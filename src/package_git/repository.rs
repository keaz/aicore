//! The only place that runs `git`, together with [`checkout`](super::checkout).
//!
//! `git` never makes a checkout for `liyana`. It fetches into an empty repository in a scratch
//! folder, and `liyana` writes the files from its objects. So no hook, no filter and no setting
//! of the user changes a file, and a package has the same files on each computer.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, ErrorKind, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, ChildStdout, Command, Stdio};

use super::Wanted;
use crate::package_workflow::is_name_in_package;
use crate::program_guard::Program;
use crate::project_files::ProjectFile;
use crate::source_files::is_source;

/// What `git` said, or what is wrong with the repository.
type Problem = String;

const WANTED: &str = "refs/aic/wanted";

/// Settings of `git` that belong to another repository. They are set while `liyana` runs in a
/// hook, and would lead `git` there.
const OF_ANOTHER_REPOSITORY: [&str; 9] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_SHALLOW_FILE",
    "GIT_NAMESPACE",
    "GIT_CEILING_DIRECTORIES",
];

/// A repository without a working folder, for one fetch, or the `.git` folder of a
/// checkout (see [`Checkout`](super::checkout::Checkout)).
pub(super) struct Repository {
    folder: PathBuf,
}

/// A file of a commit.
pub(super) struct Entry {
    pub(super) kind: EntryKind,
    pub(super) object: String,
    /// The path in the repository, with `/`.
    pub(super) path: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EntryKind {
    File,
    Link,
    Submodule,
}

impl Repository {
    /// Makes the repository in `folder`, for commits as long as `commit`.
    pub(super) fn new(folder: PathBuf, commit: &str) -> Result<Self, Problem> {
        fs::create_dir_all(&folder).map_err(|error| cannot("create", &folder, &error))?;
        let repository = Self { folder };
        let mut git = repository.git(["init", "--quiet", "--bare", "--template="]);
        if commit.len() == 64 {
            git.arg("--object-format=sha256");
        }
        run(&mut git)?;
        Ok(repository)
    }

    /// The tags of the repository at `address` with their commits.
    pub(super) fn tags_of(&self, address: &str) -> Result<BTreeMap<String, String>, Problem> {
        let output = run(self.git(["ls-remote", "--tags", "--"]).arg(address))?;
        let mut tags = BTreeMap::new();
        for line in String::from_utf8_lossy(&output).lines() {
            let Some((object, name)) = line.split_once('\t') else {
                continue;
            };
            let Some(tag) = name.strip_prefix("refs/tags/") else {
                continue;
            };
            // A tag with a message is an object of its own: `v1` has the object, and the next
            // line `v1^{}` has the commit.
            let tag = tag.strip_suffix("^{}").unwrap_or(tag);
            tags.insert(tag.to_string(), object.to_string());
        }
        Ok(tags)
    }

    /// Gets a commit without its history, and returns it.
    pub(super) fn fetch(&self, address: &str, wanted: &Wanted) -> Result<String, Problem> {
        let get = |options: &[&str], names: &[&str]| {
            let mut git = self.git(["fetch", "--quiet", "--no-tags"]);
            run(git.args(options).arg("--").arg(address).args(names))
        };
        match wanted {
            Wanted::Tag(tag) => {
                get(&["--depth=1"], &[&format!("refs/tags/{tag}:{WANTED}")])?;
            }
            Wanted::Commit(commit) => {
                let alone = get(&["--depth=1"], &[&format!("{commit}:{WANTED}")]);
                if alone.is_err() {
                    // Some servers give only the commits that have a name.
                    get(
                        &[],
                        &[
                            "refs/heads/*:refs/aic/heads/*",
                            "refs/tags/*:refs/aic/tags/*",
                        ],
                    )?;
                    return self
                        .commit(commit)
                        .map_err(|_| format!("it has no commit `{commit}`"));
                }
            }
        }
        self.commit(WANTED)
    }

    /// The repository in the existing folder `folder`.
    pub(super) fn at(folder: PathBuf) -> Self {
        Self { folder }
    }

    pub(super) fn commit(&self, name: &str) -> Result<String, Problem> {
        let mut git = self.git(["rev-parse", "--verify", "--quiet", "--end-of-options"]);
        let output = run(git.arg(format!("{name}^{{commit}}")))?;
        Ok(String::from_utf8_lossy(&output).trim().to_string())
    }

