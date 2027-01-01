//! The place in the source that a panic names: `src/shop/stock.liy:13:39`.
//!
//! It is in the file of the function that panics. The functions of `std` that declare
//! the effect `panic`, such as `assert_eq`, name the place of their call instead. All
//! others of `std` name none, because it would say nothing about the program.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use super::debug_info::folder_and_name;
use super::{escape_c_string_bytes, EditedSource, FnCtx, Generator, SourceMap};
use crate::contracts::{foreign, INVARIANT_HELPER_PREFIX, INVARIANT_HOLDS_PREFIX};
use crate::ir;
use crate::project_root::{find_project_root, project_dir, shown_path};
use crate::span::Span;
use crate::type_names::is_std;

/// The last operands of `aic_rt_panic`: the line, the column and the file.
#[derive(Debug, Clone)]
pub(super) struct PanicPlace([String; 3]);

impl PanicPlace {
    /// The place in a function that the compiler makes.
    pub(super) fn unknown() -> Self {
        Self(["0", "0", "null"].map(str::to_string))
    }
}

impl fmt::Display for PanicPlace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [line, column, file] = &self.0;
        write!(f, "i64 {line}, i64 {column}, i8* {file}")
    }
}

/// The global with the place of the call that comes next.
const CALLER: &str = "@aic_caller_place";
const CALLER_TYPE: &str = "{ i64, i64, i8* }";

/// Which functions name the place of their call.
#[derive(Default)]
pub(super) struct Callers {
    functions: BTreeSet<ir::SymbolId>,
    /// The name of such a function while it is generated, and the place of its call.
    current: Option<(String, PanicPlace)>,
    has_global: bool,
}

impl Callers {
    /// The functions of `std` that declare the effect `panic`, and those that check the
    /// clauses of a C function.
    pub(super) fn of(program: &ir::Program, modules: &BTreeMap<ir::SymbolId, String>) -> Self {
        let of_std = functions(program)
            .filter(|func| func.effects.iter().any(|effect| effect == "panic"))
            .filter(|func| modules.get(&func.symbol).is_some_and(|it| is_std(it)))
            .map(|func| func.symbol);
        let of_c = functions(program).filter_map(|func| foreign::behind_checks(&func.name));
        Self {
            functions: of_std.chain(of_c.map(|(checks, _)| checks)).collect(),
            ..Self::default()
        }
    }
}

fn functions(program: &ir::Program) -> impl Iterator<Item = &ir::Function> {
    program.items.iter().filter_map(|item| match item {
        ir::Item::Function(func) => Some(func),
        _ => None,
    })
}

/// The module of each function that checks the invariant of a struct, and of each C function
/// behind the checks of its clauses. The resolver does not know these functions: they come
/// from the contracts.
pub(super) fn modules_of_contracts(
    program: &ir::Program,
    resolution: &crate::resolver::Resolution,
) -> Vec<(ir::SymbolId, String)> {
    let modules: BTreeMap<_, _> = resolution
        .module_struct_infos
        .values()
        .map(|info| (info.symbol, &info.module))
        .collect();
    let structs = program.items.iter().filter_map(|item| match item {
        ir::Item::Struct(it) => Some((it.name.as_str(), modules.get(&it.symbol)?.as_str())),
        _ => None,
    });
    let structs: BTreeMap<_, _> = structs.collect();
    let of_functions = resolution.module_function_infos.iter();
    let of_functions = of_functions.map(|((module, _), info)| (info.symbol, module));
    let of_functions: BTreeMap<_, _> = of_functions.collect();
    functions(program)
        .filter_map(|func| {
            if let Some((checks, _)) = foreign::behind_checks(&func.name) {
                return Some((func.symbol, of_functions.get(&checks)?.to_string()));
            }
            let name = func.name.strip_prefix(INVARIANT_HELPER_PREFIX);
            let name = name.or_else(|| func.name.strip_prefix(INVARIANT_HOLDS_PREFIX))?;
            Some((func.symbol, structs.get(name)?.to_string()))
        })
        .collect()
}

struct SourceFile {
    /// The global with the path that the message has.
    name: String,
    text: String,
    lines: SourceMap,
    /// What the compiler reads, when a tool made it from `text`.
    edited: Option<EditedSource>,
}

impl SourceFile {
    fn new(name: String, text: String, edited: Option<EditedSource>) -> Self {
        let lines = SourceMap::from_source(&text);
        Self {
            name,
            text,
            lines,
            edited,
        }
    }

    /// The line and the column of `offset`. The column counts characters, as the ones of
    /// `liyana check` do. Text that a tool added has none.
    fn position(&self, offset: usize) -> Option<(u64, u64)> {
        let offset = match &self.edited {
            Some(edited) => edited.original_offset(offset)?,
            None => offset,
        };
        let (line, column) = self.lines.line_col(offset);
        let end = offset.min(self.text.len());
        let before = self.text.get(end + 1 - column as usize..end);
        let column = before.map_or(column, |it| it.chars().count() as u64 + 1);
        Some((line, column))
    }
}

