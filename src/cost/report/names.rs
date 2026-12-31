//! The names of functions and files in the report. They do not depend on the folder of
//! the program and on the line of a function, so two reports can be compared.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::ast::decode_internal_const;
use crate::contracts::{INVARIANT_HELPER_PREFIX, INVARIANT_HOLDS_PREFIX};
use crate::cost::places::Lines;
use crate::cost::report::Declaration;
use crate::cost::summary::Summaries;
use crate::driver::FrontendOutput;
use crate::ir;
use crate::machine_paths::{canonical_machine_path_buf, normalize_separators_path};
use crate::package_loader::{source_text, Sources};
use crate::package_workflow::read_manifest;
use crate::project_root::find_manifest_root;
use crate::source_files::name_of_module;
use crate::span::Span;
use crate::totality::{for_each_child, Child};
use crate::type_names::{shown, written};

/// The name of a closure in the debug information.
const CLOSURE: &str = "closure";

/// The end of the name for the check of an invariant. No function can have this name,
/// because it is a word of the language.
const INVARIANT: &str = "::invariant";

/// A function of the source, a closure in one, or the check of an invariant.
#[derive(Debug, Clone)]
pub struct Declared {
    /// `text.label::wrap`, `shop::Order::total`, `shop::Show[Order]::text` or
    /// `shop::sum::closure#1`. No other function of the program has it.
    pub key: String,
    /// The name without the module: `Order::total`.
    pub name: String,
    /// The path that the compiler read the file from.
    pub file: String,
    pub line: usize,
    /// For a closure, the span of the function around it. For an invariant, the condition.
    pub span: Span,
    /// `None` for a closure and an invariant.
    pub symbol: Option<ir::SymbolId>,
    /// The names of the type parameters.
    pub generics: Vec<String>,
    /// The function is in the package of the entry file.
    pub is_of_package: bool,
    /// The functions of the generated code by the types of the instance.
    pub code: BTreeMap<Vec<String>, Vec<String>>,
}

impl Declared {
    /// The key with the types of an instance: `list::first[Int]`.
    pub fn key_of(&self, types: &[String]) -> String {
        match types.is_empty() {
            true => self.key.clone(),
            false => format!("{}[{}]", self.key, types.join(", ")),
        }
    }

    pub fn declaration(&self) -> Declaration {
        let name = self.name.rsplit("::").next().unwrap_or(&self.name);
        (self.file.clone(), self.span.start, name.to_string())
    }
}

/// The functions of a program.
pub struct Functions {
    pub all: Vec<Declared>,
    /// The function and the types for each function of the generated code.
    by_code: HashMap<String, (usize, Vec<String>)>,
}

impl Functions {
    pub fn new(front: &FrontendOutput, summaries: &Summaries, sources: &Sources) -> Self {
        let mut functions = Self {
            all: declared(front, sources),
            by_code: HashMap::new(),
        };
        separate(&mut functions.all);
        functions.find_code(front, summaries);
        functions
    }

    pub fn index_of(&self, code: &str) -> Option<usize> {
        self.by_code.get(code).map(|(at, _)| *at)
    }

    /// The key of a function of the generated code. `None` for one that the compiler
    /// adds.
    pub fn key_of(&self, code: &str) -> Option<String> {
        let (at, types) = self.by_code.get(code)?;
        Some(self.all[*at].key_of(types))
    }

