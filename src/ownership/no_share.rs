//! `#[no_share]`: a function in which no value of a data type gets a second
//! owner (ADR 0002, `E1372`).

use super::report::{keeper_text, reason_text, share_entry};
use super::*;

/// The attribute, without `#[` and `]`.
pub const NO_SHARE: &str = "no_share";

/// Reports every share in the functions with `#[no_share]`. The functions they
/// call are not looked into. The program must have passed [`check`]. Without
/// such a function this does nothing.
pub fn check_no_share(
    program: &mut ir::Program,
    checked: &TypecheckOutput,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
) -> Vec<Diagnostic> {
    let is_marked = |func: &ir::Function| func.attrs.iter().any(|attr| attr.name == NO_SHARE);
    let has_marked = program.items.iter().any(|item| match item {
        ir::Item::Function(func) => is_marked(func),
        ir::Item::Impl(def) => def.methods.iter().any(is_marked),
        _ => false,
    });
    if !has_marked {
        return Vec::new();
    }
    let marked: Vec<(String, Span)> =
        Analysis::new(program, checked, file, item_modules, module_files)
            .functions
            .into_values()
            .filter(|info| is_marked(info.func))
            .map(|info| (info.file, info.func.span))
            .collect();
    analyze_data(program, checked, file, item_modules, module_files);

    let kept = program.ownership.data.kept.iter();
    let kept = kept.filter(|kept| {
        marked.iter().any(|(file, span)| {
            *file == kept.file && span.start <= kept.span.start && kept.span.end <= span.end
        })
    });
    kept.filter_map(share_entry)
        .map(|share| {
            let span = Span::new(share.span.start, share.span.end);
            let message = format!(
                "{} needs a second owner in a function marked `#[no_share]`",
                share.value
            );
            let in_loop = if share.in_loop {
                ", on every turn of the loop"
            } else {
                ""
            };
            let keeper = keeper_text(&share.kept_by);
            let (label, help) = match &share.later_use {
                Some(_) => (
                    format!("{keeper}{in_loop}"),
                    "move the later use before this place, remove it, or build the value again for one of the two; without `#[no_share]` the compiler adds the owner",
                ),
                None => (
                    format!("{keeper}{in_loop}, and {}", reason_text(&share)),
                    "only read the value here, or build a new one; without `#[no_share]` the compiler adds the owner",
                ),
            };
            let mut diagnostic = Diagnostic::error("E1372", message, &share.span.file, span)
                .with_label(label)
                .with_help(help);
            if let Some(mut later) = share.later_use.clone() {
                let next_turn = if later.start <= share.span.start {
                    ", on the next turn of the loop"
                } else {
                    ""
                };
                later.label = Some(format!("it is read again here{next_turn}"));
                diagnostic.spans.push(later);
            }
            diagnostic
        })
        .collect()
}
