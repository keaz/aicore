//! Writes each source that a test compiles into a folder, for the corpus of the port
//! (`docs/selfhost/port-plan.md`).
//!
//! It does nothing without the variable `LIYANA_RECORD_CORPUS`, which names the folder.
//! Three programs contain this file: the test files, the unit tests of the library, and
//! `tests/port/recorder.rs`, which stands in front of the compiler. So it uses only `std`.
//! `scripts/port/corpus.py` reads the records.

// Each of the three programs needs only a part of it.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

pub const VARIABLE: &str = "LIYANA_RECORD_CORPUS";

/// The present name of each file and the one from before.
const MANIFEST: [&str; 2] = ["liyana.toml", "aic.toml"];
const WORKSPACE: [&str; 2] = ["liyana.workspace.toml", "aic.workspace.toml"];
const LOCKFILE: [&str; 2] = ["liyana.lock", "aic.lock"];

/// The parts of a record: a name and bytes. A name can come more than once.
pub type Fields = Vec<(String, Vec<u8>)>;

/// Each part is its name, the number of its bytes, and the bytes.
pub fn encode(fields: &Fields) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (name, value) in fields {
        bytes.extend(format!("{name} {}\n", value.len()).bytes());
        bytes.extend(value);
        bytes.push(b'\n');
    }
    bytes
}

pub fn decode(mut bytes: &[u8]) -> Fields {
    let mut fields = Fields::new();
    while !bytes.is_empty() {
        let end = bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .expect("a name");
        let head = std::str::from_utf8(&bytes[..end]).expect("a name in UTF-8");
        let (name, length) = head.split_once(' ').expect("a name and a length");
        let length: usize = length.parse().expect("a length");
        let value = &bytes[end + 1..end + 1 + length];
        fields.push((name.to_string(), value.to_vec()));
        bytes = &bytes[end + 2 + length..];
    }
    fields
}

/// Writes the file under a second name first, so that no reader sees a part of it.
pub fn write_whole(file: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let part = file.with_extension(format!("{}-{next}.part", std::process::id()));
    fs::write(&part, bytes)?;
    fs::rename(&part, file)
}

fn path_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().into_owned().into_bytes()
}

/// Who compiles: the program with the tests, its file, and the test.
#[derive(Clone, Debug)]
pub struct Caller {
    /// The folder for the records.
    pub folder: PathBuf,
    pub program: PathBuf,
    /// The file as `file!()` names it, or nothing for the unit tests of the library.
    pub file: String,
    pub test: String,
    pub repository: PathBuf,
    /// The folders where the tests write files.
    pub temporary: Vec<PathBuf>,
}

impl Caller {
    pub fn fields(&self) -> Fields {
        let mut fields: Fields = vec![
            ("folder".into(), path_bytes(&self.folder)),
            ("program".into(), path_bytes(&self.program)),
            ("file".into(), self.file.clone().into_bytes()),
            ("test".into(), self.test.clone().into_bytes()),
            ("repository".into(), path_bytes(&self.repository)),
        ];
        let temporary = self.temporary.iter();
        fields.extend(temporary.map(|path| ("temporary".to_string(), path_bytes(path))));
        fields
    }

    pub fn of_fields(fields: &Fields) -> Self {
        let all = |name: &str| {
            let values = fields.iter().filter(|(it, _)| it == name);
            let texts = values.map(|(_, value)| String::from_utf8_lossy(value).into_owned());
            texts.collect::<Vec<_>>()
        };
        let one = |name: &str| all(name).pop().expect("each part of a caller");
        Caller {
            folder: one("folder").into(),
            program: one("program").into(),
            file: one("file"),
            test: one("test"),
            repository: one("repository").into(),
            temporary: all("temporary").into_iter().map(PathBuf::from).collect(),
        }
    }

    /// The source is under a folder of its own that a test made. The repository can be under a
    /// temporary folder too. Then only a temporary folder inside it counts for its files.
    fn is_temporary(&self, folder: &Path) -> bool {
        let repository = canonical(&self.repository);
        let mut roots = self.temporary.iter().map(|root| canonical(root));
        roots.any(|root| {
            let has_both = repository.starts_with(&root) && folder.starts_with(&repository);
            folder != root && folder.starts_with(&root) && !has_both
        })
    }

