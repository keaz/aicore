//! `[checks] panic = "deny"` in `liyana.toml`: each place in the code of a package that can stop
//! the program is an error, as long as the compiler does not prove that it cannot. With
//! `"warn"` it is a warning. `#[may_panic(overflow, reason = "..")]` before a function accepts
//! its places of one kind.
//!
//! The places and the proofs are those of `liyana check --show-checks` (`crate::checks`). A
//! package has the setting for its own code only: an error in the code of somebody else would
//! help nobody.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::ast::{self, Attribute, AttributeArg, AttributeValueKind};
use crate::checks::{entry, functions_with_places, PlaceEntry};
use crate::contracts::places::{places_of, Kind, Place, State};
use crate::diagnostics::{Diagnostic, Lines};
use crate::driver::FrontendOutput;
use crate::ir;
use crate::machine_paths::{canonical_machine_path, canonical_machine_path_buf};
use crate::package_loader::{is_there, source_text, Sources};
use crate::package_workflow::{read_manifest, Manifest};
use crate::parser;
use crate::program_tests::is_test;
use crate::project_files::ProjectFile;
use crate::project_root::find_manifest_root;
use crate::span::Span;
use crate::type_names::written;

pub(crate) const MAY_PANIC: &str = "may_panic";
/// A place can stop the program, and the package does not allow it.
const OPEN_PLACE: &str = "E4021";
/// `#[may_panic(..)]` without a kind or without a reason, or at a wrong place.
pub(crate) const WRONG_MAY_PANIC: &str = "E4022";
/// `#[may_panic(..)]` before a function without such a place.
const USELESS_MAY_PANIC: &str = "E4023";
/// The number of open places of a package with `panic = "warn"`.
const OPEN_PLACES: &str = "E4024";

/// The value of `panic` in `[checks]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanicSetting {
    Warn,
    Deny,
}

impl PanicSetting {
    pub(crate) fn of_name(name: &str) -> Option<Self> {
        match name {
            "warn" => Some(PanicSetting::Warn),
            "deny" => Some(PanicSetting::Deny),
            _ => None,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            PanicSetting::Warn => "warn",
            PanicSetting::Deny => "deny",
        }
    }
}

/// The kinds that a `#[may_panic(..)]` can have. `panic("..")` needs none: the code shows it.
pub(crate) fn kinds() -> impl Iterator<Item = &'static str> {
    let kinds = Kind::ALL.into_iter().filter(|kind| *kind != Kind::Panic);
    kinds.map(Kind::name)
}

/// The kind and the reason of `#[may_panic(kind, reason = "..")]`.
pub(crate) fn accepted_by(attr: &Attribute) -> Option<(&str, &str)> {
    if attr.name != MAY_PANIC {
        return None;
    }
    let (mut kind, mut reason) = (None, None);
    for arg in &attr.args {
        match arg {
            AttributeArg::Positional(value) => match &value.kind {
                AttributeValueKind::Ident(name) if kind.is_none() => kind = Some(name.as_str()),
                _ => return None,
            },
            AttributeArg::Named { name, value, .. } => match &value.kind {
                AttributeValueKind::String(text) if name == "reason" && reason.is_none() => {
                    reason = Some(text.as_str());
                }
                _ => return None,
            },
        }
    }
    let kind = kind.filter(|kind| kinds().any(|it| it == *kind))?;
    let reason = reason.filter(|reason| !reason.trim().is_empty())?;
    Some((kind, reason))
}

/// The attribute with which a function accepts its places of `kind`, and its reason.
pub(crate) fn accepted_for(attrs: &[Attribute], kind: Kind) -> Option<(&Attribute, &str)> {
    let mut accepted = attrs
        .iter()
        .filter_map(|attr| Some((attr, accepted_by(attr)?)));
    accepted.find_map(|(attr, (name, reason))| (name == kind.name()).then_some((attr, reason)))
}

