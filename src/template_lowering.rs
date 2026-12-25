use crate::ir;
use crate::span::Span;

pub fn lower_template_literals(program: &ir::Program) -> ir::Program {
    let mut lowerer = TemplateLowerer::new(program);
    lowerer.lower_program(program)
}

struct TemplateLowerer {
    next_node: u32,
}

impl TemplateLowerer {
    fn new(program: &ir::Program) -> Self {
        Self {
            next_node: max_node(program) + 1,
        }
    }

    fn fresh_node(&mut self) -> ir::NodeId {
        let out = ir::NodeId(self.next_node);
        self.next_node += 1;
        out
    }

    fn lower_program(&mut self, program: &ir::Program) -> ir::Program {
        let mut lowered = program.clone();
        lowered.items = program
            .items
            .iter()
            .map(|item| self.lower_item(item))
            .collect();
        lowered
    }

    fn lower_item(&mut self, item: &ir::Item) -> ir::Item {
        match item {
            ir::Item::Function(func) => ir::Item::Function(self.lower_function(func)),
            ir::Item::Struct(def) => {
                let mut lowered = def.clone();
                lowered.invariant = def.invariant.as_ref().map(|expr| self.lower_expr(expr));
                lowered.fields = def
                    .fields
                    .iter()
                    .map(|field| {
                        let mut lowered_field = field.clone();
                        lowered_field.default_value = field
                            .default_value
                            .as_ref()
                            .map(|expr| self.lower_expr(expr));
                        lowered_field
                    })
                    .collect();
                ir::Item::Struct(lowered)
            }
            ir::Item::Enum(def) => ir::Item::Enum(def.clone()),
            ir::Item::Trait(def) => {
                let mut lowered = def.clone();
                lowered.methods = def
                    .methods
                    .iter()
                    .map(|method| self.lower_function(method))
                    .collect();
                ir::Item::Trait(lowered)
            }
            ir::Item::Impl(def) => {
                let mut lowered = def.clone();
                lowered.methods = def
                    .methods
                    .iter()
                    .map(|method| self.lower_function(method))
                    .collect();
                ir::Item::Impl(lowered)
            }
            ir::Item::Effect(def) => ir::Item::Effect(def.clone()),
        }
    }

    fn lower_function(&mut self, func: &ir::Function) -> ir::Function {
        let mut lowered = func.clone();
        lowered.requires = func.requires.as_ref().map(|expr| self.lower_expr(expr));
        lowered.ensures = func.ensures.as_ref().map(|expr| self.lower_expr(expr));
        lowered.body = self.lower_block(&func.body);
        lowered
    }

    fn lower_block(&mut self, block: &ir::Block) -> ir::Block {
        ir::Block {
            node: block.node,
            stmts: block
                .stmts
                .iter()
                .map(|stmt| self.lower_stmt(stmt))
                .collect(),
            tail: block
                .tail
                .as_ref()
                .map(|expr| Box::new(self.lower_expr(expr))),
            span: block.span,
        }
    }

