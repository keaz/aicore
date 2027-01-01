//! Packages from git repositories, and their cache.
//!
//! The cache is one folder for all projects of the user, with a folder for each commit. A
//! commit names its content, so an entry never changes, and it does not matter from which
//! address it came. An entry gets its name when it is complete. Then another `liyana` can read
//! it already, so only a damaged entry is ever replaced.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::diagnostics::Diagnostic;
use crate::package_workflow::{checksum_of_all_files, replace_dir};
use crate::span::Span;
use crate::suggest::closest_name;
use crate::toolchain::{earlier_home_dir, home_dir, ENV_HOME};

pub(crate) mod address;
pub(crate) mod checkout;
mod repository;

use address::{check_commit, check_tag, folder_inside, kind_of, Kind};
use repository::Repository;

/// What `liyana.toml` says about a package from git.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct GitSource {
    pub url: String,
    pub wanted: Wanted,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Wanted {
    Tag(String),
    Commit(String),
}

impl Wanted {
    pub(crate) fn shown(&self) -> String {
        match self {
            Self::Tag(tag) => format!("the tag `{tag}`"),
            Self::Commit(commit) => format!("the commit `{commit}`"),
        }
    }
}

/// A package from git in `liyana.lock`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct LockedGit {
    /// A folder is relative to the folder of `liyana.lock`, unless `liyana.toml` has a full path.
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    pub commit: String,
    /// The folder of the package in the repository. The root is empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
}

impl LockedGit {
    pub(crate) fn new(source: &GitSource, commit: String, dir: String) -> Self {
        Self {
            url: source.url.clone(),
            tag: match &source.wanted {
                Wanted::Tag(tag) => Some(tag.clone()),
                Wanted::Commit(_) => None,
            },
            commit,
            dir,
        }
    }

    /// What a manifest says about this package.
    pub(crate) fn source(&self) -> GitSource {
        let commit = || Wanted::Commit(self.commit.clone());
        GitSource {
            url: self.url.clone(),
            wanted: self.tag.clone().map_or_else(commit, Wanted::Tag),
        }
    }

    /// Somebody can have changed `liyana.lock` by hand.
    pub(crate) fn check(&self) -> Result<(), String> {
        let wrong = |what: &str, value: &str| {
            let (what, value) = (what.to_string(), value.to_string());
            move |problem| format!("the {what} `{value}` {problem}")
        };
        kind_of(&self.url).map_err(wrong("address", &self.url))?;
        check_commit(&self.commit).map_err(wrong("commit", &self.commit))?;
        if let Some(tag) = &self.tag {
            check_tag(tag).map_err(wrong("tag", tag))?;
        }
        match folder_inside("", &self.dir) {
            Some(dir) if dir == self.dir => Ok(()),
            _ => Err(wrong("folder", &self.dir)(
                "is not in the repository".into(),
            )),
        }
    }

    /// The folder of the package in the cache.
    pub(crate) fn root(&self) -> Result<PathBuf, Failure> {
        Ok(entry_of(&self.commit)?.join(FILES).join(&self.dir))
    }
}

/// An error about a package. The caller knows its place.
#[derive(Debug, Clone)]
pub(crate) struct Failure {
    code: &'static str,
    message: String,
    help: String,
}

impl Failure {
    pub(crate) fn new(
        code: &'static str,
        message: impl Into<String>,
        help: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            help: help.into(),
        }
    }

    pub(crate) fn at(self, file: &str, span: Span) -> Diagnostic {
        Diagnostic::error(self.code, self.message, file, span).with_help(self.help)
    }
}

/// A package that a program needs.
pub(crate) struct Request<'a> {
    /// The name in `[dependencies]`, for messages.
    pub name: &'a str,
    pub source: &'a GitSource,
    /// The folder in which a relative address begins.
    pub base: &'a Path,
}

