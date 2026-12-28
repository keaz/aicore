//! The metadata of one part of a program, which is its debug information or what the
//! optimizer knows.
//!
//! LLVM counts the nodes of the whole program. A part gets only the nodes that its
//! functions need, with numbers of its own, so other parts do not change it.

use std::collections::HashMap;
use std::fmt::Write;
use std::ops::Range;

/// The three lists of a module that name nodes.
const LISTS: [&str; 3] = ["!llvm.dbg.cu", "!llvm.module.flags", "!llvm.ident"];

/// The nodes of the whole program.
#[derive(Default)]
pub(super) struct Nodes<'ir> {
    /// By their numbers.
    nodes: HashMap<&'ir str, &'ir str>,
    lists: Vec<&'ir str>,
    /// The lists say something about each part, and there can be others.
    pub(super) are_lists_for_all: bool,
}

/// Where a function is in the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Origin<'ir> {
    /// The node of its file.
    pub file: &'ir str,
    pub line: u64,
}

impl<'ir> Nodes<'ir> {
    /// Adds a line that starts with `!`. Nothing when it is something else.
    pub(super) fn add(&mut self, line: &'ir str) -> Option<()> {
        let (name, node) = line.split_once(" = ")?;
        if LISTS.contains(&name) || self.are_lists_for_all && name.starts_with("!llvm.") {
            self.lists.push(line);
            return Some(());
        }
        let number = &name[1..];
        let is_number = !number.is_empty() && number.bytes().all(|it| it.is_ascii_digit());
        is_number.then(|| self.nodes.insert(number, node))?;
        Some(())
    }

    /// The origin of the function with this first line. Code that only the compiler knows
    /// has none.
    pub(super) fn origin(&self, head: &str) -> Option<Origin<'ir>> {
        let (_, scope) = head.split_once(" !dbg !")?;
        let node = self.nodes.get(scope.split(' ').next()?)?;
        let file = self.nodes.get(field(node, "file: !")?)?;
        let line = field(node, "line: ")?.parse().ok()?;
        Some(Origin { file, line })
    }

    /// All that `functions` need. Each of them has the numbers of its nodes, in the order of
    /// the numbers that the text of the function has. The text comes with the new numbers.
    /// `name_of` gives the new name of a function.
    pub(super) fn of_part<'n>(
        &self,
        functions: &mut [(String, &[&'ir str])],
        name_of: impl Fn(&'ir str) -> &'n str,
    ) -> String
    where
        'ir: 'n,
    {
        let mut numbers: HashMap<&'ir str, usize> = HashMap::new();
        let mut used: Vec<&'ir str> = Vec::new();
        let mut number_of = |node: &'ir str, used: &mut Vec<&'ir str>| {
            *numbers.entry(node).or_insert_with(|| {
                used.push(node);
                used.len() - 1
            })
        };
        for (text, nodes) in functions.iter_mut().filter(|(_, nodes)| !nodes.is_empty()) {
            let of_function: Vec<usize> = nodes.iter().map(|it| number_of(it, &mut used)).collect();
            let local = |number: &str| number.parse::<usize>().ok();
            *text = with_numbers(text, |number| {
                local(number).map_or(0, |local| of_function[local])
            });
        }
        let mut result = String::new();
        if used.is_empty() && !self.are_lists_for_all {
            return result;
        }
        for list in &self.lists {
            result += &with_numbers(list, |node| number_of(node, &mut used));
            result.push('\n');
        }
        let mut next = 0;
        while let Some(number) = used.get(next).copied() {
            let node = self.nodes.get(number).copied().unwrap_or("!{}");
            let text = with_numbers(node, |node| number_of(node, &mut used));
            let _ = writeln!(result, "!{next} = {}", with_new_name(text, node, &name_of));
            next += 1;
        }
        result
    }
}

/// The text behind `name` in a node, up to the next field.
fn field<'ir>(node: &'ir str, name: &str) -> Option<&'ir str> {
    let (_, rest) = node.split_once(&format!(", {name}"))?;
    rest.split([',', ')']).next()
}

/// `text` is `node` with other numbers. The node of a function has the name of its symbol.
/// One that only the compiler knows has it as the name for the debugger.
fn with_new_name<'ir: 'n, 'n>(
    text: String,
    node: &'ir str,
    name_of: &impl Fn(&'ir str) -> &'n str,
) -> String {
    if !node.starts_with("distinct !DISubprogram(") {
        return text;
    }
    let linkage = node.split_once(" linkageName: \"");
    let start = linkage.or_else(|| node.split_once("(name: \""));
    let Some(name) = start.and_then(|(_, rest)| rest.split('"').next()) else {
        return text;
    };
    match name_of(name) {
        new if new == name => text,
        new => {
            let place = match linkage {
                Some(_) => "linkageName: ",
                None => "(name: ",
            };
            text.replacen(
                &format!("{place}\"{name}\""),
                &format!("{place}\"{new}\""),
                1,
            )
        }
    }
}

/// The places of the numbers of nodes in `text`. What is in quotes is no node.
fn places_of_nodes(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let bytes = text.as_bytes();
    let mut at = 0;
    std::iter::from_fn(move || loop {
        let next = bytes[at..]
            .iter()
            .position(|it| matches!(it, b'!' | b'"'))?
            + at;
        at = next + 1;
        if bytes[next] == b'"' {
            at += bytes[at..].iter().position(|it| *it == b'"')? + 1;
            continue;
        }
        let digits = bytes[at..].iter().take_while(|it| it.is_ascii_digit());
        let place = at..at + digits.count();
        if !place.is_empty() {
            at = place.end;
            return Some(place);
        }
    })
}

/// `text` with another number for each node.
fn with_numbers<'t>(text: &'t str, mut number_of: impl FnMut(&'t str) -> usize) -> String {
    let mut result = String::with_capacity(text.len());
    let mut done = 0;
    for place in places_of_nodes(text) {
        result.push_str(&text[done..place.start]);
        let _ = write!(result, "{}", number_of(&text[place.clone()]));
        done = place.end;
    }
    result.push_str(&text[done..]);
    result
}
