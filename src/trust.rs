//! The report of what a program believes without a proof: `liyana check --trust`.
//!
//! It names the C functions, the `unsafe` code, the accepted places, the places that stay a
//! check at run time, the packages that are not strict, and how many functions of the runtime
//! the program reaches. It judges nothing. The places come from [`crate::checks`], so this
//! report and `--show-checks` always have the same answers.
//!
//! Two reports of the same program are equal on each computer: the files have names from the
//! folder of the program, and no answer needs another program or a time limit.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

use serde::Serialize;

use crate::checks::{
    checks_of, functions_of, key_of, one_line, written_counts, Counts, FunctionChecks, PlaceEntry,
    ACCEPTED,
};
use crate::codegen::{
    emit_llvm_with_resolution_and_options, ArtifactKind, CodegenOptions, LinkOptions,
};
use crate::contracts::places::{Kind, State};
use crate::cost::report::{name_below, one_line_from, Files};
use crate::diagnostics::{Diagnostic, Lines};
use crate::docgen::{render_function_signature, type_texts};
use crate::driver::FrontendOutput;
use crate::ir::{self, DefaultMethod, ExprKind, NodeId, SymbolId};
use crate::ownership::{visit_block, visit_expr};
use crate::package_loader::{source_text, ON_DISK};
use crate::package_workflow::read_manifest;
use crate::panic_setting::{Judge, Product};
use crate::project_root::find_manifest_root;
use crate::span::Span;
use crate::type_names::{shown_in, written};

/// The version of the form of the report.
pub const SCHEMA_VERSION: &str = "1.0";

/// The depth of an entry in the JSON: `{"programs": [{"c_functions": [{`.
const ENTRY_DEPTH: usize = 5;

/// The name of the standard library among the packages.
const STD: &str = "std";

/// What the text says about the limits of the report.
const LIMITS: &str = "docs/reference/contracts.md#what-the-trust-report-cannot-show";

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema_version: &'static str,
    pub phase: &'static str,
    /// The program has no errors. Nothing in the report is an error.
    pub ok: bool,
    pub compiler_version: &'static str,
    pub diagnostics: Vec<Diagnostic>,
    /// `null` when the program has errors.
    pub programs: Option<Vec<ProgramTrust>>,
}

