//! Maps in the run of a function: the functions of `std.map`.
//!
//! A map changes in place, so a value only has the number of its map. All values with
//! this number see a change, as in the program.

use std::cmp::Ordering;

use super::lists::{element_name, whole};
use super::{Run, Stop, Value};
use crate::contracts::solver::program::{DataName, Type};

/// The entries of a map, in the order of the keys.
pub(super) type Entries = Vec<(Value, Value)>;

/// The order of two keys. `None` when the run does not know it: the program can compare
/// the keys with code of its own.
fn order(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::Int { value: a, .. }, Value::Int { value: b, .. }) => Some(a.cmp(b)),
        (Value::Bool(a), Value::Bool(b)) => Some(a.cmp(b)),
        (Value::Text(a), Value::Text(b)) => Some(a.as_bytes().cmp(b.as_bytes())),
        (Value::Char(a), Value::Char(b)) => Some(a.cmp(b)),
        _ => None,
    }
}

/// The place of `key`, or the place where it belongs.
fn find<'p>(entries: &Entries, key: &Value) -> Result<Result<usize, usize>, Stop<'p>> {
    // Also an empty map needs a key that the run can compare.
    order(key, key).ok_or(Stop::Unknown)?;
    let mut is_known = true;
    let place = entries.binary_search_by(|(other, _)| {
        order(other, key).unwrap_or_else(|| {
            is_known = false;
            Ordering::Equal
        })
    });
    is_known.then_some(place).ok_or(Stop::Unknown)
}

impl<'p> Run<'p, '_> {
    /// The function `name` of `std.map`, without "aic_map_" and "_intrinsic". The result
    /// has the type `ty`.
    pub(super) fn map_function(
        &mut self,
        name: &str,
        args: Vec<Value>,
        ty: &Type,
    ) -> Result<Value, Stop<'p>> {
        if let ("new", [], Type::Other(name)) = (name, args.as_slice(), ty) {
            self.maps.push(Entries::new());
            return Ok(Value::Map {
                ty: DataName::clone(name),
                id: self.maps.len() - 1,
            });
        }
        let Some((Value::Map { ty: map, id }, rest)) = args.split_first() else {
            return Err(Stop::Unknown);
        };
        let id = *id;
        let as_map = || Value::Map {
            ty: map.clone(),
            id,
        };
        match (name, rest) {
            ("insert", [key, value]) => {
                let place = find(&self.maps[id], key)?;
                self.pay_for_copy(key)?;
                self.pay_for_copy(value)?;
                let entries = &mut self.maps[id];
                match place {
                    Ok(place) => entries[place].1 = value.clone(),
                    Err(place) => entries.insert(place, (key.clone(), value.clone())),
                }
                self.pay(self.maps[id].len() / 16)?;
                Ok(as_map())
            }
            // The two halves of `update`. The numbers of a place have no meaning here.
            ("take", [key, first]) => {
                let found = find(&self.maps[id], key)?.ok();
                let value = found.map(|place| self.maps[id].remove(place).1);
                self.pay(self.maps[id].len() / 16)?;
                let value = value.unwrap_or_else(|| first.clone());
                self.tuple(ty, vec![whole(0), whole(0), whole(0), key.clone(), value])
            }
            ("put_back", [_, _, _, key, value]) => {
                self.map_function("insert", vec![as_map(), key.clone(), value.clone()], ty)
            }
            ("get", [key]) => {
                let found = find(&self.maps[id], key)?.ok();
                let value = found.map(|place| self.maps[id][place].1.clone());
                self.option(ty, value)
            }
            ("contains_key", [key]) => Ok(Value::Bool(find(&self.maps[id], key)?.is_ok())),
            ("remove", [key]) => {
                if let Ok(place) = find(&self.maps[id], key)? {
                    self.maps[id].remove(place);
                    self.pay(self.maps[id].len() / 16)?;
                }
                Ok(as_map())
            }
            ("clear", []) => {
                self.maps[id].clear();
                Ok(as_map())
            }
            ("size", []) => Ok(whole(self.maps[id].len())),
            ("keys", []) => {
                let keys = self.maps[id].iter().map(|(key, _)| key.clone());
                let keys = keys.collect::<Vec<_>>();
                self.pay_for_all(&keys)?;
                self.list_of(ty, keys)
            }
            ("values", []) => {
                let values = self.maps[id].iter().map(|(_, value)| value.clone());
                let values = values.collect::<Vec<_>>();
                self.pay_for_all(&values)?;
                self.list_of(ty, values)
            }
            ("entries", []) => {
                let Type::Other(list) = ty else {
                    return Err(Stop::Unknown);
                };
                let entry = element_name(list).map(|it| self.type_named(&it));
                let Some(Type::Data(entry)) = entry else {
                    return Err(Stop::Unknown);
                };
                let entries = self.maps[id].iter().map(|(key, value)| Value::Struct {
                    ty: entry.clone(),
                    fields: vec![
                        ("key".to_string(), key.clone()),
                        ("value".to_string(), value.clone()),
                    ],
                });
                let entries = entries.collect::<Vec<_>>();
                self.pay_for_all(&entries)?;
                self.list_of(ty, entries)
            }
            _ => Err(Stop::Unknown),
        }
    }
}
