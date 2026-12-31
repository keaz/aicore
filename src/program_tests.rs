//! The test functions of a loaded program, for the commands that do not run them.
//!
//! `liyana build` and `liyana run` leave the tests out ([`leave_out`]). The other commands
//! check them with what they get in `liyana test` ([`Additions`]).
//!
//! A test that another function of the program names is a function like the others.
//! Every command takes it as it is written, so `liyana check` and `liyana build` agree.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::ast::{self, Visibility};
use crate::contracts::{free_paths, rename_in_block};
use crate::ir;
use crate::ir_builder;
use crate::package_loader::{load_entry_with_options, LoadOptions};
use crate::parser;
use crate::test_functions::ASSERTIONS;
use crate::type_names::{is_std, separate_name};

const ROOT_MODULE: &str = "<root>";

/// The module of each item.
type ItemModules = Vec<Option<Vec<String>>>;
/// The modules that each module imports.
type Imports = BTreeMap<String, BTreeSet<String>>;

/// Whether `liyana test` runs a function with these attributes.
pub(crate) fn is_test(attrs: &[ast::Attribute]) -> bool {
    let mut names = attrs.iter().map(|attr| attr.name.as_str());
    names.any(|name| matches!(name, "test" | "property"))
}

/// Takes the tests out of `program`, but not those of the module `kept`. The result says
/// whether it took some.
pub(crate) fn leave_out(
    program: &mut ast::Program,
    item_modules: &mut ItemModules,
    imports: &Imports,
    kept: Option<&Option<Vec<String>>>,
) -> bool {
    let mut tests = tests(program, item_modules, imports);
    tests.retain(|index, _| kept != Some(&item_modules[*index]));
    let mut index = 0;
    program.items.retain(|_| {
        index += 1;
        !tests.contains_key(&(index - 1))
    });
    let mut index = 0;
    item_modules.retain(|_| {
        index += 1;
        !tests.contains_key(&(index - 1))
    });
    !tests.is_empty()
}

/// The names of the tests in the text of a file that another function of it names, so they
/// are functions like the others.
pub(crate) fn named_tests(source: &str) -> BTreeSet<String> {
    let Some(program) = parser::parse(source, "").0 else {
        return BTreeSet::new();
    };
    let tests = tests(&program, &vec![None; program.items.len()], &Imports::new());
    let items = program.items.iter().enumerate();
    let named = items.filter_map(|(index, item)| match item {
        ast::Item::Function(it) if is_test(&it.attrs) && !tests.contains_key(&index) => {
            Some(it.name.clone())
        }
        _ => None,
    });
    named.collect()
}

/// The indices of the tests that no other function names, each with the names that the
/// test uses.
fn tests(
    program: &ast::Program,
    item_modules: &ItemModules,
    imports: &Imports,
) -> BTreeMap<usize, BTreeSet<String>> {
    let is_test = |item: &ast::Item| matches!(item, ast::Item::Function(it) if is_test(&it.attrs));
    if !program.items.iter().any(is_test) {
        return BTreeMap::new();
    }
    let own = program.items.iter().zip(item_modules).enumerate();
    let own = own.filter(|(_, (_, module))| !is_std(&module_name(module)));
    let (indices, own): (Vec<_>, Vec<_>) = own.map(|(index, (item, _))| (index, item)).unzip();
    let own = ir_builder::build(&ast::Program {
        module: None,
        imports: Vec::new(),
        items: own.into_iter().cloned().collect(),
        span: program.span,
    });

    let mut tests = BTreeMap::new();
    let mut others = Vec::new();
    for (index, item) in indices.into_iter().zip(&own.items) {
        match item {
            ir::Item::Function(func) => {
                let names = names_of(func);
                match self::is_test(&func.attrs) {
                    true => drop(tests.insert(index, names)),
                    false => others.push((index, names)),
                }
            }
            ir::Item::Trait(ir::TraitDef { methods, .. })
            | ir::Item::Impl(ir::ImplDef { methods, .. }) => {
                others.extend(methods.iter().map(|method| (index, names_of(method))));
            }
            ir::Item::Struct(def) => {
                let fields = def.fields.iter().map(|field| field.name.as_str());
                let values = def.fields.iter().flat_map(|field| &field.default_value);
                others.push((
                    index,
                    free_paths(fields, values.chain(&def.invariant), None),
                ));
            }
            ir::Item::Enum(_) | ir::Item::Effect(_) => {}
        }
    }
    while let Some((user, names)) = others.pop() {
        let user = module_name(&item_modules[user]);
        let named = tests.keys().copied().filter(|test| {
            let module = module_name(&item_modules[*test]);
            let is_seen =
                user == module || imports.get(&user).is_some_and(|it| it.contains(&module));
            let ast::Item::Function(test) = &program.items[*test] else {
                return false;
            };
            let mut names = names.iter().map(|name| name.rsplit(['.', ':']).next());
            is_seen && names.any(|name| name == Some(&test.name))
        });
        for index in named.collect::<Vec<_>>() {
            others.extend(tests.remove(&index).map(|names| (index, names)));
        }
    }
    tests
}

fn names_of(func: &ir::Function) -> BTreeSet<String> {
    let params = func.params.iter().map(|param| param.name.as_str());
    let clauses = func.requires.iter().chain(&func.ensures);
    free_paths(params, clauses, Some(&func.body))
}

fn module_name(module: &Option<Vec<String>>) -> String {
    match module {
        Some(module) => module.join("."),
        None => ROOT_MODULE.to_string(),
    }
}

