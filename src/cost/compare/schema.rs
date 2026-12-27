//! Checks a saved ownership report against the published schema of its form,
//! `docs/agent-tooling/schemas/ownership-report.schema.json`. The reader and the schema
//! cannot say different things then, and a report without a field is never an answer.
//!
//! It knows the keywords that the schema uses, and a test fails for any other one.

use std::fmt::Write;

use serde_json::{Map, Value};

const SCHEMA: &str =
    include_str!("../../../docs/agent-tooling/schemas/ownership-report.schema.json");

/// What is wrong with a report, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// `programs[0].functions[2].sites`.
    pub field: String,
    /// The rest of a sentence that starts with the field: `is missing`.
    pub what: String,
}

pub struct Schema {
    root: Value,
    /// A report with a newer second number can have more words than this schema knows.
    /// More fields are fine in every report.
    has_new_words: bool,
}

impl Schema {
    pub fn of_reports(has_new_words: bool) -> Self {
        let root = serde_json::from_str(SCHEMA).expect("the schema is JSON");
        Self {
            root,
            has_new_words,
        }
    }

    /// The first thing in `report` that the form does not allow.
    pub fn check(&self, report: &Value) -> Result<(), Problem> {
        self.check_at(&self.root, report, &mut String::new())
    }

    fn check_at(&self, schema: &Value, value: &Value, at: &mut String) -> Result<(), Problem> {
        let problem = |what: String| {
            Err(Problem {
                field: at.clone(),
                what,
            })
        };
        if let Some(name) = schema["$ref"].as_str() {
            let target = self.root.pointer(name.trim_start_matches('#'));
            return self.check_at(target.expect("a definition"), value, at);
        }
        if let Some(types) = schema.get("type") {
            let types = strings(types);
            if !types.iter().any(|name| has_type(value, name)) {
                let types = types.join(" or ");
                return problem(format!("is {} and not {types}", type_of(value)));
            }
        }
        let words = match (schema.get("const"), &schema["enum"]) {
            (Some(word), _) => Some(std::slice::from_ref(word)),
            (None, words) => words.as_array().map(Vec::as_slice),
        };
        if words.is_some_and(|words| !self.has_new_words && !words.contains(value)) {
            return problem(format!("cannot be {value}"));
        }
        // A rule for texts or for numbers says nothing about another type, such as `null`.
        let is_fine = match value {
            Value::String(text) => schema["pattern"]
                .as_str()
                .is_none_or(|pattern| has_pattern(text, pattern)),
            Value::Number(number) => {
                let number = number.as_f64().unwrap_or(f64::NAN);
                let limit = |name: &str| schema[name].as_f64();
                limit("minimum").is_none_or(|least| number >= least)
                    && limit("maximum").is_none_or(|most| number <= most)
            }
            _ => true,
        };
        if !is_fine {
            return problem(format!("cannot be {value}"));
        }
        if let Some(choices) = schema["anyOf"].as_array() {
            let mut results = choices.iter().map(|it| self.check_at(it, value, at));
            let first = results.next().unwrap_or(Ok(()));
            if first.is_err() && !results.any(|it| it.is_ok()) {
                return first;
            }
        }
        match value {
            Value::Array(items) => self.check_items(schema, items, at),
            Value::Object(fields) => self.check_fields(schema, fields, at),
            _ => Ok(()),
        }
    }

