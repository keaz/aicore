//! Tests of a spec that call the function of the project.
//!
//! The file of the tests is a module of its own that imports the project. The front end
//! checks it before anybody gets it. When the values of the self-contained tests do not
//! fulfill the `requires` clause for certain, `liyana testgen` looks for others.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail};

use super::arguments::{self, Cases, Refused};
use super::{
    cases_of_bounds, render_tests, render_type_expr, sanitize_identifier, synthesize_fn_options,
    Binding, Dependencies, OverrideMap, ParsedSpec, TypeIndex,
};
use crate::ast;
use crate::driver::{run_frontend_on_text, FrontendOptions, FrontendOutput, Tests};
use crate::formatter::format_source;
use crate::scaffold;
use crate::testgen::{contract_arguments, error_text, ContractArguments};

/// A function of the project with its file.
#[derive(Debug, Clone)]
pub(super) struct ProjectFunction {
    /// The file below the project.
    pub(super) file: PathBuf,
    pub(super) module: Option<String>,
    /// The `import` lines of the file.
    pub(super) imports: Vec<String>,
    pub(super) function: ast::Function,
}

/// The function that the spec is for. `Ok(None)` when the project does not have it, and an
/// error when it is not clear which one it is.
pub(super) fn function_of<'i>(
    spec: &ast::Function,
    type_index: &'i TypeIndex,
) -> anyhow::Result<Option<&'i ProjectFunction>> {
    let Some(found) = type_index.functions.get(&spec.name) else {
        return Ok(None);
    };
    if let [one] = found.as_slice() {
        return Ok(Some(one));
    }
    let signature = |function: &ast::Function| {
        let params = function.params.iter().map(|it| &it.ty);
        let types = params.chain([&function.ret_type]);
        types.map(render_type_expr).collect::<Vec<_>>()
    };
    let wanted = signature(spec);
    let mut same = found.iter().filter(|it| signature(&it.function) == wanted);
    match (same.next(), same.next()) {
        (Some(one), None) => Ok(Some(one)),
        _ => {
            let files = found.iter().map(|it| it.file.display().to_string());
            bail!(
                "several files have a function `{}`: {}",
                spec.name,
                files.collect::<Vec<_>>().join(", ")
            )
        }
    }
}

/// What the tests need of the self-contained ones.
pub(super) struct Known<'k> {
    pub(super) dependencies: &'k Dependencies,
    /// The values that fulfill the bounds in `requires`.
    pub(super) positive: &'k OverrideMap,
    /// Whether they fulfill all of `requires`.
    pub(super) fulfills_requires: bool,
    /// A body for a function with the signature of the spec.
    pub(super) body: &'k str,
}

