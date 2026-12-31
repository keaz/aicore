//! Builds that count memory operations: `liyana run --count-memory` and
//! `liyana build --count-memory`.
//!
//! The runtime counts, because generated code calls it for each operation in such a
//! build (see `generator_memory::count_in_runtime`). [`CountedCode::llvm_ir`] adds what
//! only the compiler knows:
//!
//! - the facts about the build, for the report,
//! - the one operation that no function of the runtime sees, the detach of a `Box`,
//! - the place in the source that runs. The runtime has a current place for each thread,
//!   and each operation counts for that place.
//!
//! The places come from the debug information of the generated code, so a build that
//! counts always has it. A function of the program notes the place of a call before the
//! call. It takes the place of its caller at its start and puts it back at its end. So the
//! functions that the compiler writes for a type, and those of the runtime, need no place
//! of their own: what they do counts for the place that calls them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use sha2::{Digest, Sha256};

use super::escape_llvm_string;
use super::reach::EXPORTED;

/// The first line of a function that gives a write into a box a cell of its own, and the
/// label of the way with another owner. See `Generator::own_cell_fn`.
const OWN_CELL: &str = " @aic_mem_box_own_";
const SHARED_CELL: &str = "shared:";

const DEBUG: &str = "!dbg !";
/// The place of the caller, in a function that notes places.
const OUTER: &str = "%count.outer";

/// The name of a source file in the report.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CountedFile {
    pub module: String,
    pub path: String,
}

/// The generated code of a program that is to count.
pub struct CountedCode<'a> {
    /// The code, with debug information.
    pub llvm_ir: &'a str,
    /// The report shows this object as it is.
    pub build: &'a serde_json::Value,
    /// Where the report goes when the environment of the program does not name a file.
    /// Without both there is none.
    pub output: Option<&'a str>,
    /// The files of the program by their absolute paths.
    pub files: &'a BTreeMap<PathBuf, CountedFile>,
}

/// The field `name` of a node of the debug information, up to the next field.
fn field<'l>(node: &'l str, name: &str) -> Option<&'l str> {
    let (_, rest) = node.split_once(name)?;
    match rest.strip_prefix('"') {
        Some(text) => text.split_once('"').map(|(text, _)| text),
        None => rest.split([',', ')']).next(),
    }
}

/// The text of a string in LLVM IR, where `\22` stands for a quote.
fn unescape(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let code = after.get(..2).filter(|_| byte == b'\\');
        let code = code.and_then(|code| std::str::from_utf8(code).ok());
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(value) => {
                bytes.push(value);
                rest = &after[2..];
            }
            None => {
                bytes.push(byte);
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A place in the source, as the report shows it. The order is the one of the report.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    file: CountedFile,
    line: usize,
    column: usize,
    function: String,
    origin: &'static str,
}

impl Place {
    fn to_json(&self) -> String {
        json!({
            "module": self.file.module,
            "file": self.file.path,
            "line": self.line,
            "column": self.column,
            "function": self.function,
            "origin": self.origin,
        })
        .to_string()
    }
}

/// The debug information of a module, by the numbers of its nodes.
struct Nodes<'l> {
    nodes: HashMap<&'l str, &'l str>,
    files: &'l BTreeMap<PathBuf, CountedFile>,
    /// The lines of the files that were read.
    sources: HashMap<PathBuf, Vec<Vec<u8>>>,
}

impl<'l> Nodes<'l> {
    fn of(code: &CountedCode<'l>) -> Self {
        let nodes = code.llvm_ir.lines().filter_map(|line| {
            let (id, node) = line.strip_prefix('!')?.split_once(" = ")?;
            Some((id, node))
        });
        Self {
            nodes: nodes.collect(),
            files: code.files,
            sources: HashMap::new(),
        }
    }