    /// The path of a file of the repository, but not of one that a build or a test wrote.
    pub fn in_repository(&self, path: &Path) -> Option<PathBuf> {
        let below = path.strip_prefix(canonical(&self.repository)).ok()?;
        (!below.starts_with("target") && !self.is_temporary(path)).then(|| below.to_path_buf())
    }

    fn write(&self, mut fields: Fields) {
        let mut all = self.fields();
        all.append(&mut fields);
        let bytes = encode(&all);
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hash);
        let folder = self.folder.join("records");
        let file = folder.join(format!("{:016x}.record", hash.finish()));
        fs::create_dir_all(&folder)
            .and_then(|()| write_whole(&file, &bytes))
            .unwrap_or_else(|error| panic!("cannot write the record {}: {error}", file.display()));
    }

    /// A test compiles the files that `arguments` name, in the folder `current`.
    pub fn command(&self, current: &Path, arguments: &[String]) {
        let command = |fields: &mut Fields| {
            fields.push(("in".into(), path_bytes(&canonical(current))));
            let arguments = arguments.iter();
            fields.extend(arguments.map(|it| ("argument".to_string(), it.clone().into_bytes())));
        };
        let mut inputs = arguments
            .iter()
            .filter(|argument| !argument.is_empty() && !argument.starts_with('-'))
            .map(|argument| current.join(argument))
            .filter(|path| is_input(path))
            .collect::<Vec<_>>();
        // The values of options such as `--project=folder`.
        let values = arguments
            .iter()
            .filter_map(|argument| argument.split_once('='));
        inputs.extend(
            values
                .filter(|(name, value)| name.starts_with("--") && !value.is_empty())
                .map(|(_, value)| current.join(value))
                .filter(|path| is_input(path)),
        );
        // `liyana check` alone checks the package of the folder.
        if inputs.is_empty() && root_with_manifest(&canonical(current)).is_some() {
            inputs.push(current.to_path_buf());
        }
        self.inputs(&inputs, command);
    }

    /// A test gives the file or the folder `input` to the function `call` of the library.
    pub fn path(&self, call: &str, input: &Path) {
        let current = std::env::current_dir().expect("the working folder");
        let input = current.join(input);
        if !input.exists() {
            return;
        }
        let name = path_bytes(&canonical(&input));
        self.inputs(&[input], |fields| {
            fields.push(("call".into(), call.as_bytes().to_vec()));
            fields.push(("of".into(), name.clone()));
        });
    }

    /// A test gives a text to the function `call` of the library.
    pub fn text(&self, call: &str, file: &str, text: &str) {
        self.write(vec![
            ("call".into(), call.as_bytes().to_vec()),
            ("of".into(), file.as_bytes().to_vec()),
            ("text".into(), text.as_bytes().to_vec()),
        ]);
    }

    /// Like [`Caller::path`], with other texts for some files, as an editor has them.
    ///
    /// A text for a file of the repository, such as a new module of `std`, is an input too.
    pub fn open(&self, call: &str, input: &Path, texts: &BTreeMap<PathBuf, String>) {
        let input = &canonical(input);
        let others = texts.iter().filter(|(path, _)| *path != input);
        for (path, text) in others.filter(|(path, _)| self.in_repository(path).is_some()) {
            self.text(call, &path.to_string_lossy(), text);
        }
        let name = path_bytes(&canonical(input));
        self.inputs_with(&[input.to_path_buf()], texts, |fields| {
            fields.push(("call".into(), call.as_bytes().to_vec()));
            fields.push(("of".into(), name.clone()));
        });
    }

    fn inputs(&self, inputs: &[PathBuf], command: impl Fn(&mut Fields)) {
        self.inputs_with(inputs, &BTreeMap::new(), command);
    }

    fn inputs_with(
        &self,
        inputs: &[PathBuf],
        texts: &BTreeMap<PathBuf, String>,
        command: impl Fn(&mut Fields),
    ) {
        let mut trees: Vec<Tree> = Vec::new();
        for input in inputs {
            let input = canonical(input);
            let is_changed = texts.contains_key(&input);
            if let Some(path) = self.in_repository(&input).filter(|_| !is_changed) {
                // The whole repository is no entry, for example as the folder of an editor.
                if path.as_os_str().is_empty() {
                    continue;
                }
                let mut fields = vec![("tracked".to_string(), path_bytes(&path))];
                command(&mut fields);
                self.write(fields);
                continue;
            }
            let mut tree = Tree::of(&input);
            // The compiler finds a file that only the editor has when it looks for modules.
            let is_whole = input.is_dir() || tree.files.len() > 1;
            let new = texts
                .keys()
                .filter(|it| **it == input || (is_whole && it.starts_with(&tree.root)));
            tree.files.extend(new.cloned());
            // Files of one folder that a test made are one entry, such as the two programs
            // of `liyana diff`.
            while let Some(at) = trees
                .iter()
                .position(|it| self.is_temporary(&common_folder(&it.root, &tree.root)))
            {
                tree = tree.with(trees.remove(at));
            }
            trees.push(tree);
        }
        for tree in trees {
            let mut fields = vec![("root".to_string(), path_bytes(&tree.root))];
            command(&mut fields);
            let mut has_source = false;
            for path in &tree.files {
                // A file that another process removed at this moment is no input.
                let text = texts.get(&canonical(path)).cloned().map(String::into_bytes);
                let Some(bytes) = text.or_else(|| fs::read(path).ok()) else {
                    continue;
                };
                if is_program(&bytes) {
                    continue;
                }
                let name = path
                    .strip_prefix(&tree.root)
                    .expect("a file below its folder");
                fields.push(("name".into(), path_bytes(name)));
                fields.push(("text".into(), bytes));
                has_source |= is_source(path);
            }
            if has_source {
                self.write(fields);
            }
        }
    }
}

