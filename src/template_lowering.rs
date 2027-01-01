//! Rewrite interpolations in the IR owned by the code generator. The frontend
//! keeps its checked IR. A borrowing client with no templates needs no copy.

use std::borrow::Cow;

use crate::ir;
use crate::span::Span;

/// The owned result for clients that retain the input.
pub fn lower_template_literals(program: &ir::Program) -> ir::Program {
    lower_for_codegen(Cow::Borrowed(program)).into_owned()
}

pub(crate) fn lower_for_codegen(mut program: Cow<'_, ir::Program>) -> Cow<'_, ir::Program> {
    let sites = Sites::in_program(&program);
    if sites.targets.is_empty() {
        return program;
    }
    let items = &mut program.to_mut().items;
    let mut lowerer = TemplateLowerer {
        next_node: sites.highest + 1,
    };
    for target in sites.targets {
        match target {
            Target::Function(item, method) => {
                let func = &mut items[item].functions_mut()[method];
                for clause in func.requires.iter_mut().chain(&mut func.ensures) {
                    ir::visit_expr_mut_postorder(clause, &mut |e| lowerer.lower_expr(e));
                }
                ir::visit_block_mut_postorder(&mut func.body, &mut |e| lowerer.lower_expr(e));
            }
            Target::Struct(item) => {
                if let ir::Item::Struct(def) = &mut items[item] {
                    let defaults = def.fields.iter_mut().flat_map(|f| &mut f.default_value);
                    for expr in def.invariant.iter_mut().chain(defaults) {
                        ir::visit_expr_mut_postorder(expr, &mut |e| lowerer.lower_expr(e));
                    }
                }
            }
        }
    }
    program
}

/// Positions in the unchanged item and method lists, in source order.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    Function(usize, usize),
    Struct(usize),
}

#[derive(Default)]
struct Sites {
    highest: u32,
    templates: usize,
    targets: Vec<Target>,
    #[cfg(test)]
    scanned: usize,
}

impl Sites {
    /// Use the node-ID scan to also identify bodies with templates. Block nodes
    /// participate in the ID space even when the block has no expressions.
    fn in_program(program: &ir::Program) -> Self {
        let mut sites = Self::default();
        for (item_index, item) in program.items.iter().enumerate() {
            for (method, func) in item.functions().iter().enumerate() {
                let before = sites.templates;
                for expr in func.requires.iter().chain(&func.ensures) {
                    crate::ownership::visit_expr(expr, &mut |e| sites.expression(e));
                }
                sites.node(func.body.node);
                crate::ownership::visit_block(&func.body, &mut |e| sites.expression(e));
                if sites.templates != before {
                    sites.targets.push(Target::Function(item_index, method));
                }
            }
            if let ir::Item::Struct(def) = item {
                let before = sites.templates;
                let defaults = def.fields.iter().flat_map(|f| &f.default_value);
                for expr in def.invariant.iter().chain(defaults) {
                    crate::ownership::visit_expr(expr, &mut |e| sites.expression(e));
                }
                if sites.templates != before {
                    sites.targets.push(Target::Struct(item_index));
                }
            }
        }
        sites
    }

    fn node(&mut self, node: ir::NodeId) {
        self.highest = self.highest.max(node.allocation_id());
        #[cfg(test)]
        {
            self.scanned += 1;
        }
    }

    fn expression(&mut self, expr: &ir::Expr) {
        self.node(expr.node);
        match &expr.kind {
            ir::ExprKind::TemplateLiteral { .. } => self.templates += 1,
            ir::ExprKind::If {
                then_block,
                else_block,
                ..
            } => {
                self.node(then_block.node);
                self.node(else_block.node);
            }
            ir::ExprKind::Closure { body, .. }
            | ir::ExprKind::Loop { body, .. }
            | ir::ExprKind::While { body, .. }
            | ir::ExprKind::UnsafeBlock { block: body }
            | ir::ExprKind::Block { block: body } => self.node(body.node),
            _ => {}
        }
    }
}

struct TemplateLowerer {
    next_node: u32,
}

impl TemplateLowerer {
    fn fresh_node(&mut self) -> ir::NodeId {
        let out = ir::NodeId(self.next_node);
        self.next_node += 1;
        out
    }

    /// The visitor lowers arguments first. New nodes in a nested template
    /// therefore still precede its enclosing format string and callee.
    fn lower_expr(&mut self, expr: &mut ir::Expr) {
        if let ir::ExprKind::TemplateLiteral { template, args } = &mut expr.kind {
            *expr =
                self.lower_template_literal(expr.node, expr.span, template, std::mem::take(args));
        }
    }

