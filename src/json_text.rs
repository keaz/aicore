//! The JSON text of a program.

use std::io::{self, Write};

use serde::Serialize;
use serde_json::ser::{Formatter, Serializer};

/// The most levels that a line is indented for. The JSON of a program has some levels for
/// each level of the code. With an indentation for each of them, the text of a long
/// `a + b + c ..` is nothing but spaces, and grows with the square of its length.
const MOST_INDENTED_LEVELS: usize = 100;

/// `value` as [`serde_json::to_string_pretty`] writes it, with a limit for the indentation.
pub fn to_indented<T: Serialize>(value: &T) -> serde_json::Result<String> {
    let mut text = Vec::new();
    value.serialize(&mut Serializer::with_formatter(
        &mut text,
        Indented::default(),
    ))?;
    Ok(String::from_utf8(text).expect("JSON is UTF-8"))
}

#[derive(Default)]
struct Indented {
    level: usize,
    /// The list or the object that ends next has something in it.
    has_value: bool,
}

impl Indented {
    fn begin<W: ?Sized + Write>(&mut self, out: &mut W, bracket: &[u8]) -> io::Result<()> {
        self.level += 1;
        self.has_value = false;
        out.write_all(bracket)
    }

    fn end<W: ?Sized + Write>(&mut self, out: &mut W, bracket: &[u8]) -> io::Result<()> {
        self.level -= 1;
        if self.has_value {
            self.new_line(out)?;
        }
        out.write_all(bracket)
    }

    fn begin_value<W: ?Sized + Write>(&self, out: &mut W, is_first: bool) -> io::Result<()> {
        if !is_first {
            out.write_all(b",")?;
        }
        self.new_line(out)
    }

    fn new_line<W: ?Sized + Write>(&self, out: &mut W) -> io::Result<()> {
        out.write_all(b"\n")?;
        for _ in 0..self.level.min(MOST_INDENTED_LEVELS) {
            out.write_all(b"  ")?;
        }
        Ok(())
    }
}

impl Formatter for Indented {
    fn begin_array<W: ?Sized + Write>(&mut self, out: &mut W) -> io::Result<()> {
        self.begin(out, b"[")
    }

    fn end_array<W: ?Sized + Write>(&mut self, out: &mut W) -> io::Result<()> {
        self.end(out, b"]")
    }

    fn begin_array_value<W: ?Sized + Write>(&mut self, out: &mut W, first: bool) -> io::Result<()> {
        self.begin_value(out, first)
    }

    fn end_array_value<W: ?Sized + Write>(&mut self, _: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }

    fn begin_object<W: ?Sized + Write>(&mut self, out: &mut W) -> io::Result<()> {
        self.begin(out, b"{")
    }

    fn end_object<W: ?Sized + Write>(&mut self, out: &mut W) -> io::Result<()> {
        self.end(out, b"}")
    }

    fn begin_object_key<W: ?Sized + Write>(&mut self, out: &mut W, first: bool) -> io::Result<()> {
        self.begin_value(out, first)
    }

    fn begin_object_value<W: ?Sized + Write>(&mut self, out: &mut W) -> io::Result<()> {
        out.write_all(b": ")
    }

    fn end_object_value<W: ?Sized + Write>(&mut self, _: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn a_small_value_looks_like_the_one_of_serde_json() {
        let value = json!({
            "a": [], "b": {}, "c": [1, [2, {"d": null}], []], "e": {"f": "g\n\"", "h": [{}]},
        });
        let expected = serde_json::to_string_pretty(&value).expect("write");
        assert_eq!(to_indented(&value).expect("write"), expected);
    }

    #[test]
    fn the_indentation_of_a_deep_value_has_a_limit() {
        let value = (0..120).fold(json!(1), |inner, _| json!([inner]));
        let text = to_indented(&value).expect("write");
        let widest = text
            .lines()
            .map(|line| line.len() - line.trim_start().len());
        assert_eq!(widest.max(), Some(2 * MOST_INDENTED_LEVELS));
        assert_eq!(serde_json::from_str::<Value>(&text).expect("read"), value);
    }
}
