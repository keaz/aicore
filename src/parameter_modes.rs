//! Parameter modes by place in the source. The symbol query, `liyana context`,
//! hover and the `std` API baseline list functions from parsed files; the modes
//! come from the compiled program, so both meet at the file and position of a
//! function.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::ast;
use crate::driver::{run_frontend_with_options, FrontendOptions, FrontendOutput};
use crate::ir;
use crate::machine_paths;
use crate::ownership::{category_of_name, ParameterMode, ValueCategory};
use crate::package_loader::{resolve_entry_path, ON_DISK};

/// The most programs that one query compiles to find modes. A tree with more
/// files that do not belong together, such as a folder of examples, gets modes
/// only for the program that its root names.
pub const MAX_PROGRAMS: usize = 64;

/// The modes of the functions in the programs that were added.
#[derive(Debug, Default)]
pub struct ModeIndex {
    functions: BTreeMap<(String, usize, String), Vec<ParameterMode>>,
    /// Files that a program was compiled from, also when it has errors.
    entries: BTreeSet<String>,
}

impl ModeIndex {
    /// Adds the functions of a compiled program. One with errors has no modes.
    pub fn add(&mut self, front: &FrontendOutput) {
        self.entries.insert(front.file.clone());
        let Some(modes) = front.parameter_modes() else {
            return;
        };
        self.add_modes(front, &modes);
    }

    /// Hover also shows the reason a cost promise failed. That failure
    /// leaves a typed program, so its current parameter modes are available.
    /// Never fill in a missing mode from an older file on disk.
    pub(crate) fn add_for_hover(&mut self, front: &FrontendOutput) {
        if !crate::driver::has_errors(&front.diagnostics) {
            self.add(front);
        } else if front
            .diagnostics
            .iter()
            .filter(|d| d.is_error())
            .all(crate::cost::contracts::is_about_promise)
        {
            let modes = crate::ownership::parameter_modes(&front.ir, &front.typecheck);
            self.add_modes(front, &modes);
        }
    }

    fn add_modes(
        &mut self,
        front: &FrontendOutput,
        modes: &BTreeMap<ir::SymbolId, Vec<ParameterMode>>,
    ) {
        for (index, item) in front.ir.items.iter().enumerate() {
            let functions = match item {
                ir::Item::Function(func) => std::slice::from_ref(func),
                ir::Item::Impl(def) => &def.methods,
                ir::Item::Trait(def) => &def.methods,
                _ => continue,
            };
            let module = front.item_modules.get(index).and_then(Option::as_ref);
            let module = module.or(front.ir.module.as_ref());
            let file = module
                .and_then(|module| front.module_files.get(&module.join(".")))
                .unwrap_or(&front.file);
            let file = machine_paths::canonical_machine_path(Path::new(file));
            for func in functions {
                if let Some(modes) = modes.get(&func.symbol) {
                    let key = (file.clone(), func.span.start, last_name(&func.name));
                    self.functions.entry(key).or_insert_with(|| modes.clone());
                }
            }
        }
    }

    /// Compiles the program at `path`, a file or a project, and adds it. A
    /// program that cannot be loaded adds nothing.
    pub fn add_program(&mut self, path: &Path) {
        if let Some(front) = self.load(path) {
            self.add(&front);
        }
    }

    /// Compiles the program at `path` for [`Self::add`], or `None` when it cannot be loaded.
    pub(crate) fn load(&mut self, path: &Path) -> Option<FrontendOutput> {
        self.entries
            .insert(machine_paths::canonical_machine_path(path));
        resolve_entry_path(path, &ON_DISK)
            .and_then(|file| run_frontend_with_options(&file, FrontendOptions::default()))
            .ok()
    }

    /// Whether the index has the program that starts in the file `path`.
    pub fn has_program(&self, path: &Path) -> bool {
        let path = machine_paths::canonical_machine_path(path);
        self.entries.contains(&path)
    }

    /// The modes of a function that starts at `start` in `file`.
    pub fn get(&self, file: &str, start: usize, name: &str) -> Option<&Vec<ParameterMode>> {
        let key = (file.to_string(), start, last_name(name));
        self.functions.get(&key)
    }

    /// Compiles the files of these functions, as far as they have no modes yet
    /// and there are at most `MAX_PROGRAMS` of them.
    pub fn complete<'f>(&mut self, functions: impl Iterator<Item = (&'f str, usize, &'f str)>) {
        let missing: Vec<_> = functions
            .filter(|(file, start, name)| self.get(file, *start, name).is_none())
            .collect();
        let files: BTreeSet<&str> = missing
            .iter()
            .map(|(file, _, _)| *file)
            .filter(|file| !self.entries.contains(*file))
            .collect();
        if files.len() > MAX_PROGRAMS {
            return;
        }
        for (file, start, name) in missing {
            // An earlier program can have loaded the file.
            if !self.entries.contains(file) && self.get(file, start, name).is_none() {
                self.add_program(Path::new(file));
            }
        }
    }
}

/// The parameters whose `Map` or `Set` changes for a caller that does not lend it with
/// `&mut`: those of a function like `map.insert`, which returns the value too.
pub fn changes_without_lending(func: &ast::Function, modes: &[ParameterMode]) -> Vec<String> {
    let is_lent = |name: &String| {
        let param = func.params.iter().find(|param| param.name == *name);
        param.is_some_and(|param| match &param.ty.kind {
            ast::TypeKind::Named { name, .. } => param.mutable_receiver || name == "RefMut",
            _ => param.mutable_receiver,
        })
    };
    let changed = modes.iter().filter(|param| param.changes);
    let names = changed.map(|param| param.name.clone());
    names.filter(|name| !is_lent(name)).collect()
}

fn last_name(name: &str) -> String {
    name.rsplit("::").next().unwrap_or(name).to_string()
}

/// Whether the types of all parameters are plain by their names alone, so that
/// the function has no modes and needs no compiled program.
pub fn has_only_plain_parameters(func: &ast::Function) -> bool {
    func.params.iter().all(|param| match &param.ty.kind {
        ast::TypeKind::Unit => true,
        ast::TypeKind::Named { name, .. } => {
            // What is behind a `RefMut` can have the mode `changes`.
            name != "RefMut"
                && category_of_name(name) == Some(ValueCategory::Plain)
                && func.generics.iter().all(|generic| generic.name != *name)
        }
        ast::TypeKind::WithEffects { .. }
        | ast::TypeKind::DynTrait { .. }
        | ast::TypeKind::Hole => false,
    })
}
