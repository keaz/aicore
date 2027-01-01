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
//!
//! For a debugger there are also the variables. The generator notes each one with a
//! comment line, too ([`DebugInfo::variable`]), and `attach` turns it into the call that
//! tells LLVM where the value is. The types are in `debug_types`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::{escape_llvm_string, type_names, EditedSource, SourceMap};
use crate::package_loader::{source_text, Sources};

const MARK: &str = "  ; at ";
const VARIABLE: &str = "  ; variable ";

/// Tells LLVM the place of a variable.
const DECLARE: &str = "@llvm.dbg.declare";
/// Tells LLVM the value of a variable.
const SET: &str = "@llvm.dbg.value";
pub(super) const DECLARATIONS: &str = "declare void @llvm.dbg.declare(metadata, metadata, metadata)\ndeclare void @llvm.dbg.value(metadata, metadata, metadata)\n";
/// The value is behind the address.
const DEREF: &str = "DW_OP_deref";
/// Ends the declaration of a variable that another one with the same name hides.
const HIDDEN: &str = " ; hidden";

const COMPILE_UNIT: usize = 0;
const FUNCTION_TYPE: usize = 5;

/// A line and a column in the file of `scope`, which is a function or a block in one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Place {
    line: u64,
    column: u64,
    scope: usize,
}

/// A variable of the source for [`DebugInfo::variable`].
pub(super) struct Variable<'v> {
    pub name: &'v str,
    /// Its number, for a parameter.
    pub argument: Option<usize>,
    /// The number of its type.
    pub ty: usize,
    /// The type of the value in LLVM.
    pub llvm_type: &'v str,
    /// The register with the address of the value.
    pub address: &'v str,
    /// `address` is the one of a slot, which has the address of the value.
    pub is_indirect: bool,
}

struct SourceFile {
    /// The number of its `DIFile`.
    node: usize,
    lines: SourceMap,
    /// What the compiler reads, when a tool made it from the file.
    edited: Option<EditedSource>,
}

impl SourceFile {
    /// The line and the column of `offset`. Text that a tool added has none.
    fn line_col(&self, offset: usize) -> Option<(u64, u64)> {
        let offset = match &self.edited {
            Some(edited) => edited.original_offset(offset)?,
            None => offset,
        };
        Some(self.lines.line_col(offset))
    }
}

struct Scope {
    /// The place of its file in `files`.
    file: usize,
    line: u64,
    /// The text of its node without the end, and the variables.
    head: String,
    variables: Vec<usize>,
}

pub(super) struct DebugInfo {
    /// The text of files that are open in an editor.
    sources: Sources,
    /// The file of each module, except for the one of the program itself.
    module_files: BTreeMap<String, String>,
    entry_file: String,
    /// What the compiler reads for the entry file, when a tool made it from that file.
    edited: Option<EditedSource>,
    files: Vec<SourceFile>,
    /// The place of a path in `files`. A file that cannot be read has none.
    file_of_path: HashMap<String, Option<usize>>,
    /// The functions, by the number of their `DISubprogram`.
    scopes: HashMap<usize, Scope>,
    locations: HashMap<Place, usize>,
    /// The nodes. The number of a node is its place here.
    nodes: Vec<String>,
    /// Whether the variables are there, too.
    pub(super) has_variables: bool,
    /// The types of variables, by their name.
    pub(super) types: HashMap<String, usize>,
    /// Size and alignment by concrete metadata node in this module. Index
    /// 0 uses 16-byte i128 alignment, index 1 uses 8. Offsets stay local.
    pub(super) layouts: HashMap<usize, [super::debug_types::Layout; 2]>,
    /// The block that starts at a variable, by the function and the address of the
    /// variable. A block comes after all blocks around it.
    blocks: HashMap<(usize, String), usize>,
    /// The scope around each block.
    outer_scopes: HashMap<usize, usize>,
    /// The variables of each scope, and those that another one of the same name hides in
    /// a part of their scope.
    names: HashMap<usize, Vec<(String, usize)>>,
    hidden: HashSet<usize>,
}