/// The accepted places of a function as they are written: `overflow: the reason`.
pub(crate) fn accepted_places(attrs: &[Attribute]) -> impl Iterator<Item = String> + '_ {
    let accepted = attrs.iter().filter_map(accepted_by);
    accepted.map(|(kind, reason)| format!("{kind}: {reason}"))
}

/// Where the code of a program goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Product {
    /// The compiler sees the whole program.
    Program,
    /// An object file or a library: other code calls it.
    Library,
}

/// What the package of the entry file says about panics.
pub(crate) struct Judge {
    root: PathBuf,
    main: PathBuf,
    pub(crate) setting: PanicSetting,
    /// The place of the setting in `liyana.toml`.
    key: Span,
    /// The package is a program, so no code that the compiler does not see gets its values,
    /// and a proof can count on the invariants of its structs.
    pub(crate) counts_on_invariants: bool,
}

impl Judge {
    /// `None` when the package has no setting, and for a program from another folder than
    /// `src`: tests and examples can stop.
    pub(crate) fn of(front: &FrontendOutput, sources: &Sources, product: Product) -> Option<Self> {
        let file = canonical_machine_path_buf(Path::new(&front.file));
        let root = find_manifest_root(&file)?;
        let manifest = read_manifest(&root).ok().flatten()?;
        let (setting, key) = manifest.panic?;
        let root = canonical_machine_path_buf(&root);
        let main = main_of(&root, &manifest, sources);
        let judge = Self {
            counts_on_invariants: product == Product::Program && has_main(&main, sources),
            root,
            main,
            setting,
            key,
        };
        judge.has_file(&front.file).then_some(judge)
    }

    fn has_file(&self, file: &str) -> bool {
        let file = canonical_machine_path_buf(Path::new(file));
        file == self.main || file.starts_with(self.root.join("src"))
    }

    /// Whether a place in `func` of `file` needs a `#[may_panic(..)]`.
    pub(crate) fn refuses(&self, func: &ir::Function, file: &str, place: &Place) -> bool {
        let is_open = match place.state {
            State::Proved | State::NotReached | State::Counter => false,
            State::WithInvariant => !self.counts_on_invariants,
            // Nothing proves what C code returns, so this clause is always open. The code
            // shows a `panic`.
            State::Open => {
                let is_of_c = func.is_extern && place.kind == Kind::Ensures;
                place.kind != Kind::Panic && !is_of_c
            }
        };
        is_open && self.has_file(file)
    }

    /// The packages in the program, other than `std` and this one, that do not have
    /// `panic = "deny"`.
    pub(crate) fn dependencies_that_can_stop(&self, front: &FrontendOutput) -> Vec<String> {
        let dependencies = self.dependencies(front).into_iter();
        let open = dependencies.filter(|(_, manifest)| !is_strict(manifest));
        let names = open.map(|(_, manifest)| manifest.package_name);
        names.collect::<BTreeSet<_>>().into_iter().collect()
    }

    /// The packages with `panic = "deny"` that have an open place in this program. Such a
    /// package has a `main` function, so its own check counts on the invariants of its
    /// structs. That answer is for its own program, and this one can break an invariant.
    pub(crate) fn dependencies_with_lost_proofs(
        &self,
        front: &FrontendOutput,
        sources: &Sources,
    ) -> Vec<String> {
        let mut names = BTreeSet::new();
        for (root, manifest) in self.dependencies(front) {
            let main = main_of(&root, &manifest, sources);
            if !is_strict(&manifest) || !has_main(&main, sources) {
                continue;
            }
            let judge = Self {
                root,
                main,
                setting: PanicSetting::Deny,
                key: self.key,
                counts_on_invariants: self.counts_on_invariants,
            };
            if judge.has_open_place(front) {
                names.insert(manifest.package_name);
            }
        }
        names.into_iter().collect()
    }

