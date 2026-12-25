//! `effect db;`, and the names in `effects { .. }` and `capabilities { .. }`.

use super::*;
use crate::effects::KNOWN_EFFECTS;

impl Parser<'_> {
    /// `effect` is a word of the language only where an item starts, so it stays
    /// usable as a name. No item starts with a name.
    pub(super) fn at_effect_declaration(&self) -> bool {
        matches!(&self.current().kind, TokenKind::Ident(name) if name == "effect")
    }

    /// Parses `effect db;`. A wrong form is `E2021`.
    pub(super) fn parse_effect_declaration(&mut self, visibility: Visibility) -> Option<EffectDef> {
        let start = self.current_span().start;
        self.bump(); // effect
        let TokenKind::Ident(name) = self.current().kind.clone() else {
            self.wrong_effect_form(
                "expected a name after `effect`".to_string(),
                "write `effect name;`".to_string(),
            );
            return None;
        };
        self.bump();
        let end = self.current_span().end;
        let (message, help) = match &self.current().kind {
            TokenKind::Semi => {
                self.bump();
                let span = Span::new(start, end);
                return Some(EffectDef {
                    name,
                    visibility,
                    span,
                });
            }
            TokenKind::Eq | TokenKind::Colon => (
                format!("the effect `{name}` cannot include other effects"),
                format!(
                    "write `effect {name};`, and list the other effects at the functions: `effects {{ {name}, net }}`"
                ),
            ),
            TokenKind::LBrace => (
                format!("the effect `{name}` cannot have a body"),
                format!("write `effect {name};`"),
            ),
            TokenKind::LBracket => (
                format!("the effect `{name}` cannot have type parameters"),
                format!("write `effect {name};`"),
            ),
            TokenKind::Comma => (
                "expected ';': a declaration has one effect".to_string(),
                format!("write `effect {name};` and one more line for each other effect"),
            ),
            TokenKind::Dot => (
                "expected ';': an effect is declared with its name only".to_string(),
                "the module of the file is a part of the path of the effect".to_string(),
            ),
            _ => {
                let after_name = self.previous_end();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E2021",
                        format!("expected ';' after `effect {name}`"),
                        self.file,
                        self.current_span(),
                    )
                    .with_fix(SuggestedFix {
                        message: "add `;`".to_string(),
                        replacement: Some(";".to_string()),
                        start: Some(after_name),
                        end: Some(after_name), confidence: Confidence::Certain, }),
                );
                return Some(EffectDef {
                    name,
                    visibility,
                    span: Span::new(start, after_name),
                });
            }
        };
        self.wrong_effect_form(message, help);
        None
    }

    fn wrong_effect_form(&mut self, message: String, help: String) {
        self.diagnostics.push(
            Diagnostic::error("E2021", message, self.file, self.current_span()).with_help(help),
        );
    }

    /// The end of the token before the current one.
    fn previous_end(&self) -> usize {
        let previous = self.index.checked_sub(1).and_then(|it| self.tokens.get(it));
        previous.map_or(0, |token| token.span.end)
    }

    /// `effect E` in a list of type parameters. `effect` alone is the name of a
    /// type parameter.
    pub(super) fn at_effect_variable(&self) -> bool {
        self.at_effect_declaration()
            && self
                .peek(1)
                .is_some_and(|token| matches!(token.kind, TokenKind::Ident(_)))
    }

    pub(super) fn parse_effect_variable(&mut self) -> EffectName {
        self.bump(); // effect
        let span = self.current_span();
        let name = match &self.current().kind {
            TokenKind::Ident(name) => name.clone(),
            _ => String::new(),
        };
        self.bump();
        if KNOWN_EFFECTS.contains(&name.as_str()) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E2022",
                    format!("'{name}' is an effect of the language, so an effect variable cannot have this name"),
                    self.file,
                    span,
                )
                .with_help("give the variable another name, such as `E`"),
            );
        }
        EffectName { name, span }
    }

    /// The type parameters of anything but a function. Only a function can have
    /// effect variables.
    pub(super) fn parse_generics(&mut self) -> Vec<GenericParam> {
        let (generics, effects) = self.parse_function_generics();
        for effect in effects {
            let name = &effect.name;
            self.diagnostics.push(
                Diagnostic::error(
                    "E2019",
                    format!("only functions and methods can have an effect variable such as '{name}'"),
                    self.file,
                    effect.span,
                )
                .with_help(
                    "write the effects in the `Fn` type (`Fn(Int) -> Int effects { io }`), or use a type parameter for the whole function type",
                ),
            );
        }
        generics
    }

    /// The type after the `->` of a function, a closure or a `Fn` type.
    pub(super) fn parse_return_type(&mut self) -> Option<TypeExpr> {
        self.at_return_type = true;
        self.parse_type()
    }

    /// The clause of a `Fn` type with the result `result`.
    pub(super) fn parse_effects_of_fn_type(&mut self, result: TypeExpr) -> Option<TypeExpr> {
        if !self.at_kind(|k| matches!(k, TokenKind::KwEffects)) {
            return Some(result);
        }
        let effects = self.parse_effect_clause_names()?;
        let span = Span::new(result.span.start, self.previous_span().end);
        if self.at_kind(|k| matches!(k, TokenKind::KwCapabilities)) {
            let clause = self.current_span();
            self.parse_capabilities_clause()?;
            let clause = Span::new(clause.start, self.previous_span().end);
            self.refuse_clause(
                "a `Fn` type has no `capabilities` clause",
                "remove the clause; whoever calls the function needs the capabilities for its effects",
                clause,
            );
        }
        if effects.is_empty() {
            return Some(result);
        }
        let kind = TypeKind::WithEffects {
            result: Box::new(result),
            effects,
        };
        Some(TypeExpr { kind, span })
    }

    /// `|x| -> Int effects { io } { .. }` is an error.
    pub(super) fn refuse_clause_of_closure(&mut self) -> Option<()> {
        let start = self.current_span().start;
        let effects = self.at_kind(|k| matches!(k, TokenKind::KwEffects));
        if !effects && !self.at_kind(|k| matches!(k, TokenKind::KwCapabilities)) {
            return Some(());
        }
        self.parse_effect_clause_names()?;
        self.parse_capabilities_clause()?;
        self.refuse_clause(
            "a closure has no `effects` or `capabilities` clause",
            "remove the clause; the compiler finds the effects of a closure in its body",
            Span::new(start, self.previous_span().end),
        );
        Some(())
    }

    fn refuse_clause(&mut self, message: &str, help: &str, clause: Span) {
        let error = Diagnostic::error("E2019", message, self.file, clause);
        let from = self.source[..clause.start].trim_end().len();
        self.diagnostics
            .push(error.with_help(help).with_fix(SuggestedFix {
                message: "remove the clause".to_string(),
                replacement: Some(String::new()),
                start: Some(from),
                end: Some(clause.end),
                confidence: Confidence::Certain,
            }));
    }

    pub(super) fn parse_effects_clause(&mut self) -> Option<Vec<String>> {
        let effects = self.parse_effect_clause_names()?;
        Some(effects.into_iter().map(|it| it.name).collect())
    }

    fn parse_effect_clause_names(&mut self) -> Option<Vec<EffectName>> {
        if !self.at_kind(|k| matches!(k, TokenKind::KwEffects)) {
            return Some(Vec::new());
        }

        self.bump();
        self.expect(
            |k| matches!(k, TokenKind::LBrace),
            "E1007",
            "expected '{' after effects",
        )?;
        let effects = self.parse_effect_names("E1008", "expected effect name")?;
        self.expect(
            |k| matches!(k, TokenKind::RBrace),
            "E1009",
            "expected '}' to close effects list",
        )?;
        Some(effects)
    }

    pub(super) fn parse_capabilities_clause(&mut self) -> Option<Vec<String>> {
        if !self.at_kind(|k| matches!(k, TokenKind::KwCapabilities)) {
            return Some(Vec::new());
        }

        self.bump();
        self.expect(
            |k| matches!(k, TokenKind::LBrace),
            "E1017",
            "expected '{' after capabilities",
        )?;
        let capabilities = self.parse_effect_names("E1018", "expected capability name")?;
        self.expect(
            |k| matches!(k, TokenKind::RBrace),
            "E1019",
            "expected '}' to close capabilities list",
        )?;
        Some(capabilities.into_iter().map(|it| it.name).collect())
    }

    /// `io, db, app.storage.db` up to the `}`.
    fn parse_effect_names(&mut self, code: &str, message: &str) -> Option<Vec<EffectName>> {
        let mut names = Vec::new();
        while !self.at_kind(|k| matches!(k, TokenKind::RBrace)) {
            let (mut name, first) = self.expect_ident(code, message)?;
            let mut end = first.end;
            while self.at_kind(|k| matches!(k, TokenKind::Dot)) {
                self.bump();
                let (segment, span) = self.expect_ident(code, message)?;
                end = span.end;
                name.push('.');
                name.push_str(&segment);
            }
            let span = Span::new(first.start, end);
            names.push(EffectName { name, span });
            if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                self.bump();
            } else {
                break;
            }
        }
        Some(names)
    }
}