    /// The place of the `DILocation` with the number `id`.
    fn place(&mut self, id: &str) -> Option<Place> {
        let location = *self.nodes.get(id)?;
        let line = field(location, "line: ")?.parse().ok()?;
        let column = field(location, "column: ")?.parse().ok()?;
        let scope = *self.nodes.get(field(location, "scope: !")?)?;
        let file = *self.nodes.get(field(scope, "file: !")?)?;
        let folder = unescape(field(file, "directory: ")?);
        let path = Path::new(&folder).join(unescape(field(file, "filename: ")?));
        // See `DebugInfo::attach`: the code before the first statement of a function has
        // the line of the function.
        let is_start = column == 1 && field(scope, "scopeLine: ")?.parse() == Ok(line);
        let origin = match is_start {
            true => "entry",
            false if self.byte_at(&path, line, column) == Some(b'}') => "scope_end",
            false => "source",
        };
        let file = self.files.get(&path).cloned();
        Some(Place {
            file: file.unwrap_or_else(|| CountedFile {
                module: String::new(),
                path: path.to_string_lossy().into_owned(),
            }),
            line,
            column,
            function: unescape(field(scope, "name: ")?),
            origin,
        })
    }

    fn byte_at(&mut self, path: &Path, line: usize, column: usize) -> Option<u8> {
        let lines = self.sources.entry(path.to_path_buf());
        let lines = lines.or_insert_with(|| {
            let source = fs::read(path).unwrap_or_default();
            let lines = source.split(|byte| *byte == b'\n');
            lines.map(<[u8]>::to_vec).collect()
        });
        let line = lines.get(line.checked_sub(1)?)?;
        line.get(column.checked_sub(1)?).copied()
    }
}

/// The number of the `DILocation` of the instruction `line`.
fn location_of(line: &str) -> Option<&str> {
    let (instruction, id) = line.rsplit_once(DEBUG)?;
    (line.starts_with("  ") && instruction.ends_with(", ")).then_some(id)
}

/// Whether `line` calls a function that can do an operation.
fn is_counted_call(line: &str) -> bool {
    line.starts_with("  ")
        && !line.starts_with("  ;")
        && line.contains("call ")
        && !line.contains(" @llvm.")
}

fn is_label(line: &str) -> bool {
    !line.starts_with(' ') && line.ends_with(':')
}

/// The code of a function that notes its places, except for the first line. `numbers` has
/// the number of each `DILocation`.
fn push_with_places(lines: &[&str], numbers: &HashMap<&str, usize>, out: &mut Vec<String>) {
    // Each call needs a place in the debug information, so also the calls that are added.
    let first = lines.iter().find_map(|line| location_of(line));
    let Some(first) = first.filter(|_| lines.iter().any(|line| is_counted_call(line))) else {
        out.extend(lines.iter().map(|line| line.to_string()));
        return;
    };
    let note =
        |value: &str, id: &str| format!("  call void @aic_rt_count_at(i32 {value}), {DEBUG}{id}");
    let mut noted = None;
    let mut has_outer = false;
    let mut is_after_tail_call = false;
    for line in lines {
        if is_label(line) {
            out.push(line.to_string());
            noted = None;
            continue;
        }
        if !has_outer {
            let call = format!("  {OUTER} = call i32 @aic_rt_count_place(), {DEBUG}{first}");
            out.push(call);
            has_outer = true;
        }
        let id = location_of(line);
        let is_tail_call = line.contains("musttail call ");
        if is_tail_call || (line.starts_with("  ret ") && !is_after_tail_call) {
            out.push(note(OUTER, id.unwrap_or(first)));
        } else if let Some(id) = id.filter(|id| is_counted_call(line) && noted != Some(*id)) {
            let number = numbers.get(id).copied().unwrap_or_default();
            out.push(note(&number.to_string(), id));
            noted = Some(id);
        }
        is_after_tail_call = is_tail_call;
        out.push(line.to_string());
    }
}