    fn check_items(&self, schema: &Value, items: &[Value], at: &mut String) -> Result<(), Problem> {
        let problem = |what: String| {
            Err(Problem {
                field: at.clone(),
                what,
            })
        };
        if (items.len() as u64) < schema["minItems"].as_u64().unwrap_or(0) {
            return problem("has too few items".to_string());
        }
        if schema["uniqueItems"] == true {
            let again = (1..items.len()).find(|&index| items[..index].contains(&items[index]));
            if let Some(index) = again {
                return problem(format!("has {} twice", items[index]));
            }
        }
        if let Some(of_items) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                within(at, &format!("[{index}]"), |at| {
                    self.check_at(of_items, item, at)
                })?;
            }
        }
        Ok(())
    }

    fn check_fields(
        &self,
        schema: &Value,
        fields: &Map<String, Value>,
        at: &mut String,
    ) -> Result<(), Problem> {
        let missing = |at: &mut String, name: &str| {
            within(at, &step(name), |at| {
                Err(Problem {
                    field: at.clone(),
                    what: "is missing".to_string(),
                })
            })
        };
        for name in strings(&schema["required"]) {
            if !fields.contains_key(name) {
                return missing(at, name);
            }
        }
        for (name, others) in schema["dependencies"].as_object().into_iter().flatten() {
            for other in strings(others) {
                if fields.contains_key(name) && !fields.contains_key(other) {
                    return missing(at, other);
                }
            }
        }
        for (name, value) in fields {
            within(at, &step(name), |at| {
                if let Some(of_names) = schema.get("propertyNames") {
                    self.check_at(of_names, &Value::String(name.clone()), at)?;
                }
                let more = schema
                    .get("additionalProperties")
                    .filter(|it| it.is_object());
                match schema["properties"].get(name).or(more) {
                    Some(of_field) => self.check_at(of_field, value, at),
                    None => Ok(()),
                }
            })?;
        }
        Ok(())
    }
}

/// Runs `check` with one more step in the path.
fn within(
    at: &mut String,
    step: &str,
    check: impl FnOnce(&mut String) -> Result<(), Problem>,
) -> Result<(), Problem> {
    let length = at.len();
    let step = match length {
        0 => step.trim_start_matches('.'),
        _ => step,
    };
    at.push_str(step);
    let result = check(at);
    at.truncate(length);
    result
}

/// The step to a field: `.sites`, or `["a b"]` for a name that is no word.
fn step(name: &str) -> String {
    let mut step = String::new();
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let _ = match !name.is_empty() && name.chars().all(is_word) {
        true => write!(step, ".{name}"),
        false => write!(step, "[{}]", Value::from(name)),
    };
    step
}

/// One string, or a list of them.
fn strings(value: &Value) -> Vec<&str> {
    match value {
        Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
        _ => value.as_str().into_iter().collect(),
    }
}

fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        // A number above the largest `u64` is read as a float.
        Value::Number(number) if number.as_f64().is_some_and(|it| it.fract() == 0.0) => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn has_type(value: &Value, name: &str) -> bool {
    let found = type_of(value);
    found == name || (name == "number" && found == "integer")
}

/// The patterns of the schema.
fn has_pattern(text: &str, pattern: &str) -> bool {
    match pattern {
        "^[0-9a-f]{64}$" => {
            let is_digit = |c: u8| matches!(c, b'0'..=b'9' | b'a'..=b'f');
            text.len() == 64 && text.bytes().all(is_digit)
        }
        _ => {
            // `^2\.[0-9]+$`
            let start = pattern.trim_start_matches('^').split('\\').next();
            let rest = text.strip_prefix(start.unwrap_or_default());
            let number = rest.and_then(|rest| rest.strip_prefix('.'));
            number.is_some_and(|it| !it.is_empty() && it.bytes().all(|c| c.is_ascii_digit()))
        }
    }
}

#[cfg(test)]
mod tests {
    use jsonschema::JSONSchema;
    use serde_json::json;

    use super::*;

    const REPORT: &str = include_str!("../../../examples/agent/protocol_ownership.json");
    /// It has lists that a loop fills, a second owner and calls of closures.
    const LARGE_REPORT: &str = include_str!("../../../benchmarks/memory/ownership/text.json");
    const KEYWORDS: &[&str] = &[
        "$defs",
        "$id",
        "$ref",
        "$schema",
        "additionalProperties",
        "anyOf",
        "const",
        "dependencies",
        "description",
        "enum",
        "items",
        "maximum",
        "minItems",
        "minimum",
        "pattern",
        "properties",
        "propertyNames",
        "required",
        "title",
        "type",
        "uniqueItems",
    ];

