//! Where the address of a function comes from.
//!
//! A closure is a struct with the address of its code, and a `dyn` value has the
//! address of a table. This follows such an address back through the code of a
//! function to the functions that it can be, or to the parameter that it was in.
//! What it cannot follow is open: then the type of the call says which functions
//! it can be.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::llvm::{operands, split_type, Function, Module};

/// A step from a value to a part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    /// A field of a struct.
    Field(usize),
    /// An entry of the table that the value points to.
    Entry(usize),
}

/// A part of a parameter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Parameter {
    pub index: usize,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Origins {
    pub functions: BTreeSet<String>,
    pub parameters: BTreeSet<Parameter>,
    /// The address can be of another function too.
    pub is_open: bool,
}

impl Origins {
    pub fn open() -> Self {
        Origins {
            is_open: true,
            ..Origins::default()
        }
    }

    fn add(&mut self, other: Origins) {
        self.functions.extend(other.functions);
        self.parameters.extend(other.parameters);
        self.is_open |= other.is_open;
    }
}

/// How many steps one search may take. After that the value is open.
const MOST_STEPS: usize = 2_000;
const MOST_DEPTH: usize = 60;

/// The lines of a function by the name of a value.
struct Code<'a> {
    definitions: HashMap<&'a str, &'a str>,
    /// The lines that name the value, without its definition.
    uses: HashMap<&'a str, Vec<&'a str>>,
    returned: Vec<&'a str>,
}

pub struct Values<'a> {
    module: &'a Module,
    text: &'a str,
    codes: RefCell<HashMap<&'a str, std::rc::Rc<Code<'a>>>>,
    /// What a function returns. `None` while the search runs.
    returned: RefCell<BTreeMap<(String, Vec<Part>), Option<Origins>>>,
}

struct Search<'v, 'a> {
    values: &'v Values<'a>,
    name: &'a str,
    function: &'a Function,
    code: std::rc::Rc<Code<'a>>,
    seen: BTreeSet<(String, Vec<Part>)>,
    steps: usize,
}

impl<'a> Values<'a> {
    /// `text` is the text that `module` was read from.
    pub fn new(module: &'a Module, text: &'a str) -> Self {
        Self {
            module,
            text,
            codes: RefCell::default(),
            returned: RefCell::default(),
        }
    }

    /// The functions that the address in a part of `value` can have.
    pub fn origins(&self, function: &str, value: &str, parts: &[Part]) -> Origins {
        self.search(function, 0, |search, depth| {
            search.value(value, parts, depth)
        })
    }

    fn search(
        &self,
        function: &str,
        depth: usize,
        run: impl FnOnce(&mut Search<'_, 'a>, usize) -> Origins,
    ) -> Origins {
        let Some((name, function)) = self.module.functions.get_key_value(function) else {
            return Origins::open();
        };
        let mut search = Search {
            values: self,
            name,
            function,
            code: self.code(name, function),
            seen: BTreeSet::new(),
            steps: 0,
        };
        run(&mut search, depth)
    }

