//! Which functions a module has.
//!
//! A program contains the functions that it uses, the functions that these use, and
//! so on. The generator starts with `main` and the exported functions, and writes
//! each function that the text so far names. So a closure, a table for `dyn` or
//! `Box`, a `drop` method and a routine for shared values need no rule of their own:
//! whoever writes a pointer to a function names it.

use std::collections::{HashMap, VecDeque};

use super::reach::{names_in, EXPORTED};
use super::*;

/// The functions that C code can call, by name. When two modules of the package
/// export the same name, the one of the entry module has it.
pub(super) fn exported_names(
    program: &ir::Program,
    resolution: Option<&crate::resolver::Resolution>,
    modules: &BTreeMap<ir::SymbolId, String>,
) -> BTreeMap<String, ir::SymbolId> {
    let entry = resolution.and_then(|resolution| resolution.entry_module.as_ref());
    let mut names = BTreeMap::new();
    for item in &program.items {
        let ir::Item::Function(function) = item else {
            continue;
        };
        if !program.ownership.exported.contains(&function.symbol) {
            continue;
        }
        let is_of_entry = entry.is_some() && modules.get(&function.symbol) == entry;
        if is_of_entry || !names.contains_key(&function.name) {
            names.insert(function.name.clone(), function.symbol);
        }
    }
    names
}

/// Code of the program for a function of the module.
enum Definition<'a> {
    Function(&'a ir::Function),
    /// A generic function for some types.
    Instance(&'a ir::Function, Rc<GenericFnInstance>),
    /// The function that calls an `extern` function.
    Extern(&'a ir::Function),
}

impl<'a> Generator<'a> {
    pub(super) fn generate(&mut self) {
        self.evaluate_all_consts();
        self.collect_fn_sigs();
        let definitions = self.definitions();
        match self.functions {
            FunctionSet::All => {
                for (_, definition) in definitions {
                    self.define(definition);
                    self.flush_deferred_fn_defs();
                }
                self.gen_entry_wrapper();
                self.flush_deferred_fn_defs();
            }
            FunctionSet::Reached => self.define_reached(definitions),
        }
    }

    /// All functions that the module can have, with their names in it.
    fn definitions(&self) -> Vec<(String, Definition<'a>)> {
        let program = self.program;
        let functions = || {
            program.items.iter().flat_map(|item| match item {
                ir::Item::Function(function) => std::slice::from_ref(function),
                ir::Item::Impl(def) => def.methods.as_slice(),
                _ => &[],
            })
        };
        let mut definitions = Vec::new();
        for function in functions().filter(|function| function.is_extern) {
            let name = self.llvm_name_for_function(function);
            definitions.push((name, Definition::Extern(function)));
        }
        for function in functions() {
            if decode_internal_type_alias(&function.name).is_some()
                || decode_internal_const(&function.name).is_some()
                || function.is_extern
                || function.is_intrinsic
            {
                continue;
            }
            if function.generics.is_empty() {
                let name = self.llvm_name_for_function(function);
                definitions.push((name, Definition::Function(function)));
                continue;
            }
            let Some(known) = self.specializations.get(&function.symbol) else {
                continue;
            };
            // The lookup order is by type. Keep the existing emission order.
            let mut instances: Vec<_> = known.values().collect();
            instances.sort_by(|a, b| a.mangled.cmp(&b.mangled));
            for instance in instances {
                let name = mangle(&instance.mangled);
                definitions.push((name, Definition::Instance(function, instance.clone())));
            }
        }
        definitions
    }

    fn define(&mut self, definition: Definition<'a>) {
        let is_visible = match (self.functions, &definition) {
            (FunctionSet::All, _) => true,
            (FunctionSet::Reached, Definition::Function(function)) => self.is_exported(function),
            (FunctionSet::Reached, _) => false,
        };
        let start = self.out.len();
        match definition {
            Definition::Function(function) => self.gen_function(function),
            Definition::Instance(function, instance) => {
                self.gen_monomorphized_function(function, &instance);
            }
            Definition::Extern(function) => {
                self.with_file_of(function.symbol, |gen| gen.gen_extern_wrapper(function));
            }
        }
        if is_visible && self.out.len() > start {
            self.out.insert(start, EXPORTED.to_string());
        }
    }

    fn define_reached(&mut self, definitions: Vec<(String, Definition<'a>)>) {
        let mut pending = VecDeque::new();
        let mut others: HashMap<String, Vec<Definition<'a>>> = HashMap::new();
        for (name, definition) in definitions {
            match definition {
                Definition::Function(function) if self.has_code(function) => {
                    pending.push_back(definition);
                }
                _ => others.entry(name).or_default().push(definition),
            }
        }
        self.gen_entry_wrapper();
        let (mut lines, mut globals) = (0, 0);
        loop {
            self.flush_deferred_fn_defs();
            let text = self.out[lines..].iter().chain(&self.globals[globals..]);
            for name in text.flat_map(|line| names_in(line)) {
                pending.extend(others.remove(name).into_iter().flatten());
            }
            (lines, globals) = (self.out.len(), self.globals.len());
            let Some(next) = pending.pop_front() else {
                break;
            };
            self.define(next);
        }
    }

    /// Whether `function` gets code also when nothing calls it.
    fn has_code(&self, function: &ir::Function) -> bool {
        let ownership = &self.program.ownership;
        self.is_exported(function) || ownership.with_code.contains(&function.symbol)
    }

    /// Whether C code can call `function`, in an object file or a library.
    fn is_exported(&self, function: &ir::Function) -> bool {
        self.program.ownership.exported.contains(&function.symbol)
    }
}
