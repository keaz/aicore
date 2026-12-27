//! The values of enums, such as `Some(x)`, when the walk asks about all places.
//!
//! A value of an enum has a number for its variant, and one value in each variant. Both are
//! parts that cannot change. What a function says about one variant only, such as "the
//! index in `Some` is below the length", is a fact on the ways where the value has it.

use super::types::{split, TUPLE, UNKNOWN};
use super::{compared, Atom, BinOp, Known, Source, Sum, Walk, Way};
use crate::ir;

/// The part with the number of the variant. No field has such a name.
const VARIANT: &str = "$variant";

/// The part with the value in `variant`.
fn inside(variant: &str) -> String {
    format!("$in {variant}")
}

fn last_name(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

impl<'p> Walk<'p, '_> {
    /// The same number for each variant with this name. A value has the variants of one
    /// enum, so two enums can share a name.
    fn number_of(&mut self, variant: &str) -> Known {
        let known = self.variants.iter().position(|it| it == variant);
        let number = known.unwrap_or_else(|| {
            self.variants.push(variant.to_string());
            self.variants.len() - 1
        });
        Known::Int(Sum::number(number as i128), None)
    }

    /// The variant that a call of `name` makes, when it makes one.
    pub(super) fn made_variant(&self, way: &Way, name: &'p ir::Expr) -> Option<&'p str> {
        self.talk.as_ref()?;
        let ir::ExprKind::Var(path) = &name.kind else {
            return None;
        };
        let variant = last_name(path);
        let is_free = way.find(path).is_none();
        (is_free && self.scope.names().is_variant(variant)).then_some(variant)
    }

    /// The new value `variant(values)`.
    pub(super) fn with_variant(&mut self, variant: &str, mut values: Vec<Known>) -> Known {
        let inner = match values.len() {
            0 => None,
            1 => values.pop(),
            _ => Some(self.tuple(values)),
        };
        let made = self.atom(Some(UNKNOWN));
        self.set_variant(made, variant, inner);
        Known::Data(made)
    }

    pub(super) fn tuple(&mut self, values: Vec<Known>) -> Known {
        let made = self.atom(Some(TUPLE));
        for (index, value) in values.into_iter().enumerate() {
            let value = value.with_kind(None);
            self.parts.insert((made, index.to_string()), value);
        }
        Known::Data(made)
    }

    /// The value `atom` has the variant `variant`, with the value `inner` in it.
    pub(super) fn set_variant(&mut self, atom: Atom, variant: &str, inner: Option<Known>) {
        let number = self.number_of(variant);
        self.parts.insert((atom, VARIANT.to_string()), number);
        if let Some(inner) = inner {
            self.set_inside(atom, variant, inner);
        }
    }

    /// If the value `atom` has the variant `variant`, `inner` is the value in it.
    pub(super) fn set_inside(&mut self, atom: Atom, variant: &str, inner: Known) {
        // A smaller type fits into the place, so the number does not say its type.
        if inner != Known::Nothing {
            let key = (atom, inside(variant));
            self.parts.insert(key, inner.with_kind(None));
        }
    }

    /// If the value `atom` has the variant `variant`, all of `facts` are at least 0.
    pub(super) fn promise(
        &mut self,
        atom: Atom,
        variant: &str,
        facts: impl IntoIterator<Item = Option<Sum>>,
    ) {
        let key = (atom, variant.to_string());
        let facts = facts.into_iter().flatten();
        self.promises.entry(key).or_default().extend(facts);
    }

    /// The value in the variant `variant` of `value`.
    pub(super) fn inside(&mut self, way: &mut Way, value: &Known, variant: &str) -> Known {
        let Known::Data(atom) = value else {
            return Known::Nothing;
        };
        let key = (*atom, inside(variant));
        if let Some(known) = self.parts.get(&key) {
            return known.clone();
        }
        let ty = self.atoms[*atom as usize].clone().unwrap_or_default();
        let ty = self.scope.type_in_variant(&ty, variant);
        let inner = self.from(Source::Pattern, |walk| walk.any(way, ty.as_deref()));
        self.parts.insert(key, inner.clone());
        inner
    }

    /// The way on which `value` has the variant `variant`, and the way on which it has
    /// another one.
    fn split_by_variant(&mut self, way: &Way, value: &Known, variant: &str) -> [Way; 2] {
        let Known::Data(atom) = value else {
            return [way.clone(), way.clone()];
        };
        let number = match self.parts.get(&(*atom, VARIANT.to_string())) {
            Some(number) => number.clone(),
            None => {
                let number = Known::Int(Sum::atom(self.atom(None)), None);
                self.parts
                    .insert((*atom, VARIANT.to_string()), number.clone());
                number
            }
        };
        let wanted = self.number_of(variant);
        let [mut is_it, is_other] =
            [true, false].map(|truth| compared(way, BinOp::Eq, &number, &wanted, truth));
        let key = (*atom, variant.to_string());
        for fact in self.promises.get(&key).into_iter().flatten() {
            is_it.facts.add(fact.clone());
        }
        [is_it, is_other]
    }

    /// The ways on which the pattern `name(args)` fits `value`, and those on which it does
    /// not.
    pub(super) fn fitting_variant(
        &mut self,
        way: Way,
        name: &str,
        args: &[ir::Pattern],
        value: &Known,
    ) -> (Vec<Way>, Vec<Way>) {
        let (mut fitting, mut others) = match self.is_tuple(name, value) {
            true => (vec![way], Vec::new()),
            false => {
                let [is_it, is_other] = self.split_by_variant(&way, value, last_name(name));
                (vec![is_it], vec![is_other])
            }
        };
        for (index, pattern) in args.iter().enumerate() {
            let mut next = Vec::new();
            for mut way in fitting {
                let part = self.part_in_variant(&mut way, name, index, value);
                let (yes, no) = self.fitting_ways(way, pattern, &part);
                next.extend(yes);
                others.extend(no);
            }
            fitting = self.joined_ways(next);
        }
        (fitting, self.joined_ways(others))
    }

    /// The value for the pattern number `index` in the pattern `name(..)`, which fits
    /// `value`.
    pub(super) fn part_in_variant(
        &mut self,
        way: &mut Way,
        name: &str,
        index: usize,
        value: &Known,
    ) -> Known {
        match (self.talk.is_some(), self.is_tuple(name, value)) {
            (false, _) => Known::Nothing,
            (true, true) => self.part(way, value, &index.to_string()),
            (true, false) => self.inside(way, value, last_name(name)),
        }
    }

    /// Whether `name` is the pattern of a tuple. An enum can have a variant with its name.
    fn is_tuple(&self, name: &str, value: &Known) -> bool {
        let Known::Data(atom) = value else {
            return false;
        };
        let ty = self.atoms[*atom as usize].as_deref().unwrap_or_default();
        name == TUPLE && split(ty).0 == TUPLE
    }

    /// The way after `value?`, and the value that it gives.
    pub(super) fn after_try(&mut self, way: Way, value: &Known) -> (Way, Known) {
        let Known::Data(atom) = value else {
            return (way, Known::Nothing);
        };
        let ty = self.atoms[*atom as usize].clone().unwrap_or_default();
        let has = |variant: &str| self.parts.contains_key(&(*atom, inside(variant)));
        let variant = match split(&ty).0 {
            "Option" => "Some",
            "Result" => "Ok",
            UNKNOWN if has("Some") => "Some",
            UNKNOWN if has("Ok") => "Ok",
            _ => return (way, Known::Nothing),
        };
        let [mut way, _] = self.split_by_variant(&way, value, variant);
        let inner = self.inside(&mut way, value, variant);
        (way, inner)
    }
}
