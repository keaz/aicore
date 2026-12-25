//! `effect db;`, and the names in `effects { .. }` and `capabilities { .. }`.

use super::*;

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
                        end: Some(after_name),
                    }),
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

    pub(super) fn parse_effects_clause(&mut self) -> Option<Vec<String>> {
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
        Some(capabilities)
    }

    /// `io, db, app.storage.db` up to the `}`.
    fn parse_effect_names(&mut self, code: &str, message: &str) -> Option<Vec<String>> {
        let mut names = Vec::new();
        while !self.at_kind(|k| matches!(k, TokenKind::RBrace)) {
            let (mut name, _) = self.expect_ident(code, message)?;
            while self.at_kind(|k| matches!(k, TokenKind::Dot)) {
                self.bump();
                let (segment, _) = self.expect_ident(code, message)?;
                name.push('.');
                name.push_str(&segment);
            }
            names.push(name);
            if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                self.bump();
            } else {
                break;
            }
        }
        Some(names)
    }
}