/// The messages of a test for one process of `liyana lsp` or `liyana daemon`.
///
/// A read of the input can end in the middle of a message, or have several of them. So the
/// records come from whole messages only, one after the other.
pub struct Conversation {
    caller: Caller,
    /// The working folder of the process, and its arguments.
    folder: PathBuf,
    arguments: Vec<String>,
    is_lsp: bool,
    /// What came and is not a whole message yet.
    waiting: Vec<u8>,
    /// The texts of the files that are open in the editor.
    texts: BTreeMap<PathBuf, String>,
    /// The folder that the editor shows.
    root: Option<PathBuf>,
    /// The process answers nothing more.
    is_over: bool,
}

impl Conversation {
    /// Nothing for a command that reads no messages.
    pub fn new(caller: Caller, folder: &Path, arguments: &[String]) -> Option<Self> {
        let has = |name: &str| arguments.iter().any(|argument| argument == name);
        (has("lsp") || has("daemon")).then(|| Conversation {
            caller,
            folder: folder.to_path_buf(),
            arguments: arguments.to_vec(),
            is_lsp: has("lsp"),
            waiting: Vec::new(),
            texts: BTreeMap::new(),
            root: None,
            is_over: false,
        })
    }

    /// The next bytes of the input. Take the messages with [`Conversation::next_message`].
    pub fn add(&mut self, bytes: &[u8]) {
        self.waiting.extend(bytes);
    }

    /// The bytes of the next whole message for the process. Its record is written already.
    pub fn next_message(&mut self) -> Option<Vec<u8>> {
        let (start, end) = match self.is_lsp {
            true => lsp_message(&self.waiting)?,
            false => (0, self.waiting.iter().position(|byte| *byte == b'\n')? + 1),
        };
        let bytes: Vec<u8> = self.waiting.drain(..end).collect();
        self.message(&bytes[start..]);
        Some(bytes)
    }

    /// The bytes behind the last whole message, at the end of the input.
    pub fn rest(&mut self) -> Vec<u8> {
        let bytes = std::mem::take(&mut self.waiting);
        // `liyana daemon` takes a last line without its end.
        if !self.is_lsp {
            self.message(&bytes);
        }
        bytes
    }

