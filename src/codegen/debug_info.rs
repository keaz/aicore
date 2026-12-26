//! The debug information of a build with `--debug-info`.
//!
//! While the generator writes the text of a function, it notes the place in the
//! source with comment lines ([`DebugInfo::mark`]). [`DebugInfo::attach`] runs
//! over the finished functions: it removes these lines, and gives each
//! instruction the place of the last one before it. So code that writes
//! instructions does not have to know about debug information.
//!
//! LLVM ignores all debug information of a module when one call between two
//! functions that have some has no place. So a function either has a scope, and
//! then all its calls have a place, or it has none.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use super::{escape_llvm_string, SourceMap};
use crate::package_loader::{source_text, Sources};

const MARK: &str = "  ; at ";

const COMPILE_UNIT: usize = 0;
const FUNCTION_TYPE: usize = 5;

/// A line and a column in the file of a scope.
pub(super) type Place = (u64, u64);

struct SourceFile {
    /// The number of its `DIFile`.
    node: usize,
    lines: SourceMap,
}

struct Scope {
    /// The place of its file in `files`.
    file: usize,
    line: u64,
}

pub(super) struct DebugInfo {
    /// The text of files that are open in an editor.
    sources: Sources,
    /// The file of each module, except for the one of the program itself.
    module_files: BTreeMap<String, String>,
    entry_file: String,
    files: Vec<SourceFile>,
    /// The place of a path in `files`. A file that cannot be read has none.
    file_of_path: HashMap<String, Option<usize>>,
    /// The functions, by the number of their `DISubprogram`.
    scopes: HashMap<usize, Scope>,
    locations: HashMap<(usize, Place), usize>,
    /// The nodes. The number of a node is its place here.
    nodes: Vec<String>,
}

impl DebugInfo {
    pub(super) fn new(entry_file: &str, module_files: BTreeMap<String, String>) -> Self {
        let nodes = vec![
            "distinct !DICompileUnit(language: DW_LANG_C, file: !1, producer: \"aicore\", isOptimized: false, runtimeVersion: 0, emissionKind: FullDebug)".to_string(),
            file_node(entry_file),
            "!{i32 2, !\"Dwarf Version\", i32 5}".to_string(),
            "!{i32 2, !\"Debug Info Version\", i32 3}".to_string(),
            "!{!\"aicore\"}".to_string(),
            "!DISubroutineType(types: !{})".to_string(),
        ];
        Self {
            sources: Sources::new(),
            module_files,
            entry_file: entry_file.to_string(),
            files: Vec::new(),
            file_of_path: HashMap::new(),
            scopes: HashMap::new(),
            locations: HashMap::new(),
            nodes,
        }
    }

    /// Reads the files with a text in `sources` from there.
    pub(super) fn use_sources(&mut self, sources: &Sources) {
        self.sources.clone_from(sources);
    }

    fn push(&mut self, node: String) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn file(&mut self, path: &str) -> Option<usize> {
        if let Some(known) = self.file_of_path.get(path) {
            return *known;
        }
        let file = source_text(&self.sources, path).map(|source| {
            let node = match path == self.entry_file {
                true => 1,
                false => self.push(file_node(path)),
            };
            let lines = SourceMap::from_source(&source);
            self.files.push(SourceFile { node, lines });
            self.files.len() - 1
        });
        self.file_of_path.insert(path.to_string(), file);
        file
    }

    /// The scope of the function `symbol`, which `module` has at `offset` in its
    /// file. A function whose file is not known has no debug information.
    pub(super) fn scope(
        &mut self,
        module: Option<&str>,
        name: &str,
        symbol: &str,
        offset: usize,
    ) -> Option<usize> {
        let path = module.and_then(|module| self.module_files.get(module));
        let path = path.unwrap_or(&self.entry_file).clone();
        let file = self.file(&path)?;
        let SourceFile { node, lines } = &self.files[file];
        let (line, _) = lines.line_col(offset);
        let name = escape_llvm_string(&crate::type_names::written(name));
        let symbol = escape_llvm_string(symbol);
        let scope = self.push(format!(
            "distinct !DISubprogram(name: \"{name}\", linkageName: \"{symbol}\", scope: !{node}, file: !{node}, line: {line}, type: !{FUNCTION_TYPE}, scopeLine: {line}, spFlags: DISPFlagDefinition, unit: !{COMPILE_UNIT})"
        ));
        self.scopes.insert(scope, Scope { file, line });
        Some(scope)
    }

    /// The place of the byte `offset` of the file that `scope` is in.
    pub(super) fn place(&self, scope: usize, offset: usize) -> Option<Place> {
        let file = self.scopes.get(&scope)?.file;
        Some(self.files[file].lines.line_col(offset))
    }

    /// The line that notes `place` for the instructions after it.
    pub(super) fn mark((line, column): Place) -> String {
        format!("{MARK}{line}:{column}")
    }

    fn location(&mut self, scope: usize, place: Place) -> usize {
        if let Some(known) = self.locations.get(&(scope, place)) {
            return *known;
        }
        let (line, column) = place;
        let node = format!("!DILocation(line: {line}, column: {column}, scope: !{scope})");
        let id = self.push(node);
        self.locations.insert((scope, place), id);
        id
    }