    fn lower_stmt(&mut self, stmt: &ir::Stmt) -> ir::Stmt {
        match stmt {
            ir::Stmt::Let {
                symbol,
                name,
                mutable,
                ty,
                pattern,
                expr,
                span,
            } => ir::Stmt::Let {
                symbol: *symbol,
                name: name.clone(),
                mutable: *mutable,
                ty: *ty,
                pattern: pattern.clone(),
                expr: self.lower_expr(expr),
                span: *span,
            },
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                span,
            } => ir::Stmt::Assign {
                target: target.clone(),
                path: path.clone(),
                op: *op,
                expr: self.lower_expr(expr),
                span: *span,
            },
            ir::Stmt::Expr { expr, span } => ir::Stmt::Expr {
                expr: self.lower_expr(expr),
                span: *span,
            },
            ir::Stmt::Return { expr, span } => ir::Stmt::Return {
                expr: expr.as_ref().map(|value| self.lower_expr(value)),
                span: *span,
            },
            ir::Stmt::Assert {
                expr,
                message,
                span,
            } => ir::Stmt::Assert {
                expr: self.lower_expr(expr),
                message: message.clone(),
                span: *span,
            },
        }
    }

    fn lower_expr(&mut self, expr: &ir::Expr) -> ir::Expr {
        match &expr.kind {
            ir::ExprKind::TemplateLiteral { template, args } => {
                self.lower_template_literal(expr.node, expr.span, template, args)
            }
            ir::ExprKind::Call {
                callee,
                args,
                arg_names,
                symbol,
                type_args,
                is_path,
            } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Call {
                    is_path: *is_path,
                    callee: Box::new(self.lower_expr(callee)),
                    args: args.iter().map(|arg| self.lower_expr(arg)).collect(),
                    arg_names: arg_names.clone(),
                    symbol: *symbol,
                    type_args: type_args.clone(),
                },
                span: expr.span,
            },
            ir::ExprKind::Closure {
                params,
                ret_type,
                body,
            } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Closure {
                    params: params.clone(),
                    ret_type: *ret_type,
                    body: self.lower_block(body),
                },
                span: expr.span,
            },
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::If {
                    cond: Box::new(self.lower_expr(cond)),
                    then_block: self.lower_block(then_block),
                    else_block: self.lower_block(else_block),
                },
                span: expr.span,
            },
            ir::ExprKind::While { cond, body, label } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::While {
                    label: label.clone(),
                    cond: Box::new(self.lower_expr(cond)),
                    body: self.lower_block(body),
                },
                span: expr.span,
            },
            ir::ExprKind::Loop { body, label } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Loop {
                    label: label.clone(),
                    body: self.lower_block(body),
                },
                span: expr.span,
            },
            ir::ExprKind::Break { expr: inner, label } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Break {
                    label: label.clone(),
                    expr: inner.as_ref().map(|value| Box::new(self.lower_expr(value))),
                },
                span: expr.span,
            },
            ir::ExprKind::Return { expr: inner } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Return {
                    expr: inner.as_ref().map(|value| Box::new(self.lower_expr(value))),
                },
                span: expr.span,
            },
            ir::ExprKind::Match {
                expr: matched,
                arms,
            } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Match {
                    expr: Box::new(self.lower_expr(matched)),
                    arms: arms
                        .iter()
                        .map(|arm| ir::MatchArm {
                            pattern: arm.pattern.clone(),
                            guard: arm.guard.as_ref().map(|guard| self.lower_expr(guard)),
                            body: self.lower_expr(&arm.body),
                            span: arm.span,
                        })
                        .collect(),
                },
                span: expr.span,
            },
            ir::ExprKind::Binary { op, lhs, rhs } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Binary {
                    op: *op,
                    lhs: Box::new(self.lower_expr(lhs)),
                    rhs: Box::new(self.lower_expr(rhs)),
                },
                span: expr.span,
            },
            ir::ExprKind::Unary { op, expr: inner } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Unary {
                    op: *op,
                    expr: Box::new(self.lower_expr(inner)),
                },
                span: expr.span,
            },
            ir::ExprKind::Borrow {
                mutable,
                expr: inner,
            } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Borrow {
                    mutable: *mutable,
                    expr: Box::new(self.lower_expr(inner)),
                },
                span: expr.span,
            },
            ir::ExprKind::Await { expr: inner } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Await {
                    expr: Box::new(self.lower_expr(inner)),
                },
                span: expr.span,
            },
            ir::ExprKind::Try { expr: inner } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Try {
                    expr: Box::new(self.lower_expr(inner)),
                },
                span: expr.span,
            },
            ir::ExprKind::UnsafeBlock { block } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::UnsafeBlock {
                    block: self.lower_block(block),
                },
                span: expr.span,
            },
            ir::ExprKind::Block { block } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::Block {
                    block: self.lower_block(block),
                },
                span: expr.span,
            },
            ir::ExprKind::StructInit { name, fields } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::StructInit {
                    name: name.clone(),
                    fields: fields
                        .iter()
                        .map(|(field, value, span)| (field.clone(), self.lower_expr(value), *span))
                        .collect(),
                },
                span: expr.span,
            },
            ir::ExprKind::FieldAccess { base, field } => ir::Expr {
                node: expr.node,
                kind: ir::ExprKind::FieldAccess {
                    base: Box::new(self.lower_expr(base)),
                    field: field.clone(),
                },
                span: expr.span,
            },
            ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit
            | ir::ExprKind::Var(_)
            | ir::ExprKind::Continue { .. } => expr.clone(),
        }
    }

    fn lower_template_literal(
        &mut self,
        root_node: ir::NodeId,
        span: Span,
        template: &str,
        args: &[ir::Expr],
    ) -> ir::Expr {
        let lowered_args = args
            .iter()
            .map(|arg| self.lower_expr(arg))
            .collect::<Vec<_>>();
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

fn max_node(program: &ir::Program) -> u32 {
    let mut max = 0;
    for item in &program.items {
        match item {
            ir::Item::Function(func) => {
                max = max.max(max_node_block(&func.body));
                if let Some(req) = &func.requires {
                    max = max.max(max_node_expr(req));
                }
                if let Some(ens) = &func.ensures {
                    max = max.max(max_node_expr(ens));
                }
            }
            ir::Item::Struct(def) => {
                if let Some(inv) = &def.invariant {
                    max = max.max(max_node_expr(inv));
                }
                for field in &def.fields {
                    if let Some(default_value) = &field.default_value {
                        max = max.max(max_node_expr(default_value));
                    }
                }
            }
            ir::Item::Enum(_) | ir::Item::Effect(_) => {}
            ir::Item::Trait(def) => {
                for method in &def.methods {
                    max = max.max(max_node_block(&method.body));
                    if let Some(req) = &method.requires {
                        max = max.max(max_node_expr(req));
                    }
                    if let Some(ens) = &method.ensures {
                        max = max.max(max_node_expr(ens));
                    }
                }
            }
            ir::Item::Impl(def) => {
                for method in &def.methods {
                    max = max.max(max_node_block(&method.body));
                    if let Some(req) = &method.requires {
                        max = max.max(max_node_expr(req));
                    }
                    if let Some(ens) = &method.ensures {
                        max = max.max(max_node_expr(ens));
                    }
                }
            }
        }
    }
    max
}

fn max_node_block(block: &ir::Block) -> u32 {
    let mut max = block.node.allocation_id();
    for stmt in &block.stmts {
        match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => {
                max = max.max(max_node_expr(expr));
            }
            ir::Stmt::Assign { expr, .. } => {
                max = max.max(max_node_expr(expr));
            }
            ir::Stmt::Return { expr, .. } => {
                if let Some(value) = expr {
                    max = max.max(max_node_expr(value));
                }
            }
        }
    }
    if let Some(tail) = &block.tail {
        max = max.max(max_node_expr(tail));
    }
    max
}