/// What one entry file and everything that it imports believes.
#[derive(Debug, Clone, Serialize)]
pub struct ProgramTrust {
    /// Empty for a file outside of a package.
    pub package: String,
    pub input: String,
    /// The program has a `main` function, so the compiler sees all of its code.
    pub is_program: bool,
    /// The functions for `liyana test`, which the report leaves out.
    pub tests_left_out: usize,
    /// The package of the program, those that it uses, and `std`.
    pub packages: Vec<PackageTrust>,
    pub c_functions: Vec<CFunction>,
    pub unsafe_functions: Vec<UnsafeFunction>,
    pub unsafe_blocks: Vec<UnsafeBlock>,
    /// The places that a `#[may_panic(..)]` accepts.
    pub accepted: Vec<TrustedPlace>,
    /// The other places that stay a check at run time and have no proof.
    pub open: Vec<TrustedPlace>,
    pub intrinsics: Intrinsics,
    /// The names of the files in the report by their paths.
    #[serde(skip)]
    files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageTrust {
    pub name: String,
    /// `program`, `dependency` or `std`.
    pub role: &'static str,
    /// `panic` in `[checks]` of the `liyana.toml` of the package.
    pub panic: Option<&'static str>,
    pub c_functions: usize,
    pub unsafe_functions: usize,
    pub unsafe_blocks: usize,
    /// The places that can stop the program, by their kind.
    pub places: BTreeMap<&'static str, Counts>,
}

/// An `extern` declaration.
#[derive(Debug, Clone, Serialize)]
pub struct CFunction {
    pub package: String,
    pub key: String,
    pub file: String,
    pub line: usize,
    pub abi: String,
    pub signature: String,
    pub effects: Vec<String>,
    pub requires: Vec<String>,
    pub ensures: Vec<String>,
    pub uses: Vec<Use>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnsafeFunction {
    pub package: String,
    pub key: String,
    pub file: String,
    pub line: usize,
    pub signature: String,
    pub uses: Vec<Use>,
}

/// Where a program uses a C function or an `unsafe fn`.
#[derive(Debug, Clone, Serialize)]
pub struct Use {
    /// The function around it.
    #[serde(rename = "in")]
    pub in_function: String,
    pub file: String,
    pub line: usize,
    pub column: usize,
    /// `call`, or `value` when the function becomes a value. Calls of the value are not in
    /// the report.
    pub kind: &'static str,
    /// The first line of it in the source.
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnsafeBlock {
    pub package: String,
    /// The function around it.
    #[serde(rename = "in")]
    pub in_function: String,
    pub file: String,
    pub line: usize,
    pub column: usize,
    /// The C functions and the `unsafe` functions that the block uses.
    pub uses: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrustedPlace {
    pub package: String,
    /// The function around it.
    #[serde(rename = "in")]
    pub in_function: String,
    pub file: String,
    #[serde(flatten)]
    pub place: PlaceEntry,
}

/// The functions of `std` whose body is a part of the compiler or of its runtime.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Intrinsics {
    /// How many of them the program reaches, by their module.
    pub modules: BTreeMap<String, usize>,
    /// The generic functions of a package without `main`. They have no code before a
    /// program uses them, so the numbers do not have what they reach.
    pub not_counted: Vec<String>,
}

impl Report {
    /// `programs` is `None` when the program has errors. A file that no program knows gets
    /// its name from the folder `root`.
    pub fn new(
        programs: Option<Vec<ProgramTrust>>,
        mut diagnostics: Vec<Diagnostic>,
        root: &Path,
    ) -> Self {
        for span in diagnostics.iter_mut().flat_map(|it| &mut it.spans) {
            let mut programs = programs.iter().flatten();
            let known = programs.find_map(|it| it.files.get(&span.file).cloned());
            span.file = known.unwrap_or_else(|| name_below(root, &span.file));
        }
        Self {
            schema_version: SCHEMA_VERSION,
            phase: "trust",
            ok: programs.is_some(),
            compiler_version: env!("CARGO_PKG_VERSION"),
            diagnostics,
            programs,
        }
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        one_line_from(ENTRY_DEPTH, self)
    }
}

/// Collects what the program believes. It must have no errors. The files have names from the
/// folder `root`. An error comes from the code generator.
pub fn program_trust(
    front: &FrontendOutput,
    root: &Path,
    link: &LinkOptions,
) -> Result<ProgramTrust, Vec<Diagnostic>> {
    let files = Files::new(front, root);
    let is_program = front.resolution.entry_main().is_some();
    let mut packages = Packages::of(front, &files);
    let (mut accepted, mut open) = (Vec::new(), Vec::new());
    let mut tests_left_out = 0;
    for at in 0..packages.all.len() {
        let (functions, tests) = functions_of(front, |module| packages.at(module) == at);
        let own = functions.iter().map(|(func, _)| func.symbol).collect();
        let (found, _) = checks_of(front, &files, &own, &functions, None);
        let package = &mut packages.all[at];
        for function in &found {
            for (kind, counts) in &function.counts {
                let of_kind = package.places.entry(kind.name()).or_default();
                of_kind.add(*counts);
            }
        }
        if package.role == Role::Program.name() {
            tests_left_out = tests;
        }
        if package.role != STD {
            for function in found {
                sort_places(
                    &package.name,
                    function,
                    is_program,
                    &mut accepted,
                    &mut open,
                );
            }
        }
    }
    let code = Code::read(front, &files, &packages);
    let mut entry_files: BTreeMap<_, _> = front
        .module_files
        .values()
        .map(|file| (file.clone(), files.name(file)))
        .collect();
    entry_files.insert(front.file.clone(), files.name(&front.file));
    let mut trust = ProgramTrust {
        package: files.package(&front.file),
        input: files.name(&front.file),
        is_program,
        tests_left_out,
        packages: Vec::new(),
        c_functions: Vec::new(),
        unsafe_functions: Vec::new(),
        unsafe_blocks: Vec::new(),
        accepted,
        open,
        intrinsics: intrinsics(front, link, is_program)?,
        files: entry_files,
    };
    code.add_to(&mut trust, front, &mut packages);
    trust.packages = packages.all;
    Ok(trust)
}

/// Puts the places of `function` that are no proof into their list.
fn sort_places(
    package: &str,
    function: FunctionChecks,
    is_program: bool,
    accepted: &mut Vec<TrustedPlace>,
    open: &mut Vec<TrustedPlace>,
) {
    for place in function.places {
        let is_with_invariant = place.answer == State::WithInvariant.name();
        let list = match place.answer {
            ACCEPTED => &mut *accepted,
            // Another program can break the invariant.
            _ if is_with_invariant && !is_program => &mut *open,
            answer if [State::Open.name(), State::Counter.name()].contains(&answer) => &mut *open,
            _ => continue,
        };
        list.push(TrustedPlace {
            package: package.to_string(),
            in_function: function.key.clone(),
            file: function.file.clone(),
            place,
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Program,
    Dependency,
    Std,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Role::Program => "program",
            Role::Dependency => "dependency",
            Role::Std => STD,
        }
    }
}

/// The packages of the program. The first one is that of the entry file, and the last one is
/// `std`. The others are sorted by their names.
struct Packages {
    all: Vec<PackageTrust>,
    /// The number of the package of each module of another package.
    by_module: BTreeMap<String, usize>,
}

impl Packages {
    fn of(front: &FrontendOutput, files: &Files) -> Self {
        let setting = Judge::of(front, &ON_DISK, Product::Program);
        let setting = setting.map(|judge| judge.setting.name());
        let own = files.package(&front.file);
        let mut all = vec![package(own, Role::Program, setting)];
        let mut modules = Vec::new();
        let mut dependencies: BTreeMap<String, Option<&'static str>> = BTreeMap::new();
        for (module, file) in &front.module_files {
            if front.resolution.is_module_of_entry_package(module) {
                continue;
            }
            if is_of_std(module) {
                modules.push((module, None));
                continue;
            }
            let name = files.package(file);
            if !dependencies.contains_key(&name) {
                dependencies.insert(name.clone(), setting_of(file));
            }
            modules.push((module, Some(name)));
        }
        let mut numbers = BTreeMap::new();
        for (name, setting) in dependencies {
            numbers.insert(name.clone(), all.len());
            all.push(package(name, Role::Dependency, setting));
        }
        let std = all.len();
        all.push(package(STD.to_string(), Role::Std, None));
        let modules = modules.into_iter().map(|(module, name)| {
            let at = name.map_or(std, |name| numbers[&name]);
            (module.clone(), at)
        });
        Self {
            by_module: modules.collect(),
            all,
        }
    }

    /// The number of the package of `module`. An item without a module is in the entry file.
    fn at(&self, module: Option<&str>) -> usize {
        let at = module.and_then(|module| self.by_module.get(module));
        at.copied().unwrap_or(0)
    }
}

fn package(name: String, role: Role, panic: Option<&'static str>) -> PackageTrust {
    PackageTrust {
        name,
        role: role.name(),
        panic,
        c_functions: 0,
        unsafe_functions: 0,
        unsafe_blocks: 0,
        places: BTreeMap::new(),
    }
}

fn is_of_std(module: &str) -> bool {
    module == STD || module.starts_with("std.")
}

/// `panic` in the `liyana.toml` of the package of `file`.
fn setting_of(file: &str) -> Option<&'static str> {
    let root = find_manifest_root(Path::new(file))?;
    let (setting, _) = read_manifest(&root).ok().flatten()?.panic?;
    Some(setting.name())
}

/// A use of a function that the compiler believes.
struct Found {
    function: SymbolId,
    kind: &'static str,
    span: Span,
}

/// The uses of `functions` in the expressions that `visit` goes through. The compiler has
/// resolved the names, so a local with the same name is no use.
fn uses_of(
    program: &ir::Program,
    functions: impl Fn(SymbolId) -> bool,
    visit: impl FnOnce(&mut dyn FnMut(&ir::Expr)),
) -> Vec<Found> {
    let mut found = Vec::new();
    // The name in a call is a part of the call, and comes after it.
    let mut called: BTreeSet<NodeId> = BTreeSet::new();
    visit(&mut |expr| {
        let (function, kind) = match &expr.kind {
            ExprKind::Call {
                callee,
                symbol: Some(symbol),
                ..
            } => {
                called.insert(callee.node);
                (*symbol, "call")
            }
            ExprKind::Var(_) if !called.contains(&expr.node) => {
                match program.value_symbols.get(&expr.node) {
                    Some(symbol) => (*symbol, "value"),
                    None => return,
                }
            }
            _ => return,
        };
        if functions(function) {
            found.push(Found {
                function,
                kind,
                span: expr.span,
            });
        }
    });
    found
}

/// The declarations that a program believes, and the code that uses them.
struct Code<'f> {
    /// The C functions and the `unsafe` functions, with the numbers of their items.
    declared: Vec<(&'f ir::Function, usize)>,
    uses: BTreeMap<SymbolId, Vec<Use>>,
    /// The blocks with the numbers of their packages.
    blocks: Vec<(usize, UnsafeBlock)>,
    texts: Texts<'f>,
}

/// The texts of the files of a program and their names in the report.
struct Texts<'f> {
    front: &'f FrontendOutput,
    files: &'f Files,
    texts: BTreeMap<String, String>,
}

impl Texts<'_> {
    fn text(&mut self, item: usize) -> &str {
        let file = self.front.file_of_item(item);
        let text = self.texts.entry(file.to_string());
        text.or_insert_with(|| source_text(&ON_DISK, file).unwrap_or_default())
    }