    /// Whether this program has a place in the code of the package that the package refuses.
    fn has_open_place(&self, front: &FrontendOutput) -> bool {
        let mut functions = BTreeMap::new();
        for (index, item) in front.ir.items.iter().enumerate() {
            let file = front.file_of_item(index);
            if matches!(item, ir::Item::Trait(_)) || !self.has_file(file) {
                continue;
            }
            let of_item = item.functions().iter().filter(|it| !is_test(&it.attrs));
            functions.extend(of_item.map(|func| (func.symbol, (func, file))));
        }
        let own = functions.keys().copied().collect();
        let checks = places_of(&front.ir, &own, functions.values().map(|(func, _)| *func));
        checks.iter().any(|checks| {
            let (func, file) = functions[&checks.function];
            let mut places = checks.places.iter();
            places.any(|place| {
                accepted_for(&func.attrs, place.kind).is_none() && self.refuses(func, file, place)
            })
        })
    }

    /// The folder and the manifest of each package in the program, other than `std` and this
    /// one.
    fn dependencies(&self, front: &FrontendOutput) -> Vec<(PathBuf, Manifest)> {
        let mut found = Vec::new();
        let mut seen = BTreeSet::from([self.root.clone()]);
        for (module, file) in &front.module_files {
            if module == "std" || module.starts_with("std.") {
                continue;
            }
            let file = canonical_machine_path_buf(Path::new(file));
            let Some(root) = find_manifest_root(&file) else {
                continue;
            };
            let root = canonical_machine_path_buf(&root);
            if !seen.insert(root.clone()) {
                continue;
            }
            if let Some(manifest) = read_manifest(&root).ok().flatten() {
                found.push((root, manifest));
            }
        }
        found
    }

    /// The number of open places in one line, for `warn`.
    fn number(&self, front: &FrontendOutput, counts: &BTreeMap<Kind, usize>) -> Diagnostic {
        let all = counts.values().sum::<usize>();
        let kinds = counts.iter();
        let kinds = kinds.map(|(kind, count)| format!("{count} {}", kind.name()));
        let kinds = kinds.collect::<Vec<_>>().join(", ");
        let entry = canonical_machine_path_buf(Path::new(&front.file));
        let entry = entry.strip_prefix(&self.root).unwrap_or(&entry);
        let entry = entry.to_string_lossy().replace('\\', "/");
        let places = match all {
            1 => "1 place".to_string(),
            _ => format!("{all} places"),
        };
        let message =
            format!("`{entry}` and its modules have {places} that can stop the program: {kinds}");
        let file = canonical_machine_path(&ProjectFile::Manifest.path_in(&self.root));
        Diagnostic::warning(OPEN_PLACES, message, &file, self.key)
            .with_help("`panic = \"deny\"` makes each of them an error")
    }

    /// A warning for each `#[may_panic(..)]` in the package without a place that needs it.
    fn useless(&self, front: &FrontendOutput, useful: &BTreeSet<(&str, usize)>) -> Vec<Diagnostic> {
        let mut found = Vec::new();
        // A method with the default body of its trait has the attributes that are in the
        // trait.
        let mut seen = useful.clone();
        let functions = front.package_items().flat_map(|(index, _)| {
            let functions = front.ir.items[index].functions().iter();
            functions.map(move |func| (func, index))
        });
        for (func, index) in functions.filter(|(func, _)| func.default_method.is_none()) {
            let file = front.file_of_item(index);
            for attr in &func.attrs {
                let Some((kind, _)) = accepted_by(attr) else {
                    continue;
                };
                if !self.has_file(file) || !seen.insert((file, attr.span.start)) {
                    continue;
                }
                let name = written(&func.name);
                let message = format!(
                    "`#[{MAY_PANIC}({kind}, ..)]` accepts nothing: `{name}` has no open place of \
                     this kind"
                );
                found.push(
                    Diagnostic::warning(USELESS_MAY_PANIC, message, file, attr.span)
                        .with_help("remove the attribute"),
                );
            }
        }
        found
    }
}

fn is_strict(manifest: &Manifest) -> bool {
    matches!(manifest.panic, Some((PanicSetting::Deny, _)))
}

