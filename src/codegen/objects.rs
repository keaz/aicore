//! Object files from `clang`, and those of earlier builds.
//!
//! The key of an object is a checksum of the text that `clang` reads, and of all that this
//! computer adds to it. There is no list of what a program depends on: the text is made
//! anew in each build, so a changed source, interface or option is in it.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use anyhow::Context;
use sha2::{Digest, Sha256};

use super::parts::{self, SMALLEST_PROGRAM};
use super::{optimized_parts, run_checked_command};
use crate::build_cache::BuildCache;
use crate::telemetry::work;

/// Variables that change what `clang` does. Most of them also show in its arguments.
const VARIABLES_OF_CLANG: [&str; 14] = [
    "CCC_OVERRIDE_OPTIONS",
    "CLANG_CONFIG_FILE_SYSTEM_DIR",
    "CLANG_CONFIG_FILE_USER_DIR",
    "COMPILER_PATH",
    "CPATH",
    "CPLUS_INCLUDE_PATH",
    "C_INCLUDE_PATH",
    "DEVELOPER_DIR",
    "GCC_EXEC_PREFIX",
    "MACOSX_DEPLOYMENT_TARGET",
    "SDKROOT",
    "SOURCE_DATE_EPOCH",
    "TOOLCHAINS",
    "ZERO_AR_DATE",
];

/// The most calls of `clang` at a time.
const ENV_BUILD_JOBS: &str = "LIYANA_BUILD_JOBS";

/// Stands for the folder of the build, which has another name each time.
pub(super) const FOLDER_OF_BUILD: &str = "aic-build";

/// Makes the objects of one build.
pub(super) struct Objects<'a> {
    /// The name for errors.
    clang: &'a str,
    program: PathBuf,
    folder: &'a Path,
    cache: Option<&'a BuildCache>,
    /// Off after a link failed: the objects of the cache can be the reason.
    reads_cache: bool,
    from_cache: AtomicUsize,
    made: AtomicUsize,
    /// What the key has for each kind of file and its flags. Asking `clang` takes time, and
    /// the parts of a program have one answer.
    surroundings: Mutex<HashMap<(bool, Vec<String>), Arc<OnceLock<Option<Key>>>>>,
}

/// One call of `clang`.
pub(super) struct Source<'a> {
    /// The name of the file in the folder of the build.
    file: &'a str,
    flags: Vec<String>,
    /// What an error says that `liyana` was doing.
    action: &'a str,
    /// Borrow the text emitted by the compiler. The C runtime and the parts
    /// of an optimized program already have files of their own.
    llvm: Option<&'a str>,
    /// A joined program needs the runtime key for its own key. If the
    /// program misses the cache, its runtime can use the very same key.
    key: OnceLock<Option<String>>,
    /// The C runtime with [`AS_BITCODE`] in its flags. The object gets the functions of it
    /// that the program needs, and LLVM can put them into their callers.
    pub joined: Option<Box<Source<'a>>>,
}

impl<'a> Source<'a> {
    pub(super) fn new(
        file: &'a str,
        flags: Vec<String>,
        action: &'a str,
        llvm: Option<&'a str>,
    ) -> Self {
        Self {
            file,
            flags,
            action,
            llvm,
            key: OnceLock::new(),
            joined: None,
        }
    }
}

/// `clang` then writes a file that can be joined with a program. It does this itself, so it
/// needs no linker that can optimize.
pub(super) const AS_BITCODE: &str = "-emit-llvm";
/// For the C runtime that is joined with a program, and for the step that joins them.
/// `clang` 23 tunes C code on macOS for a newer processor than a program in LLVM IR, and
/// then it puts no function of one into the other.
pub(super) const NO_TUNING: [&str; 4] = ["-Xclang", "-tune-cpu", "-Xclang", ""];
/// The start of an entry of the cache that has the keys of the parts, one in each line.
const LIST_OF_PARTS: &[u8] = b"aicore parts\n";
/// Older versions of `clang` ignore the option for a program in LLVM IR.
pub(super) const FIRST_CLANG_THAT_JOINS: u32 = 18;

/// What one source gives.
struct Made {
    files: Vec<PathBuf>,
    /// The one of the cache.
    key: Option<String>,
}

/// The name of the file with the LLVM IR of a part.
pub(super) fn name_of_part(number: usize) -> String {
    format!("part-{number:03}.ll")
}

