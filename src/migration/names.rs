//! `MIG005`: the files of a project get their present names.
//!
//! `src/main.aic` becomes `src/main.liy`, `aic.toml` becomes `liyana.toml` and so on, and the
//! texts that `liyana` reads get the new names too: the manifest, the lock file and
//! `.gitignore`. This file only plans. What stops to work and has no rule here, such as a line
//! of a `Makefile`, is a manual step of the report.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::found::Found;
use super::steps::is_there;
use super::{apply_edits, MigrationEdit, MigrationNote, PendingEdit};
use crate::package_workflow::manifest::{self, Line, Text};
use crate::package_workflow::{
    checksum_after_changes, compute_package_checksum_for_path, LockedPlace, Lockfile,
};
use crate::project_files::{ProjectFile, CHECKPOINTS, SESSIONS};
use crate::project_root::relative_path;
use crate::source_files::{is_source, with_other_ending, ENDINGS};

const RULE: &str = "MIG005";

/// The folders that `liyana` makes now with another name.
const FORMER_FOLDERS: [&str; 4] = [".aic", ".aic-cache", CHECKPOINTS[1], SESSIONS[1]];

/// A file with more bytes is no text that somebody wrote.
const LONGEST_TEXT: u64 = 1 << 20;

#[derive(Default)]
pub(super) struct Plan {
    /// The old and the new path of each file and folder.
    pub renamed: Vec<(PathBuf, PathBuf)>,
    pub texts: Vec<ChangedText>,
    pub conflicts: Vec<MigrationNote>,
    pub manual_steps: Vec<MigrationNote>,
}

pub(super) struct ChangedText {
    pub path: PathBuf,
    pub kind: &'static str,
    pub before: String,
    pub after: String,
    pub edits: Vec<MigrationEdit>,
}

struct Planner<'p> {
    /// The paths in the report start here.
    root: &'p Path,
    renamed: BTreeMap<PathBuf, PathBuf>,
    /// The new text of each file that gets one.
    texts: BTreeMap<PathBuf, String>,
    plan: Plan,
}

/// The name that a file from before has now. `None` for a file that keeps its name.
pub(super) fn present_name(path: &Path) -> Option<PathBuf> {
    if path.extension() == Some(OsStr::new(ENDINGS[1])) {
        return with_other_ending(path);
    }
    if let Some(source) = source_of_snapshot(path) {
        let name = present_name(&source)?;
        let mut name = name.into_os_string();
        name.push(".golden");
        return Some(name.into());
    }
    let name = path.file_name()?.to_str()?;
    let [present, former] = ProjectFile::of(name)?.names();
    (name == former).then(|| path.with_file_name(present))
}

/// `tests/golden/list.aic` for its snapshot `tests/golden/list.aic.golden`.
pub(super) fn source_of_snapshot(path: &Path) -> Option<PathBuf> {
    let source = path.with_extension("");
    let is_snapshot = path.extension() == Some(OsStr::new("golden")) && is_source(&source);
    is_snapshot.then_some(source)
}

pub(super) fn is_former_folder_of_user(name: &str) -> bool {
    [CHECKPOINTS[1], SESSIONS[1]].contains(&name)
}

/// The plan for the files in `found`, which have no links in their folders. `folders` are the
/// ones around the migrated path: a manifest or a lock file there can name one of the files.
/// `texts` has the sources with their other edits.
pub(super) fn plan(
    root: &Path,
    found: &Found,
    folders: &[PathBuf],
    texts: BTreeMap<PathBuf, String>,
) -> anyhow::Result<Plan> {
    let mut planner = Planner {
        root,
        renamed: BTreeMap::new(),
        texts,
        plan: Plan::default(),
    };
    planner.rename_files(found);
    let is_a = |kind: ProjectFile| {
        move |file: &&PathBuf| {
            let name = file.file_name().and_then(OsStr::to_str);
            name.is_some_and(|name| kind.has_name(name))
        }
    };
    let around = |kind: ProjectFile| folders.iter().filter_map(move |it| kind.find(it));
    let own = found.project_files.iter();
    for file in own.clone().filter(is_a(ProjectFile::Manifest)) {
        planner.change_manifest(file, true)?;
    }
    for file in around(ProjectFile::Manifest) {
        planner.change_manifest(&file, false)?;
    }
    let locks = own.filter(is_a(ProjectFile::Lock)).cloned();
    for file in locks.chain(around(ProjectFile::Lock)) {
        planner.change_lock(&file)?;
    }
    for file in &found.ignore_files {
        planner.change_ignore_file(file)?;
    }
    planner.find_other_uses(found);

    let mut plan = planner.plan;
    plan.renamed = planner.renamed.into_iter().collect();
    for notes in [&mut plan.conflicts, &mut plan.manual_steps] {
        notes.sort();
    }
    Ok(plan)
}

