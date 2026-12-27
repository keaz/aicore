//! Lists in the run of a function: `Vec` and the functions of `std.vec`.
//!
//! The rules are those of the `aic_rt_vec_*` functions in the C runtime.

use std::ops::Range;
use std::sync::Arc;

use super::reasons::Reason;
use super::{type_named_vec, ExactInt, Run, Stop, Value};
use crate::const_eval::IntKind;
use crate::contracts::solver::program::{DataName, Type};
use crate::ownership::{base_of, type_args};
use crate::span::Span;

/// A run does not follow a program that asks for more room than this. The answer
/// depends on the memory of the computer.
const MAX_ROOM: u128 = 1 << 20;

/// The elements of a list. A part of a list needs no copy.
#[derive(Debug, Clone)]
pub(crate) struct Items {
    all: Arc<Vec<Value>>,
    here: Range<usize>,
}

impl PartialEq for Items {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for Items {}

impl Items {
    pub(crate) fn new(items: Vec<Value>) -> Self {
        let here = 0..items.len();
        let all = Arc::new(items);
        Self { all, here }
    }

    pub(crate) fn as_slice(&self) -> &[Value] {
        &self.all[self.here.clone()]
    }

    pub(super) fn len(&self) -> usize {
        self.here.len()
    }

    /// The elements in `range`, which counts from the first one of this list.
    fn part(&self, range: Range<usize>) -> Self {
        let start = self.here.start;
        Self {
            all: self.all.clone(),
            here: start + range.start..start + range.end,
        }
    }

    /// Whether a change needs a copy of the elements.
    pub(super) fn is_shared(&self) -> bool {
        Arc::strong_count(&self.all) > 1 || self.len() < self.all.len()
    }

    /// Changes the elements. Other values with the same elements keep them.
    fn change(&mut self, work: impl FnOnce(&mut Vec<Value>)) {
        if self.len() < self.all.len() {
            *self = Self::new(self.as_slice().to_vec());
        }
        let all = Arc::make_mut(&mut self.all);
        work(all);
        self.here = 0..all.len();
    }