/// The functions of a program with the name of an assertion.
struct Known<'p> {
    /// The name and the module of each function, and whether other modules can call it.
    functions: BTreeMap<(&'p str, String), bool>,
    imports: &'p Imports,
}

impl<'p> Known<'p> {
    fn new(program: &'p ast::Program, item_modules: &ItemModules, imports: &'p Imports) -> Self {
        let mut functions = BTreeMap::new();
        for (item, module) in program.items.iter().zip(item_modules) {
            match item {
                ast::Item::Function(func) if ASSERTIONS.iter().any(|it| it.0 == func.name) => {
                    let module = module_name(module);
                    let is_shared = is_std(&module) || func.visibility != Visibility::Private;
                    functions.insert((func.name.as_str(), module), is_shared);
                }
                _ => {}
            }
        }
        Self { functions, imports }
    }

    fn is_in(&self, name: &str, module: &str) -> bool {
        self.functions.contains_key(&(name, module.to_string()))
    }

    fn is_imported(&self, name: &str, module: &str) -> bool {
        let mut modules = self.imports.get(module).into_iter().flatten();
        modules.any(|module| self.functions.get(&(name, module.clone())) == Some(&true))
    }
}

/// The names of the assertions that `file` imports from other modules.
pub(crate) fn imported_assertions(file: &Path, options: LoadOptions) -> BTreeSet<&'static str> {
    let Ok(loaded) = load_entry_with_options(file, options) else {
        return BTreeSet::new();
    };
    let Some(program) = &loaded.program else {
        return BTreeSet::new();
    };
    let module = program.module.as_ref().map(|module| module.path.clone());
    let known = Known::new(program, &loaded.item_modules, &loaded.module_imports);
    let names = ASSERTIONS.iter().map(|(name, _)| *name);
    names
        .filter(|name| known.is_imported(name, &module_name(&module)))
        .collect()
}

/// What the tests of a program get in `liyana test`: effects, and the assertions that they
/// call and that their file neither has nor imports.
pub(crate) struct Additions {
    /// The index of each test, with the assertions that it gets.
    tests: BTreeMap<usize, Vec<&'static str>>,
    functions: Vec<ast::Item>,
    modules: ItemModules,
}

impl Additions {
    pub(crate) fn find(
        program: &ast::Program,
        item_modules: &ItemModules,
        imports: &Imports,
    ) -> Self {
        let mut found = Self {
            tests: BTreeMap::new(),
            functions: Vec::new(),
            modules: Vec::new(),
        };
        let tests = tests(program, item_modules, imports);
        let known = Known::new(program, item_modules, imports);
        let mut added = BTreeSet::new();
        for (index, names) in tests {
            let module = module_name(&item_modules[index]);
            let is_visible = |name| known.is_in(name, &module) || known.is_imported(name, &module);
            let missing = ASSERTIONS.iter();
            let missing = missing.filter(|(name, _)| names.contains(*name) && !is_visible(name));
            let missing: Vec<_> = missing.collect();
            for (name, source) in &missing {
                if added.insert((*name, module.clone())) {
                    found.functions.push(assertion(name, source));
                    found.modules.push(item_modules[index].clone());
                }
            }
            let names = missing.into_iter().map(|(name, _)| *name);
            found.tests.insert(index, names.collect());
        }
        found
    }

    pub(crate) fn has_tests(&self) -> bool {
        !self.tests.is_empty()
    }

    /// Adds the functions behind the items of the program.
    pub(crate) fn add_to(&mut self, program: &mut ast::Program, item_modules: &mut ItemModules) {
        program.items.append(&mut self.functions);
        item_modules.append(&mut self.modules);
    }

    /// Lets the tests call the functions, and gives the tests the effects and the
    /// capability that they have in `liyana test`.
    pub(crate) fn complete(&self, program: &mut ir::Program) {
        for (index, calls) in &self.tests {
            let Some(ir::Item::Function(test)) = program.items.get_mut(*index) else {
                continue;
            };
            let names = calls.iter().map(|it| (it.to_string(), added_name(it)));
            rename_in_block(&mut test.body, &names.collect::<Vec<_>>());
            if test.effects.is_empty() {
                test.effects.push("io".to_string());
            }
            if !test.effects.iter().any(|effect| effect == "panic") {
                test.effects.push("panic".to_string());
            }
            if test.capabilities.is_empty() {
                test.capabilities.push("io".to_string());
            }
        }
    }
}

/// No source has this name, and a message shows `name`. So only the tests can call the
/// function, as in the program that `liyana build` makes.
fn added_name(name: &str) -> String {
    separate_name(name, "")
}

pub(crate) fn is_added(name: &str) -> bool {
    ASSERTIONS.iter().any(|(it, _)| name == added_name(it))
}

/// The function `name`, whose condition is the one of the `if` in `source`. The rest of
/// `source` needs an import.
fn assertion(name: &str, source: &str) -> ast::Item {
    let (program, _) = parser::parse(source, "");
    let mut items = program.map(|program| program.items).unwrap_or_default();
    let Some(ast::Item::Function(mut func)) = items.pop() else {
        unreachable!("`{name}` is a function");
    };
    func.name = added_name(name);
    let tail = func.body.tail.take().map(|tail| tail.kind);
    let Some(ast::ExprKind::If { cond, .. }) = tail else {
        unreachable!("`{name}` has a condition");
    };
    func.body.stmts.push(ast::Stmt::Assert {
        span: cond.span,
        expr: *cond,
        message: format!("{name} failed"),
    });
    ast::Item::Function(func)
}