/// Adds a text that the runtime reads.
fn push_text(out: &mut Vec<String>, name: &str, text: &str) {
    let (length, text) = (text.len() + 1, escape_llvm_string(text));
    out.push(EXPORTED.to_string());
    out.push(format!(
        "@{name} = constant [{length} x i8] c\"{text}\\00\""
    ));
}

impl CountedCode<'_> {
    /// The code of a program that counts.
    pub fn llvm_ir(&self) -> String {
        let lines: Vec<&str> = self.llvm_ir.lines().collect();
        let mut nodes = Nodes::of(self);
        let calls = lines.iter().filter(|line| is_counted_call(line));
        let ids: BTreeSet<&str> = calls.filter_map(|line| location_of(line)).collect();
        let places = ids.iter().filter_map(|id| Some((nodes.place(id)?, *id)));
        let places: Vec<(Place, &str)> = places.collect();
        let table: BTreeSet<&Place> = places.iter().map(|(place, _)| place).collect();
        // The number 0 is for what belongs to no place.
        let numbers: BTreeMap<&Place, usize> = table.iter().copied().zip(1..).collect();
        let numbers = places.iter().map(|(place, id)| (*id, numbers[place]));
        let numbers: HashMap<&str, usize> = numbers.collect();

        let mut out = Vec::with_capacity(lines.len() + lines.len() / 4);
        let mut rest = &lines[..];
        while let Some((head, after)) = rest.split_first() {
            out.push(head.to_string());
            let end = after.iter().position(|line| *line == "}");
            let end = end.filter(|_| head.starts_with("define ")).unwrap_or(0);
            let (body, after) = after.split_at(end);
            if head.contains(OWN_CELL) {
                for line in body {
                    out.push(line.to_string());
                    if *line == SHARED_CELL {
                        out.push("  call void @aic_rt_count_detach()".to_string());
                    }
                }
            } else if head.contains(DEBUG) {
                push_with_places(body, &numbers, &mut out);
            } else {
                out.extend(body.iter().map(|line| line.to_string()));
            }
            rest = after;
        }
        out.push("declare void @aic_rt_count_detach()".to_string());
        out.push("declare void @aic_rt_count_at(i32)".to_string());
        out.push("declare i32 @aic_rt_count_place()".to_string());
        push_text(&mut out, "aic_count_build", &self.build.to_string());
        push_text(
            &mut out,
            "aic_count_output",
            self.output.unwrap_or_default(),
        );
        // The runtime reads the table up to the empty text.
        let table: String = table.iter().map(|place| place.to_json() + "\0").collect();
        push_text(&mut out, "aic_count_places", &table);
        out.join("\n") + "\n"
    }
}

