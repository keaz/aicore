//! A large program as several modules, so that a small change needs little work of `clang`.
//!
//! A function goes to a part by a checksum of its name. This helps only when the text of a
//! part stays the same while other parts change, so three things of the generator go away:
//!
//! - numbers that count through the whole program: they start again in each function;
//! - names of helpers with such a number: they get a checksum of the content instead;
//! - the lines that a panic names: the code has the distance to the first line of its
//!   function, and all first lines are in a small part of their own.
//!
//! Debug information has the lines themselves, and no other text can stand for them. So the
//! functions of a file are neighbors in the parts then, see [`Program::first_neighbors`].
//!
//! A name that is less stable than it could be costs time and nothing else: the names of
//! one build always fit together.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};

use sha2::{Digest, Sha256};

use super::debug_nodes::{Nodes, Origin};
use super::reach::names_in;
use crate::core_traits::CoreTrait;

/// Another number of parts. For tests: a small program has all that a large one has.
const ENV_BUILD_PARTS: &str = "LIYANA_BUILD_PARTS";
/// A program with less text stays in one part.
pub(super) const SMALLEST_PROGRAM: usize = 1 << 20;
const SIZE_OF_A_PART: usize = 500_000;

/// The functions with lines of the source in their arguments, and which ones these are.
const PANICS: [(&str, &[usize]); 3] = [
    ("aic_mem_panic_if_empty", &[1]),
    ("aic_rt_checked_panic", &[3, 7]),
    ("aic_rt_panic", &[3]),
];
/// The global with the place of a call. Its first field is the line.
const CALLER: &str = "aic_caller_place";
/// The function that the system calls.
const MAIN: &str = "main";
/// In a table of distances.
const DISTANCE: &str = " trunc (i64 sub (";
/// Before the name of a function: the constant with its first line.
const FIRST_LINE: &str = "aic_line.";

/// About how many functions that follow each other in a file go to a part together, when they
/// have debug information.
const FUNCTIONS_TOGETHER: u64 = 8;

/// How often the checksum of a helper takes in the checksums of those that it uses, when
/// it needs them to be the only one.
const ROUNDS: usize = 3;

/// Whether a debug build works for a fast build of this text and not for a fast program:
/// it has `-O0` then, and gets parts when it can.
pub(super) fn is_large(llvm_ir: &str) -> bool {
    llvm_ir.len() >= SMALLEST_PROGRAM || number_for(llvm_ir) > 1
}

/// How many parts a program with this text gets.
pub(super) fn number_for(llvm_ir: &str) -> usize {
    number_for_size(llvm_ir.len())
}

fn number_for_size(size: usize) -> usize {
    let wanted = crate::settings::var(ENV_BUILD_PARTS).ok();
    let wanted = wanted.and_then(|wanted| wanted.trim().parse().ok());
    match (wanted, size) {
        (Some(wanted), _) => wanted,
        (None, 0..SMALLEST_PROGRAM) => 1,
        // A power of two, so that a program that grows a little keeps its parts.
        (None, size) => (size / SIZE_OF_A_PART).next_power_of_two(),
    }
}

/// The text of each part. Nothing when the program is small, or when it has something that
/// this file does not know.
pub(super) fn divide(llvm_ir: &str) -> Option<Vec<String>> {
    let number = number_for(llvm_ir);
    (number > 1).then(|| divide_into(llvm_ir, number))?
}

/// The parts of a text that `optimized_parts.rs` prepared.
pub(super) fn divide_optimized(llvm_ir: &str, number: usize) -> Option<Vec<String>> {
    divide_module(Module::read(llvm_ir, true)?, number)
}

/// At most `number` parts, and one with the lines.
fn divide_into(llvm_ir: &str, number: usize) -> Option<Vec<String>> {
    divide_module(Module::read(llvm_ir, false)?, number)
}

fn divide_module(module: Module, number: usize) -> Option<Vec<String>> {
    let program = Program::of(module)?;
    let mut parts = vec![Vec::new(); number];
    let neighbors = program.first_neighbors();
    for definition in program
        .module
        .functions
        .iter()
        .chain(&program.module.globals)
    {
        if !definition.is_copied() {
            let name = definition.name;
            let first = neighbors.get(name).map(String::as_str);
            parts[place_of(first.unwrap_or(program.name(name)), number)].push(name);
        }
    }
    parts.retain(|part| !part.is_empty());
    let rendered = in_threads(&parts, |part| program.text_of(part));
    let (mut texts, lines): (Vec<_>, Vec<_>) = rendered.into_iter().unzip();
    // The linker drops the sections of a part when the program uses nothing of it.
    let with_main = parts.iter().position(|part| part.contains(&MAIN));
    for line in &program.module.assembler {
        texts[with_main?].extend([line, "\n"]);
    }
    if !program.module.is_optimized {
        texts.push(program.first_lines(lines.into_iter().flatten()));
    }
    Some(texts)
}

fn place_of(name: &str, number: usize) -> usize {
    (number_of(name) % number as u64) as usize
}

/// The start of the checksum of `name`.
fn number_of(name: &str) -> u64 {
    let checksum = Sha256::digest(name);
    let start = checksum.iter().take(8);
    start.fold(0, |start, byte| (start << 8) | u64::from(*byte))
}

fn checksum(text: &str) -> String {
    format!("{:x}", Sha256::digest(text))
}

/// `work` for each item, in the same order.
fn in_threads<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let run = || {
        let mut done = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(index) else {
                return done;
            };
            done.push((index, work(item)));
        }
    };
    let processors = std::thread::available_parallelism().map_or(1, usize::from);
    let mut done = std::thread::scope(|scope| {
        let threads = 1..processors.min(items.len());
        let threads: Vec<_> = threads.map(|_| scope.spawn(run)).collect();
        let mut done = run();
        for thread in threads {
            done.extend(thread.join().expect("a thread that divides a program"));
        }
        done
    });
    done.sort_unstable_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, result)| result).collect()
}

/// A function with all its lines, or a global with one.
struct Definition<'ir> {
    name: &'ir str,
    lines: Vec<&'ir str>,
    /// A constant that a table of the optimizer names by its distance.
    is_in_table: bool,
}

