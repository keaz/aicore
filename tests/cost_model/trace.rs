//! Compiles a program for the trace, and finds the expression at each place.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use aicore::codegen::{
    emit_llvm_with_resolution_and_options, ArtifactKind, CodegenOptions, LinkOptions,
};
use aicore::diagnostics::Severity;
use aicore::driver::{run_frontend, FrontendOutput};
use aicore::ir;
use aicore::span::Span;

use super::events::{Event, Origin, Trace};
use super::llvm::Place;

/// A program after the front end, with the text for LLVM.
pub struct Compiled {
    pub front: FrontendOutput,
    pub llvm: String,
}

pub fn compile(file: &Path, artifact: ArtifactKind) -> Result<Compiled, String> {
    let mut front = run_frontend(file).map_err(|err| err.to_string())?;
    let errors: Vec<_> = front
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect();
    if !errors.is_empty() {
        return Err(format!("{errors:#?}"));
    }
    // Fills the list of the values that something keeps.
    front.share_report();
    let lowered = front.lowered_for(artifact, &LinkOptions::default());
    let llvm = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &file.to_string_lossy(),
        CodegenOptions {
            debug_info: true,
            ..CodegenOptions::default()
        },
    )
    .map_err(|diagnostics| format!("{diagnostics:#?}"))?
    .llvm_ir;
    Ok(Compiled { front, llvm })
}

/// The expressions, statements and blocks of the files of the program.
pub struct Sites {
    pub files: BTreeMap<String, FileSites>,
}

type Range = (usize, usize);

pub struct FileSites {
    text: String,
    /// The expressions and statements.
    spans: BTreeSet<Range>,
    blocks: BTreeSet<Range>,
}

impl Sites {
    pub fn read(front: &FrontendOutput) -> Self {
        let mut items: BTreeMap<String, Vec<ir::Item>> = BTreeMap::new();
        for (module, item) in front.item_modules.iter().zip(&front.ir.items) {
            let file = module
                .as_ref()
                .and_then(|module| front.module_files.get(&module.join(".")).cloned())
                .unwrap_or_else(|| front.file.clone());
            items.entry(file).or_default().push(item.clone());
        }
        let mut empty = front.ir.clone();
        empty.items.clear();
        let mut files = BTreeMap::new();
        for (file, items) in items {
            let mut spans = BTreeSet::new();
            let mut blocks = BTreeSet::new();
            let mut program = ir::Program {
                items,
                ..empty.clone()
            };
            ir::visit_exprs_mut(&mut program, &mut |expr| {
                spans.insert((expr.span.start, expr.span.end));
            });
            ir::visit_blocks_mut(&mut program, &mut |block| {
                blocks.insert((block.span.start, block.span.end));
                let statements = block.stmts.iter().map(|stmt| stmt.span());
                spans.extend(statements.map(|span| (span.start, span.end)));
            });
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let file_sites = FileSites {
                text,
                spans,
                blocks,
            };
            files.insert(file, file_sites);
        }
        Self { files }
    }

    /// The events with a place in this file. Those at the end of a block get
    /// their origin here. An event whose place is nothing is a problem.
    pub fn events<'a>(&self, trace: &'a Trace, file: &str) -> Result<Vec<Event>, String> {
        let sites = &self.files[file];
        let is_of_file =
            |event: &&'a Event| event.place.is_some() && same_file(&event.source.file, file);
        let mut events = Vec::new();
        for event in trace.events.iter().filter(is_of_file) {
            let mut event = event.clone();
            let offset = sites.offset(event.place.expect("a place"));
            let mut starts = sites.spans.range((offset, 0)..=(offset, usize::MAX));
            if event.origin == Origin::Source && starts.next().is_none() {
                event.origin = if sites.blocks.iter().any(|(_, end)| *end == offset + 1) {
                    Origin::ScopeEnd
                } else if sites.blocks.iter().any(|(start, _)| *start == offset) {
                    Origin::Entry
                } else {
                    return Err(format!("nothing in {file} is at the place of {event:?}"));
                };
            }
            events.push(event);
        }
        Ok(events)
    }
}

pub fn same_file(left: &str, right: &str) -> bool {
    left == right
        || std::fs::canonicalize(left)
            .is_ok_and(|left| std::fs::canonicalize(right).is_ok_and(|right| left == right))
}

impl FileSites {
    /// Debug information counts bytes in a line, not characters.
    pub fn offset(&self, place: Place) -> usize {
        let lines = self.text.split_inclusive('\n').take(place.0 - 1);
        lines.map(str::len).sum::<usize>() + place.1 - 1
    }

    pub fn place(&self, offset: usize) -> Place {
        let before = &self.text[..offset];
        let line_start = before.rfind('\n').map_or(0, |at| at + 1);
        (before.matches('\n').count() + 1, offset - line_start + 1)
    }

    /// The events of one function that a decision about the value at `span` was
    /// lowered to: at the smallest expression or statement around it, where the
    /// value is read, or at the end of the block with it as the result.
    pub fn events_of_decision<'a>(&self, span: Span, events: &[&'a Event]) -> Vec<&'a Event> {
        let mut by_offset: BTreeMap<usize, Vec<&Event>> = BTreeMap::new();
        for event in events {
            if let Some(place) = event.place {
                by_offset.entry(self.offset(place)).or_default().push(event);
            }
        }
        let is_around = |start: usize| {
            self.spans
                .range((start, 0)..=(start, usize::MAX))
                .any(|(_, end)| start <= span.start && span.end <= *end)
        };
        let around = by_offset.keys().rev().find(|start| is_around(**start));
        let inside = || {
            by_offset
                .range(span.start..span.end)
                .map(|(at, _)| at)
                .next()
        };
        let at_end = || {
            self.blocks
                .iter()
                .filter(|(start, end)| *start <= span.start && span.end <= *end)
                .min_by_key(|(start, end)| end - start)
                .and_then(|(_, end)| by_offset.get_key_value(&(end - 1)))
                .map(|(at, _)| at)
        };
        around
            .or_else(inside)
            .or_else(at_end)
            .map(|at| by_offset[at].clone())
            .unwrap_or_default()
    }
}