    fn code(&self, name: &'a str, function: &Function) -> std::rc::Rc<Code<'a>> {
        if let Some(code) = self.codes.borrow().get(name) {
            return code.clone();
        }
        let mut code = Code {
            definitions: HashMap::new(),
            uses: HashMap::new(),
            returned: Vec::new(),
        };
        for line in self.text[function.body.clone()].lines() {
            let line = line.trim();
            if line.starts_with(';') || line.contains("@llvm.dbg.") {
                continue;
            }
            let line = line.find(", !dbg !").map_or(line, |end| &line[..end]);
            let mut rest = line;
            if let Some((name, definition)) = line.split_once(" = ") {
                if name.starts_with('%') {
                    code.definitions.insert(name, definition);
                    rest = definition;
                }
            }
            if let Some(value) = rest.strip_prefix("ret ") {
                code.returned.push(value);
            }
            for name in value_names(rest) {
                code.uses.entry(name).or_default().push(line);
            }
        }
        let code = std::rc::Rc::new(code);
        self.codes.borrow_mut().insert(name, code.clone());
        code
    }

    /// What `function` returns, with its own parameters.
    fn returned(&self, function: &str, parts: &[Part], depth: usize) -> Origins {
        let key = (function.to_string(), parts.to_vec());
        if let Some(found) = self.returned.borrow().get(&key) {
            // A function that returns what it returns itself is open.
            return found.clone().unwrap_or_else(Origins::open);
        }
        self.returned.borrow_mut().insert(key.clone(), None);
        let origins = self.search(function, depth, |search, depth| {
            let mut origins = Origins::default();
            for value in search.code.returned.clone() {
                let (_, value) = split_type(value);
                origins.add(search.value(value, parts, depth));
            }
            origins
        });
        self.returned
            .borrow_mut()
            .insert(key, Some(origins.clone()));
        origins
    }
}

impl<'a> Search<'_, 'a> {
    fn value(&mut self, value: &str, parts: &[Part], depth: usize) -> Origins {
        self.steps += 1;
        if self.steps > MOST_STEPS || depth > MOST_DEPTH {
            return Origins::open();
        }
        let value = value.trim();
        if ["null", "undef", "poison", "zeroinitializer"].contains(&value) {
            return Origins::default();
        }
        if !value.starts_with('%') {
            return self.constant(value, parts, depth);
        }
        if !self.seen.insert((value.to_string(), parts.to_vec())) {
            // On another way to the same value, that way has the result.
            return Origins::default();
        }
        if let Some(index) = self.function.parameters.iter().position(|p| p == value) {
            return Origins {
                parameters: BTreeSet::from([Parameter {
                    index,
                    parts: parts.to_vec(),
                }]),
                ..Origins::default()
            };
        }
        let Some(definition) = self.code.definitions.get(value).copied() else {
            return Origins::open();
        };
        self.definition(definition, parts, depth + 1)
    }

    fn constant(&mut self, value: &str, parts: &[Part], depth: usize) -> Origins {
        let fields = value
            .strip_prefix('{')
            .and_then(|value| value.strip_suffix('}'));
        if let (Some(fields), [Part::Field(at), parts @ ..]) = (fields, parts) {
            return match operands(fields).get(*at) {
                Some(field) => self.value(split_type(field).1, parts, depth + 1),
                None => Origins::open(),
            };
        }
        // `@f`, or `bitcast (.. @f to i8*)` for a function or for a table.
        let names = super::llvm::names(value);
        let [name] = names.as_slice() else {
            return Origins::open();
        };
        let module = self.values.module;
        let is_cast = ["@", "bitcast (", "ptrtoint ("]
            .iter()
            .any(|start| value.starts_with(start));
        let is_function = module.functions.contains_key(name) || module.declared.contains_key(name);
        let function = match (parts, module.constants.get(name)) {
            ([], _) if is_cast && is_function => Some(name),
            ([Part::Entry(at)], Some(entries)) if is_cast && module.tables.contains(name) => {
                entries.get(*at)
            }
            _ => None,
        };
        match function {
            Some(function) => Origins {
                functions: BTreeSet::from([function.clone()]),
                ..Origins::default()
            },
            None => Origins::open(),
        }
    }

    fn definition(&mut self, definition: &'a str, parts: &[Part], depth: usize) -> Origins {
        let (word, rest) = definition.split_once(' ').unwrap_or((definition, ""));
        match word {
            // A thread gets the address of its function as a number.
            "bitcast" | "ptrtoint" | "inttoptr" => {
                let (_, value) = split_type(rest);
                let value = value.split(" to ").next().unwrap_or(value);
                self.value(value, parts, depth)
            }
            "extractvalue" => {
                let operands = operands(rest);
                let mut all: Vec<Part> = Vec::new();
                for index in &operands[1..] {
                    match index.parse() {
                        Ok(index) => all.push(Part::Field(index)),
                        Err(_) => return Origins::open(),
                    }
                }
                all.extend(parts);
                self.value(split_type(operands[0]).1, &all, depth)
            }
            "insertvalue" => {
                let operands = operands(rest);
                let indexes: Option<Vec<Part>> = operands[2..]
                    .iter()
                    .map(|index| index.parse().ok().map(Part::Field))
                    .collect();
                let Some(indexes) = indexes else {
                    return Origins::open();
                };
                if let Some(inner) = parts.strip_prefix(indexes.as_slice()) {
                    self.value(split_type(operands[1]).1, inner, depth)
                } else if indexes.starts_with(parts) {
                    Origins::open()
                } else {
                    self.value(split_type(operands[0]).1, parts, depth)
                }
            }
            "select" => {
                let mut origins = Origins::default();
                for operand in &operands(rest)[1..] {
                    origins.add(self.value(split_type(operand).1, parts, depth));
                }
                origins
            }
            "phi" => {
                let (_, ways) = split_type(rest);
                let mut origins = Origins::default();
                for way in operands(ways) {
                    let way = way.trim_start_matches('[').trim_end_matches(']').trim();
                    let value = operands(way)[0];
                    origins.add(self.value(value, parts, depth));
                }
                origins
            }
            "load" => {
                let operands = operands(rest.strip_prefix("volatile ").unwrap_or(rest));
                match operands.get(1) {
                    Some(address) => self.memory(split_type(address).1, parts, depth),
                    None => Origins::open(),
                }
            }
            "call" | "musttail" | "tail" => self.returned_by_call(definition, parts, depth),
            _ => Origins::open(),
        }
    }