impl DebugInfo {
    pub(super) fn new(
        entry_file: &str,
        module_files: BTreeMap<String, String>,
        has_variables: bool,
    ) -> Self {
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
            edited: None,
            files: Vec::new(),
            file_of_path: HashMap::new(),
            scopes: HashMap::new(),
            locations: HashMap::new(),
            nodes,
            has_variables,
            types: HashMap::new(),
            layouts: HashMap::new(),
            blocks: HashMap::new(),
            outer_scopes: HashMap::new(),
            names: HashMap::new(),
            hidden: HashSet::new(),
        }
    }

    /// Reads the files with a text in `sources` from there.
    pub(super) fn use_sources(&mut self, sources: &Sources) {
        self.sources.clone_from(sources);
    }

    /// The entry file has the text of `source`. The places are those in the file that
    /// `source` comes from.
    pub(super) fn use_edited_source(&mut self, source: &EditedSource) {
        self.edited = Some(source.clone());
    }

    pub(super) fn push(&mut self, node: String) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    /// Replaces the node `id`, for one that others name before it is finished.
    pub(super) fn set(&mut self, id: usize, node: String) {
        self.nodes[id] = node;
    }

    fn file(&mut self, path: &str) -> Option<usize> {
        if let Some(known) = self.file_of_path.get(path) {
            return *known;
        }
        let is_entry = path == self.entry_file;
        let edited = self.edited.clone().filter(|_| is_entry);
        let source = match &edited {
            Some(edited) => Some(edited.original().to_string()),
            None => source_text(&self.sources, path),
        };
        let file = source.map(|source| {
            let node = match is_entry {
                true => 1,
                false => self.push(file_node(path)),
            };
            let lines = SourceMap::from_source(&source);
            self.files.push(SourceFile {
                node,
                lines,
                edited,
            });
            self.files.len() - 1
        });
        self.file_of_path.insert(path.to_string(), file);
        file
    }

    /// The scope of the function `symbol`, which `module` has at `offset` in its
    /// file. A function whose file is not known, or that a tool added, has no debug
    /// information.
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
        let (line, _) = self.files[file].line_col(offset)?;
        let node = self.files[file].node;
        let name = escape_llvm_string(&crate::type_names::written(name));
        let symbol = escape_llvm_string(symbol);
        let head = format!(
            "distinct !DISubprogram(name: \"{name}\", linkageName: \"{symbol}\", scope: !{node}, file: !{node}, line: {line}, type: !{FUNCTION_TYPE}, scopeLine: {line}, spFlags: DISPFlagDefinition, unit: !{COMPILE_UNIT}"
        );
        Some(self.push_scope(file, line, head))
    }

    fn push_scope(&mut self, file: usize, line: u64, head: String) -> usize {
        let scope = self.push(format!("{head})"));
        let variables = Vec::new();
        self.scopes.insert(
            scope,
            Scope {
                file,
                line,
                head,
                variables,
            },
        );
        scope
    }

    /// The place of the byte `offset` of the file that the function `scope` is in. The
    /// variables with the addresses `visible` are known there.
    pub(super) fn place<'v>(
        &self,
        scope: usize,
        visible: impl Iterator<Item = &'v str>,
        offset: usize,
    ) -> Option<Place> {
        let file = self.scopes.get(&scope)?.file;
        let (line, column) = self.files[file].line_col(offset)?;
        let block = match self.blocks.is_empty() {
            true => None,
            false => visible
                .filter_map(|address| self.blocks.get(&(scope, address.to_string())))
                .max(),
        };
        Some(Place {
            line,
            column,
            scope: block.copied().unwrap_or(scope),
        })
    }

    /// The line that notes `place` for the instructions after it.
    pub(super) fn mark(place: Place) -> String {
        let Place {
            line,
            column,
            scope,
        } = place;
        format!("{MARK}{line}:{column}:{scope}")
    }

    /// The line that notes a variable of `function`, and the place of the code that knows
    /// it. This code starts at `place`, or with the function for a parameter.
    pub(super) fn variable(
        &mut self,
        function: usize,
        place: Option<Place>,
        variable: &Variable<'_>,
    ) -> Option<(String, Option<Place>)> {
        let Scope { file, line, .. } = self.scopes.get(&function)?;
        let (node, start) = (self.files[*file].node, *line);
        let place = place.map(|place| {
            // A block of its own, so that the variable is not there before it has a value.
            let block = self.push(format!(
                "distinct !DILexicalBlock(scope: !{}, file: !{node}, line: {}, column: {})",
                place.scope, place.line, place.column
            ));
            let key = (function, variable.address.to_string());
            self.blocks.insert(key, block);
            self.outer_scopes.insert(block, place.scope);
            Place {
                scope: block,
                ..place
            }
        });
        let at = place.unwrap_or(Place {
            line: start,
            column: 1,
            scope: function,
        });
        let argument = (variable.argument).map_or_else(String::new, |it| format!("arg: {it}, "));
        let id = self.push(format!(
            "!DILocalVariable(name: \"{}\", {argument}scope: !{}, file: !{node}, line: {}, type: !{})",
            escape_llvm_string(variable.name),
            at.scope,
            at.line,
            variable.ty
        ));
        self.scopes.get_mut(&function)?.variables.push(id);
        let mut outer = Some(at.scope);
        while let Some(scope) = outer {
            let names = self.names.get(&scope).into_iter().flatten();
            let same = names.filter(|(name, _)| name == variable.name);
            self.hidden.extend(same.map(|(_, id)| *id));
            outer = self.outer_scopes.get(&scope).copied();
        }
        let names = self.names.entry(at.scope).or_default();
        names.push((variable.name.to_string(), id));
        let location = self.location(at);
        // The passes over the text of a function must not take the name for a use of the
        // register, so it has no `%`.
        let note = format!(
            "{VARIABLE}{} {} {id} {location} {}",
            variable.address.trim_start_matches('%'),
            u8::from(variable.is_indirect),
            variable.llvm_type
        );
        Some((note, place))
    }

    fn location(&mut self, place: Place) -> usize {
        if let Some(known) = self.locations.get(&place) {
            return *known;
        }
        let Place {
            line,
            column,
            scope,
        } = place;
        let node = format!("!DILocation(line: {line}, column: {column}, scope: !{scope})");
        let id = self.push(node);
        self.locations.insert(place, id);
        id
    }

    /// Replaces the marks in the finished functions by places of instructions.
    /// The code before the first mark brings the parameters to their slots. It
    /// has no place, so a debugger stops at a function after it.
    pub(super) fn attach(&mut self, lines: &mut Vec<String>) {
        if self.has_variables {
            self.add_scopes_of_callers(lines);
        }
        let mut scope = None;
        let mut place = None;
        lines.retain_mut(|line| {
            if let Some(mark) = line.strip_prefix(MARK) {
                place = place_of(mark);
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
            let start = || Place {
                line: self.scopes[&scope].line,
                column: 1,
                scope,
            };
            if let Some(place) = place.or_else(|| is_call.then(start)) {
                let location = self.location(place);
                line.push_str(&format!(", !dbg !{location}"));
            }
            true
        });
        if self.has_variables {
            declare_variables(lines, &self.hidden);
            for (id, scope) in &self.scopes {
                if !scope.variables.is_empty() {
                    let variables = scope.variables.iter().map(|id| format!("!{id}"));
                    let variables = variables.collect::<Vec<_>>().join(", ");
                    // So a debugger knows a variable that the optimizer removed.
                    let head = &scope.head;
                    self.nodes[*id] = format!("{head}, retainedNodes: !{{{variables}}})");
                }
            }
        }
    }

    /// LLVM forgets the lines of a function when it becomes a part of one without a scope.
    /// So the functions of the compiler that call one of the source get a scope: `main`,
    /// and those that the runtime calls through an address. A helper that others call by
    /// its name gets none: as a part of its caller it has the line of the call.
    fn add_scopes_of_callers(&mut self, lines: &mut [String]) {
        let known: BTreeSet<String> = lines
            .iter()
            .filter(|line| line.starts_with("define ") && scope_of(line).is_some())
            .filter_map(|line| symbol_in(line).map(str::to_string))
            .collect();
        let mut called = HashSet::new();
        let mut callers = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            if line.starts_with("define ") {
                callers.push((index, false));
            } else if let Some((_, call)) = line.split_once("call ") {
                if let (Some(callee), Some(caller)) = (symbol_in(call), callers.last_mut()) {
                    caller.1 |= known.contains(callee);
                    called.insert(callee.to_string());
                }
            }
        }
        let entry_file = self.entry_file.clone();
        let Some(file) = self.file(&entry_file) else {
            return;
        };
        for (index, calls_known) in callers {
            let head = &lines[index];
            let name = symbol_in(head).unwrap_or_default();
            if !calls_known || scope_of(head).is_some() || called.contains(name) {
                continue;
            }
            let node = self.files[file].node;
            let head = format!(
                "distinct !DISubprogram(name: \"{name}\", scope: !{node}, file: !{node}, type: !{FUNCTION_TYPE}, flags: DIFlagArtificial, spFlags: DISPFlagDefinition, unit: !{COMPILE_UNIT}"
            );
            // The line 0 says that the source has no code for it.
            let scope = self.push_scope(file, 0, head);
            let line = &mut lines[index];
            if let Some(start) = line.strip_suffix(" {") {
                *line = format!("{start}{} {{", attachment(Some(scope)));
            }
        }
    }

    /// The files that functions are in.
    pub(super) fn paths(&self) -> impl Iterator<Item = &String> {
        let known = self.file_of_path.iter();
        let paths: BTreeSet<_> = known
            .filter_map(|(path, file)| file.map(|_| path))
            .collect();
        paths.into_iter()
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

/// The folder and the name of the file `path`. Debuggers look for a relative path in the
/// folder that they were started in, so the folder is absolute.
pub(super) fn folder_and_name(path: &str) -> (String, String) {
    let path = std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
    let text = |part: Option<&str>| part.unwrap_or_default().to_string();
    let name = text(path.file_name().and_then(|name| name.to_str()));
    (text(path.parent().and_then(Path::to_str)), name)
}

fn file_node(path: &str) -> String {
    let (folder, name) = folder_and_name(path);
    let (folder, name) = (escape_llvm_string(&folder), escape_llvm_string(&name));
    format!("!DIFile(filename: \"{name}\", directory: \"{folder}\")")
}

fn place_of(mark: &str) -> Option<Place> {
    let mut parts = mark.split(':');
    Some(Place {
        line: parts.next()?.parse().ok()?,
        column: parts.next()?.parse().ok()?,
        scope: parts.next()?.parse().ok()?,
    })
}

/// The name of the first function in `text`: `i64 @f(i64 1)`.
fn symbol_in(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once('@')?;
    rest.split_once('(').map(|(name, _)| name)
}

/// Replaces the notes of variables by calls that declare them.
fn declare_variables(lines: &mut Vec<String>, hidden: &HashSet<usize>) {
    let mut function = Vec::new();
    for line in std::mem::take(lines) {
        let is_end = line == "}";
        function.push(line);
        if is_end {
            lines.extend(with_variables(std::mem::take(&mut function), hidden));
        }
    }
    lines.extend(function);
}

/// `llvm_ir` for a build that optimizes: only variables that are one number or one address
/// keep a place. The optimizer can remove a part of any other value, and lldb then shows 0
/// for this part. It can also write to memory later than the source does, so a value
/// behind an address can be an old one. And when it removes a variable, a debugger finds
/// the one that this variable hides. A debugger says that the others were removed, or does
/// not know them.
pub(super) fn without_partial_values(llvm_ir: &str) -> String {
    let mut result = String::with_capacity(llvm_ir.len());
    for line in llvm_ir.split_inclusive('\n') {
        let declared = line
            .split_once(DECLARE)
            .and_then(|(_, it)| it.strip_prefix("(metadata "));
        let is_partial = |value: &str| {
            value.starts_with(['{', '['])
                || type_names::has_name(value)
                || value.starts_with("i128*")
                || value.contains(DEREF)
                || value.trim_end().ends_with(HIDDEN)
        };
        match declared.filter(|value| is_partial(value)) {
            Some(value) => {
                let (_, variable) = value.split_once(", metadata ").unwrap_or_default();
                let (variable, _) = variable.split_once(',').unwrap_or_default();
                let (_, place) = value.rsplit_once(", !dbg ").unwrap_or_default();
                result.push_str(&format!(
                    "  call void {SET}(metadata i64 undef, metadata {variable}, metadata !DIExpression()), !dbg {place}"
                ));
            }
            None => result.push_str(line),
        }
    }
    result
}

struct Note<'l> {
    register: &'l str,
    is_indirect: bool,
    variable: &'l str,
    location: &'l str,
    llvm_type: &'l str,
}