impl<'a> Objects<'a> {
    /// `folder` is an absolute path.
    pub(super) fn new(clang: &'a str, folder: &'a Path, cache: Option<&'a BuildCache>) -> Self {
        let program = file_of_program(clang);
        // Nobody knows what a script does with the arguments.
        let is_known = program.as_deref().is_some_and(|path| !is_script(path));
        Self {
            clang,
            program: program.unwrap_or_else(|| clang.into()),
            folder,
            cache: cache.filter(|_| is_known),
            reads_cache: true,
            from_cache: AtomicUsize::new(0),
            made: AtomicUsize::new(0),
            surroundings: Mutex::default(),
        }
    }

    /// How many objects `clang` did not have to make.
    pub(super) fn from_cache(&self) -> usize {
        self.from_cache.load(Ordering::Relaxed)
    }

    /// How many files the build used, with those of the cache.
    pub(super) fn used(&self) -> usize {
        self.from_cache() + self.made.load(Ordering::Relaxed)
    }

    /// The objects of `sources`, in the same order. A large program with optimization has
    /// several. It starts several calls of `clang` at a time.
    pub(super) fn all(&self, sources: &[Source]) -> anyhow::Result<Vec<PathBuf>> {
        let made = self.made_from(sources)?;
        Ok(made.into_iter().flat_map(|made| made.files).collect())
    }