    /// A clause as the source has it, in one line.
    fn written(&mut self, item: usize, span: Span) -> String {
        let clause = self.text(item).get(span.start..span.end);
        let words = clause.unwrap_or_default().split_whitespace();
        words.collect::<Vec<_>>().join(" ")
    }

    /// The name of the file of an item, the line and the column of `span` there, and the first
    /// line of it.
    fn place(&mut self, item: usize, span: Span) -> (String, usize, usize, String) {
        let name = self.files.name(self.front.file_of_item(item));
        let text = self.text(item);
        let (line, column) = Lines::new(text).position(span.start);
        let source = text.get(span.start..span.end).unwrap_or_default();
        (name, line, column, one_line(source))
    }

    fn module(&self, item: usize) -> Option<String> {
        let module = self.front.item_modules.get(item)?.as_ref()?;
        Some(module.join("."))
    }
}

impl<'f> Code<'f> {
    fn read(front: &'f FrontendOutput, files: &'f Files, packages: &Packages) -> Self {
        let program = &front.ir;
        let written_items = program.items.iter().take(front.ast.items.len()).enumerate();
        let declared = written_items.flat_map(|(item, it)| {
            let functions = it.functions().iter();
            let functions =
                functions.filter(|func| func.default_method != DefaultMethod::Inherited);
            let functions = functions.filter(|func| func.is_extern || func.is_unsafe);
            functions.map(move |func| (func, item))
        });
        let mut code = Self {
            declared: declared.collect(),
            uses: BTreeMap::new(),
            blocks: Vec::new(),
            texts: Texts {
                front,
                files,
                texts: BTreeMap::new(),
            },
        };
        let (functions, _) = functions_of(front, |_| true);
        for (func, item) in functions {
            let clauses: Vec<&ir::Expr> = program.own_clauses(func).collect();
            code.look_at(packages, item, &written(&func.name), &|visit| {
                clauses.iter().for_each(|clause| visit_expr(clause, visit));
                visit_block(&func.body, visit);
            });
        }
        for (item, it) in program.items.iter().enumerate() {
            if let ir::Item::Struct(it) = it {
                code.look_at(packages, item, &written(&it.name), &|visit| {
                    let defaults = it.fields.iter().filter_map(|it| it.default_value.as_ref());
                    let parts = defaults.chain(&it.invariant);
                    parts.for_each(|part| visit_expr(part, visit));
                });
            }
        }
        code
    }

