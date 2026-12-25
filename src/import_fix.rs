//! The fix that adds an `import` to a file.

use crate::diagnostics::SuggestedFix;

/// Byte offset where a new `import` line goes in `source`: after the last
/// `import` line, else after the `module` line, else at the start of the file.
fn insertion_offset(source: &str) -> usize {
    let mut offset = 0usize;
    let mut after_module = None;
    let mut after_import = None;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("import ") {
            after_import = Some(offset + line.len());
        } else if trimmed.starts_with("module ") && after_import.is_none() {
            after_module = Some(offset + line.len());
        }
        offset += line.len();
    }
    after_import.or(after_module).unwrap_or(0)
}

/// Inserts `import <module>;` into the file with the text `source`.
pub fn import_fix(source: &str, module: &str) -> SuggestedFix {
    let offset = insertion_offset(source);
    // A file that does not end in a newline needs one before the import.
    let needs_newline = offset > 0 && !source[..offset].ends_with('\n');
    SuggestedFix {
        message: format!("add `import {module};`"),
        replacement: Some(format!(
            "{}import {module};\n",
            if needs_newline { "\n" } else { "" },
        )),
        start: Some(offset),
        end: Some(offset),
    }
}