    fn made_from(&self, sources: &[Source]) -> anyhow::Result<Vec<Made>> {
        let next = AtomicUsize::new(0);
        let work = || {
            let mut made = Vec::new();
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(source) = sources.get(index) else {
                    return made;
                };
                let object = self.object(source);
                if object.is_err() {
                    next.store(sources.len(), Ordering::Relaxed);
                }
                made.push(object.map(|object| (index, object)));
            }
        };
        let limit = crate::settings::var(ENV_BUILD_JOBS).ok();
        let limit = limit.and_then(|limit| limit.trim().parse().ok());
        let processors = std::thread::available_parallelism().map_or(1, usize::from);
        let threads = limit.unwrap_or(processors).min(sources.len());
        let made: anyhow::Result<Vec<(usize, Made)>> = std::thread::scope(|scope| {
            let threads: Vec<_> = (1..threads)
                .map(|_| scope.spawn(work::worker(work)))
                .collect();
            let mut made = work();
            for thread in threads {
                made.extend(thread.join().expect("a thread that builds objects"));
            }
            made.into_iter().collect()
        });
        let mut made = made?;
        made.sort_unstable_by_key(|(index, _)| *index);
        Ok(made.into_iter().map(|(_, made)| made).collect())
    }

    /// Makes all objects again and does not look into the cache, but puts them there.
    /// Whether one of them is another one than in `files`, which `all` gave.
    pub(super) fn make_again(
        &mut self,
        sources: &[Source],
        files: &[PathBuf],
    ) -> anyhow::Result<bool> {
        let read = |path: &PathBuf| fs::read(path).ok();
        let before: Vec<_> = files.iter().map(read).collect();
        self.reads_cache = false;
        let after = self.all(sources)?;
        Ok(!before.into_iter().eq(after.iter().map(read)))
    }

    fn path_of(&self, source: &Source) -> PathBuf {
        let is_bitcode = source.flags.iter().any(|flag| flag == AS_BITCODE);
        let extension = if is_bitcode { "bc" } else { "o" };
        self.folder.join(source.file).with_extension(extension)
    }

    fn object(&self, source: &Source) -> anyhow::Result<Made> {
        let object = self.path_of(source);
        let cached = self.cache.and_then(|cache| {
            let key = self.key(source)?;
            Some((cache, key))
        });
        let key = cached.as_ref().map(|(_, key)| key.clone());
        if let Some((cache, key)) = cached.as_ref().filter(|_| self.reads_cache) {
            let _read = work::phase("object_read");
            if let Some(files) = self.files_from(cache, key, &object)? {
                self.from_cache.fetch_add(files.len(), Ordering::Relaxed);
                let key = Some(key.clone());
                return Ok(Made { files, key });
            }
        }
        if let Some(text) = source.llvm {
            let path = self.folder.join(source.file);
            fs::write(&path, text)
                .with_context(|| format!("failed to write {}", path.display()))?;
        }
        let parts = match &source.joined {
            None => {
                let input = self.folder.join(source.file);
                self.compile(source, &[], &input, &object)?;
                None
            }
            Some(runtime) => self.compile_joined(source, runtime, &object)?,
        };
        let Some(parts) = parts else {
            self.made.fetch_add(1, Ordering::Relaxed);
            if let Some((cache, key)) = &cached {
                if let Ok(content) = fs::read(&object) {
                    cache.put(key, &content);
                }
            }
            let files = vec![object];
            return Ok(Made { files, key });
        };
        let keys: Option<Vec<&str>> = parts.iter().map(|part| part.key.as_deref()).collect();
        if let (Some((cache, key)), Some(keys)) = (&cached, keys) {
            cache.put(key, &[LIST_OF_PARTS, keys.join("\n").as_bytes()].concat());
        }
        let files = parts.into_iter().flat_map(|part| part.files).collect();
        Ok(Made { files, key })
    }

    /// The object with this key, or its parts. Nothing when one of them is not there.
    fn files_from(
        &self,
        cache: &BuildCache,
        key: &str,
        object: &Path,
    ) -> anyhow::Result<Option<Vec<PathBuf>>> {
        let Some(content) = cache.get(key) else {
            return Ok(None);
        };
        let write = |path: PathBuf, content: Vec<u8>| {
            fs::write(&path, content)
                .with_context(|| format!("failed to write {}", path.display()))?;
            Ok(path)
        };
        let Some(keys) = content.strip_prefix(LIST_OF_PARTS) else {
            return write(object.to_path_buf(), content).map(|path| Some(vec![path]));
        };
        let keys = String::from_utf8_lossy(keys);
        let contents: Option<Vec<_>> = keys.lines().map(|key| cache.get(key)).collect();
        let Some(contents) = contents else {
            return Ok(None);
        };
        let names = (0..).map(|number| self.folder.join(name_of_part(number)));
        let files = names.zip(contents);
        let files = files.map(|(path, content)| write(path.with_extension("o"), content));
        files.collect::<anyhow::Result<Vec<_>>>().map(Some)
    }

    fn compile(
        &self,
        source: &Source,
        options: &[&OsStr],
        input: &Path,
        output: &Path,
    ) -> anyhow::Result<()> {
        let _compile = work::phase("compile");
        let mut command = self.command(source);
        command.args(options).arg("-c").arg(input);
        command.arg("-o").arg(output);
        run_checked_command(command, self.clang, source.action)
    }

    /// The program is optimized by itself first, as before a link with optimization. In one
    /// step LLVM finds less in some loops: a program that changes a list needed 15 % more
    /// instructions. A large program does not get this step, because it takes a sixth of the
    /// time.
    ///
    /// The machine code of a large program takes three quarters of the time. So `clang`
    /// makes it from parts of the optimized program, and these are the result.
    fn compile_joined(
        &self,
        source: &Source,
        runtime: &Source,
        object: &Path,
    ) -> anyhow::Result<Option<Vec<Made>>> {
        self.object(runtime)?;
        let runtime = self.path_of(runtime);
        let mut program = self.folder.join(source.file);
        let is_large = |about: fs::Metadata| about.len() >= SMALLEST_PROGRAM as u64;
        if !fs::metadata(&program).is_ok_and(is_large) {
            let optimized = object.with_extension("bc");
            self.compile(source, &["-flto=full".as_ref()], &program, &optimized)?;
            program = optimized;
        }
        let mut join = NO_TUNING.map(OsStr::new).to_vec();
        join.extend([
            "-Xclang".as_ref(),
            "-mlink-builtin-bitcode".as_ref(),
            "-Xclang".as_ref(),
            runtime.as_os_str(),
        ]);
        let number = self.number_of_parts(source);
        if number == 1 {
            self.compile(source, &join, &program, object)?;
            return Ok(None);
        }

        let optimized = self.folder.join("optimized.ll");
        // Without its names `clang` can write a text with two values of one name.
        let as_text = ["-fno-discard-value-names", "-S", AS_BITCODE].map(OsStr::new);
        self.compile(
            source,
            &[&join[..], &as_text].concat(),
            &program,
            &optimized,
        )?;
        let only_machine_code = ["-Xclang", "-disable-llvm-passes"];
        let text = fs::read_to_string(&optimized)
            .with_context(|| format!("failed to read {}", optimized.display()))?;
        let Some(parts) = optimized_parts::divide(&text, number) else {
            self.compile(
                source,
                &only_machine_code.map(OsStr::new),
                &optimized,
                object,
            )?;
            return Ok(None);
        };
        drop(text);
        let names: Vec<String> = (0..parts.len()).map(name_of_part).collect();
        for (name, part) in names.iter().zip(parts) {
            let path = self.folder.join(name);
            fs::write(&path, part)
                .with_context(|| format!("failed to write {}", path.display()))?;
        }
        let mut flags = source.flags.clone();
        flags.extend(only_machine_code.map(str::to_string));
        let sources = names
            .iter()
            .map(|file| Source::new(file, flags.clone(), source.action, None));
        self.made_from(&sources.collect::<Vec<_>>()).map(Some)
    }

    /// Into how many parts a program goes behind the optimizer. The optimizer mixes the debug
    /// information of functions, so a program with it stays whole.
    pub(super) fn number_of_parts(&self, source: &Source) -> usize {
        if source.joined.is_none() {
            return 1;
        }
        match source.flags.iter().any(|flag| flag == "-g") {
            true => 1,
            false => source.llvm.map_or(1, parts::number_for),
        }
    }

    fn command(&self, source: &Source) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&source.flags);
        command
    }

    /// Nothing when some part of it is not known.
    fn key(&self, source: &Source) -> Option<String> {
        let _key = work::phase("object_key");
        // The source and the flags belong to this build alone. Remember a
        // failed lookup too, so that both objects agree on bypassing the cache.
        source.key.get_or_init(|| self.compute_key(source)).clone()
    }

    fn compute_key(&self, source: &Source) -> Option<String> {
        let is_c = source.file.ends_with(".c");
        let surroundings = {
            let mut known = self.surroundings.lock().ok()?;
            let of_flags = known.entry((is_c, source.flags.clone())).or_default();
            Arc::clone(of_flags)
        };
        let input = self.folder.join(source.file);
        let read = || match is_c {
            false => fs::read(&input).ok(),
            true => {
                // The headers are in this text.
                let mut run = self.command(source);
                let run = run.arg("-E").arg(&input).output().ok()?;
                let text = run.status.success().then_some(run.stdout)?;
                Some(self.without_folder(&text))
            }
        };
        // Run the driver probes and preprocessing together. Already emitted
        // LLVM needs neither a reader thread nor a round trip through a file.
        let buffer = source.llvm.map(str::as_bytes);
        let (surroundings, text, runtime) = std::thread::scope(|scope| {
            let text = buffer.is_none().then(|| scope.spawn(work::worker(read)));
            let runtime = source.joined.as_deref();
            let runtime = runtime.map(|runtime| scope.spawn(work::worker(|| self.key(runtime))));
            let surroundings = surroundings.get_or_init(|| self.surroundings_of(source));
            (
                surroundings,
                text.and_then(|job| job.join().expect("a thread that reads a source")),
                runtime.map(|key| key.join().expect("a thread that makes a key")),
            )
        });
        let mut key = surroundings.clone()?;
        key.add(buffer.or(text.as_deref())?);
        if let Some(runtime) = runtime {
            key.add(runtime?);
            key.add(self.number_of_parts(source).to_string());
            // The step that joins them has these too, and `surroundings_of` does not see it.
            key.add(NO_TUNING.join(" "));
        }
        Some(key.finish())
    }

    /// The start of the key: everything but the text.
    fn surroundings_of(&self, source: &Source) -> Option<Key> {
        let input = self.folder.join(source.file);
        if source.llvm.is_some() {
            // `clang -###` checks that the input exists. It only needs the
            // name, and one driver plan serves all parts with the same flags.
            fs::File::create(&input).ok()?;
        }
        let mut plan = self.command(source);
        plan.arg("-###").arg("-c").arg(&input);
        plan.arg("-o").arg(self.path_of(source));
        let plan = plan.output().ok().filter(|run| run.status.success())?;
        let compiler = program_in(&plan.stderr)?;
        // The name of the file is the only thing in which the parts of a program differ here.
        let name = input.file_stem()?.as_encoded_bytes();
        let plan = replace(&self.without_folder(&plan.stderr), name, b"input");

        let mut key = Key::default();
        key.add(env!("CARGO_PKG_VERSION"));
        key.add(plan);
        key.add(identity_of(&compiler)?);
        for name in VARIABLES_OF_CLANG {
            let value = std::env::var_os(name);
            key.add(format!("{name}={value:?}"));
        }
        Some(key)
    }

    fn without_folder(&self, text: &[u8]) -> Vec<u8> {
        replace(
            text,
            self.folder.as_os_str().as_encoded_bytes(),
            FOLDER_OF_BUILD.as_bytes(),
        )
    }
}