fn max_node_expr(expr: &ir::Expr) -> u32 {
    let mut max = expr.node.allocation_id();
    match &expr.kind {
        ir::ExprKind::Call { callee, args, .. } => {
            max = max.max(max_node_expr(callee));
            for arg in args {
                max = max.max(max_node_expr(arg));
            }
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                max = max.max(max_node_expr(arg));
            }
        }
        ir::ExprKind::Closure { body, .. } => {
            max = max.max(max_node_block(body));
        }
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            max = max.max(max_node_expr(cond));
            max = max.max(max_node_block(then_block));
            max = max.max(max_node_block(else_block));
        }
        ir::ExprKind::While { cond, body, .. } => {
            max = max.max(max_node_expr(cond));
            max = max.max(max_node_block(body));
        }
        ir::ExprKind::Loop { body, .. }
        | ir::ExprKind::UnsafeBlock { block: body }
        | ir::ExprKind::Block { block: body } => {
            max = max.max(max_node_block(body));
        }
        ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
            if let Some(value) = expr {
                max = max.max(max_node_expr(value));
            }
        }
        ir::ExprKind::Match { expr, arms } => {
            max = max.max(max_node_expr(expr));
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    max = max.max(max_node_expr(guard));
                }
                max = max.max(max_node_expr(&arm.body));
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            max = max.max(max_node_expr(lhs));
            max = max.max(max_node_expr(rhs));
        }
        ir::ExprKind::Unary { expr, .. }
        | ir::ExprKind::Borrow { expr, .. }
        | ir::ExprKind::Await { expr }
        | ir::ExprKind::Try { expr } => {
            max = max.max(max_node_expr(expr));
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                max = max.max(max_node_expr(value));
            }
        }
        ir::ExprKind::FieldAccess { base, .. } => {
            max = max.max(max_node_expr(base));
        }
        ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_)
        | ir::ExprKind::Continue { .. } => {}
    }
    max
}

#[cfg(test)]
mod tests {
    use super::lower_template_literals;
    use crate::ir;
    use crate::ir_builder::build;
    use crate::parser::parse;

    fn parse_ir(source: &str) -> ir::Program {
        let (program, diagnostics) = parse(source, "template_lowering_test.aic");
        assert!(
            diagnostics.is_empty(),
            "parse diagnostics: {diagnostics:#?}"
        );
        build(&program.expect("program"))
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