    /// Finds the uses and the blocks in the expressions of the function or the struct `name`.
    fn look_at(
        &mut self,
        packages: &Packages,
        item: usize,
        name: &str,
        visit: &dyn Fn(&mut dyn FnMut(&ir::Expr)),
    ) {
        let program = &self.texts.front.ir;
        let declared: BTreeMap<SymbolId, &ir::Function> = self
            .declared
            .iter()
            .map(|(func, _)| (func.symbol, *func))
            .collect();
        let is_declared = |symbol| declared.contains_key(&symbol);
        let found = uses_of(program, is_declared, |each| visit(each));
        let mut blocks = Vec::new();
        visit(&mut |expr| {
            if let ExprKind::UnsafeBlock { block } = &expr.kind {
                let uses = uses_of(program, is_declared, |each| visit_block(block, each));
                let names = uses.iter().map(|it| declared[&it.function]);
                let names = names.map(|func| written(&func.name).into_owned());
                blocks.push((expr.span, names.collect::<BTreeSet<_>>()));
            }
        });
        if found.is_empty() && blocks.is_empty() {
            return;
        }
        let module = self.texts.module(item);
        let in_function = key_of(module.as_deref(), name);
        for it in found {
            let (file, line, column, source) = self.texts.place(item, it.span);
            self.uses.entry(it.function).or_default().push(Use {
                in_function: in_function.clone(),
                file,
                line,
                column,
                kind: it.kind,
                source,
            });
        }
        let at = packages.at(module.as_deref());
        for (span, uses) in blocks {
            let (file, line, column, _) = self.texts.place(item, span);
            let block = UnsafeBlock {
                package: packages.all[at].name.clone(),
                in_function: in_function.clone(),
                file,
                line,
                column,
                uses: uses.into_iter().collect(),
            };
            self.blocks.push((at, block));
        }
    }