/// The files that a panic can name.
pub(super) struct SourceFiles {
    /// The folder that the paths in the messages start at.
    root: PathBuf,
    /// A file that cannot be read has none.
    files: BTreeMap<String, Option<SourceFile>>,
}

impl SourceFiles {
    pub(super) fn new(entry_file: &str) -> Self {
        Self {
            root: root_of(Path::new(entry_file)),
            files: BTreeMap::new(),
        }
    }
}

fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn root_of(entry_file: &Path) -> PathBuf {
    real(project_dir(&find_project_root(entry_file)))
}

/// The paths of the source files as a trace shows them, for the runtime. The debug
/// information has whole paths, because a debugger needs them. A hash of the whole path
/// finds the short one, so the program itself does not have the folders of this computer.
pub(super) const TRACE_FILES: &str = "@aic_rt_trace_files";

/// The 64-bit FNV-1a hash, as `aic_rt_trace_hash` of the runtime has it.
fn trace_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

impl Generator<'_> {
    /// Adds [`TRACE_FILES`] to a program with variables in its debug information.
    pub(super) fn add_trace_files(&mut self) {
        let Some(debug) = self.debug.as_ref().filter(|debug| debug.has_variables) else {
            return;
        };
        let paths: Vec<String> = debug.paths().cloned().collect();
        let mut entries = Vec::with_capacity(paths.len() + 1);
        for (index, path) in paths.iter().enumerate() {
            let (folder, name) = folder_and_name(path);
            let hash = trace_hash(&format!("{folder}/{name}"));
            let shown = shown_path(Path::new(path), &self.source_files.root);
            let (bytes, len) = escape_c_string_bytes(&shown);
            let global = format!("@aic_trace_file.{index}");
            self.globals.push(format!(
                "{global} = private unnamed_addr constant [{len} x i8] c\"{bytes}\""
            ));
            entries.push(format!(
                "{{ i64, i8* }} {{ i64 {}, i8* getelementptr inbounds ([{len} x i8], [{len} x i8]* {global}, i64 0, i64 0) }}",
                hash as i64
            ));
        }
        entries.push("{ i64, i8* } zeroinitializer".to_string());
        self.globals.push(super::reach::EXPORTED.to_string());
        // Weak, because a program can have several object files with one.
        self.globals.push(format!(
            "{TRACE_FILES} = weak constant [{} x {{ i64, i8* }}] [{}]",
            entries.len(),
            entries.join(", ")
        ));
    }

    /// The entry file has the text of `source`, which comes from the file `path`.
    pub(super) fn use_edited_source(&mut self, path: &Path, source: &EditedSource) {
        let entry = self.resolution.and_then(|it| it.entry_module.as_deref());
        let entry = entry.unwrap_or("<root>");
        let is_helper = |func: &&ir::Function| {
            let module = self.function_modules_by_symbol.get(&func.symbol);
            module.is_none_or(|it| it == entry) && source.is_helper(func.span.start)
        };
        let helpers = functions(self.program).filter(is_helper);
        self.callers.functions.extend(helpers.map(|it| it.symbol));

        let entry_file = self.resolution.and_then(|it| it.module_files.get(entry));
        let entry_file = entry_file.map_or(self.file, String::as_str).to_string();
        self.source_files.root = root_of(path);
        let name = self.file_name_global(path);
        let file = SourceFile::new(name, source.original().to_string(), Some(source.clone()));
        self.source_files.files.insert(entry_file, Some(file));
        if let Some(debug) = &mut self.debug {
            debug.use_edited_source(source);
        }
    }

    fn file_name_global(&mut self, path: &Path) -> String {
        let shown = shown_path(path, &self.source_files.root);
        let (bytes, len) = escape_c_string_bytes(&shown);
        let global = format!("@aic_source_file.{}", self.source_files.files.len());
        self.globals.push(format!(
            "{global} = private unnamed_addr constant [{len} x i8] c\"{bytes}\""
        ));
        format!("getelementptr inbounds ([{len} x i8], [{len} x i8]* {global}, i64 0, i64 0)")
    }

    /// The place of `span` in the file of the function that is generated now.
    fn source_place(&mut self, span: Span) -> PanicPlace {
        match self.current_type_module().is_some_and(is_std) {
            true => PanicPlace::unknown(),
            false => self.place_in_file(span),
        }
    }

    /// The operands for `aic_rt_checked_panic`: the place that a panic names, and the file
    /// with the line of the check itself, also in `std`.
    pub(super) fn check_place(&mut self, span: Span, fctx: &FnCtx) -> String {
        let PanicPlace([line, _, file]) = self.place_in_file(span);
        let named = self.panic_place(span, fctx);
        format!("{named}, i8* {file}, i64 {line}")
    }

    fn place_in_file(&mut self, span: Span) -> PanicPlace {
        let unknown = PanicPlace::unknown();
        let path = self.file;
        if !self.source_files.files.contains_key(path) {
            let source = fs::read_to_string(path).ok();
            let file = source.map(|source| {
                SourceFile::new(self.file_name_global(Path::new(path)), source, None)
            });
            self.source_files.files.insert(path.to_string(), file);
        }
        let file = self.source_files.files.get(path).and_then(Option::as_ref);
        let place = file.and_then(|file| Some((file, file.position(span.start)?)));
        place.map_or(unknown, |(file, (line, column))| {
            PanicPlace([line.to_string(), column.to_string(), file.name.clone()])
        })
    }

    /// The place that a panic at `span` names.
    pub(super) fn panic_place(&mut self, span: Span, fctx: &FnCtx) -> PanicPlace {
        let caller = self.callers.current.as_ref();
        match caller.filter(|(name, _)| *name == fctx.current_fn_llvm_name) {
            Some((_, place)) => place.clone(),
            None => self.source_place(span),
        }
    }

    /// Goes right before a call of `callee`, behind the code of its arguments: they can
    /// call such a function too.
    pub(super) fn pass_call_place(
        &mut self,
        callee: Option<ir::SymbolId>,
        span: Span,
        fctx: &mut FnCtx,
    ) {
        if !callee.is_some_and(|it| self.callers.functions.contains(&it)) {
            return;
        }
        self.declare_caller();
        let PanicPlace(parts) = self.panic_place(span, fctx);
        for (index, (part, ty)) in parts.iter().zip(["i64", "i64", "i8*"]).enumerate() {
            fctx.lines.push(format!(
                "  store {ty} {part}, {ty}* getelementptr inbounds ({CALLER_TYPE}, {CALLER_TYPE}* {CALLER}, i32 0, i32 {index})"
            ));
        }
    }

    /// Goes to the start of `function`. A call of a function value passes no place, so
    /// this one must not stay for it.
    pub(super) fn take_call_place(&mut self, function: ir::SymbolId, fctx: &mut FnCtx) {
        if !self.callers.functions.contains(&function) {
            return;
        }
        self.declare_caller();
        let all = self.new_temp();
        fctx.lines.extend([
            format!("  {all} = load {CALLER_TYPE}, {CALLER_TYPE}* {CALLER}"),
            format!("  store {CALLER_TYPE} zeroinitializer, {CALLER_TYPE}* {CALLER}"),
        ]);
        let place = [0, 1, 2].map(|index| {
            let part = self.new_temp();
            fctx.lines.push(format!(
                "  {part} = extractvalue {CALLER_TYPE} {all}, {index}"
            ));
            part
        });
        let name = fctx.current_fn_llvm_name.clone();
        self.callers.current = Some((name, PanicPlace(place)));
    }

    fn declare_caller(&mut self) {
        if !self.callers.has_global {
            self.callers.has_global = true;
            self.globals.push(format!(
                "{CALLER} = internal thread_local global {CALLER_TYPE} zeroinitializer"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_counts_characters() {
        let text = "let a = \"é\"; b\r\n\tc\n";
        let file = SourceFile::new(String::new(), text.to_string(), None);
        for part in ["let", "a", "\"; b", "b", "\tc", "c"] {
            let offset = text.find(part).expect("part");
            let (line, column) = crate::diagnostics::offset_to_line_col(text, offset);
            let expected = Some((line as u64, column as u64));
            assert_eq!(file.position(offset), expected, "{part:?}");
        }
        assert_eq!(file.position(text.len() + 5), Some((3, 1)));
    }

    #[test]
    fn a_path_starts_at_the_project_or_at_the_name_of_another_package() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = real(dir.path());
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().expect("parent")).expect("create folder");
            fs::write(&path, text).expect("write file");
            path
        };
        let manifest = "[package]\nname = \"half\"\nmain = \"src/main.liy\"\n";
        write("app/liyana.toml", "");
        // The cache has the files of each package from git in a folder with this name.
        write("cache/files/liyana.toml", manifest);
        write("other/util/liyana.toml", "not a manifest");
        let write = |path: &str| write(path, "");
        let main = write("app/src/main.liy");
        let stock = write("app/src/shop/stock.liy");
        let half = write("cache/files/src/half.liy");
        let util = write("other/util/src/util.liy");
        let single = write("single.liy");
        let app = root_of(&main);
        assert_eq!(app, root.join("app"));
        assert_eq!(shown_path(&main, &app), "src/main.liy");
        assert_eq!(shown_path(&stock, &app), "src/shop/stock.liy");
        assert_eq!(shown_path(&half, &app), "half/src/half.liy");
        assert_eq!(shown_path(&util, &app), "util/src/util.liy");
        assert_eq!(shown_path(&single, &app), "single.liy");
        assert_eq!(shown_path(&single, &root_of(&single)), "single.liy");
    }
}