    fn lower_template_literal(
        &mut self,
        root_node: ir::NodeId,
        span: Span,
        template: &str,
        lowered_args: Vec<ir::Expr>,
    ) -> ir::Expr {
        let texts = crate::ast::template_texts(template);
        if lowered_args.is_empty() {
            return ir::Expr {
                node: root_node,
                kind: ir::ExprKind::String(texts.concat()),
                span,
            };
        }

        // The runtime takes every `{N}` for a placeholder. A literal `{` that
        // could begin one goes to it as one more argument, `"{"`.
        let mut has_brace_arg = false;
        let brace_placeholder = format!("{{{}}}", lowered_args.len());
        let mut format = String::new();
        for (idx, text) in texts.iter().enumerate() {
            let mut chars = text.chars().peekable();
            while let Some(ch) = chars.next() {
                if ch == '{' && chars.peek().is_some_and(char::is_ascii_digit) {
                    has_brace_arg = true;
                    format.push_str(&brace_placeholder);
                } else {
                    format.push(ch);
                }
            }
            if idx < lowered_args.len() {
                format.push_str(&format!("{{{idx}}}"));
            }
        }

        // `$template_format(template, arg0, arg1, ...)`: code generation
        // formats it without any std declaration, so an f-string builds
        // whatever the file imports (#507).
        let template_arg = ir::Expr {
            node: self.fresh_node(),
            kind: ir::ExprKind::String(format),
            span,
        };
        let mut call_args = Vec::with_capacity(lowered_args.len() + 2);
        call_args.push(template_arg);
        call_args.extend(lowered_args);
        if has_brace_arg {
            call_args.push(ir::Expr {
                node: self.fresh_node(),
                kind: ir::ExprKind::String("{".to_string()),
                span,
            });
        }
        self.make_call(
            root_node,
            crate::ast::TEMPLATE_FORMAT_BUILTIN,
            call_args,
            span,
        )
    }

    fn make_call(
        &mut self,
        node: ir::NodeId,
        callee_name: &str,
        args: Vec<ir::Expr>,
        span: Span,
    ) -> ir::Expr {
        ir::Expr {
            node,
            kind: ir::ExprKind::Call {
                is_path: false,
                callee: Box::new(self.make_var(callee_name, span)),
                args,
                arg_names: Vec::new(),
                type_args: Vec::new(),
                symbol: None,
            },
            span,
        }
    }

