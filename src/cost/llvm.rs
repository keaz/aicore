//! A reader for the text that the compiler gives to LLVM: the functions, their
//! calls, and the place of each call in the source.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use crate::codegen::{PROVED_CALL, PUT_OFF_LABEL};

/// A line and a column.
pub type Place = (usize, usize);

#[derive(Debug, Clone)]
pub enum Callee {
    Name(String),
    /// The address is a value.
    Pointer,
}

#[derive(Debug, Clone)]
pub struct Call {
    pub callee: Callee,
    /// The functions and constants that the arguments name.
    pub arguments: Vec<String>,
    pub place: Option<Place>,
    /// Where the instruction is in the text.
    pub at: Range<usize>,
    /// The code says that the `requires` clauses of the called function are proved here. Only
    /// a build that checks the proofs has this.
    pub is_proved: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Block {
    pub calls: Vec<Call>,
    pub next: Vec<usize>,
    pub returns: bool,
}

/// The function of the source that the code was written for.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Source {
    /// The name as the source writes it: `total`, `Order::is_large` or `closure`. It is
    /// the same for each instance of a generic function.
    pub function: String,
    /// The path that the compiler read the file from.
    pub file: String,
    /// The line where the function starts.
    pub line: usize,
}

#[derive(Debug, Clone, Default)]
pub struct Function {
    /// `None` for a function that the compiler adds.
    pub source: Option<Source>,
    pub blocks: Vec<Block>,
    /// All functions and constants that the text names.
    pub mentions: BTreeSet<String>,
    /// Those that it names in another place than as the function that it calls.
    pub addresses: BTreeSet<String>,
    /// The type, like `i64 (i8*, i64)`.
    pub ty: String,
    /// The names of the parameters, like `%arg0`.
    pub parameters: Vec<String>,
    /// Where the lines between the braces are in the text.
    pub body: Range<usize>,
    /// It reads whether its call is proved, so no function that it calls can read that.
    pub takes_proof: bool,
}

#[derive(Debug, Default)]
pub struct Module {
    pub functions: BTreeMap<String, Function>,
    /// The names in the value of each constant.
    pub constants: BTreeMap<String, Vec<String>>,
    /// The constants that are an array of addresses, each with one name: the methods
    /// of a `dyn` value.
    pub tables: BTreeSet<String>,
    /// The types of the functions that are not in the module.
    pub declared: BTreeMap<String, String>,
}

impl Module {
    pub fn read(text: &str) -> Self {
        let nodes = Nodes::read(text);
        let mut module = Module::default();
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            if line.starts_with('@') {
                let mut names = names(line).into_iter();
                if let Some(name) = names.next() {
                    let names: Vec<String> = names.collect();
                    if line.contains(&format!(" constant [{} x i8*] [", names.len())) {
                        module.tables.insert(name.clone());
                    }
                    module.constants.insert(name, names);
                }
            } else if let Some(rest) = line.strip_prefix("declare ") {
                if let Some((ty, _)) = head(rest) {
                    module.declared.insert(names(rest).swap_remove(0), ty);
                }
            } else if line.starts_with("define ") {
                let name = names(line).swap_remove(0);
                let start = position(text, line) + line.len();
                let body: Vec<&str> = lines.by_ref().take_while(|line| *line != "}").collect();
                let end = body
                    .last()
                    .map_or(start, |line| position(text, line) + line.len());
                let source = debug_node(line).and_then(|node| nodes.sources.get(&node).cloned());
                let mut function = Function::read(source, &body, &nodes, text);
                function.body = start..end;
                if let Some((ty, parameters)) = head(&line["define ".len()..]) {
                    function.ty = ty;
                    function.parameters = parameters;
                }
                module.functions.insert(name, function);
            }
        }
        module
    }

    /// The functions that `entries` can run.
    pub fn reachable<'a>(
        &'a self,
        entries: impl IntoIterator<Item = &'a str>,
    ) -> BTreeSet<&'a str> {
        let mut seen = BTreeSet::new();
        let mut open: Vec<&str> = entries.into_iter().collect();
        while let Some(name) = open.pop() {
            if !seen.insert(name) {
                continue;
            }
            if let Some(function) = self.functions.get(name) {
                open.extend(function.mentions.iter().map(String::as_str));
            }
            if let Some(names) = self.constants.get(name) {
                open.extend(names.iter().map(String::as_str));
            }
        }
        seen.retain(|name| self.functions.contains_key(*name));
        seen
    }
}

