//! The parameter modes of functions, for people and tools: `liyana context`, the
//! symbol query, the documentation, hover and the baseline of the `std` API.
//!
//! The modes are those of [`check`] and of the analysis behind
//! [`super::analyze_data`]. Nothing here decides anything new. They are the
//! rules of the language, not the calling convention of generated code, see
//! `calls.rs`.

use serde::{Deserialize, Serialize};

use super::data::DataAnalysis;
use super::*;

/// What a function does with one parameter whose type is not plain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParameterMode {
    pub name: String,
    pub mode: Mode,
    pub value: ValueKind,
    /// The function hands the value back in its result. A caller that drops
    /// the result keeps the value. Only for a value that can be unique.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_if_result_kept: bool,
    /// The function uses up a shared value, such as the `Sender` in
    /// `close_sender(tx)`: the caller cannot use its name afterwards.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uses_up: bool,
    /// The function changes a `Map` or `Set` in the value, and the caller sees it. Not
    /// for a value that the caller loses.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changes: bool,
    /// For a method that a trait declares: the number of implementations in
    /// the program. The method takes a parameter when one of them does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementations: Option<usize>,
}

/// How sure it is that the caller loses the value of its argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Loss {
    Never,
    IfResultKept,
    Always,
}

impl ParameterMode {
    fn loss(&self) -> Loss {
        match (self.mode, self.value) {
            _ if self.uses_up => Loss::Always,
            // The caller can use the value, which then has a second owner.
            (Mode::Borrows, _) | (Mode::Takes, ValueKind::Data) => Loss::Never,
            _ if self.only_if_result_kept => Loss::IfResultKept,
            _ => Loss::Always,
        }
    }

    /// Whether the caller loses the value now and kept it `before`. A caller that uses
    /// its argument afterwards does not compile any more.
    pub fn loses_more_than(&self, before: &Self) -> bool {
        self.loss() > before.loss()
    }

    /// Whether the parameter costs the caller more than `before`. For data that the
    /// function takes now, each caller compiles, and only the cost is new.
    pub fn costs_more_than(&self, before: &Self) -> bool {
        self.loses_more_than(before) || (before.mode, self.mode) == (Mode::Borrows, Mode::Takes)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Borrows,
    Takes,
}

/// What the mode of a parameter is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueKind {
    /// The value has one owner: the mode tells whether the caller loses it.
    Unique,
    /// The compiler shares the value where needed: the mode only tells whether
    /// that can cost a second owner.
    Data,
    /// A type parameter decides. The mode is the one for a unique value.
    Generic,
}

impl ParameterMode {
    pub fn can_be_unique(&self) -> bool {
        self.value != ValueKind::Data
    }

    /// The mode in words, with what it means for a caller.
    pub fn describe(&self) -> String {
        let (verb, effect) = match (self.mode, self.value) {
            _ if self.uses_up => (
                "uses up",
                "the caller cannot use the value afterwards, and a copy of it gets an error",
            ),
            (Mode::Takes, _) if self.changes => (
                "changes",
                "the caller sees the change, and it loses the value when it keeps the result, which contains it",
            ),
            _ if self.changes => ("changes", "the caller sees the change"),
            (Mode::Takes, ValueKind::Data) => (
                "takes",
                "the caller can still use the value, which then gets a second owner",
            ),
            (Mode::Borrows, ValueKind::Data) => ("borrows", "no second owner is needed"),
            (Mode::Takes, _) if self.only_if_result_kept => (
                "takes",
                "the result contains the value, so the caller loses it when it keeps the result",
            ),
            (Mode::Takes, ValueKind::Unique) => ("takes", "the caller loses the value"),
            (Mode::Borrows, ValueKind::Unique) => ("borrows", "the caller keeps the value"),
            (Mode::Takes, ValueKind::Generic) => {
                ("takes", "the caller loses the value if its type is unique")
            }
            (Mode::Borrows, ValueKind::Generic) => (
                "borrows",
                "the caller keeps the value, also if its type is unique",
            ),
        };
        let scope = match self.implementations {
            Some(1) => " (one implementation in this program)".to_string(),
            Some(count) => format!(" (the {count} implementations in this program together)"),
            None => String::new(),
        };
        format!("{verb}: {effect}{scope}")
    }
}