    fn make_var(&mut self, name: &str, span: Span) -> ir::Expr {
        ir::Expr {
            node: self.fresh_node(),
            kind: ir::ExprKind::Var(name.to_string()),
            span,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{lower_for_codegen, lower_template_literals, Sites, Target};
    use crate::ir;
    use crate::ir_builder::build;
    use crate::parser::parse;
    use std::borrow::Cow;

    fn parse_ir(source: &str) -> ir::Program {
        let (program, diagnostics) = parse(source, "template_lowering_test.liy");
        assert!(
            diagnostics.is_empty(),
            "parse diagnostics: {diagnostics:#?}"
        );
        build(&program.expect("program"))
    }

    #[test]
    fn unchanged_inputs_can_stay_borrowed() {
        let program = parse_ir("fn id[T](x: T) -> T { x }");
        let lowered = lower_for_codegen(Cow::Borrowed(&program));
        assert!(matches!(lowered, Cow::Borrowed(_)));
        assert!(std::ptr::eq(&*lowered, &program));
    }

    #[test]
    fn only_the_functions_with_templates_are_rewritten_in_place() {
        crate::driver::run_on_compiler_stack("template-sites", || {
            for contracts in ["", " requires x >= 0 ensures result > 0"] {
                for interval in [None, Some(40), Some(1)] {
                    let mut source = String::new();
                    for i in 0..160 {
                        let text = if interval.is_some_and(|n| i % n == 0) {
                            r#"f"v={x}""#
                        } else {
                            r#""value""#
                        };
                        source.push_str(&format!(
                            "fn op{i}(x: Int) -> Int{contracts} {{ let label = {text}; x + 1 }}\n"
                        ));
                    }
                    source.push_str("fn main() -> Int { let value = 0; value }");
                    let checked = parse_ir(&source);
                    let program = crate::contracts::lower_runtime_asserts(&checked);
                    let sites = Sites::in_program(&program);
                    let expected = interval.map_or(0, |n| 160 / n);
                    assert_eq!(sites.templates, expected);
                    assert_eq!(sites.targets.len(), expected);
                    eprintln!(
                        "contracts={} templates={} functions={} scanned={}",
                        !contracts.is_empty(),
                        sites.templates,
                        sites.targets.len(),
                        sites.scanned
                    );
                    let items = program.items.as_ptr();
                    let stmts = program.items[160].functions()[0].body.stmts.as_ptr();
                    let result = lower_for_codegen(Cow::Owned(program));
                    assert_eq!(result.items.as_ptr(), items);
                    assert_eq!(result.items[160].functions()[0].body.stmts.as_ptr(), stmts);
                    let after = Sites::in_program(&result);
                    assert!(after.targets.is_empty());
                    // Each interpolation adds just the callee and format literal.
                    assert_eq!(after.scanned, sites.scanned + 2 * expected);
                }
            }
        })
        .expect("compiler stack");
    }

    #[test]
    fn lower_nested_arguments_before_the_outer_format_and_callee() {
        let mut program = parse_ir(r#"fn label(x: String) -> String { f"outer {f"inner {x}"}" }"#);
        let body = &mut program.items[0].functions_mut()[0].body;
        body.node = ir::NodeId(10000);
        let outer = body.tail.as_mut().expect("outer");
        outer.node = ir::NodeId(u32::MAX);
        let span = outer.span;
        let original = serde_json::to_vec(&program).unwrap();
        let lowered = lower_for_codegen(Cow::Borrowed(&program));
        assert!(matches!(lowered, Cow::Owned(_)));
        assert_eq!(original, serde_json::to_vec(&program).unwrap());
        let tail = lowered.items[0].functions()[0].body.tail.as_ref().unwrap();
        assert_eq!(tail.node, ir::NodeId(u32::MAX));
        assert_eq!(tail.span, span);
        let ir::ExprKind::Call { callee, args, .. } = &tail.kind else {
            panic!("outer format");
        };
        assert_eq!(args[0].node, ir::NodeId(10003));
        assert_eq!(callee.node, ir::NodeId(10004));
        let ir::ExprKind::Call { callee, args, .. } = &args[1].kind else {
            panic!("inner format");
        };
        assert_eq!(args[0].node, ir::NodeId(10001));
        assert_eq!(callee.node, ir::NodeId(10002));
    }

    #[test]
    fn collect_templates_in_fields_invariants_and_method_contracts() {
        let program = parse_ir(
            r#"
struct Label { text: String = f"label {1}" } invariant f"{text}" != ""
impl Label {
    fn unchanged(self: Label) -> String { self.text }
    fn render(self: Label) -> String requires f"{self.text}" != "" ensures f"{result}" != "" {
        f"{self.text}"
    }
}
"#,
        );
        let sites = Sites::in_program(&program);
        assert_eq!(sites.templates, 5);
        assert_eq!(sites.targets, [Target::Struct(0), Target::Function(1, 1)]);
        let result = lower_for_codegen(Cow::Owned(program));
        assert_eq!(Sites::in_program(&result).templates, 0);
    }

    #[test]
    fn lowers_template_literal_to_template_format_builtin() {
        let src = r#"
fn main(name: String) -> String {
    f"Hello, {name} {name}"
}
"#;
        let ir = parse_ir(src);
        let lowered = lower_template_literals(&ir);
        let ir::Item::Function(function) = &lowered.items[0] else {
            panic!("expected function item");
        };
        let tail = function.body.tail.as_ref().expect("tail expression");
        let ir::ExprKind::Call { callee, args, .. } = &tail.kind else {
            panic!("expected lowered format call");
        };
        assert!(matches!(
            callee.kind,
            ir::ExprKind::Var(ref name) if name == crate::ast::TEMPLATE_FORMAT_BUILTIN
        ));
        // The template, then one argument per interpolation, in order. No
        // std intrinsic (`aic_string_format_intrinsic`, `aic_vec_*`) is
        // referenced, so code generation does not depend on loaded modules.
        assert_eq!(args.len(), 3);
        assert!(matches!(
            args[0].kind,
            ir::ExprKind::String(ref template) if template == "Hello, {0} {1}"
        ));
        for arg in &args[1..] {
            assert!(matches!(arg.kind, ir::ExprKind::Var(ref name) if name == "name"));
        }
        // The call keeps the template literal's node, so the checker's type
        // facts about that expression still apply to it.
        let ir::Item::Function(original) = &ir.items[0] else {
            panic!("expected function item");
        };
        let original_tail = original.body.tail.as_ref().expect("tail expression");
        assert_eq!(tail.node, original_tail.node);
    }

    #[test]
    fn literal_braces_do_not_become_placeholders() {
        let ir = parse_ir(r#"fn main(a: String) -> String { f"{{0}}{{x}}-{a}" }"#);
        let ir::Item::Function(function) = &ir.items[0] else {
            panic!("expected function item");
        };
        let tail = function.body.tail.as_ref().expect("tail expression");
        let ir::ExprKind::TemplateLiteral { template, .. } = &tail.kind else {
            panic!("expected template literal");
        };
        assert_eq!(template, "{{0}}{{x}}-{0}");
        assert_eq!(crate::ast::template_texts(template), ["{0}{x}-", ""]);

        let lowered = lower_template_literals(&ir);
        let ir::Item::Function(function) = &lowered.items[0] else {
            panic!("expected function item");
        };
        let tail = function.body.tail.as_ref().expect("tail expression");
        let ir::ExprKind::Call { args, .. } = &tail.kind else {
            panic!("expected lowered format call");
        };
        let text = |expr: &ir::Expr| match &expr.kind {
            ir::ExprKind::String(text) => text.clone(),
            other => format!("{other:?}"),
        };
        assert_eq!(args.len(), 3);
        assert_eq!(text(&args[0]), "{1}0}{x}-{0}");
        assert_eq!(text(&args[2]), "{");
    }

    #[test]
    fn lowers_template_literals_in_let_initializers_and_closures() {
        let src = r#"
fn main(a: String) -> String {
    let g = f"[{a}]";
    let wrap = |x: String| -> String { let w = f"<{x}>"; w };
    wrap(g)
}
"#;
        let ir = parse_ir(src);
        let lowered = lower_template_literals(&ir);
        let ir::Item::Function(function) = &lowered.items[0] else {
            panic!("expected function item");
        };
        let let_init = |stmt: &ir::Stmt| -> ir::Expr {
            let ir::Stmt::Let { expr, .. } = stmt else {
                panic!("expected let statement");
            };
            expr.clone()
        };
        let template_of = |expr: &ir::Expr| -> String {
            let ir::ExprKind::Call { callee, args, .. } = &expr.kind else {
                panic!("expected lowered format call, got {:?}", expr.kind);
            };
            assert!(matches!(
                callee.kind,
                ir::ExprKind::Var(ref name) if name == crate::ast::TEMPLATE_FORMAT_BUILTIN
            ));
            assert_eq!(args.len(), 2);
            let ir::ExprKind::String(template) = &args[0].kind else {
                panic!("expected template string");
            };
            template.clone()
        };
        assert_eq!(template_of(&let_init(&function.body.stmts[0])), "[{0}]");
        let closure = let_init(&function.body.stmts[1]);
        let ir::ExprKind::Closure { body, .. } = &closure.kind else {
            panic!("expected closure");
        };
        assert_eq!(template_of(&let_init(&body.stmts[0])), "<{0}>");
    }

    #[test]
    fn lowering_removes_template_literal_nodes() {
        let src = r#"
fn main(name: String) -> String {
    f"hello {name}"
}
"#;
        let ir = parse_ir(src);
        let lowered = lower_template_literals(&ir);
        let ir::Item::Function(function) = &lowered.items[0] else {
            panic!("expected function item");
        };
        let tail = function.body.tail.as_ref().expect("tail expression");
        assert!(
            !contains_template_literal(tail),
            "lowered expression tree must not keep template literal nodes"
        );
    }

    fn contains_template_literal(expr: &ir::Expr) -> bool {
        match &expr.kind {
            ir::ExprKind::TemplateLiteral { .. } => true,
            ir::ExprKind::Call { callee, args, .. } => {
                contains_template_literal(callee) || args.iter().any(contains_template_literal)
            }
            ir::ExprKind::Closure { body, .. } => body
                .tail
                .as_ref()
                .map(|tail| contains_template_literal(tail))
                .unwrap_or(false),
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                contains_template_literal(cond)
                    || then_block
                        .tail
                        .as_ref()
                        .map(|tail| contains_template_literal(tail))
                        .unwrap_or(false)
                    || else_block
                        .tail
                        .as_ref()
                        .map(|tail| contains_template_literal(tail))
                        .unwrap_or(false)
            }
            ir::ExprKind::Match { expr, arms } => {
                contains_template_literal(expr)
                    || arms.iter().any(|arm| contains_template_literal(&arm.body))
            }
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                contains_template_literal(lhs) || contains_template_literal(rhs)
            }
            ir::ExprKind::Unary { expr, .. }
            | ir::ExprKind::Borrow { expr, .. }
            | ir::ExprKind::Await { expr }
            | ir::ExprKind::Try { expr }
            | ir::ExprKind::FieldAccess { base: expr, .. } => contains_template_literal(expr),
            ir::ExprKind::StructInit { fields, .. } => fields
                .iter()
                .any(|(_, value, _)| contains_template_literal(value)),
            ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit
            | ir::ExprKind::Var(_)
            | ir::ExprKind::While { .. }
            | ir::ExprKind::Loop { .. }
            | ir::ExprKind::Break { .. }
            | ir::ExprKind::Return { .. }
            | ir::ExprKind::Continue { .. }
            | ir::ExprKind::UnsafeBlock { .. }
            | ir::ExprKind::Block { .. } => false,
        }
    }
}