impl<'l> Note<'l> {
    fn of(line: &'l str) -> Option<Self> {
        let mut parts = line.strip_prefix(VARIABLE)?.splitn(5, ' ');
        Some(Self {
            register: parts.next()?,
            is_indirect: parts.next()? == "1",
            variable: parts.next()?,
            location: parts.next()?,
            llvm_type: parts.next()?,
        })
    }

    /// The type of the address in the register.
    fn address_type(&self) -> String {
        let stars = if self.is_indirect { "**" } else { "*" };
        format!("{}{stars}", self.llvm_type)
    }
}

/// LLVM follows a value in a slot of the function. An address in a register gets a slot,
/// because LLVM forgets a register after its last use.
fn with_variables(function: Vec<String>, hidden: &HashSet<usize>) -> Vec<String> {
    if !function.iter().any(|line| line.starts_with(VARIABLE)) {
        return function;
    }
    let mut slots = HashSet::new();
    let mut registers = HashSet::new();
    for line in &function {
        let Some((register, value)) = line
            .strip_prefix("  %")
            .and_then(|line| line.split_once(" = "))
        else {
            continue;
        };
        if value.starts_with("alloca ") {
            slots.insert(register);
        } else if !value.starts_with("phi ") {
            registers.insert(register);
        }
    }
    let parameters = function[0].split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    let parameters: HashSet<_> = parameters.collect();
    // The register, the type of the address in it, and its slot.
    let mut address_slots: BTreeMap<&str, (String, String)> = BTreeMap::new();
    for note in function.iter().filter_map(|line| Note::of(line)) {
        let is_register = registers.contains(note.register) || parameters.contains(note.register);
        if is_register && !slots.contains(note.register) {
            let slot = format!("%debug.{}", note.register);
            address_slots.insert(note.register, (note.address_type(), slot));
        }
    }
    let store = |register: &str| {
        let (ty, slot) = address_slots.get(register)?;
        Some(format!("  store {ty} %{register}, {ty}* {slot}"))
    };
    let mut result = Vec::with_capacity(function.len() + address_slots.len() * 2);
    let mut in_head = true;
    for line in &function {
        if let Some(note) = Note::of(line) {
            let mut ty = note.address_type();
            let mut address = format!("%{}", note.register);
            let mut steps = vec![DEREF; usize::from(note.is_indirect)];
            if let Some((_, slot)) = address_slots.get(note.register) {
                ty.push('*');
                address.clone_from(slot);
                steps.push(DEREF);
            } else if !slots.contains(note.register) {
                continue;
            }
            let is_hidden = note.variable.parse().is_ok_and(|id| hidden.contains(&id));
            let hidden = if is_hidden { HIDDEN } else { "" };
            result.push(format!(
                "  call void {DECLARE}(metadata {ty} {address}, metadata !{}, metadata !DIExpression({})), !dbg !{}{hidden}",
                note.variable,
                steps.join(", "),
                note.location
            ));
            continue;
        }
        result.push(line.clone());
        if in_head && line.ends_with(':') {
            in_head = false;
            for (register, (ty, slot)) in &address_slots {
                result.push(format!("  {slot} = alloca {ty}"));
                if parameters.contains(register) {
                    result.extend(store(register));
                }
            }
        }
        let defined = line.strip_prefix("  %").and_then(|it| it.split_once(" = "));
        result.extend(defined.and_then(|(register, _)| store(register)));
    }
    result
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
        let path = std::env::temp_dir().join(format!("aic-debug-info-{}.liy", std::process::id()));
        fs::write(&path, "fn main() -> Int {\n    f(1)\n}\n").expect("write source");
        let mut info = DebugInfo::new(path.to_str().expect("path"), BTreeMap::new(), false);
        let scope = info.scope(None, "main", "aic_main", 0).expect("scope");
        fs::remove_file(&path).expect("remove source");
        let place = info.place(scope, [].into_iter(), 23).expect("place");
        assert_eq!((place.line, place.column), (2, 5));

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