impl Request<'_> {
    fn address(&self) -> String {
        match kind_of(&self.source.url) {
            Ok(Kind::Network) => self.source.url.clone(),
            _ => {
                let folder = self.base.join(&self.source.url);
                folder.to_string_lossy().into_owned()
            }
        }
    }

    fn no_package(&self, problem: String) -> Failure {
        let Self { name, source, .. } = self;
        Failure::new(
            "E2134",
            format!(
                "cannot get the package `{name}` from `{}`: {problem}",
                source.url
            ),
            "`liyana` runs the installed `git` with its settings and credentials; `git ls-remote` with this address shows whether it can read the repository",
        )
    }

    /// Asks the repository for the commit of `tag`. `known` has the answers of the earlier
    /// questions.
    pub(crate) fn commit_of(
        &self,
        tag: &str,
        known: &mut BTreeMap<String, BTreeMap<String, String>>,
    ) -> Result<String, Failure> {
        let address = self.address();
        if !known.contains_key(&address) {
            let scratch = Scratch::new()?;
            let tags = Repository::new(scratch.0.join("git"), "")
                .and_then(|repository| repository.tags_of(&address))
                .map_err(|problem| self.no_package(problem))?;
            known.insert(address.clone(), tags);
        }
        let tags = &known[&address];
        tags.get(tag).cloned().ok_or_else(|| {
            let message = format!(
                "the repository `{}` of the package `{}` has no tag `{tag}`",
                self.source.url, self.name
            );
            let help = match closest_name(tag, tags.keys().map(String::as_str)) {
                Some(near) => format!("did you mean `{near}`?"),
                None if tags.is_empty() => "it has no tags; `rev` names a commit".to_string(),
                None => {
                    let names = tags.keys().rev().take(8).map(|tag| format!("`{tag}`"));
                    format!("it has {}", names.collect::<Vec<_>>().join(", "))
                }
            };
            Failure::new("E2134", message, help)
        })
    }

    /// The error for a tag that is not where the lockfile says.
    pub(crate) fn moved(&self, tag: &str, locked: &str, found: &str) -> Failure {
        Failure::new(
            "E2133",
            format!(
                "the tag `{tag}` of the package `{}` has moved: the lockfile has the commit `{locked}`, and in `{}` it is now at `{found}`",
                self.name, self.source.url
            ),
            "a tag of a version must not move, so ask the author of the package; if the new commit is right, delete the lockfile and run `liyana lock`",
        )
    }

    /// Puts the files of `commit` into the cache if they are not there. Without the network
    /// (`is_offline`) a missing entry is an error.
    pub(crate) fn get(&self, commit: &str, is_offline: bool) -> Result<(), Failure> {
        static FETCH: Mutex<BTreeMap<String, (Instant, Failure)>> = Mutex::new(BTreeMap::new());
        let name = self.name;
        let entry = entry_of(commit)?;
        let state = state_of(&entry);
        if state == State::Complete {
            return Ok(());
        }
        if is_offline {
            return Err(match state {
                State::Damaged => Failure::new(
                    "E2109",
                    format!(
                        "the files of the package `{name}` in the cache have changed: `{}`",
                        entry.display()
                    ),
                    "run the command without `--offline` to get the package again",
                ),
                _ => Failure::new(
                    "E2108",
                    format!(
                        "the package `{name}` from `{}` is not in the cache, and `--offline` gets nothing",
                        self.source.url
                    ),
                    "run `liyana lock` or the same command without `--offline` once",
                ),
            });
        }
        // One fetch at a time, because the threads of one command need the same packages. An
        // editor checks after each key, so it does not repeat a fetch that has just failed.
        let mut failures = FETCH.lock().unwrap_or_else(|error| error.into_inner());
        if state_of(&entry) == State::Complete {
            return Ok(());
        }
        if let Some((time, failure)) = failures.get(commit) {
            if time.elapsed() < Duration::from_secs(30) {
                return Err(failure.clone());
            }
        }
        // Nothing is written to the folder from before, also when its entry is damaged.
        let result = self.fetch(commit, &cache()?.join(commit));
        if let Err(failure) = &result {
            failures.insert(commit.to_string(), (Instant::now(), failure.clone()));
        }
        result
    }

    fn fetch(&self, commit: &str, entry: &Path) -> Result<(), Failure> {
        let Self { name, source, .. } = self;
        let wanted = &source.wanted;
        eprintln!("fetching `{name}`, {} of `{}`", wanted.shown(), source.url);
        let scratch = Scratch::new()?;
        let repository = Repository::new(scratch.0.join("git"), commit)
            .map_err(|problem| self.no_package(problem))?;
        let found = repository
            .fetch(&self.address(), wanted)
            .map_err(|problem| self.no_package(problem))?;
        if found != commit {
            return Err(match wanted {
                Wanted::Tag(tag) => self.moved(tag, commit, &found),
                Wanted::Commit(_) => {
                    self.no_package(format!("`git` gave the commit `{found}` for `{commit}`"))
                }
            });
        }
        let new = scratch.0.join("new");
        repository
            .write_files(commit, &new.join(FILES))
            .map_err(|problem| self.no_package(problem))?;
        let complete = || -> anyhow::Result<()> {
            fs::write(new.join(CHECKSUM), checksum_of_all_files(&new.join(FILES))?)?;
            if fs::rename(&new, entry).is_err() && state_of(entry) != State::Complete {
                replace_dir(&scratch.0, entry)?;
            }
            Ok(())
        };
        complete().map_err(|error| cannot_write(entry, &error))
    }
}