#[derive(Clone, Default)]
struct Key(Sha256);

impl Key {
    /// The length comes first, so that two lists of parts never have the same bytes.
    fn add(&mut self, part: impl AsRef<[u8]>) {
        let part = part.as_ref();
        self.0.update((part.len() as u64).to_le_bytes());
        self.0.update(part);
    }

    fn finish(self) -> String {
        format!("{:x}", self.0.finalize())
    }
}

fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    if from.is_empty() {
        return text.to_vec();
    }
    // Preprocessing the runtime gives over a megabyte of text. Use the
    // standard text search for UTF-8 and preserve arbitrary path bytes too.
    if let (Ok(text), Ok(from), Ok(to)) = (
        std::str::from_utf8(text),
        std::str::from_utf8(from),
        std::str::from_utf8(to),
    ) {
        return text.replace(from, to).into_bytes();
    }
    let mut result = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((first, after)) = rest.split_first() {
        if rest.starts_with(from) {
            result.extend_from_slice(to);
            rest = &rest[from.len()..];
        } else {
            result.push(*first);
            rest = after;
        }
    }
    result
}

/// The program that `clang -###` would start. Its line has each argument in quotes.
fn program_in(plan: &[u8]) -> Option<PathBuf> {
    let plan = std::str::from_utf8(plan).ok()?;
    let line = plan.lines().find_map(|line| line.strip_prefix(" \""))?;
    Some(PathBuf::from(line.split('"').next()?))
}

