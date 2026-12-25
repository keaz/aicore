//! `newtype UserId = Int;` and `type Port = Int where 1 <= self;`: structs with one field
//! that has no name.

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
        let invariant = self.parse_condition()?;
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
            "expected ';' after the declaration of a `newtype`",
        )?;
        Some(StructDef {
            name,
            shape: StructShape::Newtype,
            visibility,
            attrs,
            generics,
            fields: vec![field],
            invariant,
            span: Span::new(start, semi.end),
        })
    }

    /// `where 1 <= self`, when there is one.
    fn parse_condition(&mut self) -> Option<Option<Expr>> {
        if !self.at_kind(|k| matches!(k, TokenKind::KwWhere)) {
            return Some(None);
        }
        self.bump(); // where
        self.parse_expr().map(Some)
    }

    /// Parses `type Bytes = Vec[UInt8];`, which is another name for the type, or
    /// `type Port = Int where 1 <= self;`, which is a type of its own. Like an alias, it
    /// has no visibility: each module that sees this one can name it.
    pub(super) fn parse_type_item(&mut self, attrs: Vec<Attribute>) -> Option<Item> {
        let start = self.current_span().start;
        let (name, generics, ty) = self.parse_type_alias_head()?;
        let condition = self.parse_condition()?;
        let target = match condition {
            Some(_) => AttributeTarget::RefinementType,
            None => AttributeTarget::TypeAlias,
        };
        self.validate_attributes(&attrs, target);
        let Some(condition) = condition else {
            let alias = self.finish_type_alias(start, attrs, name, generics, ty);
            return alias.map(Item::Function);
        };
        let semi = self.expect(
            |k| matches!(k, TokenKind::Semi),
            "E1077",
            "expected ';' after the condition of a type",
        )?;
        let field = Field {
            name: "0".to_string(),
            visibility: Visibility::Public,
            attrs: Vec::new(),
            span: ty.span,
            ty,
            default_value: None,
        };
        Some(Item::Struct(StructDef {
            name,
            shape: StructShape::Refined,
            visibility: Visibility::Public,
            attrs,
            generics,
            fields: vec![field],
            invariant: Some(condition),
            span: Span::new(start, semi.end),
        }))
    }
}
