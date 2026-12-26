//! A reader for the text that the compiler gives to LLVM: the functions, their
//! calls, and the place of each call in the source.

use std::collections::{BTreeMap, BTreeSet};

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
    pub has_null: bool,
    pub place: Option<Place>,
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
    pub function: String,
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
}

#[derive(Debug, Default)]
pub struct Module {
    pub functions: BTreeMap<String, Function>,
    /// The names in the value of each constant.
    pub constants: BTreeMap<String, Vec<String>>,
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
                    module.constants.insert(name, names.collect());
                }
            } else if line.starts_with("define ") {
                let name = names(line).swap_remove(0);
                let body: Vec<&str> = lines.by_ref().take_while(|line| *line != "}").collect();
                let source = debug_node(line).and_then(|node| nodes.sources.get(&node).cloned());
                module
                    .functions
                    .insert(name, Function::read(source, &body, &nodes));
            }
        }
        module
    }

    /// The functions that the program can reach from `entry`.
    pub fn reachable(&self, entry: &str) -> BTreeSet<&str> {
        let mut seen = BTreeSet::new();
        let mut open: Vec<&str> = self
            .functions
            .get_key_value(entry)
            .map(|(name, _)| name.as_str())
            .into_iter()
            .collect();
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
    fn read(source: Option<Source>, body: &[&str], nodes: &Nodes) -> Self {
        let mut labels: BTreeMap<&str, usize> = BTreeMap::new();
        let mut blocks: Vec<Vec<&str>> = vec![Vec::new()];
        for line in body {
            let line = line.trim_end();
            match line.strip_suffix(':') {
                Some(label) if !line.starts_with([' ', ';']) => {
                    if !(blocks.len() == 1 && blocks[0].is_empty()) {
                        blocks.push(Vec::new());
                    }
                    labels.insert(label.trim_matches('"'), blocks.len() - 1);
                }
                _ if line.trim_start().starts_with(';') => {}
                _ => blocks.last_mut().expect("a block").push(line.trim_start()),
            }
        }
        let mut function = Function {
            source,
            ..Function::default()
        };
        for lines in blocks {
            let mut block = Block::default();
            for line in lines {
                function.mentions.extend(names(line));
                if let Some(call) = Call::read(line, nodes) {
                    block.calls.push(call);
                }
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
    fn read(line: &str, nodes: &Nodes) -> Option<Self> {
        let instruction = match line.split_once(" = ") {
            Some((result, rest)) if result.starts_with('%') => rest,
            _ => line,
        };
        let words = ["call ", "tail call ", "musttail call ", "notail call "];
        let rest = words
            .iter()
            .find_map(|word| instruction.strip_prefix(word))?;
        // The callee is the last name before the list of arguments.
        let mut depth = 0;
        let mut open = None;
        for (at, c) in rest.char_indices() {
            match c {
                '(' if depth == 0 => {
                    let before = rest[..at].trim_end();
                    let word = before.rsplit([' ', '*']).next().unwrap_or("");
                    if word.starts_with(['@', '%']) {
                        open = Some((word, at));
                        break;
                    }
                    depth += 1;
                }
                '(' | '{' | '[' | '<' => depth += 1,
                ')' | '}' | ']' | '>' => depth -= 1,
                _ => {}
            }
        }
        let (word, at) = open?;
        let arguments = &rest[at..rest.find(", !dbg").unwrap_or(rest.len())];
        Some(Call {
            callee: match word.strip_prefix('@') {
                Some(name) => Callee::Name(name.trim_matches('"').to_string()),
                None => Callee::Pointer,
            },
            arguments: names(arguments),
            has_null: arguments.contains("* null"),
            place: debug_node(line).and_then(|node| nodes.places.get(&node).copied()),
        })
    }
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
fn names(line: &str) -> Vec<String> {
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