/// The path in a report: from `root`, with `..` for a file around it.
pub(super) fn shown(root: &Path, path: &Path) -> String {
    let inside = path.strip_prefix(root).map(Path::to_path_buf);
    let path = inside.or_else(|_| relative_path(root, path));
    let path = path.unwrap_or_else(|_| PathBuf::from("?"));
    path.to_string_lossy().replace('\\', "/")
}

/// The path without links in its folders. The file itself can be a link.
fn place(path: &Path) -> Option<PathBuf> {
    let folder = fs::canonicalize(path.parent()?).ok()?;
    Some(folder.join(path.file_name()?))
}

fn edit(start: usize, before: &str, after: &str, description: impl Into<String>) -> PendingEdit {
    PendingEdit {
        start,
        end: start + before.len(),
        replacement: after.to_string(),
        rule: RULE.to_string(),
        risk: "low".to_string(),
        description: description.into(),
    }
}

impl Planner<'_> {
    fn note(&self, path: &Path, message: impl Into<String>) -> MigrationNote {
        MigrationNote {
            path: shown(self.root, path),
            message: message.into(),
        }
    }

    fn conflict(&mut self, path: &Path, message: impl Into<String>) {
        let note = self.note(path, message);
        self.plan.conflicts.push(note);
    }

    fn manual_step(&mut self, path: &Path, message: impl Into<String>) {
        let note = self.note(path, message);
        self.plan.manual_steps.push(note);
    }

    fn rename_files(&mut self, found: &Found) {
        let files = [&found.candidates, &found.snapshots, &found.project_files];
        for file in files.into_iter().flatten() {
            let Some(new) = present_name(file) else {
                continue;
            };
            if is_there(&new) {
                let new = shown(self.root, &new);
                self.conflict(
                    file,
                    format!(
                        "`{new}` is there already. Delete the one that is out of date, or give one of them another name"
                    ),
                );
            }
            self.renamed.insert(file.clone(), new);
        }
        let links = self.renamed.keys().filter(|file| file.is_symlink());
        let targets = links.filter_map(|link| Some((link.clone(), fs::canonicalize(link).ok()?)));
        for (link, target) in targets.collect::<Vec<_>>() {
            if self.renamed.contains_key(&target) {
                let target = shown(self.root, &target);
                self.conflict(
                    &link,
                    format!(
                        "it is a link to `{target}`, which gets another name. Delete the link, and make it again after the migration"
                    ),
                );
            }
        }
        for folder in &found.folders_of_user {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            let new = folder.with_file_name(name.replacen(".aic", ".liyana", 1));
            if is_there(&new) {
                let new = shown(self.root, &new);
                self.manual_step(
                    folder,
                    format!("`{new}` is there too, and `liyana` uses only that one. Move what you need from here to it"),
                );
            } else {
                self.renamed.insert(folder.clone(), new);
            }
        }
    }

    fn add_text(
        &mut self,
        path: &Path,
        kind: &'static str,
        before: String,
        edits: Vec<PendingEdit>,
    ) {
        if edits.is_empty() {
            return;
        }
        let (after, edits) = apply_edits(&before, edits);
        self.texts.insert(path.to_path_buf(), after.clone());
        self.plan.texts.push(ChangedText {
            path: path.to_path_buf(),
            kind,
            before,
            after,
            edits,
        });
    }

    /// Whether the file that a project names as `file` gets another name, or got it before this
    /// migration.
    fn is_renamed(&self, file: &Path) -> bool {
        let Some(file) = place(file) else {
            return false;
        };
        let was_renamed = || !file.exists() && present_name(&file).is_some_and(|it| it.exists());
        self.renamed.contains_key(&file) || was_renamed()
    }

    /// `is_own` for a manifest that gets the present name itself.
    fn change_manifest(&mut self, file: &Path, is_own: bool) -> anyhow::Result<()> {
        let text = read(file)?;
        let folder = file.parent().unwrap_or(Path::new(""));
        let [present, former] = manifest::TOOL_KEYS;
        let mut edits = Vec::new();
        let mut section = "";
        let mut keys = Vec::new();
        for line in manifest::lines(&text) {
            match line {
                Line::Section(name) => section = name.text,
                Line::Value(key, value) if section == "package" => {
                    if manifest::TOOL_KEYS.contains(&key.key()) {
                        keys.push(key);
                    } else if key.key() == "main" {
                        edits.extend(self.main_edit(folder, value));
                    }
                }
                _ => {}
            }
        }
        if is_own && keys.len() > 1 {
            let name = shown(self.root, file);
            self.conflict(
                file,
                format!("`{name}` has the keys `{present}` and `{former}` in `[package]`, or one of them twice. Keep one"),
            );
        } else if let Some(key) = keys.first().filter(|key| is_own && key.key() == former) {
            // The name can be in quotes.
            let start = key.start + key.text.find(former).unwrap_or(0);
            let description = "the key for the version of the tool has its present name";
            edits.push(edit(start, former, present, description));
        }
        edits.sort_by_key(|edit| edit.start);
        self.add_text(file, "manifest", text, edits);
        Ok(())
    }

    /// The edit for the value of `main` in the manifest of `folder`.
    fn main_edit(&self, folder: &Path, value: Text) -> Option<PendingEdit> {
        let main = value.text.strip_prefix('"')?.strip_suffix('"')?;
        let new = present_name(Path::new(main)).filter(|_| self.is_renamed(&folder.join(main)))?;
        let new = new.to_string_lossy();
        let description = "`main` names the file with its present name";
        Some(edit(value.start + 1, main, &new, description))
    }

    /// The lock file has a checksum over the names and the texts of each package in a folder. An
    /// entry that was wrong before stays wrong: this command cannot know why.
    fn change_lock(&mut self, file: &Path) -> anyhow::Result<()> {
        let text = read(file)?;
        let folder = file.parent().unwrap_or(Path::new(""));
        let Ok(lock) = serde_json::from_str::<Lockfile>(&text) else {
            if self.renamed.contains_key(file) {
                self.manual_step(file, "it cannot be read. Run `liyana lock` for a new one");
            }
            return Ok(());
        };
        let mut edits = Vec::new();
        for dependency in &lock.dependencies {
            let LockedPlace::Path(path) = &dependency.place else {
                continue;
            };
            let Ok(root) = fs::canonicalize(folder.join(path)) else {
                continue;
            };
            let before = compute_package_checksum_for_path(&root)?;
            let after = checksum_after_changes(&root, |file| {
                let Some(file) = place(file) else {
                    return (None, None);
                };
                let name = self.renamed.get(&file).cloned();
                (name, self.texts.get(&file).cloned())
            })?;
            if before == after {
                continue;
            }
            if before != dependency.checksum {
                let name = &dependency.name;
                self.manual_step(
                    file,
                    format!("its entry for `{name}` was out of date before. Look at the changes of `{name}`, and run `liyana lock`"),
                );
                continue;
            }
            let places = text.match_indices(&before);
            edits.extend(places.map(|(start, _)| {
                let name = &dependency.name;
                let description = format!("the checksum of `{name}` with the new names");
                edit(start, &before, &after, description)
            }));
        }
        let mut rest = text.find("\"workspace\"").unwrap_or(text.len());
        for member in lock.workspace.iter().flat_map(|it| &it.members) {
            let Some(start) = value_of_main(&text, rest) else {
                break;
            };
            rest = start + member.main.len();
            let main = folder.join(&member.path).join(&member.main);
            let new = present_name(Path::new(&member.main)).filter(|_| self.is_renamed(&main));
            if let Some(new) = new {
                let new = new.to_string_lossy();
                let description = "`main` names the file with its present name";
                edits.push(edit(start, &member.main, &new, description));
            }
        }
        edits.sort_by_key(|edit| edit.start);
        edits.dedup_by_key(|edit| edit.start);
        self.add_text(file, "lock", text, edits);
        Ok(())
    }

    /// The rule for a folder that gets another name has to hold for the new one.
    fn change_ignore_file(&mut self, file: &Path) -> anyhow::Result<()> {
        let text = read(file)?;
        let mut rules = Vec::new();
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            let rule = line.trim_end().trim_end_matches('/');
            let name = rule.rsplit(['/', '!']).next().unwrap_or_default();
            rules.push((start + rule.len() - name.len(), name));
            start += line.len();
        }
        let mut edits = Vec::new();
        for &(start, name) in &rules {
            let new = if FORMER_FOLDERS.contains(&name) {
                name.replacen(".aic", ".liyana", 1)
            } else if let Some(kind) = ProjectFile::of(name).filter(|it| it.names()[1] == name) {
                kind.names()[0].to_string()
            } else {
                continue;
            };
            if rules.iter().all(|(_, known)| *known != new) {
                edits.push(edit(
                    start,
                    name,
                    &new,
                    "git ignores the present name of the file or folder",
                ));
            }
        }
        self.add_text(file, "ignore", text, edits);
        Ok(())
    }

    /// Lists the lines that name a file with its old name, where no rule knows what they are for.
    fn find_other_uses(&mut self, found: &Found) {
        if self.renamed.is_empty() {
            return;
        }
        let sources = found.candidates.iter().filter(|file| is_source(file));
        let files = found.others.iter().chain(&found.snapshots);
        for file in files.chain(sources) {
            let text = match self.texts.get(file) {
                Some(text) => text.clone(),
                None => {
                    let is_short = fs::metadata(file).is_ok_and(|it| it.len() <= LONGEST_TEXT);
                    let text = is_short.then(|| fs::read_to_string(file).ok()).flatten();
                    let Some(text) = text else {
                        continue;
                    };
                    text
                }
            };
            let lines = text.lines().enumerate();
            let lines = lines.filter(|(_, line)| has_former_name(line));
            let lines: Vec<_> = lines.map(|(index, _)| (index + 1).to_string()).collect();
            let message = match lines.as_slice() {
                [] => continue,
                [line] => format!("line {line} has the old name of a file"),
                [lines @ .., last] => {
                    format!(
                        "the lines {} and {last} have old names of files",
                        lines.join(", ")
                    )
                }
            };
            self.manual_step(file, message);
        }
    }
}