/// The modes of all functions, methods and trait methods of `program`, which
/// must have passed [`check`] without errors. Plain parameters are left out,
/// and so are trait methods without an implementation: nobody knows theirs.
pub fn parameter_modes(
    program: &ir::Program,
    checked: &TypecheckOutput,
) -> BTreeMap<ir::SymbolId, Vec<ParameterMode>> {
    modes_with(program, checked, None)
}

/// Like [`parameter_modes`], when [`analyze_data`] has just looked at `program`. Both need
/// the same analysis of all functions, which takes most of their time.
pub fn parameter_modes_after_analysis(
    program: &ir::Program,
    checked: &TypecheckOutput,
) -> BTreeMap<ir::SymbolId, Vec<ParameterMode>> {
    modes_with(program, checked, Some(&program.ownership.data.params))
}

fn modes_with(
    program: &ir::Program,
    checked: &TypecheckOutput,
    known: Option<&CallModes>,
) -> BTreeMap<ir::SymbolId, Vec<ParameterMode>> {
    let analysis = Analysis::new(program, checked, "", None, None);
    let mut data = DataAnalysis::new(&analysis, program, None);
    if known.is_none() {
        data.solve();
    }
    of_data(program, &analysis, &data, known.unwrap_or(&data.params))
}

pub(super) fn of_data(
    program: &ir::Program,
    analysis: &Analysis,
    data: &DataAnalysis,
    data_modes: &CallModes,
) -> BTreeMap<ir::SymbolId, Vec<ParameterMode>> {
    let mut functions = Vec::new();
    for item in &program.items {
        match item {
            ir::Item::Function(func) => functions.push((func, false)),
            ir::Item::Impl(def) => functions.extend(def.methods.iter().map(|it| (it, false))),
            ir::Item::Trait(def) => functions.extend(def.methods.iter().map(|it| (it, true))),
            _ => {}
        }
    }
    let kinds: Vec<Vec<Option<ValueKind>>> = functions
        .iter()
        .map(|(func, _)| {
            let generics: BTreeSet<_> = func.generics.iter().map(|g| g.name.clone()).collect();
            let kind_of = |param: &ir::Param| {
                let ty = analysis.type_of_id(param.ty);
                match analysis.holds(&ty, &generics) {
                    Holds::Yes => Some(ValueKind::Unique),
                    Holds::Generic(_) => Some(ValueKind::Generic),
                    Holds::No => (data.category(&ty, &generics) == ValueCategory::Data)
                        .then_some(ValueKind::Data),
                }
            };
            func.params.iter().map(kind_of).collect()
        })
        .collect();

    let mut found = BTreeMap::new();
    for ((func, is_declaration), kinds) in functions.into_iter().zip(kinds) {
        let targets = analysis.targets_of(func.symbol);
        if is_declaration && targets.is_empty() {
            continue;
        }
        let summaries: Vec<_> = targets
            .iter()
            .filter_map(|target| program.ownership.functions.get(target))
            .collect();
        let mut modes = Vec::new();
        for (index, (param, value)) in func.params.iter().zip(kinds).enumerate() {
            let changes = summaries.iter().any(|summary| summary.changes(index));
            // The value behind a `RefMut` that the function changes has one owner.
            let Some(value) = value.or(changes.then_some(ValueKind::Unique)) else {
                continue;
            };
            let is_changed = |summary: &&FnOwnership| summary.changed.contains(&index);
            let (takes, returns) = if value == ValueKind::Data {
                let takes = |target| {
                    data_modes
                        .get(target)
                        .is_some_and(|modes| modes.get(index) == Some(&ParamMode::Take))
                };
                (targets.iter().any(takes), false)
            } else {
                (
                    summaries.iter().any(|summary| summary.takes(index)),
                    summaries
                        .iter()
                        .any(|summary| summary.returned.contains_key(&index)),
                )
            };
            modes.push(ParameterMode {
                uses_up: value == ValueKind::Data
                    && summaries.iter().any(|summary| summary.uses_up(index)),
                changes: changes && !takes,
                name: param.name.clone(),
                mode: if takes || returns {
                    Mode::Takes
                } else {
                    Mode::Borrows
                },
                value,
                only_if_result_kept: returns && !takes && !summaries.iter().any(is_changed),
                implementations: is_declaration.then_some(targets.len()),
            });
        }
        found.insert(func.symbol, modes);
    }
    found
}