    fn returned_by_call(&mut self, call: &'a str, parts: &[Part], depth: usize) -> Origins {
        let Some((callee, arguments)) = super::llvm::callee_and_arguments(call) else {
            return Origins::open();
        };
        let Some(callee) = callee.strip_prefix('@') else {
            return Origins::open();
        };
        if !self.values.module.functions.contains_key(callee) {
            return Origins::open();
        }
        let returned = self.values.returned(callee, parts, depth + 1);
        let mut origins = Origins {
            functions: returned.functions,
            is_open: returned.is_open,
            ..Origins::default()
        };
        let arguments = operands(arguments);
        for parameter in returned.parameters {
            origins.add(match arguments.get(parameter.index) {
                Some(argument) => self.value(split_type(argument).1, &parameter.parts, depth),
                None => Origins::open(),
            });
        }
        origins
    }

    /// The parts of what is in memory at `address`.
    fn memory(&mut self, address: &str, parts: &[Part], depth: usize) -> Origins {
        self.steps += 1;
        if self.steps > MOST_STEPS || depth > MOST_DEPTH {
            return Origins::open();
        }
        let Some(definition) = self.code.definitions.get(address).copied() else {
            return Origins::open();
        };
        if definition.starts_with("alloca ") || self.is_in_frame(address) {
            return self.variable(address, parts, depth);
        }
        if let Some((slot, ty)) = pointer_cast(definition) {
            return match self.is_in_frame(slot) {
                true => self.slot(slot, ty, parts, depth),
                false => Origins::open(),
            };
        }
        let Some((base, index)) = field_address(definition) else {
            return Origins::open();
        };
        let mut all = vec![index];
        all.extend(parts);
        match index {
            Part::Field(_) => self.memory(base, &all, depth + 1),
            Part::Entry(_) => self.value(base, &all, depth + 1),
        }
    }

    /// Everything that the function writes to a local variable. The variable is
    /// open when its address goes somewhere else.
    fn variable(&mut self, address: &str, parts: &[Part], depth: usize) -> Origins {
        let uses = self.code.uses.get(address).cloned().unwrap_or_default();
        let mut origins = Origins::default();
        for line in uses {
            let (result, instruction) = match line.split_once(" = ") {
                Some((result, instruction)) if result.starts_with('%') => (result, instruction),
                _ => ("", line),
            };
            if instruction.starts_with("load ") {
                continue;
            }
            if let Some(rest) = instruction.strip_prefix("store ") {
                let operands = operands(rest);
                let value = split_type(operands[0]).1;
                if value == address {
                    return Origins::open();
                }
                origins.add(self.value(value, parts, depth + 1));
                continue;
            }
            let field = field_address(instruction).filter(|(base, _)| *base == address);
            let Some((_, field @ Part::Field(_))) = field else {
                return Origins::open();
            };
            let inner = match parts.split_first() {
                Some((first, inner)) if *first == field => Some(inner),
                Some(_) => None,
                None => return Origins::open(),
            };
            match inner {
                Some(inner) => origins.add(self.variable(result, inner, depth + 1)),
                // What is written to another field is not in these parts, but its
                // address must stay in the function too.
                None => origins.is_open |= !self.is_only_a_place(result),
            }
        }
        origins
    }