impl Function {
    fn read(source: Option<Source>, body: &[&str], nodes: &Nodes, text: &str) -> Self {
        let mut labels: BTreeMap<&str, usize> = BTreeMap::new();
        let mut blocks: Vec<Vec<&str>> = vec![Vec::new()];
        let mut put_off: BTreeSet<usize> = BTreeSet::new();
        for line in body {
            let line = line.trim_end();
            match line.strip_suffix(':') {
                Some(label) if !line.starts_with([' ', ';']) => {
                    if !(blocks.len() == 1 && blocks[0].is_empty()) {
                        blocks.push(Vec::new());
                    }
                    let label = label.trim_matches('"');
                    labels.insert(label, blocks.len() - 1);
                    if label.starts_with(PUT_OFF_LABEL) {
                        put_off.insert(blocks.len() - 1);
                    }
                }
                _ if line.trim_start().starts_with(';') => {}
                _ => blocks.last_mut().expect("a block").push(line.trim_start()),
            }
        }
        let mut function = Function {
            source,
            ..Function::default()
        };
        for (at, lines) in blocks.into_iter().enumerate() {
            let mut block = Block::default();
            // The mark is for the next function of the program. The runtime does not read it.
            let mut is_proved = false;
            for line in lines {
                let names = names(line);
                if names.first().is_some_and(|name| PROVED_CALL[1..] == **name) {
                    is_proved |= line.starts_with("store i64 1,");
                    function.takes_proof |= line.starts_with("store i64 0,");
                }
                match Call::read(line, nodes, text) {
                    Some(mut call) => {
                        let is_outside = matches!(&call.callee, Callee::Name(name)
                            if name.starts_with("aic_rt_") || name.starts_with("llvm."));
                        call.is_proved = is_proved && !is_outside;
                        is_proved &= is_outside;
                        function.addresses.extend(call.arguments.iter().cloned());
                        // The outermost release has the costs of what it puts off.
                        if !put_off.contains(&at) {
                            block.calls.push(call);
                        }
                    }
                    None => function.addresses.extend(names.iter().cloned()),
                }
                function.mentions.extend(names);
                if line.starts_with("ret ") {
                    block.returns = true;
                } else if line.starts_with("br ") || line.contains("label %") {
                    block.next.extend(
                        line.split("label %")
                            .skip(1)
                            .filter_map(|rest| {
                                let end = rest.find([',', ' ', ']']).unwrap_or(rest.len());
                                labels.get(rest[..end].trim_matches('"'))
                            })
                            .copied(),
                    );
                }
            }
            function.blocks.push(block);
        }
        function
    }

    /// Whether each call of the function that returns goes through `block`
    /// after `from`.
    pub fn is_on_each_way(&self, from: usize, block: usize) -> bool {
        let mut seen = BTreeSet::from([block]);
        let mut open = vec![from];
        while let Some(at) = open.pop() {
            if seen.insert(at) {
                if self.blocks[at].returns {
                    return false;
                }
                open.extend(&self.blocks[at].next);
            }
        }
        true
    }

    pub fn is_in_loop(&self, block: usize) -> bool {
        let mut seen = BTreeSet::new();
        let mut open = self.blocks[block].next.clone();
        while let Some(at) = open.pop() {
            if at == block {
                return true;
            }
            if seen.insert(at) {
                open.extend(&self.blocks[at].next);
            }
        }
        false
    }
}

