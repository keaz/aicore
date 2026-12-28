//! The report as JSON. A function of the short form is one line, and so is each place of
//! the full form. That is less text for a reader, and `diff` shows what changed.

use std::io::{self, Write};

use serde::Serialize;
use serde_json::ser::{Formatter, PrettyFormatter, Serializer};

use super::{Form, Report};
use crate::telemetry;

/// The depth of a function in the report: `{"programs": [{"functions": [{`.
const FUNCTION_DEPTH: usize = 5;

pub fn to_json(report: &Report) -> serde_json::Result<String> {
    let depth = match report.form {
        Form::Short => FUNCTION_DEPTH,
        // The places are in a list in the function.
        Form::Full => FUNCTION_DEPTH + 2,
    };
    telemetry::timed("cost", "json", || one_line_from(depth, report))
}

/// JSON with each value from `depth` on in one line.
pub fn one_line_from(depth: usize, value: &impl Serialize) -> serde_json::Result<String> {
    let mut out = Vec::new();
    let formatter = OneLineFrom {
        depth,
        open: 0,
        above: PrettyFormatter::new(),
    };
    value.serialize(&mut Serializer::with_formatter(&mut out, formatter))?;
    Ok(String::from_utf8(out).expect("JSON is UTF-8"))
}

/// Writes each value from a depth on in one line, and those above as usual.
struct OneLineFrom {
    depth: usize,
    /// How many arrays and objects are open.
    open: usize,
    above: PrettyFormatter<'static>,
}

impl OneLineFrom {
    fn is_one_line(&self) -> bool {
        self.open >= self.depth
    }

    fn comma<W: ?Sized + Write>(writer: &mut W, first: bool) -> io::Result<()> {
        writer.write_all(if first { b"" } else { b"," })
    }
}

impl Formatter for OneLineFrom {
    fn begin_array<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.open += 1;
        match self.is_one_line() {
            true => writer.write_all(b"["),
            false => self.above.begin_array(writer),
        }
    }

    fn end_array<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        let is_one_line = self.is_one_line();
        self.open -= 1;
        match is_one_line {
            true => writer.write_all(b"]"),
            false => self.above.end_array(writer),
        }
    }

    fn begin_array_value<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        match self.is_one_line() {
            true => Self::comma(w, first),
            false => self.above.begin_array_value(w, first),
        }
    }

    fn end_array_value<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        match self.is_one_line() {
            true => Ok(()),
            false => self.above.end_array_value(writer),
        }
    }

    fn begin_object<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.open += 1;
        match self.is_one_line() {
            true => writer.write_all(b"{"),
            false => self.above.begin_object(writer),
        }
    }

    fn end_object<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        let is_one_line = self.is_one_line();
        self.open -= 1;
        match is_one_line {
            true => writer.write_all(b"}"),
            false => self.above.end_object(writer),
        }
    }

    fn begin_object_key<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        match self.is_one_line() {
            true => Self::comma(w, first),
            false => self.above.begin_object_key(w, first),
        }
    }

    fn begin_object_value<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        match self.is_one_line() {
            true => writer.write_all(b":"),
            false => self.above.begin_object_value(writer),
        }
    }

    fn end_object_value<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        match self.is_one_line() {
            true => Ok(()),
            false => self.above.end_object_value(writer),
        }
    }
}