fn read(file: &Path) -> anyhow::Result<String> {
    fs::read_to_string(file).with_context(|| format!("failed to read {}", file.display()))
}

/// The place of the next value of a key `"main"` in the JSON `text`, without its quote.
fn value_of_main(text: &str, from: usize) -> Option<usize> {
    let keys = text[from..].match_indices("\"main\"");
    keys.map(|(at, key)| from + at + key.len()).find_map(|end| {
        let value = text[end..].trim_start().strip_prefix(':')?.trim_start();
        value
            .strip_prefix('"')
            .map(|value| text.len() - value.len())
    })
}

/// Whether `line` has a name such as `main.aic`, `*.aic`, `.aic-cache` or `aic.toml`.
fn has_former_name(line: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    let has_ending = line.match_indices(".aic").any(|(start, found)| {
        let after = line[start + found.len()..].chars().next();
        !after.is_some_and(is_part)
    });
    let kinds = ProjectFile::ALL.into_iter();
    has_ending
        || kinds.map(|kind| kind.names()[1]).any(|name| {
            line.match_indices(name).any(|(start, _)| {
                let before = line[..start].chars().next_back();
                !before.is_some_and(|c| is_part(c) || c == '-' || c == '.')
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_from_before_has_a_present_name() {
        for (old, new) in [
            ("src/main.aic", Some("src/main.liy")),
            ("src/main.liy", None),
            ("golden/list.aic.golden", Some("golden/list.liy.golden")),
            ("golden/list.liy.golden", None),
            ("golden/list.golden", None),
            ("app/aic.toml", Some("app/liyana.toml")),
            ("aic.workspace.toml", Some("liyana.workspace.toml")),
            ("aic.lock", Some("liyana.lock")),
            ("aic.registry.json", Some("liyana.registry.json")),
            ("liyana.toml", None),
            ("aic", None),
            ("tool.aicx", None),
        ] {
            let name = present_name(Path::new(old));
            assert_eq!(name.as_deref(), new.map(Path::new), "{old}");
        }
    }

    #[test]
    fn a_line_with_a_former_name_is_found() {
        for line in [
            "aic check src/main.aic",
            "*.aic linguist-language=Rust",
            "cache: .aic-cache",
            "COPY aic.toml aic.lock /app/",
            "read(\"list.aic.golden\")",
        ] {
            assert!(has_former_name(line), "{line}");
        }
        for line in [
            "aic check .",
            "liyana check src/main.liy",
            "https://example.org/x.aicore",
            "mosaic.toml",
            "AIC_STD_ROOT=std",
        ] {
            assert!(!has_former_name(line), "{line}");
        }
    }

    #[test]
    fn the_value_of_main_is_not_the_name_of_a_package() {
        let text = r#"{ "name": "main", "main" : "src/a.aic", "b": "main", "main": "c.aic" }"#;
        let first = value_of_main(text, 0).expect("a value");
        assert!(text[first..].starts_with("src/a.aic"));
        let second = value_of_main(text, first).expect("a value");
        assert!(text[second..].starts_with("c.aic"));
        assert_eq!(value_of_main(text, second), None);
    }
}