    /// Adds the code of `std` only to its counts.
    fn add_to(mut self, trust: &mut ProgramTrust, front: &FrontendOutput, packages: &mut Packages) {
        let types = type_texts(&front.ir);
        for (func, item) in std::mem::take(&mut self.declared) {
            let module = self.texts.module(item);
            let at = packages.at(module.as_deref());
            let package = &mut packages.all[at];
            match func.is_extern {
                true => package.c_functions += 1,
                false => package.unsafe_functions += 1,
            }
            if package.role == STD {
                continue;
            }
            let shown = |text: String| shown_in(&text, module.as_deref()).into_owned();
            let requires = func.requires_clauses().into_iter();
            let requires = requires
                .map(|it| self.texts.written(item, it.span))
                .collect();
            let ensures = func.ensures_clauses().into_iter();
            let ensures = ensures
                .map(|it| self.texts.written(item, it.span))
                .collect();
            let mut uses = self.uses.remove(&func.symbol).unwrap_or_default();
            uses.sort_by(|a, b| (&a.file, a.line, a.column).cmp(&(&b.file, b.line, b.column)));
            let (file, line, _, _) = self.texts.place(item, func.span);
            let package = package.name.clone();
            let key = key_of(module.as_deref(), &written(&func.name));
            let abi = func.extern_abi.clone().unwrap_or_default();
            let before = match func.is_extern {
                true => format!("extern \"{abi}\" "),
                false => "unsafe ".to_string(),
            };
            let signature = before + &shown(render_function_signature(func, &types));
            match func.is_extern {
                true => trust.c_functions.push(CFunction {
                    package,
                    key,
                    file,
                    line,
                    abi,
                    signature,
                    effects: func.effects.iter().cloned().map(shown).collect(),
                    requires,
                    ensures,
                    uses,
                }),
                false => trust.unsafe_functions.push(UnsafeFunction {
                    package,
                    key,
                    file,
                    line,
                    signature,
                    uses,
                }),
            }
        }
        for (at, block) in self.blocks {
            packages.all[at].unsafe_blocks += 1;
            if packages.all[at].role != STD {
                trust.unsafe_blocks.push(block);
            }
        }
        // The files of the own package have no package in front of their names.
        let own = trust.package.clone();
        let place = |package: &str, file: &str, line| {
            (package != own, package.to_string(), file.to_string(), line)
        };
        trust
            .c_functions
            .sort_by_key(|it| place(&it.package, &it.file, (it.line, 0)));
        trust
            .unsafe_functions
            .sort_by_key(|it| place(&it.package, &it.file, (it.line, 0)));
        trust
            .unsafe_blocks
            .sort_by_key(|it| place(&it.package, &it.file, (it.line, it.column)));
    }
}

/// How many functions of the runtime the generated code of the program reaches.
fn intrinsics(
    front: &FrontendOutput,
    link: &LinkOptions,
    is_program: bool,
) -> Result<Intrinsics, Vec<Diagnostic>> {
    let (own, _) = crate::checks::functions_with_places(front);
    let own = own.into_iter().map(|(func, _)| func);
    let own = own.filter(|func| !func.is_extern && !func.is_intrinsic);
    let (generic, plain): (Vec<_>, Vec<_>) = own.partition(|func| !func.generics.is_empty());
    let (artifact, with_code) = match is_program {
        true => (ArtifactKind::Exe, BTreeSet::new()),
        // Any function can be the one that another program calls.
        false => (
            ArtifactKind::Lib,
            plain.iter().map(|func| func.symbol).collect(),
        ),
    };
    let lowered = front.lowered_for_analysis(artifact, link, with_code);
    let code = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &front.file,
        CodegenOptions::default(),
    )?;
    let reached: BTreeSet<SymbolId> = code.instances.values().map(|it| it.function).collect();
    let mut module_of: BTreeMap<SymbolId, String> = BTreeMap::new();
    for (item, module) in front.ir.items.iter().zip(&front.item_modules) {
        let module = module.as_ref().map(|module| module.join("."));
        let functions = item.functions().iter().filter(|func| func.is_intrinsic);
        module_of.extend(functions.map(|it| (it.symbol, module.clone().unwrap_or_default())));
    }
    let functions = lowered.items.iter().flat_map(ir::Item::functions);
    let functions: BTreeMap<SymbolId, _> = functions.map(|it| (it.symbol, it)).collect();
    let mut called: BTreeSet<SymbolId> = BTreeSet::new();
    let mut seen = reached.clone();
    let mut next: Vec<SymbolId> = reached.iter().copied().collect();
    while let Some(symbol) = next.pop() {
        let Some(func) = functions.get(&symbol) else {
            continue;
        };
        for found in uses_of(&lowered, |_| true, |each| visit_block(&func.body, each)) {
            if module_of.contains_key(&found.function) {
                called.insert(found.function);
            } else if seen.insert(found.function) && functions.contains_key(&found.function) {
                // The code generator puts the work of a small function of `std`, such as
                // `io.print_int`, in the place of its call, so it has no code of its own.
                next.push(found.function);
            }
        }
    }
    let mut modules: BTreeMap<String, usize> = BTreeMap::new();
    for symbol in called {
        *modules.entry(module_of[&symbol].clone()).or_default() += 1;
    }
    let not_counted = generic.iter().filter(|func| {
        // The contract of a trait method has an empty body.
        let has_code = func.default_method != DefaultMethod::Contract && !func.is_const;
        !is_program && has_code && !reached.contains(&func.symbol)
    });
    let not_counted: BTreeSet<String> = not_counted
        .map(|func| {
            let module = front.ir.items.iter().zip(&front.item_modules);
            let mut of = module.filter(|(it, _)| {
                let mut functions = it.functions().iter();
                functions.any(|it| it.symbol == func.symbol)
            });
            let module = of.next().and_then(|(_, module)| module.as_ref());
            let module = module.map(|module| module.join("."));
            key_of(module.as_deref(), &written(&func.name))
        })
        .collect();
    Ok(Intrinsics {
        modules,
        not_counted: not_counted.into_iter().collect(),
    })
}