    /// Records what the process compiles for one message.
    fn message(&mut self, message: &[u8]) {
        if self.is_over {
            return;
        }
        let strings = strings_of_json(&String::from_utf8_lossy(message));
        let first = |name: &str| strings.iter().find(|(key, _)| key == name);
        let method = first("method").map_or("", |(_, method)| method);
        if matches!(method, "shutdown" | "exit") {
            // Nobody reads a message behind it.
            self.is_over = true;
            return;
        }
        if let Some((_, uri)) = first("uri") {
            let file = canonical(&self.path_of(uri));
            let text = strings.iter().rfind(|(key, _)| key == "text");
            match (method, text) {
                (
                    "textDocument/didOpen" | "textDocument/didChange" | "textDocument/didSave",
                    Some((_, text)),
                ) => {
                    self.texts.insert(file, text.clone());
                }
                ("textDocument/didClose", _) => {
                    self.texts.remove(&file);
                }
                _ => {}
            }
        }
        if let Some((_, root)) = first("rootUri").filter(|_| method == "initialize") {
            self.root = Some(self.path_of(root));
        }
        let mut inputs = Vec::new();
        for (key, value) in strings.iter().filter(|(key, _)| key != "text") {
            let path = self.path_of(value);
            let is_named = is_input(&path) || (key == "uri" && is_source(&path));
            if is_named && !inputs.contains(&path) {
                inputs.push(path);
            }
        }
        // It asks for the names of the whole folder, and has no path.
        if method == "workspace/symbol" {
            inputs.extend(self.root.clone().filter(|root| is_input(root)));
        }
        let command = |fields: &mut Fields| {
            fields.push(("in".into(), path_bytes(&canonical(&self.folder))));
            let arguments = self.arguments.iter();
            fields.extend(arguments.map(|it| ("argument".to_string(), it.clone().into_bytes())));
        };
        self.caller.inputs_with(&inputs, &self.texts, command);
    }

