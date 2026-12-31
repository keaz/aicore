//! The function, struct or enum that the tests are for.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail};

use crate::ast;
use crate::contracts::old::visit;
use crate::contracts::solver::program::{Type, TypeArgs, TypedProgram};
use crate::diagnostics::Diagnostic;
use crate::driver::{has_errors, run_frontend, FrontendOutput};
use crate::ir;
use crate::parser;
use crate::span::Span;
use crate::symbol_query::SymbolRecord;
use crate::type_names::written;

pub(super) enum Item<'p> {
    Function(&'p ir::Function),
    Struct(&'p ir::StructDef),
    Enum(&'p ir::EnumDef),
}

pub(super) struct Target<'p> {
    pub(super) front: &'p FrontendOutput,
    pub(super) program: TypedProgram<'p>,
    pub(super) item: Item<'p>,
    /// The file of the target below the project, with its text and its imports.
    pub(super) file: PathBuf,
    pub(super) source: &'p str,
    pub(super) imports: Vec<String>,
    pub(super) module: Option<String>,
    /// The name of the target for the names of its tests: `account_withdraw`.
    pub(super) label: String,
    /// The type parameters. Each one is `Int`.
    pub(super) type_args: TypeArgs,
    pub(super) seed: u64,
    /// The parts of the clauses that a method has from its trait. The text of the file at
    /// their places is another one: the trait can be in another file, or have other names
    /// for the parameters.
    inherited: BTreeSet<ir::NodeId>,
}

/// Checks the file of the target `symbol`.
pub(super) fn load(symbol: &SymbolRecord) -> anyhow::Result<FrontendOutput> {
    let file = &symbol.location.file;
    let front = run_frontend(Path::new(file))?;
    if has_errors(&front.diagnostics) {
        let error = error_text(&front.diagnostics);
        bail!("the program has errors, and `liyana testgen` needs one that passes `liyana check {file}`: {error}");
    }
    Ok(front)
}

/// The first error, with its place.
pub(crate) fn error_text(diagnostics: &[Diagnostic]) -> String {
    let error = diagnostics.iter().find(|it| it.is_error());
    error.map_or_else(String::new, |error| {
        format!("{}: {}", error.code, error.message)
    })
}

impl<'p> Target<'p> {
    pub(super) fn new(
        front: &'p FrontendOutput,
        source: &'p str,
        symbol: &SymbolRecord,
        project: &Path,
        seed: u64,
    ) -> anyhow::Result<Self> {
        let span = Span::new(symbol.location.span_start, symbol.location.span_end);
        let (item, generics) = find(front, symbol, span)
            .ok_or_else(|| anyhow!("cannot find `{}` in the checked program", symbol.name))?;
        let int = |param: &ir::GenericParam| (param.name.clone(), "Int".to_string());
        let label = match &item {
            Item::Function(func) => written(&func.name).replace("::", "_"),
            Item::Struct(_) | Item::Enum(_) => symbol.name.clone(),
        };
        let mut inherited = BTreeSet::new();
        if let Item::Function(func) = item {
            let own = front.ir.own_clauses(func).map(|clause| clause.node);
            let own = own.collect::<BTreeSet<_>>();
            let clauses = func.requires.iter().chain(func.ensures_clauses());
            for clause in clauses.filter(|clause| !own.contains(&clause.node)) {
                visit(clause, &mut |part| {
                    inherited.insert(part.node);
                });
            }
        }
        let file = Path::new(&symbol.location.file);
        let project = project.canonicalize().unwrap_or_else(|_| project.into());
        let (parsed, _) = parser::parse(source, &symbol.location.file);
        let imports = parsed.map_or(Vec::new(), |program: ast::Program| program.imports);
        let imports = imports.iter();
        let imports = imports.map(|import| text_at(source, import.span).trim_end_matches(';'));
        Ok(Self {
            front,
            program: TypedProgram::new(&front.ir, &front.typecheck),
            item,
            file: file.strip_prefix(&project).unwrap_or(file).to_path_buf(),
            source,
            imports: imports.map(|import| format!("{import};")).collect(),
            module: symbol.module.clone(),
            label: super::sanitize_identifier(&label),
            type_args: generics.iter().map(int).collect(),
            seed,
            inherited,
        })
    }

    /// The type of the struct or enum `name`, with `Int` for each parameter.
    pub(super) fn own_type(&self, name: &str) -> (String, Type) {
        let name = match self.type_args.len() {
            0 => name.to_string(),
            count => format!("{name}[{}]", vec!["Int"; count].join(", ")),
        };
        let ty = self.program.type_named(&name, &TypeArgs::new());
        (written(&name).into_owned(), ty)
    }

    /// Whether the file has the text of `expr`, a part of the target.
    pub(super) fn has_text(&self, expr: &ir::Expr) -> bool {
        !self.inherited.contains(&expr.node)
    }

    /// The text of a part of the file.
    pub(super) fn text(&self, span: Span) -> &'p str {
        text_at(self.source, span)
    }

    /// The module of the struct or enum `name`, when it is another one than that of
    /// the target.
    pub(super) fn other_module(&self, name: &str) -> Option<String> {
        let items = self.front.ir.items.iter().zip(&self.front.item_modules);
        let mut modules = items.filter_map(|(item, module)| {
            let declared = match item {
                ir::Item::Struct(def) => &def.name,
                ir::Item::Enum(def) => &def.name,
                _ => return None,
            };
            (declared == name).then(|| module.as_ref().map(|module| module.join(".")))
        });
        let module = modules.next()??;
        (Some(&module) != self.module.as_ref()).then_some(module)
    }
}

fn find<'p>(
    front: &'p FrontendOutput,
    symbol: &SymbolRecord,
    span: Span,
) -> Option<(Item<'p>, &'p [ir::GenericParam])> {
    let is_function = |func: &&ir::Function| {
        let name = written(&func.name);
        func.span == span && name.rsplit("::").next() == Some(symbol.name.as_str())
    };
    front.package_items().find_map(|(index, module)| {
        if module != symbol.module {
            return None;
        }
        match front.ir.items.get(index)? {
            ir::Item::Function(func) => {
                let func = Some(func).filter(is_function)?;
                Some((Item::Function(func), func.generics.as_slice()))
            }
            ir::Item::Impl(def) => {
                let func = def.methods.iter().find(is_function)?;
                Some((Item::Function(func), func.generics.as_slice()))
            }
            ir::Item::Struct(def) if def.span == span => Some((Item::Struct(def), &def.generics)),
            ir::Item::Enum(def) if def.span == span => Some((Item::Enum(def), &def.generics)),
            _ => None,
        }
    })
}

fn text_at(source: &str, span: Span) -> &str {
    source.get(span.start..span.end).unwrap_or_default()
}