    /// Replaces the marks in the finished functions by places of instructions.
    /// The code before the first mark brings the parameters to their slots. It
    /// has no place, so a debugger stops at a function after it.
    pub(super) fn attach(&mut self, lines: &mut Vec<String>) {
        let mut scope = None;
        let mut place = None;
        lines.retain_mut(|line| {
            if let Some(mark) = line.strip_prefix(MARK) {
                place = mark
                    .split_once(':')
                    .and_then(|(line, column)| Some((line.parse().ok()?, column.parse().ok()?)));
                return false;
            }
            if line.starts_with("define ") {
                scope = scope_of(line);
                place = None;
                return true;
            }
            let Some(scope) = scope.filter(|_| ends_instruction(line)) else {
                return true;
            };
            let is_call = line.contains("call ");
            let start = || (self.scopes[&scope].line, 1);
            if let Some(place) = place.or_else(|| is_call.then(start)) {
                let location = self.location(scope, place);
                line.push_str(&format!(", !dbg !{location}"));
            }
            true
        });
    }

    pub(super) fn push_metadata(&self, text: &mut String) {
        text.push_str(
            "!llvm.dbg.cu = !{!0}\n!llvm.module.flags = !{!2, !3}\n!llvm.ident = !{!4}\n",
        );
        for (id, node) in self.nodes.iter().enumerate() {
            text.push_str(&format!("!{id} = {node}\n"));
        }
    }
}

/// Debuggers look for a relative path in the folder that they were started in, so
/// the path is absolute.
fn file_node(path: &str) -> String {
    let path = std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
    let text = |part: Option<&str>| escape_llvm_string(part.unwrap_or_default());
    let name = text(path.file_name().and_then(|name| name.to_str()));
    let folder = text(path.parent().and_then(Path::to_str));
    format!("!DIFile(filename: \"{name}\", directory: \"{folder}\")")
}

/// What the first line of a function has when it has a scope.
pub(super) fn attachment(scope: Option<usize>) -> String {
    scope.map_or_else(String::new, |scope| format!(" !dbg !{scope}"))
}

/// `define i64 @f(i64 %arg0) !dbg !7 {`
fn scope_of(head: &str) -> Option<usize> {
    let (_, rest) = head.rsplit_once(" !dbg !")?;
    rest.strip_suffix(" {")?.parse().ok()
}

/// Whether metadata can follow `line`. A `switch` has several lines: its first
/// one ends with `[`, each case starts with four spaces, and the last one is `]`.
/// The slots of a function need no place.
fn ends_instruction(line: &str) -> bool {
    let Some(text) = line.strip_prefix("  ") else {
        return false;
    };
    !text.starts_with([' ', ';']) && !text.ends_with('[') && !text.contains(" = alloca ")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn instructions_get_the_place_of_the_last_mark() {
        let path = std::env::temp_dir().join(format!("aic-debug-info-{}.aic", std::process::id()));
        fs::write(&path, "fn main() -> Int {\n    f(1)\n}\n").expect("write source");
        let mut info = DebugInfo::new(path.to_str().expect("path"), BTreeMap::new());
        let scope = info.scope(None, "main", "aic_main", 0).expect("scope");
        fs::remove_file(&path).expect("remove source");
        let place = info.place(scope, 23).expect("place");
        assert_eq!(place, (2, 5));

        let mark = DebugInfo::mark(place);
        let head = format!("define i64 @aic_main(i64 %arg0) !dbg !{scope} {{");
        let mut lines: Vec<String> = [
            &head[..],
            "entry:",
            "  %t0 = alloca i64",
            "  store i64 %arg0, i64* %t0",
            "  call void @start()",
            &mark,
            "  ; own slot %t0 @release i64",
            "  switch i64 %arg0, label %a [",
            "    i64 1, label %b",
            "  ]",
            "a:",
            "  ret i64 1",
            "}",
            "define void @helper() {",
            "entry:",
            "  call void @start()",
            "}",
        ]
        .map(str::to_string)
        .to_vec();
        info.attach(&mut lines);
        let (start, call) = (scope + 1, scope + 2);
        assert_eq!(
            lines.join("\n"),
            format!(
                "{head}
entry:
  %t0 = alloca i64
  store i64 %arg0, i64* %t0
  call void @start(), !dbg !{start}
  ; own slot %t0 @release i64
  switch i64 %arg0, label %a [
    i64 1, label %b
  ], !dbg !{call}
a:
  ret i64 1, !dbg !{call}
}}
define void @helper() {{
entry:
  call void @start()
}}"
            )
        );
        let mut metadata = String::new();
        info.push_metadata(&mut metadata);
        assert!(metadata.contains(&format!(
            "!{start} = !DILocation(line: 1, column: 1, scope: !{scope})"
        )));
        assert!(metadata.contains(&format!(
            "!{call} = !DILocation(line: 2, column: 5, scope: !{scope})"
        )));
    }
}