impl Definition<'_> {
    /// Whether other modules cannot name it.
    fn is_internal(&self) -> bool {
        let line = self.lines[0];
        let line = line.strip_prefix("define ").unwrap_or(line);
        let line = line.split_once(" = ").map_or(line, |(_, value)| value);
        line.starts_with("internal ") || line.starts_with("private ")
    }

    /// Whether it is a constant that has no address of its own.
    fn is_text(&self) -> bool {
        self.is_in_table || self.lines[0].contains(" = private unnamed_addr constant ")
    }

    /// Whether each part that uses it has a copy.
    fn is_copied(&self) -> bool {
        // `clang` puts a function only into callers in the same module.
        let head = self.lines[0];
        let is_inlined = head.starts_with("define internal ") && head.contains(" alwaysinline ");
        is_inlined || self.is_text()
    }
}

/// The text of the generator in its parts.
#[derive(Default)]
struct Module<'ir> {
    /// The definitions of types, by the name with its `%`.
    types: BTreeMap<&'ir str, &'ir str>,
    /// What the C runtime defines.
    declarations: HashMap<&'ir str, &'ir str>,
    globals: Vec<Definition<'ir>>,
    functions: Vec<Definition<'ir>>,
    /// The debug information.
    nodes: Nodes<'ir>,
    /// Lines for the assembler.
    assembler: Vec<&'ir str>,
    /// The optimizer wrote it, so its functions stay as they are, also the lines in them.
    is_optimized: bool,
}

impl<'ir> Module<'ir> {
    fn read(llvm_ir: &'ir str, is_optimized: bool) -> Option<Self> {
        // Names in quotes. The generator makes none.
        if llvm_ir.contains("@\"") || llvm_ir.contains("%\"") {
            return None;
        }
        let mut module = Self {
            is_optimized,
            ..Self::default()
        };
        module.nodes.are_lists_for_all = is_optimized;
        let mut lines = llvm_ir.lines();
        while let Some(line) = lines.next() {
            let name = || names_in(line).next();
            if line.starts_with("define ") {
                let body = lines.by_ref().take_while(|line| *line != "}");
                let mut definition = Definition {
                    name: name()?,
                    lines: std::iter::once(line).chain(body).collect(),
                    is_in_table: false,
                };
                definition.lines.push("}");
                module.functions.push(definition);
            } else if line.starts_with("declare ") {
                module.declarations.insert(name()?, line);
            } else if line.starts_with('@') {
                if line.split_once(" = ")?.1.starts_with("external ") {
                    module.declarations.insert(name()?, line);
                    continue;
                }
                module.globals.push(Definition {
                    name: name()?,
                    lines: vec![line],
                    is_in_table: false,
                });
            } else if line.starts_with('%') {
                module.types.insert(line.split_once(" = ")?.0, line);
            } else if line.starts_with('!') {
                module.nodes.add(line)?;
            } else if line.starts_with("module asm ") {
                module.assembler.push(line);
            } else if !(line.is_empty()
                || line.starts_with(';')
                || line.starts_with("source_filename = "))
            {
                return None;
            }
        }
        if is_optimized {
            module.mark_constants_in_tables()?;
        }
        Some(module)
    }

    /// The optimizer makes tables with the distance from the table to each constant. The object
    /// files of macOS have no distance to something in another file, so each part with such a
    /// table needs the constants too. The optimizer took `unnamed_addr` away from them, for the
    /// linker of Linux, but only texts of the generator come here, and they all had it.
    fn mark_constants_in_tables(&mut self) -> Option<()> {
        let tables = self.globals.iter().map(|it| it.lines[0]);
        let tables = tables.filter(|line| line.contains(DISTANCE));
        let named: HashSet<&str> = tables.flat_map(|line| names_in(line)).collect();
        for global in &mut self.globals {
            if named.contains(global.name) && !global.is_text() {
                global.is_in_table = global.lines[0].contains(" = private constant ");
            }
        }
        let texts = self.globals.iter().filter(|it| it.is_text());
        let texts: HashSet<&str> = texts.map(|it| it.name).collect();
        named.is_subset(&texts).then_some(())
    }
}

/// What replaces the number in a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Numbered {
    /// The number of a symbol. A checksum of the types of the function replaces it, so
    /// another body does not change the callers.
    Symbol,
    /// The number of a helper. A checksum of the content replaces it.
    Helper,
}

/// The place of the number in a name that has one.
fn number_in(name: &str) -> Option<(Numbered, Range<usize>)> {
    let number_at = |start: usize| {
        let digits = name[start..].bytes().take_while(u8::is_ascii_digit);
        let end = start + digits.count();
        (end > start).then_some(start..end)
    };
    let is_last = |it: &Range<usize>| matches!(name.as_bytes().get(it.end), None | Some(b'.'));
    // `f__s12`, and `fn_f_x23_12_SInt` for `f#12[Int]`.
    let symbol = name.rfind("__s").and_then(|at| number_at(at + 3));
    let instance = name.find("_x23_").and_then(|at| number_at(at + 5));
    if let Some(number) = symbol.filter(is_last).or(instance) {
        return Some((Numbered::Symbol, number));
    }
    let start = name.find(|c: char| c.is_ascii_digit())?;
    let is_helper = is_start_of_helper(&name[..start]);
    let number = number_at(start).filter(|number| is_helper && is_last(number))?;
    Some((Numbered::Helper, number))
}

/// The same for a name of the optimizer, which puts more numbers behind equal names.
fn number_of_optimizer(name: &str) -> Option<(Numbered, Range<usize>)> {
    let before = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    let is_number = name[before.len()..].starts_with('.') && !name.ends_with('.');
    is_number.then(|| (Numbered::Helper, before.len() + 1..name.len()))
}

/// Whether the generator puts a number behind `start`. A function of the program can have
/// such a name too, and this does no harm.
fn is_start_of_helper(start: &str) -> bool {
    const TEXTS: [&str; 3] = [".str.", ".debug.", "aic_source_file."];
    const FUNCTIONS: [&str; 6] = [
        "__aic_",
        "aic_arbitrary_",
        "aic_index_of_",
        "aic_json_",
        "aic_map_",
        "aic_mem_",
    ];
    let is_method = |core: CoreTrait| {
        let rest = start.strip_prefix("aic_");
        let rest = rest.and_then(|rest| rest.strip_prefix(core.method()));
        rest.is_some_and(|rest| rest == "_" || rest == "_text_")
    };
    TEXTS.contains(&start)
        || start.ends_with('_')
            && (FUNCTIONS.iter().any(|it| start.starts_with(it))
                || CoreTrait::ALL.into_iter().any(is_method))
}