    /// Everything that an `async fn` writes with the type `ty` to a slot of its frame,
    /// which it uses for one value after the other. The slot is open when its address goes
    /// somewhere else, or when it also gets a value of another type.
    fn slot(&mut self, slot: &str, ty: &str, parts: &[Part], depth: usize) -> Origins {
        let mut origins = Origins::default();
        for line in self.code.uses.get(slot).cloned().unwrap_or_default() {
            let cast = line.split_once(" = ").and_then(|(result, instruction)| {
                let (_, other) = pointer_cast(instruction)?;
                Some((result, other))
            });
            match cast {
                Some((result, other)) if other == ty => {
                    origins.add(self.variable(result, parts, depth + 1));
                }
                _ => return Origins::open(),
            }
        }
        origins
    }

    /// Whether `address` is a part of the frame of this `async fn`. Between two calls of
    /// the function its values stay there, and no other code writes to it. So such a part
    /// is like a local variable, when only one instruction makes its address.
    fn is_in_frame(&self, address: &str) -> bool {
        let field = |name: &str| field_address(self.code.definitions.get(name)?);
        let mut address = address;
        while let Some((base, part @ Part::Field(_))) = field(address) {
            let uses = self.code.uses.get(base).into_iter().flatten();
            let mut fields = uses.map(|line| {
                let (_, instruction) = line.split_once(" = ")?;
                Some(field_address(instruction)?.1)
            });
            if !fields.clone().all(|field| field.is_some())
                || fields.by_ref().filter(|field| *field == Some(part)).count() != 1
            {
                return false;
            }
            address = base;
        }
        let of_frame = self.code.definitions.get(address);
        let is_frame = of_frame.is_some_and(|definition| {
            let raw = self.function.parameters.first();
            let cast = definition.strip_prefix("bitcast i8* ");
            let from = cast.and_then(|rest| rest.split(" to ").next());
            from.is_some() && from == raw.map(String::as_str)
        });
        is_frame && self.name.starts_with("__aic_async_poll_")
    }

    /// Whether the function only loads from `address` and stores to it.
    fn is_only_a_place(&self, address: &str) -> bool {
        let uses = self.code.uses.get(address);
        uses.into_iter().flatten().all(|line| {
            let instruction = line.split_once(" = ").map_or(*line, |(_, rest)| rest);
            instruction.starts_with("load ")
                || instruction
                    .strip_prefix("store ")
                    .is_some_and(|rest| split_type(operands(rest)[0]).1 != address)
        })
    }
}

impl std::fmt::Debug for Search<'_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "a search in {}", self.name)
    }
}

/// `getelementptr T, T* base, i32 0, i32 2` is the address of a field, and
/// `getelementptr i8*, i8** base, i64 2` the one of an entry of a table.
fn field_address(definition: &str) -> Option<(&str, Part)> {
    let rest = definition.strip_prefix("getelementptr ")?;
    let operands = operands(rest.strip_prefix("inbounds ").unwrap_or(rest));
    let index = |operand: &str| split_type(operand).1.parse::<usize>().ok();
    match operands.as_slice() {
        [ty, base, first, second] if ty.starts_with(['{', '%']) && index(first) == Some(0) => {
            Some((split_type(base).1, Part::Field(index(second)?)))
        }
        ["i8*", base, at] => Some((split_type(base).1, Part::Entry(index(at)?))),
        _ => None,
    }
}

/// `bitcast T* %slot to U*`: the address, and the type `U*`.
fn pointer_cast(definition: &str) -> Option<(&str, &str)> {
    let (from, to) = definition.strip_prefix("bitcast ")?.rsplit_once(" to ")?;
    let (ty, address) = split_type(from);
    (ty.ends_with('*') && to.ends_with('*')).then_some((address, to))
}

/// The values that an instruction names.
fn value_names(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        let tail = &rest[start..];
        let end = tail[1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || "_.$-".contains(c)))
            .map_or(tail.len(), |end| end + 1);
        found.push(&tail[..end]);
        rest = &tail[end..];
    }
    found
}