/// Identifies the code that runs: what the compiler wrote and the runtime. The debug
/// information is not part of it, because it has the folder of the source.
pub fn code_fingerprint(llvm_ir: &str) -> String {
    let mut hasher = Sha256::new();
    for line in llvm_ir.lines() {
        if !line.starts_with('!') && !line.starts_with("source_filename") {
            hasher.update(line);
            hasher.update("\n");
        }
    }
    hasher.update(super::runtime_c_source());
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module with a function of the program, one for a type and one without calls.
    const CODE: &str = r#"define i64 @aic_f(i64 %a) !dbg !7 {
entry:
  %t0 = alloca i64
  call void @start(), !dbg !8
  ; own slot %t0 @release i64
  %t1 = call i64 @read(i64 %a), !dbg !9
  %t2 = call i64 @read(i64 %t1), !dbg !9
  br label %end, !dbg !9
end:
  call void @llvm.trap(), !dbg !9
  call void @release(i64 %t2), !dbg !10
  ret i64 1, !dbg !10
}
define internal i64* @aic_mem_box_own_3(i64* %slot) {
shared:
  ret i64* null
}
define i64 @aic_g(i64 %a) !dbg !7 {
entry:
  %t0 = musttail call i64 @aic_f(i64 %a), !dbg !9
  ret i64 %t0, !dbg !9
}
define i64 @aic_h() !dbg !7 {
shared:
  ret i64 1, !dbg !9
}
!1 = !DIFile(filename: "f.aic", directory: "FOLDER")
!7 = distinct !DISubprogram(name: "f[\22]", scope: !1, file: !1, line: 1, type: !5, scopeLine: 1, unit: !0)
!8 = !DILocation(line: 1, column: 1, scope: !7)
!9 = !DILocation(line: 2, column: 5, scope: !7)
!10 = !DILocation(line: 3, column: 1, scope: !7)
"#;

    #[test]
    fn a_function_notes_the_places_of_its_calls() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("f.aic");
        fs::write(&path, "fn f(a: Int) -> Int {\n    g(a)\n}\n").expect("write the source");
        let file = CountedFile {
            module: "m".to_string(),
            path: "src/f.aic".to_string(),
        };
        let code = CODE.replace(
            "FOLDER",
            &escape_llvm_string(&folder.path().to_string_lossy()),
        );
        let counted = CountedCode {
            llvm_ir: &code,
            build: &json!({"input": "a\"b"}),
            output: None,
            files: &BTreeMap::from([(path, file)]),
        };
        let counted = counted.llvm_ir();
        let (functions, _) = counted.split_once("!1 = ").expect("metadata");
        let expected = r#"define i64 @aic_f(i64 %a) !dbg !7 {
entry:
  %count.outer = call i32 @aic_rt_count_place(), !dbg !8
  %t0 = alloca i64
  call void @aic_rt_count_at(i32 1), !dbg !8
  call void @start(), !dbg !8
  ; own slot %t0 @release i64
  call void @aic_rt_count_at(i32 2), !dbg !9
  %t1 = call i64 @read(i64 %a), !dbg !9
  %t2 = call i64 @read(i64 %t1), !dbg !9
  br label %end, !dbg !9
end:
  call void @llvm.trap(), !dbg !9
  call void @aic_rt_count_at(i32 3), !dbg !10
  call void @release(i64 %t2), !dbg !10
  call void @aic_rt_count_at(i32 %count.outer), !dbg !10
  ret i64 1, !dbg !10
}
define internal i64* @aic_mem_box_own_3(i64* %slot) {
shared:
  call void @aic_rt_count_detach()
  ret i64* null
}
define i64 @aic_g(i64 %a) !dbg !7 {
entry:
  %count.outer = call i32 @aic_rt_count_place(), !dbg !9
  call void @aic_rt_count_at(i32 %count.outer), !dbg !9
  %t0 = musttail call i64 @aic_f(i64 %a), !dbg !9
  ret i64 %t0, !dbg !9
}
define i64 @aic_h() !dbg !7 {
shared:
  ret i64 1, !dbg !9
}
"#;
        assert_eq!(functions, expected);
        for origin in ["entry", "source", "scope_end"] {
            let origin = format!(r#"\22origin\22:\22{origin}\22"#);
            assert_eq!(counted.matches(&origin).count(), 1, "{counted}");
        }
        assert!(counted.contains(r#"\22function\22:\22f[\5C\22]\22"#));
        assert!(counted.contains(r#"\22file\22:\22src/f.aic\22"#));
        assert!(counted.contains(
            r#"@aic_count_build = constant [17 x i8] c"{\22input\22:\22a\5C\22b\22}\00""#
        ));
        assert!(counted.contains(r#"@aic_count_output = constant [1 x i8] c"\00""#));
    }

    #[test]
    fn the_folder_of_the_source_does_not_change_the_fingerprint() {
        let other = CODE.replace("FOLDER", "/elsewhere");
        assert_eq!(code_fingerprint(CODE), code_fingerprint(&other));
        let other = CODE.replace("ret i64 1", "ret i64 2");
        assert_ne!(code_fingerprint(CODE), code_fingerprint(&other));
    }
}
