//! The text of the tests.

use std::collections::BTreeSet;

use super::target::{Item, Target};
use crate::contracts::old::old_values;
use crate::contracts::solver::evaluate::Value;
use crate::contracts::text;
use crate::ir;
use crate::lexer;
use crate::ownership::base_of;
use crate::span::Span;
use crate::type_names::written;

/// The name in a test for what a clause calls `self`.
pub(super) const RECEIVER: &str = "this";

/// A test function without the name of its target.
#[derive(Clone, Default)]
pub(super) struct Test {
    /// Why the test is there.
    pub(super) comment: String,
    /// `accepts_1`.
    pub(super) name: String,
    pub(super) expects_panic: bool,
    /// The parameters of a property: `n: Int, on: Bool`. Another test has none.
    pub(super) params: String,
    pub(super) lines: Vec<String>,
}

/// Where a test has the arguments of its call from.
pub(super) enum Arguments<'a> {
    Values(&'a [Value]),
    /// From its parameters. Those with these names have a type of their own.
    Parameters(BTreeSet<&'a str>),
}

/// Where the tests stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Home {
    /// In a module of their own.
    OwnModule,
    /// In the module of the target.
    TargetModule,
}

impl Target<'_> {
    /// `let name: Type = value;`
    pub(super) fn binding(&self, name: &str, ty: &str, value: &Value, is_mutable: bool) -> String {
        let mutable = if is_mutable { "mut " } else { "" };
        format!("let {mutable}{name}: {ty} = {};", value_text(value))
    }

    /// The name in a test for the value of `param`.
    pub(super) fn owner_name(&self, param: &ir::Param) -> String {
        match param.name.as_str() {
            "self" => RECEIVER.to_string(),
            name if self.is_reference(param.ty) => format!("{name}_value"),
            name => name.to_string(),
        }
    }

    /// The call of `func` with `args`, and the assertions of its `ensures` clauses.
    pub(super) fn call(
        &self,
        func: &ir::Function,
        args: &Arguments,
        home: Home,
        has_assertions: bool,
    ) -> Vec<String> {
        let mut lines = Vec::new();
        let mut names = Vec::new();
        let mut has_receiver = false;
        for (index, param) in func.params.iter().enumerate() {
            let ty = self.program.name_with_id(param.ty, &self.type_args);
            let ty = written(&ty);
            let owner = self.owner_name(param);
            let is_mutable = param.mutable_receiver;
            match args {
                Arguments::Values(values) => {
                    lines.push(self.binding(&owner, &ty, &values[index], is_mutable));
                }
                Arguments::Parameters(own) if own.contains(owner.as_str()) => {
                    lines.push(format!("let {owner}: {ty} = {owner};"));
                }
                Arguments::Parameters(_) if is_mutable => {
                    lines.push(format!("let mut {owner} = {owner};"));
                }
                Arguments::Parameters(_) => {}
            }
            if param.name == "self" {
                has_receiver = true;
                continue;
            }
            if owner != param.name {
                lines.push(format!("let {} = &{owner};", param.name));
            }
            names.push(param.name.as_str());
        }
        let name = written(&func.name);
        let short = name.rsplit("::").next().unwrap_or_default();
        let module = self.module.as_deref().filter(|_| home == Home::OwnModule);
        let module = module.and_then(|module| module.rsplit('.').next());
        let callee = match (has_receiver, module) {
            (true, _) => format!("{RECEIVER}.{short}"),
            (false, Some(module)) if !name.contains("::") => format!("{module}.{name}"),
            (false, _) => name.to_string(),
        };
        let call = format!("{callee}({})", names.join(", "));
        let clauses = func.ensures_clauses();
        // `old(e)` becomes a name for the value of `e` before the call.
        let is_free = |name: &String| func.params.iter().all(|param| param.name != *name);
        let free_names = (1..).map(|number| format!("old_{number}")).filter(is_free);
        let old = clauses.iter().flat_map(|clause| old_values(clause));
        let old = old.zip(free_names).collect::<Vec<_>>();
        if has_assertions {
            lines.extend(old.iter().map(|(old, name)| {
                let value = self.clause(old.value, &[]);
                format!("let {name} = {value};")
            }));
        }
        let names_of_old = old.into_iter().map(|(old, name)| (old.expr, name));
        let names_of_old = names_of_old.collect::<Vec<_>>();
        let returns_unit = self.program.name_with_id(func.ret_type, &self.type_args) == "()";
        lines.push(match clauses.is_empty() || !has_assertions {
            true if returns_unit => format!("{call};"),
            true => format!("let _ = {call};"),
            false => format!("let result = {call};"),
        });
        if has_assertions {
            let clauses = clauses.iter();
            let clauses = clauses.map(|clause| self.clause(clause, &names_of_old));
            lines.extend(clauses.map(|clause| format!("assert({clause});")));
        }
        lines
    }

    /// A clause of the target with the name of the receiver in the test. `names` are the
    /// names of parts of the clause.
    pub(super) fn clause(&self, clause: &ir::Expr, names: &[(&ir::Expr, String)]) -> String {
        if !self.has_text(clause) {
            let mut clause = clause.clone();
            ir::visit_expr_mut(&mut clause, &mut |part| {
                let name = names.iter().find(|(it, _)| it.node == part.node);
                if let Some((_, name)) = name {
                    part.kind = ir::ExprKind::Var(name.clone());
                } else if matches!(&part.kind, ir::ExprKind::Var(name) if name == "self") {
                    part.kind = ir::ExprKind::Var(RECEIVER.to_string());
                }
            });
            return text::expr(&clause);
        }
        let span = clause.span;
        let text = self.text(span);
        let (tokens, _) = lexer::lex(text, "");
        let mut clause = String::new();
        let mut copied = 0;
        for token in tokens {
            let Span { start, end } = token.span;
            let mut parts = names.iter();
            let part = parts.find(|(part, _)| part.span.start == span.start + start);
            let (name, end) = match part {
                Some((part, name)) => (name.as_str(), part.span.end - span.start),
                None if text.get(start..end) == Some("self") => (RECEIVER, end),
                None => continue,
            };
            if start >= copied {
                clause.push_str(&text[copied..start]);
                clause.push_str(name);
                copied = end;
            }
        }
        clause.push_str(&text[copied..]);
        clause
    }

    fn is_reference(&self, ty: ir::TypeId) -> bool {
        let types = &self.front.ir.types;
        let repr = types.iter().find(|it| it.id == ty).map(|it| &it.repr);
        repr.is_some_and(|repr| repr.starts_with("Ref["))
    }

    /// The effects and capabilities of the target.
    fn effects(&self) -> (Vec<String>, Vec<String>) {
        match &self.item {
            Item::Function(func) => (func.effects.clone(), func.capabilities.clone()),
            Item::Struct(_) | Item::Enum(_) => (Vec::new(), Vec::new()),
        }
    }

    /// `effects { .. } capabilities { .. }` for a function with `lines`, which also
    /// has the effects `more`.
    pub(super) fn effect_clauses(&self, lines: &[String], more: &[&str]) -> String {
        let (mut effects, mut capabilities) = self.effects();
        effects.extend(more.iter().map(|it| it.to_string()));
        capabilities.extend(more.iter().map(|it| it.to_string()));
        if has_assertion(lines) {
            effects.push("panic".to_string());
        }
        let clause = |word: &str, mut names: Vec<String>| {
            names = names.iter().map(|name| written(name).to_string()).collect();
            names.sort();
            names.dedup();
            match names.is_empty() {
                true => String::new(),
                false => format!(" {word} {{ {} }}", names.join(", ")),
            }
        };
        clause("effects", effects) + &clause("capabilities", capabilities)
    }

    /// The test functions.
    pub(super) fn functions(&self, strategy: &str, tests: &[Test]) -> String {
        let functions = tests.iter().map(|test| {
            let Test {
                comment,
                name,
                expects_panic,
                params,
                lines,
            } = test;
            let attribute = match (params.is_empty(), expects_panic) {
                (false, _) => "#[property]",
                (true, false) => "#[test]",
                (true, true) => "#[test]\n#[should_panic]",
            };
            format!(
                "// {comment}\n{attribute}\nfn test_{}_{strategy}_{name}({params}) -> (){} {{\n    {}\n}}\n",
                self.label,
                self.effect_clauses(lines, &[]),
                lines.join("\n    ")
            )
        });
        functions.collect::<Vec<_>>().join("\n")
    }

    /// The `module` line and the imports of a file for the target. `lines` are those
    /// of its functions, `values` those that they have, and `type_names` more structs and
    /// enums in them. A clause can need what
    /// the file of the target imports, when it calls a function (`has_file_imports`).
    pub(super) fn header(
        &self,
        name: &str,
        lines: &[&[String]],
        values: &[Value],
        type_names: &[String],
        has_file_imports: bool,
    ) -> String {
        let mut imports = BTreeSet::new();
        let modules = type_names.iter().flat_map(|name| self.other_module(name));
        imports.extend(modules.map(|module| format!("import {module};")));
        imports.extend(self.module.iter().map(|module| format!("import {module};")));
        let mut types = BTreeSet::new();
        for value in values {
            types_in(value, &mut types);
        }
        for ty in types {
            let module = self.other_module(ty);
            imports.extend(module.map(|module| format!("import {module};")));
        }
        if values.iter().any(|value| value_text(value).contains("[]")) {
            imports.insert("import std.vec;".to_string());
        }
        if lines.iter().any(|lines| has_assertion(lines)) {
            imports.insert("import std.testing;".to_string());
        }
        if has_file_imports {
            imports.extend(self.imports.iter().cloned());
        }
        let imports = imports.into_iter().collect::<Vec<_>>().join("\n");
        format!("module generated.testgen.{name};\n\n{imports}\n")
    }
}

fn has_assertion(lines: &[String]) -> bool {
    lines.iter().any(|line| line.starts_with("assert("))
}

/// `value` as a program writes it.
pub(super) fn value_text(value: &Value) -> String {
    let text = value.text().unwrap_or_default();
    written(&text).into_owned()
}

/// The names of the structs and enums in `value`.
fn types_in<'v>(value: &'v Value, types: &mut BTreeSet<&'v str>) {
    match value {
        Value::Struct { ty, fields } => {
            types.insert(base_of(ty));
            for (_, field) in fields {
                types_in(field, types);
            }
        }
        Value::Enum { ty, payload, .. } => {
            types.insert(base_of(ty));
            if let Some(payload) = payload {
                types_in(payload, types);
            }
        }
        _ => {}
    }
}

/// `text` in one line, and not too long.
pub(super) fn short(text: &str) -> String {
    const MAX: usize = 70;
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(MAX) {
        Some((end, _)) => format!("{}..", &text[..end]),
        None => text,
    }
}