    /// Gives each function of the generated code to the one of the source that it was made
    /// for. The code generator says which one that is, so no line or column counts.
    fn find_code(&mut self, front: &FrontendOutput, summaries: &Summaries) {
        let mut by_symbol: HashMap<ir::SymbolId, usize> = HashMap::new();
        // The checks of an invariant are functions that the compiler adds.
        let mut invariants: HashMap<(&str, &str), usize> = HashMap::new();
        for (at, function) in self.all.iter().enumerate() {
            let file = function.file.as_str();
            if let Some(symbol) = function.symbol {
                by_symbol.insert(symbol, at);
            } else if let Some(of) = function.name.strip_suffix(INVARIANT) {
                invariants.insert((file, of), at);
            }
        }
        let mut code: Vec<(usize, Vec<String>, &String)> = Vec::new();
        for (symbol, source) in &summaries.trace().functions {
            let Some(instance) = summaries.instance_of(symbol) else {
                continue;
            };
            let at = by_symbol.get(&instance.function).copied().or_else(|| {
                let of = written(invariant_of(&source.function)?);
                invariants.get(&(source.file.as_str(), &*of)).copied()
            });
            let Some(at) = at else { continue };
            let types = self.all[at].generics.iter();
            let types = types.filter_map(|name| instance.type_arguments.get(name));
            let types = types.map(|ty| shown(ty).into_owned()).collect();
            code.push((at, types, symbol));
        }
        self.add_code(code);
        self.find_closures(front, summaries);
    }

    /// The closures are functions of their own. The number of one is its place among those
    /// with code in the function around it, in the order of the source, so it stays when
    /// only the layout changes. A closure in a generic function has the types of the
    /// instance.
    fn find_closures(&mut self, front: &FrontendOutput, summaries: &Summaries) {
        let mut found: BTreeMap<usize, BTreeMap<ir::NodeId, Vec<&String>>> = BTreeMap::new();
        for symbol in summaries.trace().functions.keys() {
            let closure = summaries.closures().get(symbol);
            let around = closure.and_then(|it| Some((self.index_of(&it.within)?, it.node)));
            if let Some((around, node)) = around {
                let of_function = found.entry(around).or_default();
                of_function.entry(node).or_default().push(symbol);
            }
        }
        let order = match found.is_empty() {
            true => HashMap::new(),
            false => order_of_closures(front),
        };
        let mut code = Vec::new();
        for (around, closures) in found {
            let mut closures: Vec<_> = closures.into_iter().collect();
            // One that comes with a clause of a trait is not in the function itself.
            closures
                .sort_by_key(|(node, _)| (order.get(node).copied().unwrap_or(usize::MAX), *node));
            for (number, (_, symbols)) in (1..).zip(closures) {
                let trace = summaries.trace();
                let around = &self.all[around];
                let closure = Declared {
                    key: format!("{}::{CLOSURE}#{number}", around.key),
                    name: format!("{}::{CLOSURE}#{number}", around.name),
                    line: trace.functions[symbols[0]].line,
                    symbol: None,
                    code: BTreeMap::new(),
                    ..around.clone()
                };
                for symbol in symbols {
                    let within = &summaries.closures()[symbol].within;
                    let types = self.by_code[within].1.clone();
                    code.push((self.all.len(), types, symbol));
                }
                self.all.push(closure);
            }
        }
        self.add_code(code);
    }

    fn add_code(&mut self, code: Vec<(usize, Vec<String>, &String)>) {
        for (at, types, symbol) in code {
            let instances = &mut self.all[at].code;
            let symbols = instances.entry(types.clone()).or_default();
            symbols.push(symbol.clone());
            self.by_code.insert(symbol.clone(), (at, types));
        }
    }
}

/// The closures of the program in the order of the source. One comes before those in it.
fn order_of_closures(front: &FrontendOutput) -> HashMap<ir::NodeId, usize> {
    fn block(block: &ir::Block, order: &mut HashMap<ir::NodeId, usize>) {
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Let { expr: it, .. }
                | ir::Stmt::Assign { expr: it, .. }
                | ir::Stmt::Expr { expr: it, .. }
                | ir::Stmt::Assert { expr: it, .. } => expr(it, order),
                ir::Stmt::Return { expr: it, .. } => {
                    it.iter().for_each(|it| expr(it, order));
                }
            }
        }
        block.tail.iter().for_each(|it| expr(it, order));
    }
    fn expr(it: &ir::Expr, order: &mut HashMap<ir::NodeId, usize>) {
        if matches!(it.kind, ir::ExprKind::Closure { .. }) {
            let number = order.len();
            order.entry(it.node).or_insert(number);
        }
        for_each_child(it, &mut |child| match child {
            Child::Expr(child) => expr(child, order),
            Child::Block(child) => block(child, order),
        });
    }
    let mut order = HashMap::new();
    for item in &front.ir.items {
        if let ir::Item::Struct(def) = item {
            let defaults = def.fields.iter().flat_map(|field| &field.default_value);
            defaults
                .chain(&def.invariant)
                .for_each(|it| expr(it, &mut order));
        }
        for function in item.functions() {
            let clauses = function.requires.iter().chain(&function.ensures);
            clauses.for_each(|it| expr(it, &mut order));
            block(&function.body, &mut order);
        }
    }
    order
}