/// The new names of the functions and globals that get one.
type Names<'ir> = HashMap<&'ir str, String>;

/// Nothing when two things would have the same name.
fn new_names<'ir>(module: &Module<'ir>) -> Option<Names<'ir>> {
    let mut names = Names::new();
    let mut helpers = Vec::new();
    // How many have the name already.
    let mut taken: HashMap<String, usize> = HashMap::new();
    let mut unique = |name: String| {
        let count = taken.entry(name.clone()).or_default();
        *count += 1;
        match *count {
            1 => name,
            count => format!("{name}.{count}"),
        }
    };
    let with = |name: &str, number: &Range<usize>, checksum: &str| {
        let (before, after) = (&name[..number.start], &name[number.end..]);
        format!("{before}{}{after}", &checksum[..16])
    };

    let definitions = module.functions.iter().chain(&module.globals);
    for definition in definitions.filter(|it| it.is_internal()) {
        let name = definition.name;
        let of_optimizer = module.is_optimized.then(|| number_of_optimizer(name));
        match of_optimizer.flatten().or_else(|| number_in(name)) {
            Some((Numbered::Symbol, number)) => {
                // What is behind the parameters can change with the body.
                let types = declaration(definition.lines[0]).unwrap_or_default();
                let types = checksum(&types.replacen(name, "", 1));
                names.insert(name, unique(with(name, &number, &types)));
            }
            Some((Numbered::Helper, number)) => helpers.push((definition, number)),
            None => {}
        }
    }

    let indexes = helpers.iter().enumerate();
    let indexes: HashMap<&str, usize> = indexes.map(|(at, (it, _))| (it.name, at)).collect();
    let contents = in_threads(&helpers, |(definition, _)| {
        // The names of helpers are not known yet.
        let name_of = |name: &'ir str| match indexes.contains_key(name) {
            true => "",
            false => names.get(name).map_or(name, String::as_str),
        };
        let content = Written::of(definition, module, name_of);
        let used = definition.lines.iter().flat_map(|line| names_in(line));
        let used = used.filter(|name| *name != definition.name);
        let used = used.filter_map(|name| indexes.get(name).copied());
        (checksum(&content.text), used.collect::<Vec<_>>())
    });
    // The content itself says enough for most helpers. It is the most stable one: the
    // checksum of another helper in it can change too.
    let mut checksums: Vec<String> = contents.iter().map(|(own, _)| own.clone()).collect();
    let mut found: Vec<Option<String>> = vec![None; helpers.len()];
    for round in 0..=ROUNDS {
        let mut counts: HashMap<(&str, &str), usize> = HashMap::new();
        for ((definition, number), checksum) in helpers.iter().zip(&checksums) {
            let kind = &definition.name[..number.start];
            *counts.entry((kind, checksum)).or_default() += 1;
        }
        for (at, (definition, number)) in helpers.iter().enumerate() {
            let kind = &definition.name[..number.start];
            let is_unique = counts[&(kind, checksums[at].as_str())] == 1;
            // Equal texts are one constant, so a second one must not change the name.
            let is_text = definition.is_text() && contents[at].1.is_empty();
            if found[at].is_none() && (is_unique || is_text || round == ROUNDS) {
                found[at] = Some(checksums[at].clone());
            }
        }
        let next = contents.iter().map(|(own, used)| {
            let used = used.iter().map(|at| checksums[*at].as_str());
            checksum(
                &std::iter::once(own.as_str())
                    .chain(used)
                    .collect::<String>(),
            )
        });
        checksums = next.collect();
    }
    for ((definition, number), checksum) in helpers.iter().zip(found.iter().flatten()) {
        let name = with(definition.name, number, checksum);
        // Equal constants are one constant.
        let name = match definition.is_text() {
            true => name,
            false => unique(name),
        };
        names.insert(definition.name, name);
    }

    let mut seen: HashSet<&str> = HashSet::new();
    let mut texts: HashMap<&str, &str> = HashMap::new();
    let definitions = module.functions.iter().chain(&module.globals);
    for definition in definitions {
        let name = definition.name;
        let new = names.get(name).map_or(name, String::as_str);
        let is_known = match definition.is_text() {
            true => {
                let value = definition.lines[0].split_once(" = ")?.1;
                texts.insert(new, value).is_some_and(|other| other != value)
            }
            false => !seen.insert(new),
        };
        if is_known || module.declarations.contains_key(new) {
            return None;
        }
    }
    texts
        .keys()
        .all(|name| !seen.contains(name))
        .then_some(names)
}

/// The text of a definition with its new names.
#[derive(Default)]
struct Written<'ir> {
    text: String,
    /// What the text names: functions and globals by their old names, without itself.
    uses: BTreeSet<&'ir str>,
    /// With the `%`.
    types: BTreeSet<&'ir str>,
    /// The debug information that it names. The text has the place in this list, and not
    /// the number of the node.
    nodes: Vec<&'ir str>,
    /// The line of the source that the others are compared with.
    first_line: Option<u64>,
    is_copied: bool,
}

impl<'ir> Written<'ir> {
    fn of<'n>(
        definition: &Definition<'ir>,
        module: &Module<'ir>,
        name_of: impl Fn(&'ir str) -> &'n str,
    ) -> Self {
        Self::write(definition, &definition.lines, module, name_of)
    }

