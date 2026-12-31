//! `MIG004`: a function that changes a `Map` or `Set` of its caller takes a `RefMut`.
//!
//! The compiler reports such a function with `E1378`. The edits keep what the program
//! does, see [`crate::ownership::lend_changed_parameters`]. A function that has no safe
//! edit stays as it is, and the report has a warning for it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::{MigrationEdit, PendingEdit, SourceFile};
use crate::driver::{run_frontend_with_sources, FrontendOptions, FrontendOutput};
use crate::ownership::{self, HiddenChange, Limits, Obstacle};
use crate::package_loader::Sources;
use crate::source_files::without_ending;

const HIDDEN_CHANGE: &str = "E1378";

/// The code and the message of each error.
type Errors = BTreeSet<(String, String)>;

/// The files that nobody imports, with what they had before the edits.
struct Program {
    entry: PathBuf,
    errors: Errors,
}

#[derive(Default)]
struct Plan {
    edits: BTreeSet<ownership::Edit>,
    /// Callers come before the functions they call.
    lent: Vec<BTreeSet<HiddenChange>>,
    left: BTreeMap<HiddenChange, Obstacle>,
}

struct Migration<'m> {
    files: &'m [SourceFile],
    programs: Vec<Program>,
    sources: Sources,
}

pub(super) fn migrate(files: &mut [SourceFile], warnings: &mut Vec<String>) {
    let can_have_one = |file: &SourceFile| {
        let text = file.text.to_ascii_lowercase();
        text.contains("map") || text.contains("set")
    };
    if !files.iter().any(can_have_one) {
        return;
    }
    let mut migration = Migration {
        sources: sources_of(files.iter().map(|file| (file, file.text.clone()))),
        files,
        programs: Vec::new(),
    };
    migration.find_programs(warnings);
    let mut left = BTreeMap::new();
    let plan = migration.plan(&left);
    let plan = match migration.new_error(&plan.edits) {
        None => plan,
        Some(_) => {
            left = migration.refuse_errors(plan);
            migration.plan(&left)
        }
    };
    left.extend(plan.left);
    let mut edits: BTreeMap<&str, Vec<&ownership::Edit>> = BTreeMap::new();
    for edit in &plan.edits {
        edits.entry(&edit.file).or_default().push(edit);
    }
    for (change, obstacle) in left {
        let place = |file: &str, start: usize| {
            let known = files.iter().find(|known| known.key == file);
            let Some(known) = known else {
                return file.to_string();
            };
            let edits = edits.get(file).into_iter().flatten();
            let edits = edits.filter(|edit| edit.start <= start);
            let lines = edits.map(|edit| edit.replacement.matches('\n').count());
            let (line, _) = super::offset_to_line_col(&known.text, start);
            format!("{}:{}", known.rel, line + lines.sum::<usize>())
        };
        warnings.push(format!(
            "{}: '{}' changes its parameter '{}', and its signature does not say so ({HIDDEN_CHANGE}). No edit, because {} ({})",
            place(&change.file, change.start),
            change.function,
            change.parameter,
            obstacle.reason,
            place(&obstacle.file, obstacle.start),
        ));
    }
    for file in files {
        let Some(edits) = edits.get(file.key.as_str()) else {
            continue;
        };
        let pending = edits.iter().map(|edit| PendingEdit {
            start: edit.start,
            end: edit.end,
            replacement: edit.replacement.clone(),
            rule: "MIG004".to_string(),
            risk: "medium".to_string(),
            description: "lend a `Map` or `Set` with `&mut` to a function that changes it"
                .to_string(),
        });
        let (text, edits): (String, Vec<MigrationEdit>) =
            super::apply_edits(&file.text, pending.collect());
        file.text = text;
        file.edits.extend(edits);
    }
}

fn sources_of<'f>(files: impl Iterator<Item = (&'f SourceFile, String)>) -> Sources {
    files
        .map(|(file, text)| (PathBuf::from(&file.key), text))
        .collect()
}

fn compile(entry: &Path, sources: &Sources) -> anyhow::Result<FrontendOutput> {
    let options = FrontendOptions { offline: false };
    run_frontend_with_sources(entry, options, sources)
}

fn errors_of(front: &FrontendOutput) -> Errors {
    let errors = front.diagnostics.iter().filter(|found| found.is_error());
    errors
        .map(|found| (found.code.clone(), found.message.clone()))
        .collect()
}

