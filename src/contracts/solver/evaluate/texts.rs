//! Texts in the run of a function: the functions of `std.string` and `std.char`.
//!
//! The rules are those of the `aic_rt_string_*` and `aic_rt_char_*` functions in the C
//! runtime. A text of a run is always UTF-8. How a float becomes a text is not known
//! here, and neither are the letters outside of ASCII in the other case.

use super::lists::whole;
use super::{ExactInt, Run, Stop, Value};
use crate::const_eval::IntKind;
use crate::contracts::solver::program::Type;

/// The longest text that `repeat` makes.
const MAX_LENGTH: usize = 1 << 20;

/// The white space of the runtime, which is that of Unicode.
fn is_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}'..='\u{D}'
            | ' '
            | '\u{85}'
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// The number in `text`, or the message of `string.parse_int`.
fn parsed(text: &str) -> Result<ExactInt, &'static str> {
    let text = text.trim_matches(is_space);
    if text.is_empty() {
        return Err("invalid integer: empty");
    }
    let is_negative = text.starts_with('-');
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    if digits.is_empty() {
        return Err("invalid integer: no digits");
    }
    let mut number = Some(0u128);
    for c in digits.chars() {
        let digit = c.to_digit(10).ok_or("invalid integer: invalid character")?;
        let next = number.and_then(|it| it.checked_mul(10)?.checked_add(u128::from(digit)));
        number = next;
        let number = number.map(|it| ExactInt::new(is_negative, it));
        if !number.is_some_and(|it| IntKind::INT.contains(it)) {
            return Err("invalid integer: overflow");
        }
    }
    let number = number.map(|it| ExactInt::new(is_negative, it));
    number.ok_or("invalid integer: overflow")
}

/// The characters from `start` to `end`, each moved to the closest one in the text.
fn part(text: &str, start: &ExactInt, end: &ExactInt) -> String {
    let count = text.chars().count();
    let clamped = |bound: &ExactInt| match bound.is_negative() {
        true => 0,
        false => bound.magnitude().min(count as u128) as usize,
    };
    let start = clamped(start);
    let length = clamped(end).saturating_sub(start);
    text.chars().skip(start).take(length).collect()
}

fn text(value: impl Into<String>) -> Value {
    Value::Text(value.into())
}