/// The parts of an entry: the files of the repository, and their checksum.
const FILES: &str = "files";
const CHECKSUM: &str = "checksum";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Missing,
    Damaged,
    Complete,
}

fn state_of(entry: &Path) -> State {
    let Ok(checksum) = fs::read_to_string(entry.join(CHECKSUM)) else {
        return if entry.exists() {
            State::Damaged
        } else {
            State::Missing
        };
    };
    match checksum_of_all_files(&entry.join(FILES)) {
        Ok(found) if found == checksum => State::Complete,
        _ => State::Damaged,
    }
}

fn cache() -> Result<PathBuf, Failure> {
    let home = home_dir().ok_or_else(|| {
        Failure::new(
            "E2134",
            "there is no folder for the cache of packages",
            format!("set `{ENV_HOME}` to a folder, or `HOME`"),
        )
    })?;
    Ok(cache_in(&home))
}

fn cache_in(home: &Path) -> PathBuf {
    home.join("packages").join("git")
}

/// The place of the entry for `commit`. An entry that only the folder from before has is used
/// there, so a project works on without the network.
fn entry_of(commit: &str) -> Result<PathBuf, Failure> {
    let entry = cache()?.join(commit);
    let earlier = || Some(cache_in(&earlier_home_dir()?).join(commit));
    Ok(match entry.exists() {
        true => entry,
        false => earlier().filter(|it| it.exists()).unwrap_or(entry),
    })
}

fn cannot_write(folder: &Path, error: &anyhow::Error) -> Failure {
    Failure::new(
        "E2134",
        format!(
            "cannot write the cache of packages `{}`: {error}",
            folder.display()
        ),
        format!("`{ENV_HOME}` names another folder for it"),
    )
}

/// A folder next to the entries for one fetch.
struct Scratch(PathBuf);

const SCRATCH: &str = ".tmp-";

impl Scratch {
    fn new() -> Result<Self, Failure> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let cache = cache()?;
        remove_old(&cache);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = cache.join(format!("{SCRATCH}{}-{number}", std::process::id()));
        let new = || -> anyhow::Result<()> {
            if folder.exists() {
                fs::remove_dir_all(&folder)?;
            }
            Ok(fs::create_dir_all(&folder)?)
        };
        new().map_err(|error| cannot_write(&cache, &error))?;
        Ok(Self(folder))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Removes the scratch folders of processes that somebody stopped.
fn remove_old(cache: &Path) {
    let day = Duration::from_secs(24 * 60 * 60);
    for entry in fs::read_dir(cache).into_iter().flatten().flatten() {
        let is_scratch = entry.file_name().to_string_lossy().starts_with(SCRATCH);
        let changed = entry.metadata().and_then(|about| about.modified());
        let is_old = changed.is_ok_and(|time| time.elapsed().is_ok_and(|age| age > day));
        if is_scratch && is_old {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}
