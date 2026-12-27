//! Where the items of a file and the members of its `impl` blocks and traits are, and the
//! operations that replace or remove one of them.

use std::collections::BTreeSet;

use super::{indent_lines, item_name, layout, new_items, Plan, SourceFile, TextEdit};
use crate::ast::{self, TypeKind};
use crate::lexer::TokenKind;
use crate::span::Span;
use crate::symbol_query::is_same_head;

/// An item, or a member of an `impl` block or a trait.
pub(in crate::patch_protocol) struct Place {
    /// With the attributes, the `pub` and the `;`.
    pub range: Span,
    /// The one name for it in the file, such as `impl Show[Point]::show`.
    pub key: String,
    /// The index of the item, and that of the member in it.
    item: usize,
    member: Option<usize>,
}

impl SourceFile<'_> {
    /// Every declaration that `name` can stand for: the name of an item, `Type::method`,
    /// `Trait::method`, the head of an `impl` block such as `impl Show[Point]`, or this head
    /// with `::method`.
    fn places(&self, name: &str) -> Vec<Place> {
        let (owner, member) = match name.trim().rsplit_once("::") {
            Some((owner, member)) => (owner.trim(), Some(member.trim())),
            None => (name.trim(), None),
        };
        let mut found = Vec::new();
        for (index, item) in self.items().iter().enumerate() {
            // An item that the parser made has the range of the one before it.
            if index > 0 && self.ranges[index] == self.ranges[index - 1] {
                continue;
            }
            let is_impl = matches!(item, ast::Item::Impl(_));
            let is_head = is_impl && is_same_head(owner, &self.head_of_item(item));
            match member {
                None if is_head || !is_impl && item_name(item) == owner => found.push(Place {
                    range: self.ranges[index],
                    key: self.key_of_item(item),
                    item: index,
                    member: None,
                }),
                Some(member) if is_head || is_owner(item, owner) => {
                    let functions = item.functions().iter().enumerate();
                    let same = functions.filter(|(_, function)| function.name == member);
                    found.extend(same.map(|(at, function)| Place {
                        range: self.range_of_member(item, function),
                        key: format!("{}::{member}", self.key_of_item(item)),
                        item: index,
                        member: Some(at),
                    }));
                }
                _ => {}
            }
        }
        // `Trait::method` is the one of the trait. The head of an `impl` block names the others.
        let is_of_trait = |place: &Place| matches!(self.items()[place.item], ast::Item::Trait(_));
        if member.is_some() && found.iter().any(is_of_trait) {
            found.retain(is_of_trait);
        }
        found
    }

    /// The declaration with this name, if there is one.
    pub fn place(&self, name: &str) -> Result<Option<Place>, String> {
        let mut found = self.places(name);
        match found.len() {
            0 | 1 => Ok(found.pop()),
            _ => {
                let keys: Vec<_> = found.iter().map(|it| format!("`{}`", it.key)).collect();
                Err(format!(
                    "`{name}` stands for more than one declaration in {}: {}",
                    self.label,
                    keys.join(", ")
                ))
            }
        }
    }

    fn known_place(&self, name: &str) -> Result<Place, String> {
        if let Some(place) = self.place(name)? {
            return Ok(place);
        }
        let mut message = format!("`{name}` was not found in {}", self.label);
        let owners = self.items().iter().filter(|item| {
            let mut members = item.functions().iter();
            is_block(item) && members.any(|member| member.name == name)
        });
        let names: Vec<_> = owners
            .map(|item| format!("`{}::{name}`", self.key_of_item(item)))
            .collect();
        if !names.is_empty() {
            message.push_str(&format!("; a method has the name {}", names.join(" or ")));
        }
        Err(message)
    }

    /// The functions that `target` with a `::` stands for.
    pub(super) fn members_by_name(&self, target: &str) -> Vec<&ast::Function> {
        let places = self.places(target).into_iter();
        let functions = places.filter_map(|place| {
            let member = place.member?;
            self.items()[place.item].functions().get(member)
        });
        functions.collect()
    }

    /// The name of an item in a [`Place::key`].
    pub(super) fn key_of_item(&self, item: &ast::Item) -> String {
        match item {
            ast::Item::Impl(_) => self.head_of_item(item),
            _ => item_name(item).to_string(),
        }
    }

    fn range_of_member(&self, item: &ast::Item, member: &ast::Function) -> Span {
        let types = match item {
            ast::Item::Trait(it) => it.types.iter().map(|it| it.span.end).collect(),
            ast::Item::Impl(it) => it.types.iter().map(|it| it.span.end).collect(),
            _ => Vec::new(),
        };
        let ends = item.functions().iter().map(|it| it.span.end).chain(types);
        let tokens = self.tokens_in(item.span().start, item.span().end);
        let mut opens = tokens
            .iter()
            .filter(|it| matches!(it.kind, TokenKind::LBrace));
        let open = opens.next().map_or(item.span().start, |it| it.span.end);
        let before = ends
            .filter(|end| *end <= member.span.start)
            .fold(open, usize::max);
        let is_semicolon = |kind: &TokenKind| matches!(kind, TokenKind::Semi);
        let mut own = (self.tokens_in(before, member.span.end).iter())
            .skip_while(|token| is_semicolon(&token.kind));
        let start = own.next().map_or(member.span.start, |it| it.span.start);
        let next = self.tokens_in(member.span.end, item.span().end).first();
        let semicolon = next.filter(|token| is_semicolon(&token.kind));
        Span::new(start, semicolon.map_or(member.span.end, |it| it.span.end))
    }

    /// The start of the `///` lines directly above `start`, or `start`.
    pub(super) fn comment_start(&self, start: usize) -> usize {
        let mut start = start;
        loop {
            let before = self.text[..start].trim_end_matches([' ', '\t']);
            let Some(above) = before.strip_suffix('\n') else {
                return start;
            };
            let line = above.rfind('\n').map_or(0, |at| at + 1);
            let text = &above[line..];
            if !text.trim_start().starts_with("///") {
                return start;
            }
            start = line + text.len() - text.trim_start().len();
        }
    }

    /// Every name that code can use because of the declaration `name`.
    pub fn names_of(&self, name: &str) -> BTreeSet<String> {
        let Ok(Some(place)) = self.place(name) else {
            return BTreeSet::new();
        };
        let item = &self.items()[place.item];
        let members = item.functions().iter().map(|it| it.name.clone());
        let mut names: BTreeSet<String> = match place.member {
            Some(member) => BTreeSet::from([item.functions()[member].name.clone()]),
            None => match item {
                ast::Item::Function(_) | ast::Item::Effect(_) => BTreeSet::new(),
                ast::Item::Struct(it) => it.fields.iter().map(|it| it.name.clone()).collect(),
                ast::Item::Enum(it) => it.variants.iter().map(|it| it.name.clone()).collect(),
                ast::Item::Trait(_) | ast::Item::Impl(_) => members.collect(),
            },
        };
        if place.member.is_none() {
            names.insert(item_name(item).to_string());
        }
        names
    }

    pub fn replace_item(&self, name: &str, source: &str) -> Result<Plan, String> {
        let source = source.trim();
        let place = self.known_place(name)?;
        let item = &self.items()[place.item];
        let new = match place.member {
            Some(member) => {
                let new = new_members(source, item, "replace_item")?;
                (new.len() == 1 && new[0] == item.functions()[member].name).then_some(())
            }
            None => {
                let new = new_items(source, "replace_item")?;
                let mut items = new.written_items();
                let only = items.next().filter(|_| items.next().is_none());
                let is_impl = |it: &ast::Item| matches!(it, ast::Item::Impl(_));
                let is_same = |new: &ast::Item| match is_impl(item) {
                    true => is_impl(new),
                    false => !is_impl(new) && item_name(new) == item_name(item),
                };
                only.filter(|new| is_same(new)).map(|_| ())
            }
        };
        if new.is_none() {
            return Err(format!(
                "`source` of replace_item must have one declaration, which has the same name as `{name}`"
            ));
        }
        let start = match source.starts_with("///") {
            true => self.comment_start(place.range.start),
            false => place.range.start,
        };
        let new = match place.member {
            Some(_) => layout::members(source, matches!(item, ast::Item::Trait(_))),
            None => layout::items(source),
        };
        let text = indent_lines(&new, self.indent_at(place.range.start), false);
        let message = format!("replace `{name}`");
        Ok(Plan::one(start, place.range.end, text, message))
    }

    pub fn remove_item(&self, name: &str) -> Result<Plan, String> {
        let range = self.known_place(name)?.range;
        let start = self.comment_start(range.start);
        Ok(self.removal(start, range.end, format!("remove `{name}`")))
    }

    pub fn remove_import(&self, module: &str) -> Result<Plan, String> {
        let module = module.trim();
        let mut imports = self.program.imports.iter();
        let Some(import) = imports.find(|it| it.path.join(".") == module) else {
            return Err(format!("{} has no `import {module};`", self.label));
        };
        let semicolon = self.tokens_in(import.span.end, self.text.len()).first();
        let end = semicolon.map_or(import.span.end, |token| token.span.end);
        let message = format!("remove the import of `{module}`");
        Ok(self.removal(import.span.start, end, message))
    }

    /// Removes a range with its lines, and one of the two gaps around it.
    fn removal(&self, start: usize, end: usize, message: String) -> Plan {
        let line = self.text[..start].rfind('\n').map_or(0, |at| at + 1);
        let is_first_in_line = self.text[line..start].trim().is_empty();
        let Some(end) = (self.free_line_end(end)).filter(|_| is_first_in_line) else {
            let rest = &self.text[end..];
            let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
            return Plan::one(start, end + spaces, String::new(), message);
        };
        let before = self.text[..line].trim_end();
        let after = self.text[end..].trim_start();
        let next = self.text.len() - after.len();
        let next_line = self.text[..next].rfind('\n').map_or(0, |at| at + 1);
        let lines = |start: usize, end: usize| self.text[start..end].matches('\n').count();
        let is_first = before.is_empty() || before.ends_with('{');
        let is_last = after.is_empty() || after.starts_with('}');
        let has_larger_gap = lines(before.len(), line) > lines(end, next);
        let (start, end) = if is_first || has_larger_gap && !is_last {
            let start = if before.is_empty() { 0 } else { line };
            (start, if after.is_empty() { next } else { next_line })
        } else {
            (before.len(), end)
        };
        Plan::one(start, end, String::new(), message)
    }

    /// The `impl` block or the trait of the member `symbol`, for new members after it.
    pub(super) fn block_of_member(&self, symbol: Option<&str>) -> Option<&ast::Item> {
        let place = self.place(symbol?).ok()??;
        place.member.map(|_| &self.items()[place.item])
    }

    /// The key that a new declaration with `name` after `symbol` gets.
    pub fn key_of_new(&self, symbol: Option<&str>, name: &str) -> String {
        match self.block_of_member(symbol) {
            Some(item) => format!("{}::{name}", self.key_of_item(item)),
            None => name.to_string(),
        }
    }
}