impl Migration<'_> {
    /// Finds the programs with a file that has a hidden change.
    fn find_programs(&mut self, warnings: &mut Vec<String>) {
        // The file `main` imports most of the other files.
        let mut order: Vec<_> = self.files.iter().collect();
        order.sort_by_key(|file| !without_ending(&file.key).ends_with("/main"));
        let mut seen = BTreeSet::new();
        let mut with_change = BTreeSet::new();
        let mut programs = Vec::new();
        for file in order {
            if seen.contains(&file.key) {
                continue;
            }
            let entry = PathBuf::from(&file.key);
            let front = match compile(&entry, &self.sources) {
                Ok(front) => front,
                Err(error) => {
                    warnings.push(format!("skipped `MIG004` for {}: {error}", file.rel));
                    continue;
                }
            };
            let errors = errors_of(&front);
            if let Some((code, message)) = errors.iter().find(|(code, _)| code != HIDDEN_CHANGE) {
                let rel = &file.rel;
                warnings.push(format!(
                    "skipped `MIG004` for {rel}: it has another error, {code}: {message}"
                ));
                continue;
            }
            for found in &front.diagnostics {
                if found.code == HIDDEN_CHANGE {
                    with_change.extend(found.spans.first().map(|span| span.file.clone()));
                }
            }
            let mut parts: BTreeSet<_> = front.module_files.values().cloned().collect();
            parts.insert(file.key.clone());
            seen.extend(parts.iter().cloned());
            programs.push((Program { entry, errors }, parts));
        }
        programs.retain(|(_, parts)| !parts.is_disjoint(&with_change));
        self.programs = programs.into_iter().map(|(program, _)| program).collect();
    }

    /// The edits for all programs together. The parameters in `refused` stay.
    fn plan(&self, refused: &BTreeMap<HiddenChange, Obstacle>) -> Plan {
        let mut refused = refused.clone();
        loop {
            let mut plan = Plan::default();
            for program in &self.programs {
                // It did compile before.
                let Ok(front) = compile(&program.entry, &self.sources) else {
                    continue;
                };
                let limits = Limits {
                    refuse: &|change| refused.get(change).cloned(),
                    can_edit: &|file| self.files.iter().any(|known| known.key == file),
                };
                let repair = ownership::lend_changed_parameters(
                    &front.ir,
                    &front.typecheck,
                    &front.file,
                    Some(&front.item_modules),
                    Some(&front.module_files),
                    &self.sources,
                    &limits,
                );
                plan.edits.extend(repair.edits);
                for group in repair.lent {
                    if !plan.lent.contains(&group) {
                        plan.lent.push(group);
                    }
                }
                plan.left.extend(repair.left);
            }
            // What one program cannot lend stays the same for the others too.
            let count = refused.len();
            refused.extend(plan.left.clone());
            if refused.len() == count || self.programs.len() < 2 {
                return plan;
            }
        }
    }

    /// The first error that a program has only with the edits.
    fn new_error(&self, edits: &BTreeSet<ownership::Edit>) -> Option<String> {
        if edits.is_empty() {
            return None;
        }
        let edited = self.files.iter().map(|file| {
            let edits = edits.iter().filter(|edit| edit.file == file.key);
            let mut text = file.text.clone();
            for edit in edits.rev() {
                text.replace_range(edit.start..edit.end, &edit.replacement);
            }
            (file, text)
        });
        let sources = sources_of(edited);
        self.programs.iter().find_map(|program| {
            let errors = match compile(&program.entry, &sources) {
                Ok(front) => errors_of(&front),
                Err(error) => return Some(error.to_string()),
            };
            let new = errors.difference(&program.errors).next();
            new.map(|(code, message)| format!("{code}: {message}"))
        })
    }

    /// Finds the parameters whose edits bring a new error. Each group is tried alone, on
    /// top of those that are fine.
    fn refuse_errors(&self, plan: Plan) -> BTreeMap<HiddenChange, Obstacle> {
        let mut left = plan.left;
        for (index, group) in plan.lent.iter().enumerate() {
            let leave = |changes: &BTreeSet<HiddenChange>, reason: &str| {
                let changes = changes.iter().map(|change| {
                    let obstacle = Obstacle {
                        file: change.file.clone(),
                        start: change.start,
                        reason: reason.to_string(),
                    };
                    (change.clone(), obstacle)
                });
                changes.collect::<Vec<_>>()
            };
            let mut refused = left.clone();
            for later in &plan.lent[index + 1..] {
                refused.extend(leave(later, "another function has to change first"));
            }
            let trial = self.plan(&refused);
            let found = trial.left.into_iter();
            let found: Vec<_> = found.filter(|(change, _)| group.contains(change)).collect();
            if !found.is_empty() {
                left.extend(found);
            } else if let Some(error) = self.new_error(&trial.edits) {
                let reason = format!("the program then has the error {error}");
                left.extend(leave(group, &reason));
            }
        }
        left
    }
}