/// Whether the file at `path` has a `main` function.
fn main_of(root: &Path, manifest: &Manifest, sources: &Sources) -> PathBuf {
    let main = manifest.main_file(root, |file| is_there(file, sources));
    canonical_machine_path_buf(&root.join(main))
}

fn has_main(path: &Path, sources: &Sources) -> bool {
    let shown = path.to_string_lossy();
    let Some(text) = source_text(sources, &shown) else {
        return false;
    };
    let (program, _) = parser::parse(&text, &shown);
    let items = program.map(|program| program.items).unwrap_or_default();
    let mut items = items.iter();
    items.any(|item| matches!(item, ast::Item::Function(func) if func.name == "main"))
}

/// The open places in the code of the package, and the `#[may_panic(..)]` that accept nothing.
/// The program must have no errors. Without the setting there is nothing to do.
pub(crate) fn check(
    front: &FrontendOutput,
    sources: &Sources,
    product: Product,
) -> Vec<Diagnostic> {
    let Some(judge) = Judge::of(front, sources, product) else {
        return Vec::new();
    };
    let (functions, _) = functions_with_places(front);
    let own: BTreeMap<_, _> = functions.iter().map(|it| (it.0.symbol, *it)).collect();
    let mut texts: BTreeMap<&str, String> = BTreeMap::new();
    let mut counts: BTreeMap<Kind, usize> = BTreeMap::new();
    let mut found = Vec::new();
    let mut useful = BTreeSet::new();
    let symbols = own.keys().copied().collect();
    for checks in places_of(&front.ir, &symbols, functions.iter().map(|(func, _)| *func)) {
        let (func, item) = own[&checks.function];
        let file = front.file_of_item(item);
        let text = texts
            .entry(file)
            .or_insert_with(|| source_text(sources, file).unwrap_or_default());
        let lines = Lines::new(text);
        let module = front.item_modules[item].as_ref().map(|it| it.join("."));
        for place in checks.places {
            if let Some((attr, _)) = accepted_for(&func.attrs, place.kind) {
                // A library needs it also for a proof with an invariant.
                if matches!(place.state, State::Open | State::WithInvariant) {
                    useful.insert((file, attr.span.start));
                }
                continue;
            }
            if !judge.refuses(func, file, &place) {
                continue;
            }
            *counts.entry(place.kind).or_default() += 1;
            let (kind, state, span) = (place.kind, place.state, place.span);
            let place = entry(place, 0, None, text, &lines, module.as_deref());
            let message = message(kind, &place);
            let diagnostic = match judge.setting {
                PanicSetting::Deny => Diagnostic::error(OPEN_PLACE, message, file, span),
                PanicSetting::Warn => Diagnostic::warning(OPEN_PLACE, message, file, span),
            };
            found.push(match state {
                State::WithInvariant => with_invariant(diagnostic, &place),
                _ => open_place(
                    diagnostic,
                    kind,
                    &place,
                    checks.is_cut.then_some(&func.name),
                ),
            });
        }
    }
    found.extend(judge.useless(front, &useful));
    if judge.setting == PanicSetting::Warn && !counts.is_empty() {
        found.push(judge.number(front, &counts));
    }
    found
}

/// The missing condition, what the compiler knows, and what helps. `too_large` is the name of
/// a function that the compiler did not look at to its end.
fn open_place(
    mut diagnostic: Diagnostic,
    kind: Kind,
    place: &PlaceEntry,
    too_large: Option<&String>,
) -> Diagnostic {
    if !place.missing.is_empty() {
        diagnostic = diagnostic.with_label(format!("not proved: {}", place.missing.join("; ")));
    }
    if !place.known.is_empty() {
        let known = place.known.join("; ");
        diagnostic = diagnostic.with_help(format!("the compiler knows: {known}"));
    }
    if let Some(name) = too_large {
        diagnostic = diagnostic.with_help(format!(
            "`{}` is too large for the compiler, so the rest of it has no proofs: make smaller \
             functions of it",
            written(name)
        ));
    }
    diagnostic
        .with_help(repair(kind, place.detail))
        .with_help(accept(kind))
}