    fn write<'n>(
        definition: &Definition<'ir>,
        lines: &[&'ir str],
        module: &Module<'ir>,
        name_of: impl Fn(&'ir str) -> &'n str,
    ) -> Self {
        let mut written = Self {
            is_copied: definition.is_copied(),
            ..Self::default()
        };
        let mut locals = HashMap::new();
        let mut nodes = HashMap::new();
        let own_name = name_of(definition.name);
        // Debug information has the lines anyway.
        let has_lines = module.is_optimized || definition.lines[0].contains(" !dbg !");
        for line in lines {
            let start = written.text.len();
            let has_place = written.push(line, module, &name_of, &mut locals, &mut nodes);
            if has_place && !has_lines {
                written.replace_source_lines(start, own_name);
            }
            written.text.push('\n');
        }
        written.uses.remove(definition.name);
        written
    }

    /// Adds `line`. Whether it can have a line of the source.
    fn push<'n>(
        &mut self,
        line: &'ir str,
        module: &Module<'ir>,
        name_of: &impl Fn(&'ir str) -> &'n str,
        locals: &mut HashMap<&'ir str, usize>,
        nodes: &mut HashMap<&'ir str, usize>,
    ) -> bool {
        let mut has_place = false;
        let mut rest = line;
        let label = line.split_once(':').map(|(label, _)| label);
        if let Some(label) = label.filter(|label| label.bytes().all(is_part_of_name)) {
            self.push_local(label, locals);
            rest = &line[label.len()..];
        }
        while let Some(at) = rest
            .bytes()
            .position(|it| matches!(it, b'%' | b'@' | b'"' | b'!'))
        {
            let (before, found) = rest.split_at(at + 1);
            self.text.push_str(before);
            if before.ends_with('"') {
                // The text of a constant.
                let end = found.find('"').map_or(found.len(), |end| end + 1);
                self.text.push_str(&found[..end]);
                rest = &found[end..];
                continue;
            }
            if before.ends_with('!') {
                let end = found.bytes().position(|it| !it.is_ascii_digit());
                let (node, after) = found.split_at(end.unwrap_or(found.len()));
                if !node.is_empty() {
                    let number = *nodes.entry(node).or_insert_with(|| {
                        self.nodes.push(node);
                        self.nodes.len() - 1
                    });
                    let _ = write!(self.text, "{number}");
                }
                rest = after;
                continue;
            }
            let end = found.bytes().position(|it| !is_part_of_name(it));
            let (name, after) = found.split_at(end.unwrap_or(found.len()));
            if before.ends_with('@') {
                self.text.push_str(name_of(name));
                self.uses.insert(name);
                has_place |= name == CALLER || PANICS.iter().any(|(panic, _)| *panic == name);
            } else {
                match module.types.get_key_value(&rest[at..at + 1 + name.len()]) {
                    Some((ty, _)) => {
                        self.text.push_str(name);
                        self.types.insert(ty);
                    }
                    None => self.push_local(name, locals),
                }
            }
            rest = after;
        }
        self.text.push_str(rest);
        has_place
    }

    /// A name with a number gets another one, which counts the names of the function.
    fn push_local(&mut self, name: &'ir str, locals: &mut HashMap<&'ir str, usize>) {
        if !name.bytes().any(|it| it.is_ascii_digit()) {
            self.text.push_str(name);
            return;
        }
        let next = locals.len();
        let number = *locals.entry(name).or_insert(next);
        let letters = name.chars().filter(|it| !it.is_ascii_digit());
        self.text.extend(letters);
        let _ = write!(self.text, ".{number}");
    }

    /// Replaces the lines of the source in the text behind `start`, which is one
    /// instruction, by the distance to the first line of `function`.
    fn replace_source_lines(&mut self, start: usize, function: &str) {
        let mut instruction = self.text.split_off(start);
        for place in places_of_lines(&instruction).into_iter().rev() {
            let Ok(line @ 1..) = instruction[place.clone()].parse::<u64>() else {
                continue;
            };
            let first = *self.first_line.get_or_insert(line);
            let distance = line as i64 - first as i64;
            let value = format!("%source_line.{}", self.text.len());
            let _ = writeln!(
                self.text,
                "  {value}.first = load i64, i64* @{FIRST_LINE}{function}\n  \
                 {value} = add i64 {value}.first, {distance}"
            );
            instruction.replace_range(place, &value);
        }
        self.text.push_str(&instruction);
    }
}

fn is_part_of_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-$._".contains(&byte)
}

/// Where an instruction has a line of the source.
fn places_of_lines(instruction: &str) -> Vec<Range<usize>> {
    let number_at = |start: usize| {
        let digits = instruction[start..].bytes().take_while(u8::is_ascii_digit);
        let end = start + digits.count();
        (end > start).then_some(start..end)
    };
    const STORE: &str = "  store i64 ";
    if instruction.starts_with(STORE) && instruction.ends_with(", i32 0, i32 0)") {
        return number_at(STORE.len()).into_iter().collect();
    }
    for (name, wanted) in PANICS {
        let call = format!("@{name}(");
        if let Some(at) = instruction.find(&call) {
            let arguments = arguments_from(instruction, at + call.len());
            let line = |index: &usize| {
                let argument = arguments.get(*index)?;
                let value = instruction[argument.clone()].strip_prefix("i64 ")?;
                number_at(argument.end - value.len())
            };
            return wanted.iter().filter_map(line).collect();
        }
    }
    Vec::new()
}