impl<'p> Run<'p, '_> {
    /// The function `name` of `std.string`, without "aic_string_" and "_intrinsic". The
    /// result has the type `ty`.
    pub(super) fn text_function(
        &mut self,
        name: &str,
        args: &[Value],
        ty: &Type,
    ) -> Result<Value, Stop<'p>> {
        for arg in args {
            if let Value::Text(text) = arg {
                self.pay(text.len() / 16)?;
            }
        }
        let value = match (name, args) {
            ("len", [Value::Text(s)]) => whole(s.len()),
            ("contains", [Value::Text(s), Value::Text(part)]) => Value::Bool(s.contains(part)),
            ("starts_with", [Value::Text(s), Value::Text(part)]) => {
                Value::Bool(s.starts_with(part))
            }
            ("ends_with", [Value::Text(s), Value::Text(part)]) => Value::Bool(s.ends_with(part)),
            ("index_of", [Value::Text(s), Value::Text(part)]) => {
                return self.option(ty, s.find(part).map(whole));
            }
            ("last_index_of", [Value::Text(s), Value::Text(part)]) => {
                return self.option(ty, s.rfind(part).map(whole));
            }
            (
                "substring",
                [Value::Text(s), Value::Int { value: start, .. }, Value::Int { value: end, .. }],
            ) => text(part(s, start, end)),
            ("char_at", [Value::Text(s), Value::Int { value, .. }]) => {
                let place = usize::try_from(value.magnitude()).ok();
                let place = place.filter(|_| !value.is_negative());
                let found = place.and_then(|place| s.chars().nth(place));
                return self.option(ty, found.map(text));
            }
            ("split", [Value::Text(s), Value::Text(by)]) => {
                let parts = match by.is_empty() {
                    true => vec![text(s)],
                    false => s.split(by.as_str()).map(text).collect(),
                };
                self.pay_for_all(&parts)?;
                return self.list_of(ty, parts);
            }
            ("split_first", [Value::Text(s), Value::Text(by)]) => {
                let parts = match by.is_empty() {
                    true => None,
                    false => s.split_once(by.as_str()),
                };
                let parts = match (parts, self.payload_type(ty, "Some")) {
                    (None, _) => None,
                    (Some((start, rest)), Some(list)) => {
                        Some(self.list_of(&list, vec![text(start), text(rest)])?)
                    }
                    (Some(_), None) => return Err(Stop::Unknown),
                };
                return self.option(ty, parts);
            }
            ("trim", [Value::Text(s)]) => text(s.trim_matches(is_space)),
            ("trim_start", [Value::Text(s)]) => text(s.trim_start_matches(is_space)),
            ("trim_end", [Value::Text(s)]) => text(s.trim_end_matches(is_space)),
            ("to_upper", [Value::Text(s)]) if s.is_ascii() => text(s.to_ascii_uppercase()),
            ("to_lower", [Value::Text(s)]) if s.is_ascii() => text(s.to_ascii_lowercase()),
            ("replace", [Value::Text(s), Value::Text(from), Value::Text(to)]) => {
                if from.is_empty() {
                    return Ok(text(s));
                }
                let count = s.matches(from.as_str()).count();
                self.pay(count.saturating_mul(to.len()) / 16)?;
                text(s.replace(from.as_str(), to))
            }
            ("repeat", [Value::Text(s), Value::Int { value, .. }]) => {
                if value.is_negative() || s.is_empty() {
                    return Ok(text(""));
                }
                let count = usize::try_from(value.magnitude()).ok();
                let count = count.filter(|it| it.saturating_mul(s.len()) <= MAX_LENGTH);
                let count = count.ok_or(Stop::Unknown)?;
                self.pay(count * s.len() / 16)?;
                text(s.repeat(count))
            }
            ("parse_int", [Value::Text(s)]) => {
                return match parsed(s) {
                    Ok(value) => {
                        let kind = IntKind::INT;
                        self.variant_value(ty, "Ok", Some(Value::Int { value, kind }))
                    }
                    Err(message) => self.variant_value(ty, "Err", Some(text(message))),
                };
            }
            ("int_to_string", [Value::Int { value, .. }]) => text(value.to_string()),
            ("bool_to_string", [Value::Bool(value)]) => text(value.to_string()),
            ("is_ascii", [Value::Text(s)]) => Value::Bool(s.is_ascii()),
            ("is_valid_utf8", [Value::Text(_)]) => Value::Bool(true),
            ("bytes_to_string_lossy", [Value::Text(s)]) => text(s),
            ("join", [Value::List { items, .. }, Value::Text(between)]) => {
                let mut parts = Vec::new();
                for item in items.as_slice() {
                    let Value::Text(part) = item else {
                        return Err(Stop::Unknown);
                    };
                    self.pay((part.len() + between.len()) / 16)?;
                    parts.push(part.as_str());
                }
                self.pay(parts.len() / 16)?;
                text(parts.join(between))
            }
            _ => return Err(Stop::Unknown),
        };
        Ok(value)
    }

    /// The function `name` of `std.char`, without "aic_char_" and "_intrinsic".
    pub(super) fn char_function(
        &mut self,
        name: &str,
        args: &[Value],
        ty: &Type,
    ) -> Result<Value, Stop<'p>> {
        match (name, args) {
            ("is_digit", [Value::Char(c)]) => Ok(Value::Bool(c.is_ascii_digit())),
            ("is_alpha", [Value::Char(c)]) => Ok(Value::Bool(c.is_ascii_alphabetic())),
            ("is_whitespace", [Value::Char(c)]) => Ok(Value::Bool(is_space(*c))),
            ("to_int", [Value::Char(c)]) => Ok(whole(*c as usize)),
            ("int_to_char", [Value::Int { value, .. }]) => {
                let code = u32::try_from(value.magnitude()).ok();
                let code = code.filter(|_| !value.is_negative());
                let found = code.and_then(char::from_u32);
                self.option(ty, found.map(Value::Char))
            }
            ("chars", [Value::Text(s)]) => {
                self.pay(s.len() / 8)?;
                let chars = s.chars().map(Value::Char);
                self.list_of(ty, chars.collect())
            }
            ("from_chars", [Value::List { items, .. }]) => {
                self.pay(items.len() / 8)?;
                let chars = items.as_slice().iter().map(|item| match item {
                    Value::Char(c) => Ok(*c),
                    _ => Err(Stop::Unknown),
                });
                Ok(Value::Text(chars.collect::<Result<_, _>>()?))
            }
            _ => Err(Stop::Unknown),
        }
    }

    /// The text of `value` in an f-string.
    pub(super) fn shown(&self, value: &Value) -> Result<String, Stop<'p>> {
        match value {
            Value::Text(text) => Ok(text.clone()),
            Value::Int { value, .. } => Ok(value.to_string()),
            Value::Bool(value) => Ok(value.to_string()),
            Value::Char(value) => Ok(value.to_string()),
            _ => Err(Stop::Unknown),
        }
    }
}