/// The report as text. The diagnostics are not in it. The places of other packages are only
/// counted.
pub fn render(report: &Report) -> String {
    let Some(programs) = &report.programs else {
        return "trust: not computed, because the program has errors\n".to_string();
    };
    let mut out = String::new();
    for program in programs {
        write_program(&mut out, program);
    }
    let _ = writeln!(out, "what no report can show: {LIMITS}");
    out
}

fn write_program(out: &mut String, program: &ProgramTrust) {
    let _ = writeln!(out, "trust: {}", program.input);
    let _ = writeln!(out, "C functions: {}", program.c_functions.len());
    for it in &program.c_functions {
        let _ = writeln!(out, "  {}:{}: {}", it.file, it.line, it.signature);
        for (word, clauses) in [("requires", &it.requires), ("ensures", &it.ensures)] {
            for clause in clauses {
                let _ = writeln!(out, "    {word} {clause}");
            }
        }
        if it.requires.is_empty() && it.ensures.is_empty() {
            let _ = writeln!(out, "    no clause: nothing checks its calls");
        }
        write_uses(out, &it.uses);
    }
    let _ = writeln!(out, "unsafe functions: {}", program.unsafe_functions.len());
    for it in &program.unsafe_functions {
        let _ = writeln!(out, "  {}:{}: {}", it.file, it.line, it.signature);
        write_uses(out, &it.uses);
    }
    let _ = writeln!(out, "unsafe blocks: {}", program.unsafe_blocks.len());
    for it in &program.unsafe_blocks {
        let _ = write!(
            out,
            "  {}:{}:{}: in {}",
            it.file, it.line, it.column, it.in_function
        );
        let _ = match it.uses.is_empty() {
            true => writeln!(out),
            false => writeln!(out, ", uses {}", it.uses.join(", ")),
        };
    }
    let _ = writeln!(out, "accepted places: {}", program.accepted.len());
    program.accepted.iter().for_each(|it| write_place(out, it));
    write_checks(out, program);
    write_packages(out, program);
    write_intrinsics(out, &program.intrinsics);
    let _ = match program.tests_left_out {
        0 => Ok(()),
        1 => writeln!(out, "1 test function is not in the report"),
        tests => writeln!(out, "{tests} test functions are not in the report"),
    };
}