impl Call {
    fn read(line: &str, nodes: &Nodes, text: &str) -> Option<Self> {
        let instruction = match line.split_once(" = ") {
            Some((result, rest)) if result.starts_with('%') => rest,
            _ => line,
        };
        let (callee, arguments) = callee_and_arguments(instruction)?;
        let start = position(text, instruction);
        Some(Call {
            callee: match callee.strip_prefix('@') {
                Some(name) => Callee::Name(name.trim_matches('"').to_string()),
                None => Callee::Pointer,
            },
            arguments: names(arguments),
            place: debug_node(line).and_then(|node| nodes.places.get(&node).copied()),
            at: start..start + instruction.len(),
            is_proved: false,
        })
    }
}

/// `@f` and `i8* %a, i64 1` of `call void @f(i8* %a, i64 1), !dbg !5`.
pub(super) fn callee_and_arguments(instruction: &str) -> Option<(&str, &str)> {
    let rest = after_call(instruction)?;
    // The callee is the last name before the list of arguments.
    let mut depth = 0;
    for (at, c) in rest.char_indices() {
        match c {
            '(' if depth == 0 => {
                let before = rest[..at].trim_end();
                let word = before.rsplit([' ', '*']).next().unwrap_or("");
                if word.starts_with(['@', '%']) {
                    return Some((word, &rest[at + 1..at + closing(&rest[at..])?]));
                }
                depth += 1;
            }
            '(' | '{' | '[' | '<' => depth += 1,
            ')' | '}' | ']' | '>' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn after_call(instruction: &str) -> Option<&str> {
    let words = ["call ", "tail call ", "musttail call ", "notail call "];
    words.iter().find_map(|word| instruction.strip_prefix(word))
}

/// The type of the function that `instruction` calls, like `i64 (i8*, i64)`.
pub(super) fn called_type(instruction: &str) -> Option<String> {
    let (callee, arguments) = callee_and_arguments(instruction)?;
    let rest = after_call(instruction)?;
    let result = &rest[..position(rest, callee)];
    Some(function_type(result, arguments))
}

fn function_type(result: &str, parameters: &str) -> String {
    let types: Vec<&str> = operands(parameters)
        .into_iter()
        .map(|parameter| split_type(parameter).0)
        .collect();
    format!(
        "{} ({})",
        split_type(without_words(result)).0,
        types.join(", ")
    )
}

/// The type and the names of the parameters of `internal i64 @f(i8* %a) {`.
fn head(rest: &str) -> Option<(String, Vec<String>)> {
    let name = rest.find('@')?;
    let open = name + rest[name..].find('(')?;
    let parameters = &rest[open + 1..open + closing(&rest[open..])?];
    let names = operands(parameters)
        .into_iter()
        .map(|parameter| parameter.rsplit(' ').next().unwrap_or("").to_string())
        .collect();
    Some((function_type(&rest[..name], parameters), names))
}

/// The text without `internal`, `fastcc` and other words before a type.
fn without_words(text: &str) -> &str {
    let mut rest = text.trim();
    while let Some((word, after)) = rest.split_once(' ') {
        let is_type = ["void", "float", "double", "half", "ptr"].contains(&word);
        if is_type || !word.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
            break;
        }
        rest = after.trim_start();
    }
    rest
}

/// Where `part` starts in `text`, which it is a part of.
fn position(text: &str, part: &str) -> usize {
    part.as_ptr() as usize - text.as_ptr() as usize
}

/// The place of the bracket that closes the one at the start of `text`.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 0;
    let mut in_text = false;
    for (at, c) in text.bytes().enumerate() {
        match c {
            b'"' => in_text = !in_text,
            _ if in_text => {}
            b'(' | b'{' | b'[' | b'<' => depth += 1,
            b')' | b'}' | b']' | b'>' => {
                depth -= 1;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// The parts of a list between its commas.
pub(super) fn operands(list: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0;
    let mut in_text = false;
    for (at, c) in list.bytes().enumerate() {
        match c {
            b'"' => in_text = !in_text,
            _ if in_text => {}
            b'(' | b'{' | b'[' | b'<' => depth += 1,
            b')' | b'}' | b']' | b'>' => depth -= 1,
            b',' if depth == 0 => {
                parts.push(list[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    let last = list[start..].trim();
    if !(last.is_empty() && parts.is_empty()) {
        parts.push(last);
    }
    parts
}

/// `i64 (i8*)*` and `%f` of `i64 (i8*)* %f`.
pub(super) fn split_type(operand: &str) -> (&str, &str) {
    let operand = operand.trim();
    let mut end = if operand.starts_with(['{', '[', '<']) {
        closing(operand).map_or(operand.len(), |at| at + 1)
    } else {
        operand.find([' ', '*', ',']).unwrap_or(operand.len())
    };
    loop {
        let rest = &operand[end..];
        let next = rest.trim_start();
        if rest.starts_with('*') {
            end += 1;
        } else if next.starts_with('(') {
            let open = operand.len() - next.len();
            match closing(next) {
                Some(close) => end = open + close + 1,
                None => break,
            }
        } else {
            break;
        }
    }
    (&operand[..end], operand[end..].trim_start())
}

/// The debug information.
#[derive(Default)]
struct Nodes {
    places: BTreeMap<usize, Place>,
    sources: BTreeMap<usize, Source>,
}

impl Nodes {
    fn read(text: &str) -> Self {
        let mut nodes = Nodes::default();
        let mut files: BTreeMap<usize, String> = BTreeMap::new();
        let mut functions: Vec<(usize, String, usize, usize)> = Vec::new();
        for line in text.lines().filter(|line| line.starts_with('!')) {
            let Some((number, node)) = line[1..].split_once(" = ") else {
                continue;
            };
            let Ok(number) = number.parse::<usize>() else {
                continue;
            };
            let text = |key: &str| {
                let start = node.find(&format!("{key}: \""))? + key.len() + 3;
                Some(node[start..start + node[start..].find('"')?].to_string())
            };
            let value = |key: &str| {
                let start = node.find(&format!("{key}: "))? + key.len() + 2;
                let digits = node[start..].trim_start_matches('!');
                let end = digits
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(digits.len());
                digits[..end].parse::<usize>().ok()
            };
            if node.starts_with("!DILocation(") {
                if let (Some(line), Some(column)) = (value("line"), value("column")) {
                    nodes.places.insert(number, (line, column));
                }
            } else if node.starts_with("!DIFile(") {
                if let (Some(name), Some(directory)) = (text("filename"), text("directory")) {
                    files.insert(number, format!("{directory}/{name}"));
                }
            } else if node.contains("!DISubprogram(") {
                if let (Some(name), Some(file), Some(line)) =
                    (text("name"), value("file"), value("line"))
                {
                    functions.push((number, name, file, line));
                }
            }
        }
        for (number, function, file, line) in functions {
            let file = files.get(&file).cloned().unwrap_or_default();
            nodes.sources.insert(
                number,
                Source {
                    function,
                    file,
                    line,
                },
            );
        }
        nodes
    }
}

fn debug_node(line: &str) -> Option<usize> {
    let start = line.rfind("!dbg !")? + "!dbg !".len();
    let digits = &line[start..];
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse().ok()
}

/// The names after an `@`, without those in a text.
pub(super) fn names(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut in_text = false;
    for (at, c) in line.char_indices() {
        match c {
            '"' => in_text = !in_text,
            '@' if !in_text => {
                let rest = &line[at + 1..];
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || "_.$".contains(c)))
                    .unwrap_or(rest.len());
                if end > 0 {
                    found.push(rest[..end].to_string());
                }
            }
            _ => {}
        }
    }
    found
}