fn is_block(item: &ast::Item) -> bool {
    matches!(item, ast::Item::Trait(_) | ast::Item::Impl(_))
}

/// Whether `owner` in `owner::method` can stand for the item: a trait, the type of an
/// `impl` block, or its trait.
fn is_owner(item: &ast::Item, owner: &str) -> bool {
    let is_type = |it: &ast::ImplDef| {
        let target = it.trait_args.first().filter(|_| !it.is_inherent);
        let name = target.map(|it| &it.kind);
        matches!(name, Some(TypeKind::Named { name, .. }) if name == owner)
    };
    match item {
        ast::Item::Trait(it) => it.name == owner,
        ast::Item::Impl(it) => it.trait_name == owner || is_type(it),
        _ => false,
    }
}

/// The names of the members in `source`, which go into the block of `owner`.
pub(super) fn new_members(
    source: &str,
    owner: &ast::Item,
    operation: &str,
) -> Result<Vec<String>, String> {
    match owner {
        ast::Item::Trait(_) => members_in("trait Block", source, operation),
        _ => members_in("impl Block", source, operation),
    }
}

/// The names of the members in `source` for the block of a type, or else of a trait.
pub(in crate::patch_protocol) fn new_methods(
    source: &str,
    operation: &str,
) -> Result<Vec<String>, String> {
    let of_impl = members_in("impl Block", source, operation);
    of_impl.or_else(|error| members_in("trait Block", source, operation).map_err(|_| error))
}

pub(super) fn members_in(head: &str, source: &str, operation: &str) -> Result<Vec<String>, String> {
    let text = format!("{head} {{\n{source}\n}}\n");
    let new = SourceFile::parse("source", &text)
        .map_err(|error| format!("`source` of {operation} has errors: {error}"))?;
    let types = match new.items() {
        [ast::Item::Trait(it)] => it.types.len(),
        [ast::Item::Impl(it)] => it.types.len(),
        _ => return Err(format!("`source` of {operation} must have only members")),
    };
    let names = new.items()[0].functions().iter();
    let names: Vec<_> = names.map(|it| it.name.clone()).collect();
    if types > 0 || names.is_empty() {
        return Err(format!(
            "`source` of {operation} must have a method or a `const` of the block"
        ));
    }
    Ok(names)
}

/// The edits in the order of the text, without those that change nothing.
pub(super) fn plan_of(text: &str, mut edits: Vec<TextEdit>) -> Plan {
    edits.retain(|edit| text[edit.start..edit.end] != edit.replacement);
    edits.sort_by_key(|edit| (edit.start, edit.end));
    Plan { edits, tail: None }
}
