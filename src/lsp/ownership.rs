//! What a call of a function costs, in its hover. This needs the code of the whole program,
//! so only a client that asks for it gets it: with `aic.hover.ownership` in
//! `initializationOptions` or in the settings.

use super::*;
use crate::cost::evidence::{lines, Detail, EvidenceIndex};

/// The answer to `aic.hover.ownership` in `settings`, or `None` when it is not there.
pub(super) fn is_asked_for(settings: Option<&Value>) -> Option<bool> {
    let hover = settings?.get("aic")?.get("hover")?;
    hover.get("ownership")?.as_bool()
}

/// The facts about the function `decl` in the project of the file `active`, with the text
/// of the `open` files.
pub(super) fn markdown(active: &Path, decl: &SymbolDecl, open: &Sources) -> String {
    let file = machine_paths::canonical_machine_path(&decl.file);
    let name = decl.name.rsplit("::").next().unwrap_or(&decl.name);
    let function = (file, decl.span.start, name.to_string());
    let mut modes = ModeIndex::default();
    let mut evidence = EvidenceIndex::new([function.clone()], Detail::Places, open);
    evidence.add_program(&find_project_root(active), &mut modes);
    evidence.complete(&mut modes);
    let facts = lines(&evidence.take(&function)).join("\n");
    format!("\n\n**Costs of a call:**\n\n```text\n{facts}\n```")
}