/// The file with the tests that call `target`, and notes about the clauses that they do not
/// break. The error says why there is no such file.
pub(super) fn tests(
    spec: &ParsedSpec,
    type_index: &TypeIndex,
    target: &ProjectFunction,
    known: &Known,
    project_root: &Path,
) -> anyhow::Result<(String, Vec<String>)> {
    let function = &target.function;
    let Some(module) = &target.module else {
        bail!("{} has no `module` line", target.file.display());
    };
    if function.is_async || function.is_unsafe || !function.generics.is_empty() {
        bail!("it is `async`, `unsafe` or generic there");
    }
    let known_cases = match known.fulfills_requires {
        true => Some(cases_of_bounds(
            spec,
            type_index,
            known.dependencies,
            known.positive,
        )?),
        false => None,
    };
    let mut tested = spec.clone();
    tested.function.effects = function.effects.clone();
    tested.function.capabilities = function.capabilities.clone();

    // The error with the imports of the file is the better one: fewer names are unknown.
    let mut last_error = anyhow!("there is no test");
    for has_file_imports in [false, true] {
        let header = header(spec, type_index, target, known, module, has_file_imports);
        let attempt = || {
            let search = || searched_cases(spec, type_index, known, &header, project_root);
            let cases = match &known_cases {
                Some(cases) => cases.clone(),
                None => search()?,
            };
            let cases = match (&known_cases, arguments::notes(spec, &cases).is_empty()) {
                // The other search also knows the enums and runs the functions of the project.
                (Some(_), false) => match search() {
                    Ok(searched) => cases.completed(searched),
                    Err(_) => cases,
                },
                _ => cases,
            };
            let callee = format!("{module}.{}", function.name);
            let tests = render_tests(&tested, &callee, &cases, true);
            let content = format!("{header}\n{}\n", tests.join("\n\n"));
            let content = format_source(&content, "tests")
                .map_err(|error| anyhow!("cannot format the generated tests: {error}"))?;
            check(project_root, &content)?;
            anyhow::Ok((content, arguments::notes(spec, &cases)))
        };
        match attempt() {
            Ok(tests) => return Ok(tests),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

fn header(
    spec: &ParsedSpec,
    type_index: &TypeIndex,
    target: &ProjectFunction,
    known: &Known,
    module: &str,
    has_file_imports: bool,
) -> String {
    let types = known.dependencies.types.iter();
    let modules = types.filter_map(|name| type_index.modules.get(name));
    let mut imports: BTreeSet<_> = modules.map(|it| format!("import {it};")).collect();
    imports.insert(format!("import {module};"));
    let of_std = known.dependencies.modules.iter();
    imports.extend(of_std.map(|it| format!("import {it};")));
    if spec.raw_ensures.is_some() {
        imports.insert("import std.testing;".to_string());
    }
    if has_file_imports {
        imports.extend(target.imports.iter().cloned());
    }
    let imports = imports.into_iter().collect::<Vec<_>>().join("\n");
    format!("{}\n{imports}\n", module_line(&spec.function.name))
}

/// The module of the tests for the function `name`. The type index leaves such files out.
pub(super) fn module_line(name: &str) -> String {
    let name = sanitize_identifier(name);
    format!("module generated.synthesize.{name}_spec_tests;\n")
}

fn check(project_root: &Path, source: &str) -> anyhow::Result<FrontendOutput> {
    // The file does not have to exist: its folder says what it can import.
    let file = project_root.join("synthesize.liy");
    let front = run_frontend_on_text(&file, source, FrontendOptions::default(), Tests::Checked)?;
    match front.diagnostics.iter().any(|it| it.is_error()) {
        true => {
            let error = error_text(&front.diagnostics);
            let is_hidden = error.starts_with("E2102");
            let help = if is_hidden {
                ". Make it `pub(crate)`"
            } else {
                ""
            };
            bail!("{error}{help}")
        }
        false => Ok(front),
    }
}

/// The values that `liyana testgen` finds for a function with the `requires` clause of the spec.
/// The functions of the project count there.
fn searched_cases(
    spec: &ParsedSpec,
    type_index: &TypeIndex,
    known: &Known,
    header: &str,
    project_root: &Path,
) -> anyhow::Result<Cases> {
    let mut options = synthesize_fn_options(spec);
    options.name = format!("synthesized_{}", options.name);
    options.ensures = None;
    let probe = scaffold::scaffold_function_with_body(&options, known.body);
    let front = check(project_root, &format!("{header}\n{}", probe.content))?;
    let ContractArguments {
        accepted,
        edges,
        refused,
    } = contract_arguments(&front, &options.name)?;
    let bindings = |values: Vec<String>| {
        let params = options.params.iter().zip(values);
        let bindings = params.map(|(param, value)| Binding {
            name: param.name.clone(),
            ty: param.ty.clone(),
            value,
        });
        bindings.collect::<Vec<_>>()
    };
    let Some(accepted) = accepted else {
        bail!("`liyana testgen` finds no arguments that fulfill its `requires` clause");
    };
    let labels = arguments::labels(spec, type_index);
    let label = |part: usize| labels.get(part).cloned().unwrap_or_default();
    let edges = edges.into_iter();
    let edges = edges.map(|(part, values)| (label(part), bindings(values)));
    let refused = refused.into_iter().map(|(part, values)| Refused {
        part,
        label: label(part),
        bindings: bindings(values),
        is_call: true,
    });
    Ok(Cases {
        accepted: bindings(accepted),
        edges: edges.collect(),
        refused: refused.collect(),
    })
}