/// What can happen at the place.
pub(crate) fn message(kind: Kind, place: &PlaceEntry) -> String {
    let source = &place.source;
    match kind {
        Kind::Overflow => format!("`{source}` can overflow, and this stops the program"),
        Kind::Index if place.detail == "map key" => {
            format!("`{source}` stops the program when the map does not have the key")
        }
        Kind::Index => {
            format!("the index in `{source}` can be outside, and this stops the program")
        }
        Kind::Division => format!("`{source}` can divide by 0, and this stops the program"),
        Kind::Shift => {
            format!("`{source}` can shift by too many bits, and this stops the program")
        }
        Kind::Requires if place.detail == "function value" => {
            format!(
                "nothing checks the `requires` clause of `{source}` before a call of this value"
            )
        }
        Kind::Requires => {
            format!("the call `{source}` can break a `requires` clause, and this stops the program")
        }
        Kind::Ensures => {
            format!("the clause `ensures {source}` can be false, and this stops the program")
        }
        Kind::Invariant => format!("`{source}` can break a condition, and this stops the program"),
        Kind::Panic => format!("`{source}` stops the program"),
    }
}

/// What to write, with the best way first. `saturating_` functions can hide a mistake, so only
/// the text about times names one. `wrapping_` functions are never here.
pub(crate) fn repair(kind: Kind, detail: &str) -> &'static str {
    match (kind, detail) {
        (Kind::Overflow, _) => {
            "limit the values where they come in, with a `requires` clause or a type such as \
             `type Count = Int where 0 <= self && self <= 1_000_000`; or use a function such as \
             `a.checked_add(b)` and return an error for `None`; a time limit can use \
             `a.saturating_add(b)`"
        }
        (Kind::Index, "map key") => "use `m.get(key)`, which has `None` for a missing key",
        (Kind::Index, _) => {
            "limit the index where it comes in, with a `requires` clause; or compare it with the \
             length before; or use `v.get(i)`, which has `None` for a wrong index"
        }
        (Kind::Division, _) => {
            "limit the divisor where it comes in, with a `requires` clause or a type such as \
             `type Count = Int where self > 0`; or use `a.checked_div(b)` and return an error for \
             `None`"
        }
        (Kind::Shift, _) => {
            "limit the number of bits where it comes in, with a `requires` clause; or compare it \
             with the size of the type before"
        }
        (Kind::Requires, "function value") => {
            "write a closure with the call, which checks the clause: `|n| f(n)`"
        }
        (Kind::Requires, _) => {
            "limit the values where they come in, with a `requires` clause; or compare them \
             before the call"
        }
        (Kind::Ensures, _) => {
            "add a comparison before the result, or an `ensures` clause to the functions that it \
             comes from"
        }
        (Kind::Invariant, _) => {
            "add a comparison before this place, or a `requires` clause that says what the \
             condition needs"
        }
        (Kind::Panic, _) => "return an error",
    }
}

fn accept(kind: Kind) -> String {
    format!(
        "when it cannot happen for a reason that the compiler does not see, write \
         `#[{MAY_PANIC}({}, reason = \"..\")]` before the function",
        kind.name()
    )
}

/// The error of a place that is proved only as long as the invariants of some structs are true.
fn with_invariant(diagnostic: Diagnostic, place: &PlaceEntry) -> Diagnostic {
    let names = place.relies_on.iter().map(|name| format!("`{name}`"));
    let names = names.collect::<Vec<_>>().join(", ");
    diagnostic
        .with_label(format!(
            "proved only while the invariant of {names} is true"
        ))
        .with_help(
            "a panic can leave a struct with a false invariant, and a program that uses this \
             package can read it then, in a `drop` method or after `clear_panic`",
        )
        .with_help(
            "compare the values in this function, or write a `requires` clause; in a package \
             with a `main` function this proof is enough",
        )
}