/// The files of the compiler and of the libraries of LLVM next to it. An update can keep
/// the version that `clang` prints.
fn identity_of(compiler: &Path) -> Option<String> {
    let compiler = fs::canonicalize(compiler).ok()?;
    let mut files = BTreeSet::from([compiler.clone()]);
    let libraries = compiler.parent()?.parent()?.join("lib");
    for file in fs::read_dir(libraries).into_iter().flatten().flatten() {
        let name = file.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("libLLVM") || name.starts_with("libclang-cpp") {
            files.extend(fs::canonicalize(file.path()));
        }
    }
    let mut identity = String::new();
    for file in files {
        let about = fs::metadata(&file).ok()?;
        let changed = about.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        let bytes = about.len();
        identity += &format!("{} {bytes} {changed:?}\n", file.display());
    }
    Some(identity)
}

/// The file of a program, also when it only has a name in `PATH`.
fn file_of_program(program: &str) -> Option<PathBuf> {
    let path = Path::new(program);
    if path.components().count() > 1 {
        return std::path::absolute(path).ok();
    }
    let folders = std::env::var_os("PATH")?;
    let mut paths = std::env::split_paths(&folders).map(|folder| folder.join(program));
    paths
        .find(|path| path.is_file())
        .and_then(|path| std::path::absolute(path).ok())
}