    /// The file of a URI, or of a path as `liyana daemon` gets it.
    fn path_of(&self, value: &str) -> PathBuf {
        let Some(path) = value.strip_prefix("file://") else {
            return self.folder.join(value);
        };
        let mut bytes = Vec::with_capacity(path.len());
        let mut rest = path.as_bytes();
        while let Some((first, after)) = rest.split_first() {
            // `%20` is one byte of the path.
            let digits = after.get(..2).and_then(|it| std::str::from_utf8(it).ok());
            let digits = digits.filter(|it| *first == b'%' && !it.starts_with('+'));
            let byte = digits.and_then(|it| u8::from_str_radix(it, 16).ok());
            bytes.push(byte.unwrap_or(*first));
            rest = if byte.is_some() { &after[2..] } else { after };
        }
        PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Where the text of the first message starts and ends, when all of it is there. The lines
/// before it say how long it is.
fn lsp_message(bytes: &[u8]) -> Option<(usize, usize)> {
    let mut length = None;
    let mut at = 0;
    loop {
        let end = at + bytes[at..].iter().position(|byte| *byte == b'\n')? + 1;
        let line = String::from_utf8_lossy(&bytes[at..end]);
        let line = line.trim_end_matches(['\r', '\n']);
        at = end;
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    // Without a length `liyana lsp` ends with an error, so it gets the lines at once.
    let end = at + length.unwrap_or(0);
    (bytes.len() >= end).then_some((at, end))
}

pub fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn common_folder(a: &Path, b: &Path) -> PathBuf {
    let pairs = a.components().zip(b.components());
    pairs.take_while(|(a, b)| a == b).map(|(a, _)| a).collect()
}

/// Whether the file is a source. The second ending is the one from before the language was
/// called Liyana.
pub fn is_source(path: &Path) -> bool {
    let ending = path.extension();
    ending.is_some_and(|ending| ending == "liy" || ending == "aic")
}

/// A program or an object file that a build wrote, for tests with a name such as `tool.aic`.
/// The compiler leaves it out too, and each system writes other bytes.
fn is_program(bytes: &[u8]) -> bool {
    let first = [&b"\x7fELF"[..], b"\xcf\xfa\xed\xfe", b"!<arch>\n", b"\0asm"];
    first.iter().any(|it| bytes.starts_with(it))
}

/// An argument of the compiler that has a source: a source, a manifest, or their folder.
fn is_input(path: &Path) -> bool {
    if path.is_dir() {
        return root_with_manifest(&canonical(path)).is_some() || !files_below(path).is_empty();
    }
    path.is_file() && (is_source(path) || is_one_of(path, MANIFEST) || is_one_of(path, WORKSPACE))
}

fn is_one_of(path: &Path, names: [&str; 2]) -> bool {
    let name = path.file_name().unwrap_or_default();
    names.iter().any(|known| name == *known)
}

fn has_one_of(folder: &Path, names: [&str; 2]) -> bool {
    names.iter().any(|name| folder.join(name).is_file())
}

/// The folder of the package, or of the workspace around it.
fn root_with_manifest(folder: &Path) -> Option<PathBuf> {
    let package = folder
        .ancestors()
        .find(|it| has_one_of(it, MANIFEST) || has_one_of(it, WORKSPACE))?;
    let workspace = package.ancestors().find(|it| has_one_of(it, WORKSPACE));
    Some(workspace.unwrap_or(package).to_path_buf())
}

/// The sources, manifests and lockfiles below a folder. The compiler does not look into
/// the folders that this function leaves out.
fn files_below(folder: &Path) -> BTreeSet<PathBuf> {
    let mut files = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        if !seen.insert(canonical(&folder)) {
            continue;
        }
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || matches!(name.as_str(), "target" | "node_modules") {
                continue;
            }
            if path.is_dir() {
                folders.push(path);
            } else if is_source(&path)
                || [MANIFEST, WORKSPACE, LOCKFILE]
                    .into_iter()
                    .any(|names| is_one_of(&path, names))
            {
                files.insert(path);
            }
        }
    }
    files
}

/// The folders that the manifest names with `path = "..."`.
fn dependencies(manifest: &Path) -> Vec<PathBuf> {
    let text = fs::read(manifest).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let folder = manifest.parent().expect("the folder of a manifest");
    let mut found = Vec::new();
    for part in text.split("path").skip(1) {
        let Some(value) = part.trim_start().strip_prefix('=') else {
            continue;
        };
        let Some(value) = value.trim_start().strip_prefix('"') else {
            continue;
        };
        if let Some((path, _)) = value.split_once('"') {
            found.push(folder.join(path));
        }
    }
    found.retain(|path| path.is_dir());
    found
}

/// The strings of JSON that are values, each with its key. In a list it is the key of the
/// list.
fn strings_of_json(text: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut key = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('"') {
        let mut value = String::new();
        let mut units = Vec::new();
        let mut chars = rest[start + 1..].char_indices();
        let mut end = rest.len();
        while let Some((at, char)) = chars.next() {
            let escaped = match char {
                '"' => {
                    end = start + 1 + at + 1;
                    break;
                }
                '\\' => chars.next().map(|(_, char)| char).unwrap_or_default(),
                _ => {
                    value.push(char);
                    continue;
                }
            };
            match escaped {
                'n' => value.push('\n'),
                'r' => value.push('\r'),
                't' => value.push('\t'),
                'b' => value.push('\u{8}'),
                'f' => value.push('\u{c}'),
                'u' => {
                    let digits: String = chars.by_ref().take(4).map(|(_, char)| char).collect();
                    units.push(u16::from_str_radix(&digits, 16).unwrap_or(0xfffd));
                    // The first half of a pair waits for the second one.
                    if !(0xd800..0xdc00).contains(units.last().expect("a unit")) {
                        value.push_str(&String::from_utf16_lossy(&units));
                        units.clear();
                    }
                }
                other => value.push(other),
            }
        }
        rest = &rest[end..];
        match rest.trim_start().starts_with(':') {
            true => key = value,
            false => found.push((key.clone(), value)),
        }
    }
    found
}

/// The source imports a module that is not in `std`.
fn imports_a_module(source: &[u8]) -> bool {
    let text = String::from_utf8_lossy(source);
    let mut words = text.split(|c: char| c.is_whitespace() || c == ';');
    while let Some(word) = words.next() {
        if word == "import" {
            let name = words.find(|word| !word.is_empty()).unwrap_or_default();
            if name != "std" && !name.starts_with("std.") {
                return true;
            }
        }
    }
    false
}

/// An input with all files that the compiler can read for it.
struct Tree {
    root: PathBuf,
    files: BTreeSet<PathBuf>,
}

impl Tree {
    fn of(input: &Path) -> Self {
        let folder = match input.is_dir() {
            true => input,
            false => input.parent().expect("the folder of a file"),
        };
        let mut tree = match root_with_manifest(folder) {
            Some(root) => Tree {
                files: files_below(&root),
                root,
            },
            None => {
                let imports = || imports_a_module(&fs::read(input).unwrap_or_default());
                let files = match input.is_dir() || imports() {
                    true => files_below(folder),
                    false => BTreeSet::new(),
                };
                Tree {
                    files,
                    root: folder.to_path_buf(),
                }
            }
        };
        if input.is_file() {
            tree.files.insert(input.to_path_buf());
        }
        let mut seen = BTreeSet::new();
        loop {
            let manifests = tree.files.iter().filter(|file| is_one_of(file, MANIFEST));
            let folders = manifests.flat_map(|file| dependencies(file));
            let folders = folders.map(|folder| canonical(&folder));
            let new = folders
                .filter(|it| !seen.contains(it))
                .collect::<BTreeSet<_>>();
            if new.is_empty() {
                return tree;
            }
            for folder in new {
                tree = tree.with(Tree {
                    files: files_below(&folder),
                    root: folder.clone(),
                });
                seen.insert(folder);
            }
        }
    }