fn write_uses(out: &mut String, uses: &[Use]) {
    for it in uses {
        let _ = writeln!(
            out,
            "    {} at {}:{}:{}: `{}` in {}",
            it.kind, it.file, it.line, it.column, it.source, it.in_function
        );
    }
    if uses.is_empty() {
        let _ = writeln!(out, "    not used");
    }
}

fn write_place(out: &mut String, it: &TrustedPlace) {
    let place = &it.place;
    let detail = match place.detail {
        "" => String::new(),
        detail => format!(" ({detail})"),
    };
    let _ = write!(
        out,
        "  {}:{}:{}: {}{detail}: `{}` in {}",
        it.file, place.line, place.column, place.kind, place.source, it.in_function
    );
    let _ = match place.answer {
        "counter" => writeln!(out, ", needs more than 100 years"),
        "proved_with_invariant" => {
            let structs = place.relies_on.join(", ");
            writeln!(out, ", proved only with the invariant of {structs}")
        }
        _ => writeln!(out),
    };
    if let Some(reason) = &place.reason {
        let _ = writeln!(out, "    reason: {reason}");
    }
    for missing in &place.missing {
        let _ = writeln!(out, "    not proved: {missing}");
    }
}

/// The places without a proof: each one of the own package, and a count for the others.
fn write_checks(out: &mut String, program: &ProgramTrust) {
    let own: Vec<_> = program
        .open
        .iter()
        .filter(|it| it.package == program.package)
        .collect();
    let _ = writeln!(out, "checks at run time without a proof: {}", own.len());
    own.into_iter().for_each(|it| write_place(out, it));
    for package in &program.packages {
        if package.role == Role::Program.name() || package.places.is_empty() {
            continue;
        }
        let kinds = Kind::ALL.iter().filter_map(|kind| {
            let counts = package.places.get(kind.name())?;
            Some((kind.name(), *counts))
        });
        let mut all = Counts::default();
        kinds.clone().for_each(|(_, counts)| all.add(counts));
        let _ = writeln!(out, "  {}: {}", package.name, written_counts(all));
        for (kind, counts) in kinds {
            let _ = writeln!(out, "    {kind:<10}{}", written_counts(counts));
        }
        if package.role == Role::Dependency.name() {
            let _ = writeln!(out, "    `--json` lists each of them that has no proof");
        }
    }
}

fn write_packages(out: &mut String, program: &ProgramTrust) {
    let used = program
        .packages
        .iter()
        .filter(|it| it.role == Role::Dependency.name());
    let loose = used.filter(|it| it.panic != Some("deny"));
    let loose: Vec<_> = loose.map(|it| it.name.as_str()).collect();
    let _ = match loose.is_empty() {
        true => writeln!(out, "packages without `panic = \"deny\"`: 0"),
        false => writeln!(
            out,
            "packages without `panic = \"deny\"`: {} ({})",
            loose.len(),
            loose.join(", ")
        ),
    };
    for it in program.packages.iter().filter(|it| it.role == STD) {
        if it.c_functions + it.unsafe_functions + it.unsafe_blocks > 0 {
            let _ = writeln!(
                out,
                "std has {} C functions, {} unsafe functions and {} unsafe blocks",
                it.c_functions, it.unsafe_functions, it.unsafe_blocks
            );
        }
    }
}

fn write_intrinsics(out: &mut String, intrinsics: &Intrinsics) {
    let all: usize = intrinsics.modules.values().sum();
    let _ = writeln!(
        out,
        "functions of the runtime that the program reaches: {all}"
    );
    for (module, count) in &intrinsics.modules {
        let _ = writeln!(out, "  {module}: {count}");
    }
    if !intrinsics.not_counted.is_empty() {
        let names = intrinsics.not_counted.join(", ");
        let _ = writeln!(
            out,
            "  generic functions without code of their own, not in these numbers: {names}"
        );
    }
}