    fn assert_known(schema: &Value) {
        let Value::Object(fields) = schema else {
            return;
        };
        for (keyword, value) in fields {
            assert!(KEYWORDS.contains(&keyword.as_str()), "{keyword}: {value}");
            match keyword.as_str() {
                "$defs" | "properties" => {
                    value
                        .as_object()
                        .into_iter()
                        .flatten()
                        .for_each(|(_, it)| assert_known(it));
                }
                "anyOf" => value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .for_each(assert_known),
                "additionalProperties" | "items" | "propertyNames" => assert_known(value),
                "pattern" => {
                    let known = ["^2\\.[0-9]+$", "^[0-9a-f]{64}$"];
                    assert!(known.contains(&value.as_str().expect("a pattern")));
                }
                "minimum" | "maximum" => assert!(value.is_u64(), "{value}"),
                _ => {}
            }
        }
    }

    /// The pointers to all values in `value`.
    fn places(value: &Value, at: &str, found: &mut Vec<String>) {
        found.push(at.to_string());
        match value {
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    places(item, &format!("{at}/{index}"), found);
                }
            }
            Value::Object(fields) => {
                for (name, field) in fields {
                    places(field, &format!("{at}/{name}"), found);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn every_keyword_of_the_schema_is_checked() {
        assert_known(&Schema::of_reports(false).root);
    }

    #[test]
    fn the_reader_and_the_schema_refuse_the_same_reports() {
        let schema = Schema::of_reports(false);
        let published = JSONSchema::compile(&schema.root).expect("a schema");
        for text in [REPORT, LARGE_REPORT] {
            let report: Value = serde_json::from_str(text).expect("JSON");
            let mut all = Vec::new();
            places(&report, "", &mut all);
            let mut refused = 0;
            let mut same = |changed: &Value, what: &str| {
                let result = schema.check(changed);
                let is_valid = published.is_valid(changed);
                assert_eq!(result.is_ok(), is_valid, "{what}: {result:?}");
                refused += usize::from(result.is_err());
            };
            same(&report, "the report");
            for place in &all[1..] {
                let (above, name) = place.rsplit_once('/').expect("a value above");
                let mut changed = report.clone();
                match changed.pointer_mut(above) {
                    Some(Value::Object(fields)) => drop(fields.remove(name)),
                    Some(Value::Array(items)) => {
                        let index: usize = name.parse().expect("an index");
                        items.push(items[index].clone());
                    }
                    _ => unreachable!("{place}"),
                }
                same(&changed, place);
                for other in [
                    json!(null),
                    json!(-1),
                    json!(1.5),
                    json!(1e20),
                    json!("x"),
                    json!([1]),
                ] {
                    let mut changed = report.clone();
                    *changed.pointer_mut(place).expect("the value") = other.clone();
                    same(&changed, &format!("{place} = {other}"));
                }
            }
            assert!(all.len() > 100 && refused > all.len(), "{refused}");
        }
    }

    #[test]
    fn a_problem_has_its_place() {
        let of = |edit: &dyn Fn(&mut Value)| {
            let mut report: Value = serde_json::from_str(REPORT).expect("JSON");
            edit(&mut report);
            let old = Schema::of_reports(false).check(&report);
            (old, Schema::of_reports(true).check(&report))
        };
        let problem = |field: &str, what: &str| {
            Err(Problem {
                field: field.to_string(),
                what: what.to_string(),
            })
        };
        let missing = of(&|it| drop(it["programs"][0].as_object_mut().unwrap().remove("input")));
        let expected = problem("programs[0].input", "is missing");
        assert_eq!(missing, (expected.clone(), expected));
        let (other_type, _) = of(&|it| it["error"] = json!("none"));
        assert_eq!(other_type, problem("error", "is string and not object"));
        // A newer report can have a new word and a new field.
        let place = "programs[0].functions[0].possible[0]";
        let new_word = of(&|it| it["programs"][0]["functions"][0]["possible"][0] = json!("move"));
        assert_eq!(new_word, (problem(place, "cannot be \"move\""), Ok(())));
        assert_eq!(of(&|it| it["color"] = json!("red")), (Ok(()), Ok(())));
        let name = of(&|it| it["programs"][0]["functions"][0]["witnesses"]["a b"] = json!({}));
        let place = "programs[0].functions[0].witnesses[\"a b\"]";
        assert_eq!(name.0, problem(place, "cannot be \"a b\""));
    }
}