    fn with(mut self, other: Tree) -> Self {
        self.root = common_folder(&self.root, &other.root);
        self.files.extend(other.files);
        self
    }
}

thread_local! {
    /// The test that started this thread, see [`in_new_thread`].
    static TEST: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The library works on an input that is recorded.
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

/// The folder for the records, when the tests record.
pub fn folder() -> Option<&'static Path> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = std::env::var_os(VARIABLE).filter(|it| !it.is_empty())?;
            let folder = std::path::absolute(folder).expect("the folder for the records");
            fs::create_dir_all(&folder).expect("make the folder for the records");
            Some(folder)
        })
        .as_deref()
}

/// The name of the test. The harness gives it to the thread of the test.
pub fn test() -> String {
    let of_parent = TEST.with(|test| test.borrow().clone());
    of_parent.unwrap_or_else(|| {
        let name = std::thread::current().name().map(str::to_string);
        name.unwrap_or_default()
    })
}

/// Gives `work` for a new thread the name of the test that starts the thread.
pub fn in_new_thread<R>(work: impl FnOnce() -> R + Send) -> impl FnOnce() -> R + Send {
    let test = test();
    let is_inside = INSIDE.with(Cell::get);
    move || {
        TEST.with(|it| *it.borrow_mut() = Some(test));
        INSIDE.with(|it| it.set(is_inside));
        work()
    }
}

/// Does work that only the first test does, and that is for all tests of the file: which one
/// is the first changes with each run. The records name `function`, the one that does it.
pub fn for_all_tests<R>(function: &str, work: impl FnOnce() -> R) -> R {
    let test = TEST.with(|it| it.replace(Some(function.to_string())));
    let result = work();
    TEST.with(|it| it.replace(test));
    result
}

/// While it lives, the library reads only parts of an input that is recorded.
pub struct Inside(bool);

pub fn inside() -> Inside {
    Inside(INSIDE.with(|it| it.replace(true)))
}

impl Drop for Inside {
    fn drop(&mut self) {
        INSIDE.with(|it| it.set(self.0));
    }
}

/// A unit test of the library parses `text`. The parts of it that the library parses while
/// the result lives are not recorded.
pub fn text_in_library(call: &str, file: &str, text: &str) -> Inside {
    if let Some(caller) = caller("") {
        caller.text(call, file, text);
    }
    inside()
}

/// A unit test of the library loads `input`, with `texts` for the files that are open.
pub fn input_in_library(call: &str, input: &Path, texts: &BTreeMap<PathBuf, String>) -> Inside {
    if let Some(caller) = caller("") {
        caller.open(call, input, texts);
    }
    inside()
}

/// The caller for this test of `file`, when the tests record.
pub fn caller(file: &str) -> Option<Caller> {
    let folder = folder()?;
    if INSIDE.with(Cell::get) {
        return None;
    }
    let mut temporary = vec![std::env::temp_dir()];
    temporary.extend(option_env!("CARGO_TARGET_TMPDIR").map(PathBuf::from));
    Some(Caller {
        folder: folder.to_path_buf(),
        program: std::env::current_exe().expect("the path of the tests"),
        file: file.to_string(),
        test: test(),
        repository: PathBuf::from(option_env!("CARGO_MANIFEST_DIR").expect("a build of cargo")),
        temporary,
    })
}