/// Whether the program is a text for another program. A file that nobody can read counts
/// as one.
fn is_script(program: &Path) -> bool {
    let mut start = [0u8; 2];
    let read = fs::File::open(program).and_then(|mut file| file.read_exact(&mut start));
    read.is_err() || &start == b"#!"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_knows_where_a_part_ends() {
        let key_of = |parts: &[&str]| {
            let mut key = Key::default();
            parts.iter().for_each(|part| key.add(part));
            key.finish()
        };
        assert_eq!(key_of(&["ab", "c"]), key_of(&["ab", "c"]));
        assert_ne!(key_of(&["ab", "c"]), key_of(&["a", "bc"]));
        assert_ne!(key_of(&["ab", ""]), key_of(&["ab"]));
    }

    #[test]
    fn the_folder_of_the_build_is_not_in_a_key() {
        assert_eq!(
            replace(b"\"/t/b-1/x.c\" /t/b-", b"/t/b-1", b"aic-build"),
            b"\"aic-build/x.c\" /t/b-"
        );
    }

    #[test]
    fn folder_replacement_keeps_non_utf8_bytes() {
        assert_eq!(
            replace(b"/a/\xff/x\xff", b"/a/\xff", b"folder"),
            b"folder/x\xff"
        );
        assert_eq!(replace("ñ ñ".as_bytes(), "ñ".as_bytes(), b"/"), b"/ /");
        assert_eq!(replace(b"same", b"", b"other"), b"same");
    }

    #[test]
    fn the_llvm_buffer_gives_the_same_key_as_the_file() {
        let folder = tempfile::tempdir().expect("a folder");
        let (clang, _) = super::super::resolve_clang_binary().expect("clang");
        let objects = Objects::new(&clang, folder.path(), None);
        let program = |text| Source::new("main.ll", vec![], "the test", text);
        let input = folder.path().join("main.ll");
        let text = "define i64 @number() { ret i64 42 }\n";
        let key = objects
            .key(&program(Some(text)))
            .expect("key from a buffer");
        // The driver needed a file name, but did not read the program.
        assert_eq!(fs::metadata(&input).expect("driver input").len(), 0);
        fs::write(&input, text).expect("the same text");
        assert_eq!(objects.key(&program(None)).as_ref(), Some(&key));
        let other = "define i64 @number() { ret i64 43 }\n";
        let edited = objects.key(&program(Some(other))).expect("the new key");
        assert_ne!(edited, key);
    }

    #[test]
    fn a_joined_key_prepares_the_runtime_key_for_just_this_build() {
        let folder = tempfile::tempdir().expect("a folder");
        let (clang, _) = super::super::resolve_clang_binary().expect("clang");
        let build = |text| {
            fs::write(folder.path().join("runtime.c"), text).expect("the runtime");
            let objects = Objects::new(&clang, folder.path(), None);
            let runtime = Source::new("runtime.c", vec![AS_BITCODE.to_string()], "a runtime", None);
            let mut program = Source::new("main.ll", vec![], "a program", Some("; unchanged\n"));
            program.joined = Some(Box::new(runtime));
            let joined = objects.key(&program).expect("the joined key");
            let runtime = program.joined.as_ref().expect("the runtime");
            let prepared = runtime.key.get().expect("a prepared runtime key");
            assert!(prepared.is_some());
            assert_eq!(&objects.key(runtime), prepared);
            joined
        };
        assert_ne!(build("int n = 1;"), build("int n = 2;"));
    }

    #[test]
    fn the_plan_of_clang_names_its_compiler() {
        let plan = b"clang version 18.1.3\nInstalledDir: /usr/bin\n \"/usr/lib/llvm-18/bin/clang\" \"-cc1\" \"-O0\"\n";
        assert_eq!(program_in(plan), Some("/usr/lib/llvm-18/bin/clang".into()));
        assert_eq!(program_in(b"clang version 18.1.3\n"), None);
    }

    #[cfg(unix)]
    #[test]
    fn an_update_of_the_compiler_shows() {
        let folder = tempfile::tempdir().expect("a folder");
        let compiler = folder.path().join("bin/clang-18");
        let library = folder.path().join("lib/libLLVM-18.so");
        for file in [&compiler, &library, &folder.path().join("lib/other.so")] {
            fs::create_dir_all(file.parent().expect("a parent")).expect("create a folder");
            fs::write(file, "old").expect("write a file");
        }
        std::os::unix::fs::symlink("clang-18", compiler.with_file_name("clang")).expect("link");
        let identity = || identity_of(&compiler.with_file_name("clang")).expect("identity");
        let mut last = identity();
        for file in [&compiler, &library] {
            fs::write(file, "newer").expect("write a file");
            assert_ne!(identity(), last, "{}", file.display());
            last = identity();
        }
        fs::write(folder.path().join("lib/other.so"), "newer").expect("write a file");
        assert_eq!(identity(), last);
        assert_eq!(identity_of(&folder.path().join("bin/missing")), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_script_is_no_compiler() {
        let folder = tempfile::tempdir().expect("a folder");
        let script = folder.path().join("clang");
        fs::write(&script, "#!/bin/sh\nexec clang \"$@\"\n").expect("write a script");
        assert!(is_script(&script));
        assert!(is_script(&folder.path().join("missing")));
        assert!(!is_script(&file_of_program("sh").expect("the shell")));
        assert_eq!(file_of_program("no-such-program"), None);
    }
}
