//! The errors of `liyana check` for one program.
//!
//! The frontend finds most of them. A command that says whether a program is right also needs
//! those that come after it, and gets all of them here, so that none can be forgotten. A new
//! check of `liyana check` belongs into [`complete_check`].

use crate::contracts::trial::{check_by_running, Trial};
use crate::contracts::{ask_about_operations, check_with_solver};
use crate::diagnostics::{attach_positions, Diagnostic};
use crate::driver::{has_errors, sort_diagnostics, FrontendOptions, FrontendOutput};
use crate::package_loader::Sources;

/// The steps after the frontend. The default is `liyana check` without an option.
#[derive(Debug, Clone, Copy)]
pub struct Steps<'a> {
    /// `[checks] panic = ".."` in `liyana.toml`.
    pub panics: bool,
    /// Runs the functions without effects.
    pub runs: bool,
    /// The functions that ran for another program of the same check.
    pub known: &'a [Trial],
    /// `liyana check --solver`, which reads the texts on the disk.
    pub solver: Option<FrontendOptions>,
}

impl Default for Steps<'_> {
    fn default() -> Self {
        Self {
            panics: true,
            runs: true,
            known: &[],
            solver: None,
        }
    }
}

/// Adds the diagnostics of `steps` to those of the frontend, which read `sources`. `warnings`
/// gives the warnings that the caller wants. The result says what the runs have shown, when
/// the program had no errors before them.
pub fn complete_check(
    front: &mut FrontendOutput,
    steps: Steps,
    sources: &Sources,
    warnings: impl FnOnce(&FrontendOutput) -> Vec<Diagnostic>,
) -> anyhow::Result<Option<Vec<Trial>>> {
    if steps.panics {
        front.check_panic_setting(sources);
    }
    let warnings = warnings(front);
    front.diagnostics.extend(warnings);
    sort_diagnostics(&mut front.diagnostics);
    if has_errors(&front.diagnostics) {
        return Ok(None);
    }
    if let Some(options) = steps.solver {
        check_with_solver(front);
        ask_about_operations(front, options)?;
    }
    let trials = steps.runs.then(|| check_by_running(front, steps.known));
    let spans = front.diagnostics.iter_mut().flat_map(|it| &mut it.spans);
    attach_positions(spans, sources);
    Ok(trials)
}
