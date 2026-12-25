//! `newtype UserId = Int;`: a struct with one field that has no name.

use super::*;

impl Parser<'_> {
    /// `newtype` is a word of the language only before the name of a type where an item
    /// starts, so it stays usable as a name.
    pub(super) fn at_newtype_declaration(&self) -> bool {
        matches!(&self.current().kind, TokenKind::Ident(name) if name == "newtype")
            && matches!(
                self.peek(1).map(|token| &token.kind),
                Some(TokenKind::Ident(_))
            )
    }

    /// Parses `newtype Id[T] = pub Int;`. The value in it is the field `0`.
    pub(super) fn parse_newtype(
        &mut self,
        attrs: Vec<Attribute>,
        visibility: Visibility,
    ) -> Option<StructDef> {
        let start = self.current_span().start;
        self.bump(); // newtype
        let (name, _) = self.expect_ident("E1010", "expected a name after `newtype`")?;
        let generics = self.parse_generics();
        if !self.at_kind(|k| matches!(k, TokenKind::Eq)) {
            let message = format!("expected '=' after `newtype {name}`");
            self.diagnostics.push(
                Diagnostic::error("E1076", message, self.file, self.current_span()).with_help(
                    format!("write `newtype {name} = Int;` with the type of the value"),
                ),
            );
            return None;
        }
        self.bump(); // =
        let field_start = self.current_span().start;
        let field_visibility = self.parse_tuple_field_visibility();
        let ty = self.parse_type()?;
        let field = Field {
            name: "0".to_string(),
            visibility: field_visibility,
            attrs: Vec::new(),
            span: Span::new(field_start, ty.span.end),
            ty,
            default_value: None,
        };
        let semi = self.expect(
            |k| matches!(k, TokenKind::Semi),
            "E1077",
            "expected ';' after the type of a `newtype`",
        )?;
        Some(StructDef {
            name,
            shape: StructShape::Newtype,
            visibility,
            attrs,
            generics,
            fields: vec![field],
            invariant: None,
            span: Span::new(start, semi.end),
        })
    }
}