    /// The files of `commit`.
    pub(super) fn entries(&self, commit: &str) -> Result<Vec<Entry>, Problem> {
        let list = run(self.git(["ls-tree", "-r", "-z", "--full-tree"]).arg(commit))?;
        let entries = list.split(|byte| *byte == 0).filter(|it| !it.is_empty());
        let entries = entries.map(|entry| {
            let entry = std::str::from_utf8(entry)
                .map_err(|_| "it has a file whose name is no UTF-8".to_string())?;
            // `100644 blob <object>\t<path>`
            let (about, path) = entry.split_once('\t').unwrap_or((entry, ""));
            let mut about = about.split(' ');
            let kind = match about.next().unwrap_or_default() {
                "160000" => EntryKind::Submodule,
                "120000" => EntryKind::Link,
                _ => EntryKind::File,
            };
            let object = about.nth(1).unwrap_or_default().to_string();
            let mut parts = path.split('/');
            if parts.any(|part| matches!(part, "" | "." | "..") || part.contains('\\')) {
                return Err(format!(
                    "it has a file with the name `{path}`, which is no path"
                ));
            }
            let path = path.to_string();
            Ok(Entry { kind, object, path })
        });
        entries.collect()
    }

    /// Writes the files of `commit` into the new folder `to`.
    pub(super) fn write_files(&self, commit: &str, to: &Path) -> Result<(), Problem> {
        fs::create_dir_all(to).map_err(|error| cannot("create", to, &error))?;
        let mut objects = Objects::of(self)?;
        for Entry { kind, object, path } in self.entries(commit)? {
            if kind == EntryKind::Submodule {
                return Err(format!(
                    "it has the submodule `{path}`, and `liyana` gets no submodules"
                ));
            }
            if !path.split('/').all(is_name_in_package) {
                continue;
            }
            if kind == EntryKind::Link {
                // It can lead out of the package.
                let name = path.rsplit('/').next().unwrap_or(&path);
                if is_source(Path::new(&path)) || ProjectFile::Manifest.has_name(name) {
                    return Err(format!(
                        "`{path}` is a symbolic link, and `liyana` reads only files"
                    ));
                }
                continue;
            }
            objects.write(&object, &path, &to.join(&path))?;
        }
        Ok(())
    }

    fn git<const N: usize>(&self, arguments: [&str; N]) -> Command {
        let mut git = git_in(&self.folder);
        git.arg("--git-dir=.").args(arguments);
        git
    }
}

/// A call of `git` in `folder` with the settings that all calls have.
pub(super) fn git_in(folder: &Path) -> Command {
    let mut git = Command::new("git");
    for name in OF_ANOTHER_REPOSITORY {
        git.env_remove(name);
    }
    // An address can name another transport only through a setting of the user, for
    // example `insteadOf`. This holds then too.
    git.env("GIT_ALLOW_PROTOCOL", "https:ssh:file");
    git.env("GIT_NO_REPLACE_OBJECTS", "1");
    git.env("LC_ALL", "C");
    // A question about a checkout must not change its index.
    git.env("GIT_OPTIONAL_LOCKS", "0");
    if !io::stdin().is_terminal() {
        // Nobody can answer a question.
        git.env("GIT_TERMINAL_PROMPT", "0");
        set_unless_there(&mut git, "SSH_ASKPASS_REQUIRE", "force");
        if std::env::var_os("SSH_ASKPASS_REQUIRE").is_none() {
            git.env("SSH_ASKPASS", "false");
        }
    }
    // A server that sends nothing for a minute has stopped.
    set_unless_there(&mut git, "GIT_HTTP_LOW_SPEED_LIMIT", "1");
    set_unless_there(&mut git, "GIT_HTTP_LOW_SPEED_TIME", "60");
    for setting in [
        "core.hooksPath=/dev/null",
        "core.fsmonitor=false",
        "submodule.recurse=false",
        "fetch.recurseSubmodules=false",
        "gc.auto=0",
        "maintenance.auto=false",
    ] {
        git.args(["-c", setting]);
    }
    git.current_dir(folder);
    git
}

fn set_unless_there(git: &mut Command, name: &str, value: &str) {
    if std::env::var_os(name).is_none() {
        git.env(name, value);
    }
}

pub(super) fn cannot(what: &str, path: &Path, error: &io::Error) -> Problem {
    format!("`liyana` cannot {what} `{}`: {error}", path.display())
}

/// Starts `git`. It ends when `liyana` ends.
fn start(git: &mut Command) -> Result<Program, Problem> {
    Program::start(git).map_err(|error| match error.kind() {
        ErrorKind::NotFound => "`git` is not installed, or its folder is not in `PATH`".to_string(),
        _ => format!("`git` does not start: {error}"),
    })
}

/// The output of `git`, or its error text.
pub(super) fn run(git: &mut Command) -> Result<Vec<u8>, Problem> {
    git.stdin(Stdio::null());
    git.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut program = start(git)?;
    let mut stderr = program.stderr.take().expect("piped output");
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stderr.read_to_end(&mut text);
        text
    });
    let mut output = Vec::new();
    let stdout = program.stdout.as_mut().expect("piped output");
    let has_read = stdout.read_to_end(&mut output);
    let errors = errors.join().unwrap_or_default();
    let status = program.wait().map_err(|error| error.to_string())?;
    has_read.map_err(|error| error.to_string())?;
    if status.success() {
        return Ok(output);
    }
    let text = String::from_utf8_lossy(&errors);
    let text = first_paragraph(&text);
    Err(if text.is_empty() {
        format!("`git` ended with {status}")
    } else {
        text
    })
}