    pub(super) fn get_mut(&mut self, index: usize) -> Option<&mut Value> {
        if self.len() < self.all.len() {
            *self = Self::new(self.as_slice().to_vec());
        }
        Arc::make_mut(&mut self.all).get_mut(index)
    }
}

/// The type of the elements of the list type `ty`.
pub(super) fn element_name(ty: &str) -> Option<String> {
    let is_list = base_of(ty) == "Vec";
    type_args(ty).into_iter().next().filter(|_| is_list)
}

/// The place of `index` in a list with `length` elements.
pub(super) fn place_in(index: &Value, length: usize) -> Option<usize> {
    let Value::Int { value, .. } = index else {
        return None;
    };
    let index = usize::try_from(value.magnitude()).ok()?;
    (!value.is_negative() && index < length).then_some(index)
}

/// An `Int` with the number `value`.
pub(super) fn whole(value: usize) -> Value {
    Value::Int {
        value: ExactInt::from(value as u128),
        kind: IntKind::INT,
    }
}

impl<'p> Run<'p, '_> {
    /// Counts the steps for a copy of `items`, when a change needs one.
    fn pay_for_change(&mut self, items: &Items) -> Result<(), Stop<'p>> {
        match items.is_shared() {
            true => self.pay_for_all(items.as_slice()),
            false => Ok(()),
        }
    }

    /// `[a, b, c]` of the type `ty`.
    pub(super) fn list_literal(
        &mut self,
        ty: &Type,
        values: Vec<Value>,
    ) -> Result<Value, Stop<'p>> {
        let name = match ty {
            Type::Other(name) if base_of(name) == "Vec" => name.clone(),
            _ => type_named_vec("<?>"),
        };
        let element = element_name(&name).map(|it| self.type_named(&it));
        let values = values.into_iter().map(|value| match &element {
            Some(ty) => self.converted(value, ty),
            None => value,
        });
        let items = Items::new(values.collect());
        self.pay_for_all(items.as_slice())?;
        Ok(Value::List { ty: name, items })
    }

    /// `v[i]` where `v` has `items`.
    pub(super) fn element(
        &mut self,
        items: &Items,
        index: &Value,
        span: Span,
    ) -> Result<Value, Stop<'p>> {
        let Value::Int { value, .. } = index else {
            return Err(Stop::Unknown);
        };
        match place_in(index, items.len()) {
            Some(place) => {
                let value = &items.as_slice()[place];
                self.pay_for_copy(value)?;
                Ok(value.clone())
            }
            None => {
                let found = Some((*value, items.len()));
                Err(Stop::Panic(Reason::Index { found }, span))
            }
        }
    }

    /// The function `name` of `std.vec`, without "aic_vec_" and "_intrinsic". The result
    /// has the type `ty`.
    pub(super) fn list_function(
        &mut self,
        name: &str,
        args: Vec<Value>,
        ty: &Type,
    ) -> Result<Value, Stop<'p>> {
        let mut args = args.into_iter();
        let first = args.next();
        let rest = args.collect::<Vec<_>>();
        match (name, &first) {
            ("new", None) => return self.list_literal(ty, Vec::new()),
            ("new_with_capacity", Some(room)) if has_room(room) => {
                return self.list_literal(ty, Vec::new());
            }
            ("of", Some(value)) => return self.list_literal(ty, vec![value.clone()]),
            _ => {}
        }
        let Some(Value::List {
            ty: list,
            mut items,
        }) = first
        else {
            return Err(Stop::Unknown);
        };
        let length = items.len();
        let as_list = |items: Items| Value::List {
            ty: list.clone(),
            items,
        };
        let place = rest.first().and_then(|index| place_in(index, length));
        match (name, rest.as_slice()) {
            ("get", [Value::Int { .. }]) => {
                let found = place.map(|place| items.as_slice()[place].clone());
                self.option(ty, found)
            }
            ("first", []) => {
                let found = items.as_slice().first().cloned();
                self.option(ty, found)
            }
            ("last", []) => {
                let found = items.as_slice().last().cloned();
                self.option(ty, found)
            }
            ("push", [value]) => {
                self.pay_for_change(&items)?;
                self.pay_for_copy(value)?;
                items.change(|all| all.push(value.clone()));
                Ok(as_list(items))
            }
            ("pop", []) => Ok(as_list(items.part(0..length.saturating_sub(1)))),
            ("set", [Value::Int { .. }, value]) => {
                if let Some(place) = place {
                    self.pay_for_change(&items)?;
                    items.change(|all| all[place] = value.clone());
                }
                Ok(as_list(items))
            }
            ("insert", [index @ Value::Int { .. }, value]) => {
                // The place after the last element is one too.
                if let Some(place) = place_in(index, length + 1) {
                    self.pay_for_change(&items)?;
                    items.change(|all| all.insert(place, value.clone()));
                }
                Ok(as_list(items))
            }
            ("remove_at", [Value::Int { .. }]) => {
                let rest = self.without(items, place)?;
                Ok(as_list(rest))
            }
            ("take", [Value::Int { .. }]) => {
                let taken = place.map(|place| items.as_slice()[place].clone());
                let rest = self.without(items, place)?;
                self.taken(ty, taken, as_list(rest))
            }
            ("swap_remove", [Value::Int { .. }]) => {
                let taken = place.map(|place| items.as_slice()[place].clone());
                if let Some(place) = place {
                    self.pay_for_change(&items)?;
                    items.change(|all| {
                        all.swap_remove(place);
                    });
                }
                self.taken(ty, taken, as_list(items))
            }
            ("contains" | "index_of", [value]) => {
                let mut found = None;
                for (place, item) in items.as_slice().iter().enumerate() {
                    if self.are_equal(item, value)? {
                        found = Some(place);
                        break;
                    }
                }
                match name {
                    "contains" => Ok(Value::Bool(found.is_some())),
                    _ => self.option(ty, found.map(whole)),
                }
            }
            ("reverse", []) => {
                self.pay_for_change(&items)?;
                items.change(|all| all.reverse());
                Ok(as_list(items))
            }
            ("slice", [Value::Int { value: start, .. }, Value::Int { value: end, .. }]) => {
                // A bound outside of the list is the end that is next to it.
                let clamped = |bound: &ExactInt| match bound.is_negative() {
                    true => 0,
                    false => bound.magnitude().min(length as u128) as usize,
                };
                let start = clamped(start);
                Ok(as_list(items.part(start..clamped(end).max(start))))
            }
            ("append", [Value::List { items: more, .. }]) => {
                self.pay_for_change(&items)?;
                self.pay_for_all(more.as_slice())?;
                items.change(|all| all.extend_from_slice(more.as_slice()));
                Ok(as_list(items))
            }
            ("clear", []) => Ok(as_list(items.part(0..0))),
            ("reserve", [room]) if has_room(room) => Ok(as_list(items)),
            ("shrink_to_fit", []) => Ok(as_list(items)),
            ("try_reserve", [room]) if has_room(room) => {
                self.tuple(ty, vec![whole(0), as_list(items)])
            }
            _ => Err(Stop::Unknown),
        }
    }

    /// `items` without the element at `place`.
    fn without(&mut self, mut items: Items, place: Option<usize>) -> Result<Items, Stop<'p>> {
        let length = items.len();
        Ok(match place {
            None => items,
            Some(0) => items.part(1..length),
            Some(place) if place + 1 == length => items.part(0..place),
            Some(place) => {
                self.pay_for_change(&items)?;
                items.change(|all| {
                    all.remove(place);
                });
                items
            }
        })
    }

    /// `(taken, rest)` of the tuple type `ty`.
    fn taken(&mut self, ty: &Type, taken: Option<Value>, rest: Value) -> Result<Value, Stop<'p>> {
        let option = self.part_type(ty, 0).ok_or(Stop::Unknown)?;
        let taken = self.option(&option, taken)?;
        self.tuple(ty, vec![taken, rest])
    }

    /// The list type with elements of the type `element` has the name of `ty`.
    pub(super) fn list_of(&self, ty: &Type, items: Vec<Value>) -> Result<Value, Stop<'p>> {
        match ty {
            Type::Other(name) if base_of(name) == "Vec" => Ok(Value::List {
                ty: DataName::clone(name),
                items: Items::new(items),
            }),
            _ => Err(Stop::Unknown),
        }
    }
}

/// Whether each computer has room for so many elements. A negative number is no room.
fn has_room(room: &Value) -> bool {
    let is_small = |value: &ExactInt| value.is_negative() || value.magnitude() <= MAX_ROOM;
    matches!(room, Value::Int { value, .. } if is_small(value))
}