/// The parts of a list with commas, up to the `)` that ends it.
pub(super) fn arguments_from(text: &str, start: usize) -> Vec<Range<usize>> {
    let mut arguments = Vec::new();
    let mut depth = 0;
    let mut first = start;
    for (at, byte) in text.bytes().enumerate().skip(start) {
        match byte {
            b')' if depth == 0 => {
                arguments.push(first..at);
                break;
            }
            b',' if depth == 0 => {
                arguments.push(first..at);
                first = at + ", ".len();
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
    }
    arguments
}

/// Takes away what says who sees a function or a global. Gives the word for another
/// module, and the rest.
fn without_linkage(text: &str) -> (&'static str, &str) {
    const LINKAGE: [&str; 3] = ["internal ", "private ", "weak "];
    let linkage = LINKAGE.iter().find(|word| text.starts_with(**word));
    let rest = linkage.map_or(text, |word| &text[word.len()..]);
    match linkage {
        Some(&"internal " | &"private ") => ("hidden ", rest),
        _ => ("", rest),
    }
}

/// A global as its own part has it.
fn visible_global(line: &str) -> Option<String> {
    let (name, value) = line.split_once(" = ")?;
    let (visibility, rest) = without_linkage(value);
    Some(match visibility {
        "" => line.to_string(),
        _ => format!("{name} = {visibility}{rest}"),
    })
}

/// A global as the other parts have it.
fn external_global(line: &str) -> Option<String> {
    let (name, value) = line.split_once(" = ")?;
    let (visibility, rest) = without_linkage(value);
    let kinds = ["global ", "constant "];
    let ends = kinds.map(|kind| rest.find(kind).map(|at| at + kind.len()));
    let (kind, value) = rest.split_at(ends.into_iter().flatten().min()?);
    let kind = kind.replace("unnamed_addr ", "");
    let ty = &value[..length_of_type(value)];
    let align = value.rsplit_once(", align ").map(|(_, align)| align);
    let align = align.filter(|align| align.bytes().all(|it| it.is_ascii_digit()));
    let align = align.map_or_else(String::new, |align| format!(", align {align}"));
    Some(format!("{name} = external {visibility}{kind}{ty}{align}"))
}

/// The length of the type at the start of `text`.
fn length_of_type(text: &str) -> usize {
    let mut depth = 0;
    for (at, byte) in text.bytes().enumerate() {
        match byte {
            b'(' | b'[' | b'{' | b'<' => depth += 1,
            b')' | b']' | b'}' | b'>' => depth -= 1,
            // A list of parameters comes after a space.
            b' ' if depth == 0 && !text[at..].starts_with(" (") => return at,
            _ => {}
        }
    }
    text.len()
}

/// A function as the other parts have it. `head` is its line with `define`.
fn declaration(head: &str) -> Option<String> {
    let (visibility, rest) = without_linkage(head.strip_prefix("define ")?);
    let name = rest.find('@')?;
    let start = name + rest[name..].find('(')? + 1;
    let end = arguments_from(rest, start).last()?.end;
    let words = rest[end..].split(' ');
    let words = words.filter(|word| word.ends_with("unnamed_addr") || word.starts_with('#'));
    let words: String = words.flat_map(|word| [" ", word]).collect();
    Some(format!("declare {visibility}{}){words}", &rest[..end]))
}

struct Program<'ir> {
    module: Module<'ir>,
    names: Names<'ir>,
    /// Only a function's owner needs the body. Other parts use its declaration.
    functions: HashMap<&'ir str, (usize, Option<String>)>,
    /// Inlined helpers are shared by all their callers.
    copied: HashMap<&'ir str, Written<'ir>>,
    globals: HashMap<&'ir str, Written<'ir>>,
}

impl<'ir> Program<'ir> {
    fn of(module: Module<'ir>) -> Option<Self> {
        let names = new_names(&module)?;
        let name_of = |name: &'ir str| names.get(name).map_or(name, String::as_str);
        let mut copied = HashMap::new();
        let mut functions = HashMap::new();
        for (index, function) in module.functions.iter().enumerate() {
            if function.is_copied() {
                copied.insert(function.name, Written::of(function, &module, name_of));
            } else {
                let head = Written::write(function, &function.lines[..1], &module, name_of);
                let declare = declaration(head.text.trim_end_matches('\n'));
                functions.insert(function.name, (index, declare));
            }
        }
        let written = in_threads(&module.globals, |global| {
            Written::of(global, &module, name_of)
        });
        let globals = module
            .globals
            .iter()
            .map(|it| it.name)
            .zip(written)
            .collect();
        Some(Self {
            functions,
            copied,
            globals,
            module,
            names,
        })
    }

    /// For each function that knows its place in the source: the name of the first one that
    /// goes to the same part. The place is in the debug information. So a new line changes
    /// all functions behind it in its file, and they are in a few parts this way. The names
    /// alone say where the next part starts, so a change of one does not move the others.
    fn first_neighbors(&self) -> HashMap<&'ir str, String> {
        let known = self.module.functions.iter().filter_map(|function| {
            let origin = self.module.nodes.origin(function.lines[0])?;
            Some((origin, self.name(function.name), function.name))
        });
        let mut known: Vec<(Origin, &str, &'ir str)> = known.collect();
        known.sort_unstable();
        let mut first = String::new();
        let mut file = None;
        let neighbors = known.into_iter().map(|(origin, name, old)| {
            if file != Some(origin.file) {
                file = Some(origin.file);
                first = origin.file.to_string();
            } else if number_of(name) % FUNCTIONS_TOGETHER == 0 {
                first = name.to_string();
            }
            (old, first.clone())
        });
        neighbors.collect()
    }

    fn name<'n>(&'n self, old: &'n str) -> &'n str {
        self.names.get(old).map_or(old, String::as_str)
    }

    /// The module with the functions and globals in `own`, and with all that they need.
    fn text_of(&self, own: &[&'ir str]) -> (String, Vec<String>) {
        // Normalize bodies while writing their part, so they die before the next part.
        let bodies: HashMap<_, _> = own
            .iter()
            .filter_map(|&name| {
                let &(index, _) = self.functions.get(name)?;
                let function = &self.module.functions[index];
                let body = Written::of(function, &self.module, |name| self.name(name));
                Some((name, body))
            })
            .collect();
        let mut types = BTreeSet::new();
        let mut lines = BTreeSet::new();
        let mut functions = BTreeMap::new();
        let mut seen: HashSet<&str> = own.iter().copied().collect();
        let mut pending: Vec<(&str, bool)> = own.iter().map(|name| (*name, true)).collect();
        while let Some((name, is_own)) = pending.pop() {
            if !is_own {
                if let Some((_, declare)) = self.functions.get(name) {
                    lines.extend(declare.iter().cloned());
                    continue;
                }
            }
            let function = bodies.get(name).or_else(|| self.copied.get(name));
            let written = function.or_else(|| self.globals.get(name));
            let Some(written) = written else {
                lines.extend(self.module.declarations.get(name).map(ToString::to_string));
                continue;
            };

            if is_own || written.is_copied {
                let new = written.uses.iter().filter(|name| seen.insert(name));
                pending.extend(new.map(|name| (*name, false)));
                types.extend(written.types.iter().copied());
                if function.is_some() {
                    functions.insert(self.name(name), written);
                    let line = written.first_line.map(|_| self.first_line_of(name));
                    lines.extend(line.map(|it| format!("{it} = external hidden constant i64")));
                    continue;
                }
            }
            let first = written.text.lines().next().unwrap_or_default();
            lines.extend(if is_own {
                visible_global(first)
            } else if written.is_copied {
                Some(first.to_string())
            } else {
                external_global(first)
            });
        }

        // The types in the declarations, and those that a type has in it.
        types.extend(lines.iter().flat_map(|line| self.types_in(line)));
        let mut pending: Vec<&str> = types.iter().copied().collect();
        while let Some(ty) = pending.pop() {
            let inner = self.types_in(self.module.types[ty]);
            pending.extend(inner.into_iter().filter(|ty| types.insert(ty)));
        }

        let mut text = String::from("source_filename = \"main.ll\"\n");
        for ty in types {
            text.extend([self.module.types[ty], "\n"]);
        }
        for line in lines {
            text.extend([line.as_str(), "\n"]);
        }
        text.reserve_exact(functions.values().map(|f| f.text.len()).sum());
        let functions = functions.into_values().map(|function| {
            let internal = function.text.strip_prefix("define internal ");
            let (prefix, body) = match internal.filter(|_| !function.is_copied) {
                Some(rest) => ("define hidden ", rest),
                None => ("", function.text.as_str()),
            };
            (prefix, body, function.nodes.as_slice())
        });
        self.module
            .nodes
            .append(&mut text, functions, |name| self.name(name));
        text.shrink_to_fit();
        let lines = bodies
            .iter()
            .filter_map(|(name, body)| self.line(name, body));
        (text, lines.collect())
    }

    fn types_in(&self, line: &str) -> Vec<&'ir str> {
        let names = line.split('%').skip(1).filter_map(|rest| {
            let end = rest.bytes().position(|it| !is_part_of_name(it));
            let name = format!("%{}", &rest[..end.unwrap_or(rest.len())]);
            let known = self.module.types.get_key_value(name.as_str());
            known.map(|(name, _)| *name)
        });
        names.collect()
    }

    fn first_line_of(&self, function: &str) -> String {
        format!("@{FIRST_LINE}{}", self.name(function))
    }

    fn line(&self, name: &str, function: &Written) -> Option<String> {
        let line = function.first_line?;
        let name = self.first_line_of(name);
        Some(format!("{name} = hidden constant i64 {line}\n"))
    }

    /// The part with all first lines, including helpers without callers.
    fn first_lines(&self, lines: impl Iterator<Item = String>) -> String {
        let copied = self
            .copied
            .iter()
            .filter_map(|(name, body)| self.line(name, body));
        let lines: BTreeSet<_> = lines.chain(copied).collect();
        let start = "source_filename = \"main.ll\"\n".to_string();
        std::iter::once(start).chain(lines).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_gets_parts_and_no_optimization_from_the_same_size_on() {
        let text = ";".repeat(SMALLEST_PROGRAM);
        assert!(is_large(&text) && number_for(&text) > 1);
        assert!(!is_large(&text[1..]) && number_for(&text[1..]) == 1);
    }

    #[test]
    fn names_with_a_number_of_the_generator() {
        use Numbered::{Helper, Symbol};
        let found = |name: &str| number_in(name).map(|(kind, at)| (kind, name[at].to_string()));
        for (name, kind, number) in [
            (".str.17", Helper, "17"),
            ("aic_mem_release_9", Helper, "9"),
            ("aic_mem_elem_ops_9.release", Helper, "9"),
            ("aic_map_hash_3", Helper, "3"),
            ("aic_debug_text_4", Helper, "4"),
            ("__aic_closure_5", Helper, "5"),
            ("aic_find__s12", Symbol, "12"),
            ("aic_find__s12.tail", Symbol, "12"),
            ("aic_fn_find_x23_12_SInt64", Symbol, "12"),
        ] {
            assert_eq!(found(name), Some((kind, number.to_string())), "{name}");
        }
        for name in [
            "main",
            "aic_step_1",
            "aic_f64_eq",
            "aic_mem_empty_place",
            "aic_x__s1y",
        ] {
            assert_eq!(found(name), None, "{name}");
        }
    }

    #[test]
    fn a_definition_as_another_module_has_it() {
        assert_eq!(
            declaration("define internal { i64, i8* } @f.tail({ i64, i8* }* %out, void (i8*)* %g) \"a\"=\"b\" personality i32 (...)* @p {").as_deref(),
            Some("declare hidden { i64, i8* } @f.tail({ i64, i8* }* %out, void (i8*)* %g)")
        );
        assert_eq!(
            declaration("define i32 @main() {").as_deref(),
            Some("declare i32 @main()")
        );
        for (line, own, other) in [
            (
                "@a = private constant { void (i8*)*, i64 } { void (i8*)* @f, i64 8 }",
                "@a = hidden constant { void (i8*)*, i64 } { void (i8*)* @f, i64 8 }",
                "@a = external hidden constant { void (i8*)*, i64 }",
            ),
            (
                "@b = internal thread_local global i64 -1",
                "@b = hidden thread_local global i64 -1",
                "@b = external hidden thread_local global i64",
            ),
            (
                "@c = weak constant [2 x i64] zeroinitializer",
                "@c = weak constant [2 x i64] zeroinitializer",
                "@c = external constant [2 x i64]",
            ),
            (
                "@d = private unnamed_addr constant void (i8*)* @f",
                "@d = hidden unnamed_addr constant void (i8*)* @f",
                "@d = external hidden constant void (i8*)*",
            ),
        ] {
            assert_eq!(visible_global(line).as_deref(), Some(own));
            assert_eq!(external_global(line).as_deref(), Some(other));
        }
    }

    /// A program with numbers that start at `first`, and panics `lines` further down.
    fn program(first: usize, lines: usize, more: &str) -> String {
        let number = |at: usize| first + at;
        format!(
            r#"source_filename = "main.ll"
%type.a = type {{ i64, %type.b }}
%type.b = type {{ i8*, i8* }}
%type.c = type {{ i64 }}
@aic_caller_place = internal thread_local global {{ i64, i64, i8* }} zeroinitializer
@.str.{text} = private unnamed_addr constant [8 x i8] c"50% @x\22\00"
@aic_mem_box_ops_{ops} = private constant {{ void (i8*)* }} {{ void (i8*)* @aic_mem_box_ops_{ops}.release }}
declare void @aic_rt_panic(i8*, i64, i64, i64, i64, i8*)
declare void @aic_rt_use(i8*)
{more}
define internal void @aic_mem_panic_if_empty(i8* %ptr, i64 %line, i64 %column, i8* %file) alwaysinline {{
  ret void
}}
define internal void @aic_mem_box_ops_{ops}.release(i8* %slot) {{
entry:
  call void @aic_rt_use(i8* %slot)
  ret void
}}
define internal i64 @aic_f__s{f}(%type.a %arg0) {{
entry:
  %t{t0} = extractvalue %type.a %arg0, 0
  %t{t1} = icmp eq i64 %t{t0}, 0
  br i1 %t{t1}, label %if_then_{t0}, label %if_else_{t1}
if_then_{t0}:
  store i64 {line}, i64* getelementptr inbounds ({{ i64, i64, i8* }}, {{ i64, i64, i8* }}* @aic_caller_place, i32 0, i32 0)
  call void @aic_mem_panic_if_empty(i8* null, i64 0, i64 0, i8* null)
  call void @aic_rt_panic(i8* null, i64 0, i64 0, i64 {next}, i64 5, i8* getelementptr inbounds ([8 x i8], [8 x i8]* @.str.{text}, i64 0, i64 0))
  unreachable
if_else_{t1}:
  ret i64 %t{t0}
}}
define i32 @main() {{
entry:
  call void @aic_rt_use(i8* bitcast ({{ void (i8*)* }}* @aic_mem_box_ops_{ops} to i8*))
  %t{t2} = call i64 @aic_f__s{f}(%type.a zeroinitializer)
  ret i32 0
}}
"#,
            text = number(1),
            ops = number(2),
            f = number(3),
            t0 = number(4),
            t1 = number(5),
            t2 = number(6),
            line = 7 + lines,
            next = 9 + lines,
        )
    }

    #[test]
    fn a_part_has_all_that_it_needs_and_no_more() {
        let whole = program(10, 0, "");
        let program = Program::of(Module::read(&whole, false).expect("a module"));
        let program = program.expect("names");
        let (text, lines) = program.text_of(&["aic_f__s13"]);
        let name = program.name("aic_f__s13");
        let constant = program.name(".str.11");
        let wanted = format!(
            r#"source_filename = "main.ll"
%type.a = type {{ i64, %type.b }}
%type.b = type {{ i8*, i8* }}
@{constant} = private unnamed_addr constant [8 x i8] c"50% @x\22\00"
@aic_caller_place = external hidden thread_local global {{ i64, i64, i8* }}
@aic_line.{name} = external hidden constant i64
declare void @aic_rt_panic(i8*, i64, i64, i64, i64, i8*)
define hidden i64 @{name}(%type.a %arg.0) {{
entry:
  %t.1 = extractvalue %type.a %arg.0, 0
  %t.2 = icmp eq i64 %t.1, 0
  br i1 %t.2, label %if_then_.3, label %if_else_.4
if_then_.3:
  %source_line.LINE.first = load i64, i64* @aic_line.{name}
  %source_line.LINE = add i64 %source_line.LINE.first, 0
  store i64 %source_line.LINE, i64* getelementptr inbounds ({{ i64, i64, i8* }}, {{ i64, i64, i8* }}* @aic_caller_place, i32 0, i32 0)
  call void @aic_mem_panic_if_empty(i8* null, i64 0, i64 0, i8* null)
  %source_line.NEXT.first = load i64, i64* @aic_line.{name}
  %source_line.NEXT = add i64 %source_line.NEXT.first, 2
  call void @aic_rt_panic(i8* null, i64 0, i64 0, i64 %source_line.NEXT, i64 5, i8* getelementptr inbounds ([8 x i8], [8 x i8]* @{constant}, i64 0, i64 0))
  unreachable
if_else_.4:
  ret i64 %t.1
}}
define internal void @aic_mem_panic_if_empty(i8* %ptr, i64 %line, i64 %column, i8* %file) alwaysinline {{
  ret void
}}
"#
        );
        let ids: Vec<&str> = text
            .split("%source_line.")
            .skip(1)
            .filter_map(|rest| rest.split_once(".first = "))
            .map(|(id, _)| id)
            .collect();
        let wanted = wanted.replace("LINE", ids[0]).replace("NEXT", ids[1]);
        assert_eq!(text, wanted);
        assert_eq!(
            program.first_lines(lines.into_iter()),
            format!("source_filename = \"main.ll\"\n@aic_line.{name} = hidden constant i64 7\n")
        );
    }

    #[test]
    fn a_caller_uses_only_the_normalized_declaration_of_a_foreign_body() {
        let whole = program(10, 0, "");
        let module = Module::read(&whole, false).expect("module");
        let program = Program::of(module).expect("names");
        let (caller, lines) = program.text_of(&["main"]);
        let name = program.name("aic_f__s13");
        let head = format!("hidden i64 @{name}(%type.a %arg.0)");
        assert!(caller.contains(&format!("declare {head}\n")));
        assert!(!caller.contains("aic_rt_panic"));
        assert!(lines.is_empty());
        let (together, lines) = program.text_of(&["main", "aic_f__s13"]);
        assert!(together.contains(&format!("define {head} {{\n")));
        assert!(!together.contains(&format!("declare {head}")));
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn lines_of_inline_helpers_appear_once_even_without_callers() {
        let extra = "define internal void @helper() alwaysinline {\n  \
                call void @aic_rt_panic(i8* null, i64 0, i64 0, i64 313, i64 5, i8* null)\n  \
                unreachable\n}";
        for caller in ["", "  call void @helper()\n"] {
            let source = program(10, 0, extra).replace("entry:\n", &format!("entry:\n{caller}"));
            let parts = divide_into(&source, 32).expect("parts");
            let (lines, bodies) = parts.split_last().expect("lines");
            let wanted = "@aic_line.helper = hidden constant i64 313\n";
            assert_eq!(lines.matches(wanted).count(), 1);
            assert!(bodies.iter().all(|body| !body.contains(wanted)));
            for body in bodies {
                let uses = body.contains("call void @helper()");
                assert_eq!(body.contains("define internal void @helper()"), uses);
                assert_eq!(body.contains("@aic_line.helper = external"), uses);
            }
        }
    }

    #[test]
    fn debug_numbers_remain_local_when_combining_many_bodies() {
        let labels: Vec<_> = (0..100).map(|i| format!("f{i}")).collect();
        let names: Vec<_> = labels.iter().map(String::as_str).collect();
        let parts = |first| {
            let source = program_with_lines(first, &names, |i| 7 * i + 1);
            divide_into(&source, 2).expect("parts")
        };
        let before = parts(10);
        assert_eq!(before, parts(1_000_000));
        let all = before.concat();
        assert_eq!(all.matches("distinct !DISubprogram(").count(), 100);
        assert_eq!(all.matches("name: \"!7\"").count(), 100);
    }

    #[test]
    fn a_change_in_another_function_does_not_change_a_part() {
        let parts = |text: &str| divide_into(text, 8).expect("parts");
        let before = parts(&program(10, 0, ""));
        assert_eq!(parts(&program(10, 0, "")), before);
        // Other numbers for everything.
        assert_eq!(parts(&program(99, 0, "")), before);

        // A comment at the top of the file: only the lines are different.
        let after = parts(&program(10, 1, ""));
        let (last, others) = after.split_last().expect("parts");
        assert_eq!(others, &before[..before.len() - 1]);
        assert_ne!(Some(last), before.last());

        // A new function: only its part is different.
        let new = "define internal void @aic_new() {\n  ret void\n}";
        let after = parts(&program(11, 0, new));
        let changed = after.iter().filter(|part| !before.contains(part));
        assert_eq!(changed.count(), 1);
    }

    #[test]
    fn a_program_with_something_new_is_not_divided() {
        let more = [
            "!aic = !{}",
            "attributes #0 = { nounwind }",
            "@\"a b\" = internal global i64 0",
        ];
        for more in more {
            assert_eq!(divide_into(&program(1, 0, more), 4), None, "{more}");
        }
    }

    /// The functions `names` of one file with debug information. The numbers of the nodes
    /// start at `first`, and `line` is the first line of a function in the source.
    fn program_with_lines(first: usize, names: &[&str], line: impl Fn(usize) -> usize) -> String {
        let mut text = String::from("source_filename = \"app.liy\"\n");
        let mut nodes = vec![
            "distinct !DICompileUnit(language: DW_LANG_C, file: !FILE, producer: \"a !0\")".into(),
            "!DIFile(filename: \"app.liy\", directory: \"/!1\")".to_string(),
            "!{i32 2, !\"Debug Info Version\", i32 3}".to_string(),
            "!{!\"aicore\"}".to_string(),
        ];
        nodes[0] = nodes[0].replace("FILE", &(first + 1).to_string());
        for (index, name) in names.iter().enumerate() {
            let (scope, line) = (first + nodes.len(), line(index));
            text += &format!(
                "define internal void @aic_{name}__s{index}() !dbg !{scope} {{\n  \
                 call void @llvm.dbg.value(metadata i64 1, metadata !{}, metadata !DIExpression()), !dbg !{}\n  \
                 ret void, !dbg !{}\n}}\n",
                scope + 1, scope + 2, scope + 2,
            );
            nodes.extend([
                format!("distinct !DISubprogram(name: \"{name}\", linkageName: \"aic_{name}__s{index}\", file: !{file}, line: {line}, unit: !{first}, retainedNodes: !{{!{}}})", scope + 1, file = first + 1),
                format!("!DILocalVariable(name: \"!7\", scope: !{scope}, line: {line})"),
                format!("!DILocation(line: {}, column: 5, scope: !{scope})", line + 1),
            ]);
        }
        text += "declare void @llvm.dbg.value(metadata, metadata, metadata)\n";
        text += &format!("!llvm.dbg.cu = !{{!{first}}}\n");
        text += &format!("!llvm.module.flags = !{{!{}}}\n", first + 2);
        text += &format!("!llvm.ident = !{{!{}}}\n", first + 3);
        for (number, node) in nodes.iter().enumerate() {
            text += &format!("!{} = {node}\n", first + number);
        }
        text
    }

    #[test]
    fn a_part_has_only_its_own_debug_information() {
        let whole = program_with_lines(20, &["one", "two"], |index| 10 * index + 3);
        let program = Program::of(Module::read(&whole, false).expect("a module"));
        let program = program.expect("names");
        let name = program.name("aic_two__s1");
        assert_ne!(name, "aic_two__s1");
        let wanted = format!(
            r#"source_filename = "main.ll"
declare void @llvm.dbg.value(metadata, metadata, metadata)
define hidden void @{name}() !dbg !0 {{
  call void @llvm.dbg.value(metadata i64 1, metadata !1, metadata !DIExpression()), !dbg !2
  ret void, !dbg !2
}}
!llvm.dbg.cu = !{{!3}}
!llvm.module.flags = !{{!4}}
!llvm.ident = !{{!5}}
!0 = distinct !DISubprogram(name: "two", linkageName: "{name}", file: !6, line: 13, unit: !3, retainedNodes: !{{!1}})
!1 = !DILocalVariable(name: "!7", scope: !0, line: 13)
!2 = !DILocation(line: 14, column: 5, scope: !0)
!3 = distinct !DICompileUnit(language: DW_LANG_C, file: !6, producer: "a !0")
!4 = !{{i32 2, !"Debug Info Version", i32 3}}
!5 = !{{!"aicore"}}
!6 = !DIFile(filename: "app.liy", directory: "/!1")
"#
        );
        assert_eq!(program.text_of(&["aic_two__s1"]).0, wanted);
    }

    /// `gdb` needs such lines once. The linker drops the sections of a part when the program
    /// uses nothing of it, so they are where the program starts.
    #[test]
    fn lines_for_the_assembler_are_only_in_the_part_with_main() {
        let names: Vec<String> = (0..80).map(|index| format!("f{index}x")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let main = "define i32 @main() {\n  ret i32 0\n}\n";
        let line = "module asm \".section .debug_gdb_scripts\"\n";
        let whole = program_with_lines(0, &names, |index| index + 1) + main + line;
        let parts = divide_into(&whole, 16).expect("parts");
        assert!(parts.len() > 2, "{} parts", parts.len());
        for part in &parts {
            let wanted = usize::from(part.contains(main));
            assert_eq!(part.matches(line).count(), wanted, "{part}");
        }
        assert_eq!(parts.concat().matches(line).count(), 1);
    }

    /// An absolute line is in the debug information of a function. So the functions behind a
    /// new line change, and those before it are in other parts.
    #[test]
    fn a_new_line_changes_only_the_parts_behind_it() {
        let names: Vec<String> = (0..400).map(|index| format!("f{index}x")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let parts = |first: usize, from: usize| {
            let line = |index: usize| 5 * index + usize::from(index >= from);
            divide_into(&program_with_lines(first, &names, line), 512).expect("parts")
        };
        let before = parts(0, 400);
        assert!(before.len() > 10, "{} parts", before.len());
        // Other numbers of the nodes change nothing.
        assert_eq!(parts(7, 400), before);
        let changed = |from: usize| {
            let after = parts(0, from);
            after.iter().filter(|part| !before.contains(part)).count()
        };
        assert_eq!(changed(0), before.len() - 1);
        assert!(
            (1..before.len() / 4).contains(&changed(360)),
            "{}",
            changed(360)
        );
    }
}