/// The first lines of `git` say what is wrong. General advice comes after an empty line.
fn first_paragraph(text: &str) -> String {
    let lines = text.trim().lines().take_while(|line| !line.is_empty());
    let lines = lines.map(|line| line.strip_prefix("fatal: ").unwrap_or(line).trim());
    let text = lines.collect::<Vec<_>>().join("; ");
    text.replace(char::is_control, " ")
}

/// A `git` that gives the content of objects.
pub(super) struct Objects {
    program: Program,
    questions: ChildStdin,
    answers: BufReader<ChildStdout>,
}

impl Objects {
    pub(super) fn of(repository: &Repository) -> Result<Self, Problem> {
        let mut git = repository.git(["cat-file", "--batch"]);
        git.stdin(Stdio::piped()).stdout(Stdio::piped());
        git.stderr(Stdio::null());
        let mut program = start(&mut git)?;
        Ok(Self {
            questions: program.stdin.take().expect("piped input"),
            answers: BufReader::new(program.stdout.take().expect("piped output")),
            program,
        })
    }

    /// Writes the content of `object` into the new file `file`, which is `path` in the
    /// repository.
    pub(super) fn write(&mut self, object: &str, path: &str, file: &Path) -> Result<(), Problem> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder).map_err(|error| cannot("create", folder, &error))?;
        }
        let mut new = OpenOptions::new();
        let mut to = new.write(true).create_new(true).open(file);
        let to = to.as_mut().map_err(|error| match error.kind() {
            ErrorKind::AlreadyExists => {
                format!("it has two files whose names are one on this disk: `{path}`")
            }
            _ => cannot("write", file, error),
        })?;
        let size = self.size_of(object).map_err(|_| {
            // The reason is the end of `git`, whatever the pipe says.
            let _ = self.program.kill();
            format!("`git` ended before it gave the file `{path}`")
        })?;
        let mut content = (&mut self.answers).take(size);
        let copied = io::copy(&mut content, to).map_err(|error| cannot("write", file, &error))?;
        let mut line_end = [0];
        if copied != size || self.answers.read_exact(&mut line_end).is_err() {
            return Err(format!("`git` ended in the middle of the file `{path}`"));
        }
        // An editor that shows the source of a package cannot change the cache by accident.
        let read_only = to.metadata().and_then(|about| {
            let mut permissions = about.permissions();
            permissions.set_readonly(true);
            to.set_permissions(permissions)
        });
        read_only.map_err(|error| cannot("write", file, &error))
    }

    /// Asks for an object. Its content comes after the answer `<object> blob <size>`.
    fn size_of(&mut self, object: &str) -> io::Result<u64> {
        writeln!(self.questions, "{object}")?;
        let mut answer = String::new();
        self.answers.read_line(&mut answer)?;
        let mut parts = answer.split_whitespace().skip(1);
        match (parts.next(), parts.next().and_then(|it| it.parse().ok())) {
            (Some("blob"), Some(size)) => Ok(size),
            _ => Err(io::Error::from(ErrorKind::InvalidData)),
        }
    }
}

impl Drop for Objects {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}
