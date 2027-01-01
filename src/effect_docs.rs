//! The declarations behind the effects of a function, with their `///` text.
//! Hover, `liyana context` and `liyana doc` show them next to the function, so that a
//! reader does not have to look for `effect db;` to know what `db` stands for.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::driver::FrontendOutput;
use crate::ir;
use crate::lsp::symbol_docs_for_offset;
use crate::lsp_names::files_of_items;
use crate::machine_paths::canonical_machine_path_buf;
use crate::package_loader::{source_text, Sources};
use crate::type_names::{shown_in, written};

/// `effect db;` in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EffectDoc {
    /// The name as the module of the function shows it.
    pub(crate) shown: String,
    pub(crate) name: String,
    pub(crate) module: Option<String>,
    /// The first line of `doc`.
    pub(crate) summary: Option<String>,
    pub(crate) doc: Option<String>,
}

/// The items of the program that declare the effects of these functions, in the
/// order of the names.
pub(crate) fn declarations<'f>(
    program: &ir::Program,
    functions: impl IntoIterator<Item = &'f ir::Function>,
) -> Vec<usize> {
    let declared = program.items.iter().enumerate();
    let declared: BTreeMap<&str, usize> = declared
        .filter_map(|(index, item)| match item {
            ir::Item::Effect(def) => Some((def.name.as_str(), index)),
            _ => None,
        })
        .collect();
    let functions = functions.into_iter();
    let names = functions.flat_map(|func| func.effects.iter().chain(&func.capabilities));
    let names: BTreeSet<&str> = names.map(String::as_str).collect();
    let found = names.into_iter().filter_map(|name| declared.get(name));
    found.copied().collect()
}

/// The declared effects of the function that starts at `start` in `file`. `None`
/// when the program does not have the function.
pub(crate) fn effects_at(
    front: &FrontendOutput,
    sources: &Sources,
    file: &Path,
    start: usize,
) -> Option<Vec<EffectDoc>> {
    let file = canonical_machine_path_buf(file);
    let files = files_of_items(front);
    let (at, func) = (front.ir.items.iter().enumerate())
        .filter(|(index, _)| files.get(*index) == Some(&file))
        .flat_map(|(index, item)| item.functions().iter().map(move |func| (index, func)))
        .find(|(_, func)| func.span.start == start)?;
    let own = module_of(front, at);
    let found = declarations(&front.ir, [func]).into_iter();
    Some(
        found
            .filter_map(|item| effect_doc(front, sources, &files, item, own.as_deref()))
            .collect(),
    )
}

fn module_of(front: &FrontendOutput, item: usize) -> Option<String> {
    let module = front.item_modules.get(item).and_then(Option::as_ref);
    let module = module.or(front.ir.module.as_ref());
    module.map(|path| path.join("."))
}

fn effect_doc(
    front: &FrontendOutput,
    sources: &Sources,
    files: &[PathBuf],
    item: usize,
    seen_from: Option<&str>,
) -> Option<EffectDoc> {
    let ir::Item::Effect(def) = &front.ir.items[item] else {
        return None;
    };
    let file = files.get(item)?;
    let text = source_text(sources, &file.to_string_lossy())?;
    let (summary, doc) = symbol_docs_for_offset(&text, def.span.start);
    Some(EffectDoc {
        shown: shown_in(&def.name, seen_from).into_owned(),
        name: written(&def.name).into_owned(),
        module: module_of(front, item),
        summary,
        doc,
    })
}
