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

use super::parts::SMALLEST_PROGRAM;
use super::run_checked_command;
use crate::build_cache::BuildCache;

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
const ENV_BUILD_JOBS: &str = "AIC_BUILD_JOBS";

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
    pub file: &'a str,
    pub flags: Vec<String>,
    /// What an error says that `aic` was doing.
    pub action: &'a str,
    /// The C runtime with [`AS_BITCODE`] in its flags. The object gets the functions of it
    /// that the program needs, and LLVM can put them into their callers.
    pub joined: Option<Box<Source<'a>>>,
}

/// `clang` then writes a file that can be joined with a program. It does this itself, so it
/// needs no linker that can optimize.
pub(super) const AS_BITCODE: &str = "-emit-llvm";
/// Older versions of `clang` ignore the option for a program in LLVM IR.
pub(super) const FIRST_CLANG_THAT_JOINS: u32 = 18;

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

    /// The objects of `sources`, in the same order. It starts several calls of `clang` at a
    /// time.
    pub(super) fn all(&self, sources: &[Source]) -> anyhow::Result<Vec<PathBuf>> {
        let next = AtomicUsize::new(0);
        let work = || {
            let mut made = Vec::new();
            while let Some(source) = sources.get(next.fetch_add(1, Ordering::Relaxed)) {
                let object = self.object(source);
                if object.is_err() {
                    next.store(sources.len(), Ordering::Relaxed);
                }
                made.push(object);
            }
            made
        };
        let limit = std::env::var(ENV_BUILD_JOBS).ok();
        let limit = limit.and_then(|limit| limit.trim().parse().ok());
        let processors = std::thread::available_parallelism().map_or(1, usize::from);
        let threads = limit.unwrap_or(processors).min(sources.len());
        let made: anyhow::Result<Vec<PathBuf>> = std::thread::scope(|scope| {
            let threads: Vec<_> = (1..threads).map(|_| scope.spawn(work)).collect();
            let mut made = work();
            for thread in threads {
                made.extend(thread.join().expect("a thread that builds objects"));
            }
            made.into_iter().collect()
        });
        made?;
        Ok(sources.iter().map(|source| self.path_of(source)).collect())
    }

    /// Makes all objects again and does not look into the cache, but puts them there.
    /// Whether one of them is another one now.
    pub(super) fn make_again(&mut self, sources: &[Source]) -> anyhow::Result<bool> {
        let read = |path: PathBuf| fs::read(path).ok();
        let before: Vec<_> = sources
            .iter()
            .map(|source| read(self.path_of(source)))
            .collect();
        self.reads_cache = false;
        let after = self.all(sources)?.into_iter().map(read);
        Ok(!before.into_iter().eq(after))
    }

    fn path_of(&self, source: &Source) -> PathBuf {
        let is_bitcode = source.flags.iter().any(|flag| flag == AS_BITCODE);
        let extension = if is_bitcode { "bc" } else { "o" };
        self.folder.join(source.file).with_extension(extension)
    }

    fn object(&self, source: &Source) -> anyhow::Result<PathBuf> {
        let object = self.path_of(source);
        let cached = self.cache.and_then(|cache| {
            let key = self.key(source)?;
            Some((cache, key))
        });
        if let Some((cache, key)) = cached.as_ref().filter(|_| self.reads_cache) {
            if let Some(content) = cache.get(key) {
                fs::write(&object, content)
                    .with_context(|| format!("failed to write {}", object.display()))?;
                self.from_cache.fetch_add(1, Ordering::Relaxed);
                return Ok(object);
            }
        }
        match &source.joined {
            None => {
                let input = self.folder.join(source.file);
                self.compile(source, &[], &input, &object)?;
            }
            Some(runtime) => self.compile_joined(source, runtime, &object)?,
        }
        self.made.fetch_add(1, Ordering::Relaxed);
        if let Some((cache, key)) = &cached {
            if let Ok(content) = fs::read(&object) {
                cache.put(key, &content);
            }
        }
        Ok(object)
    }

    fn compile(
        &self,
        source: &Source,
        options: &[&OsStr],
        input: &Path,
        output: &Path,
    ) -> anyhow::Result<()> {
        let mut command = self.command(source);
        command.args(options).arg("-c").arg(input);
        command.arg("-o").arg(output);
        run_checked_command(command, self.clang, source.action)
    }

    /// The program is optimized by itself first, as before a link with optimization. In one
    /// step LLVM finds less in some loops: a program that changes a list needed 15 % more
    /// instructions. A large program gets one step, because the first one takes a sixth of
    /// the time.
    fn compile_joined(
        &self,
        source: &Source,
        runtime: &Source,
        object: &Path,
    ) -> anyhow::Result<()> {
        let runtime = self.object(runtime)?;
        let mut program = self.folder.join(source.file);
        let is_large = |about: fs::Metadata| about.len() >= SMALLEST_PROGRAM as u64;
        if !fs::metadata(&program).is_ok_and(is_large) {
            let optimized = object.with_extension("bc");
            self.compile(source, &["-flto=full".as_ref()], &program, &optimized)?;
            program = optimized;
        }
        let join = [
            "-Xclang".as_ref(),
            "-mlink-builtin-bitcode".as_ref(),
            "-Xclang".as_ref(),
            runtime.as_os_str(),
        ];
        self.compile(source, &join, &program, object)
    }

    fn command(&self, source: &Source) -> Command {
        let mut command = Command::new(&self.program);
        command.args(&source.flags);
        command
    }

    /// Nothing when some part of it is not known.
    fn key(&self, source: &Source) -> Option<String> {
        let is_c = source.file.ends_with(".c");
        let surroundings = {
            let mut known = self.surroundings.lock().ok()?;
            let of_flags = known.entry((is_c, source.flags.clone())).or_default();
            Arc::clone(of_flags)
        };
        let input = self.folder.join(source.file);
        let text = || match is_c {
            false => fs::read(&input).ok(),
            true => {
                // The headers are in this text.
                let mut run = self.command(source);
                let run = run.arg("-E").arg(&input).output().ok()?;
                let text = run.status.success().then_some(run.stdout)?;
                Some(self.without_folder(&text))
            }
        };
        // Each of them starts `clang`, so a small program would wait for all.
        let (surroundings, text, runtime) = std::thread::scope(|scope| {
            let text = scope.spawn(text);
            let runtime = source.joined.as_deref();
            let runtime = runtime.map(|runtime| scope.spawn(|| self.key(runtime)));
            let surroundings = surroundings.get_or_init(|| self.surroundings_of(source));
            (
                surroundings,
                text.join().expect("a thread that reads a source"),
                runtime.map(|key| key.join().expect("a thread that makes a key")),
            )
        });
        let mut key = surroundings.clone()?;
        key.add(text?);
        if let Some(runtime) = runtime {
            key.add(runtime?);
        }
        Some(key.finish())
    }

    /// The start of the key: everything but the text.
    fn surroundings_of(&self, source: &Source) -> Option<Key> {
        let input = self.folder.join(source.file);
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
    let mut result = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((first, after)) = rest.split_first() {
        if rest.starts_with(from) && !from.is_empty() {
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