/// No two functions of a report have the same key: a comparison would not see the second one.
/// The `impl` in the keys is enough for each program that the checker accepts today.
fn separate(all: &mut [Declared]) {
    let mut numbers: HashMap<&str, usize> = HashMap::new();
    for function in all.iter() {
        *numbers.entry(&function.key).or_default() += 1;
    }
    numbers.retain(|_, count| *count > 1);
    let mut numbers: HashMap<String, usize> = numbers
        .into_keys()
        .map(|key| (key.to_string(), 0))
        .collect();
    for function in all {
        if let Some(number) = numbers.get_mut(&function.key) {
            *number += 1;
            function.key = format!("{}#{number}", function.key);
        }
    }
}

/// What stands before the name of a method in its key: `Show[Order]` for a method of a
/// trait, because two traits can have methods with one name, and `Stack[Int]` for a type
/// that can have another `impl` with other types. For `impl[T] Stack[T]` it is `Stack`, and
/// for all other methods the name has the type already.
fn impl_of_method(item: &ir::Item, types: &HashMap<ir::TypeId, &str>) -> Option<String> {
    let ir::Item::Impl(def) = item else {
        return None;
    };
    let text = |ty: &ir::TypeId| shown(types.get(ty).copied().unwrap_or_default());
    if !def.is_inherent {
        let types: Vec<_> = def.trait_args.iter().map(text).collect();
        return Some(format!("{}[{}]", shown(&def.trait_name), types.join(", ")));
    }
    let target = text(def.target.as_ref()?);
    let (_, arguments) = target.strip_suffix(']')?.split_once('[')?;
    let generics: Vec<&str> = def.generics.iter().map(|it| it.name.as_str()).collect();
    (arguments != generics.join(", ")).then(|| target.into_owned())
}

/// The functions with a body and the invariants, in the order of the source.
fn declared(front: &FrontendOutput, sources: &Sources) -> Vec<Declared> {
    let own: BTreeSet<usize> = front.package_items().map(|(index, _)| index).collect();
    let of_traits: BTreeSet<ir::SymbolId> = front
        .package_functions_of_traits()
        .map(|function| function.symbol)
        .collect();
    let types = front.ir.types.iter();
    let types = types.map(|ty| (ty.id, ty.repr.as_str())).collect();
    let mut texts: HashMap<&str, Lines> = HashMap::new();
    let mut all = Vec::new();
    let items = front.item_modules.iter().zip(&front.ir.items);
    for (index, (module, item)) in items.enumerate() {
        let file = front.file_of_item(index);
        let lines = texts
            .entry(file)
            .or_insert_with(|| Lines::read(file, sources));
        let module = module.as_ref().map(|module| module.join("."));
        let of = impl_of_method(item, &types);
        let mut add = |name: String, generics: &[ir::GenericParam], span: Span, symbol, is_own| {
            let method = of.as_ref().zip(name.rsplit("::").next());
            let within = match method {
                Some((of, method)) => format!("{of}::{method}"),
                None => name.clone(),
            };
            all.push(Declared {
                key: match &module {
                    Some(module) => format!("{module}::{within}"),
                    None => within,
                },
                name,
                file: file.to_string(),
                line: lines.place(span.start).0,
                span,
                symbol,
                generics: generics.iter().map(|it| it.name.clone()).collect(),
                is_of_package: is_own,
                code: BTreeMap::new(),
            });
        };
        let is_own = own.contains(&index);
        match item {
            ir::Item::Trait(_) => continue,
            ir::Item::Struct(it) => {
                if let Some(invariant) = &it.invariant {
                    let name = format!("{}{INVARIANT}", written(&it.name));
                    add(name, &it.generics, invariant.span, None, is_own);
                }
            }
            _ => {}
        }
        for function in item.functions() {
            if function.is_extern || function.is_intrinsic {
                continue;
            }
            // The function that uses a constant has the costs of its value.
            let is_const = function.is_const || decode_internal_const(&function.name).is_some();
            let is_own = !is_const && (is_own || of_traits.contains(&function.symbol));
            let (name, symbol) = (written(&function.name).into_owned(), function.symbol);
            add(
                name,
                &function.generics,
                function.span,
                Some(symbol),
                is_own,
            );
        }
    }
    all
}

/// The struct whose invariant the function `name` checks.
fn invariant_of(name: &str) -> Option<&str> {
    let of = name.strip_prefix(INVARIANT_HELPER_PREFIX);
    of.or_else(|| name.strip_prefix(INVARIANT_HOLDS_PREFIX))
}

/// The names of the files.
pub struct Files {
    root: PathBuf,
    names: HashMap<String, String>,
}

impl Files {
    /// The files below `root` have names from there.
    pub fn new(front: &FrontendOutput, root: &Path) -> Self {
        let mut files = Self {
            root: canonical_machine_path_buf(root),
            names: HashMap::new(),
        };
        for (module, file) in &front.module_files {
            let is_std = module == "std" || module.starts_with("std.");
            let name = match is_std {
                true => name_of_module(module, Path::new(file)),
                false => files.name_below(file),
            };
            files.names.insert(file.clone(), name);
        }
        files
    }

    pub fn name(&self, file: &str) -> String {
        let known = self.names.get(file).cloned();
        known.unwrap_or_else(|| self.name_below(file))
    }

    fn name_below(&self, file: &str) -> String {
        name_below(&self.root, file)
    }

    /// The name of the package of a file, or nothing for a file outside of a package.
    pub fn package(&self, file: &str) -> String {
        let root = find_manifest_root(Path::new(file));
        let manifest = root.and_then(|root| read_manifest(&root).ok().flatten());
        manifest.map_or(String::new(), |manifest| manifest.package_name)
    }

    /// The hash of the names and the texts of the files of the program.
    pub fn digest(&self, front: &FrontendOutput, sources: &Sources) -> String {
        let mut files: BTreeMap<String, &str> = BTreeMap::new();
        for file in front.module_files.values().chain([&front.file]) {
            files.insert(self.name(file), file);
        }
        let mut hash = Sha256::new();
        for (name, file) in files {
            let text = source_text(sources, file).unwrap_or_default();
            for part in [name.as_bytes(), text.as_bytes()] {
                hash.update((part.len() as u64).to_le_bytes());
                hash.update(part);
            }
        }
        format!("{:x}", hash.finalize())
    }
}

/// The name of a file from the folder `root`. A file of another package has the name of
/// that package in front.
pub fn name_below(root: &Path, file: &str) -> String {
    let file = canonical_machine_path_buf(Path::new(file));
    if let Ok(inside) = file.strip_prefix(canonical_machine_path_buf(root)) {
        return normalize_separators_path(inside);
    }
    let of_package = find_manifest_root(&file).and_then(|root| {
        let package = read_manifest(&root).ok().flatten()?.package_name;
        let root = canonical_machine_path_buf(&root);
        let inside = normalize_separators_path(file.strip_prefix(root).ok()?);
        Some(format!("{package}:{inside}"))
    });
    // The rest of the path is a folder of this computer.
    let last = || file.file_name().unwrap_or_default().to_string_lossy();
    of_package.unwrap_or_else(|| last().into_owned())
}
