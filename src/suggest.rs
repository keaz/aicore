//! "Did you mean" support shared by the resolver and the type checker.
//!
//! Two sources of suggestions exist:
//!
//! - [`closest_name`] picks the nearest candidate by edit distance from a
//!   symbol table (locals, fields, functions, methods).
//! - [`std_alias`] maps names that agents commonly guess from other
//!   languages (`println`, `to_uppercase`, `Vec::new`) to the AICore std
//!   name, where edit distance is too far to find it.

/// Edit distance counted in Unicode scalar values. Two neighbours in the wrong
/// order (`tset`) are one edit.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a_chars = a.chars().collect::<Vec<_>>();
    let b_chars = b.chars().collect::<Vec<_>>();
    let mut before_prev = vec![0usize; b_chars.len() + 1];
    let mut prev = (0..=b_chars.len()).collect::<Vec<_>>();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (curr[j] + 1).min(prev[j + 1] + 1).min(prev[j] + cost);
            if i > 0 && j > 0 && *ca == b_chars[j - 1] && a_chars[i - 1] == *cb {
                curr[j + 1] = curr[j + 1].min(before_prev[j - 1] + 1);
            }
        }
        std::mem::swap(&mut before_prev, &mut prev);
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

/// Largest edit distance accepted for a name of this length: 1 for names
/// up to 4 characters, 2 up to 7, 3 beyond.
pub fn distance_limit(name: &str) -> usize {
    match name.chars().count() {
        0..=4 => 1,
        5..=7 => 2,
        _ => 3,
    }
}

/// The candidate closest to `name`, or `None` when nothing is within
/// [`distance_limit`]. A case-insensitive exact match wins. Ties go to the
/// lexicographically smallest candidate, so the result is deterministic.
/// `name` itself is never suggested, and neither is a name that only the compiler can write.
pub fn closest_name<'a, I>(name: &str, candidates: I) -> Option<String>
where
    I: IntoIterator<Item = &'a str>,
{
    let lowered = name.to_lowercase();
    let limit = distance_limit(name);
    let mut best: Option<(usize, &str)> = None;
    for candidate in candidates {
        let is_added = candidate.contains(crate::type_names::is_marker);
        if candidate == name || candidate.is_empty() || is_added {
            continue;
        }
        let candidate_lowered = candidate.to_lowercase();
        let distance = if candidate_lowered == lowered {
            0
        } else {
            edit_distance(&lowered, &candidate_lowered)
        };
        if distance > limit {
            continue;
        }
        let better = match best {
            None => true,
            Some((best_distance, best_name)) => {
                distance < best_distance || (distance == best_distance && candidate < best_name)
            }
        };
        if better {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, candidate)| candidate.to_string())
}

/// A std name to use instead of a guessed one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StdAlias {
    /// The replacement text for the guessed name.
    pub replacement: &'static str,
    /// The std module that declares the replacement, when it needs an import.
    pub module: Option<&'static str>,
}

const fn alias(replacement: &'static str, module: Option<&'static str>) -> StdAlias {
    StdAlias {
        replacement,
        module,
    }
}

/// Known guesses for free function calls. `arg_type` is the checked type of
/// the first argument, when there is one; it picks the `print` variant.
/// The replacement takes the place of the callee only, so the call keeps
/// its arguments.
pub fn std_callable_alias(name: &str, arg_type: Option<&str>) -> Option<StdAlias> {
    let print_suffix = || match arg_type.map(str::trim) {
        Some("Int") => "int",
        Some("Float" | "Float64") => "float",
        Some("Bool") => "bool",
        _ => "str",
    };
    let io = Some("std.io");
    match name {
        "println" | "puts" | "print_line" | "printLine" => match print_suffix() {
            "int" => Some(alias("println_int", io)),
            "bool" => Some(alias("println_bool", io)),
            // std.io has no `println_float`.
            "float" => None,
            _ => Some(alias("println_str", io)),
        },
        "print" | "write" => Some(alias(
            match print_suffix() {
                "int" => "print_int",
                "float" => "print_float",
                "bool" => "print_bool",
                _ => "print_str",
            },
            io,
        )),
        "eprintln" | "eprint" => Some(alias(
            match print_suffix() {
                "int" => "eprint_int",
                _ => "eprint_str",
            },
            io,
        )),
        "Vec::new" | "Vec.new" | "vec!" => Some(alias("vec.new_vec", Some("std.vec"))),
        "Vec::with_capacity" | "Vec.with_capacity" => {
            Some(alias("vec.new_vec_with_capacity", Some("std.vec")))
        }
        "Box::new" | "Box.new" | "Box" => Some(alias("box.new_box", Some("std.box"))),
        "Map::new" | "Map.new" | "HashMap::new" | "HashMap.new" => {
            Some(alias("map.new_map", Some("std.map")))
        }
        "Set::new" | "Set.new" | "HashSet::new" | "HashSet.new" => {
            Some(alias("set.new_set", Some("std.set")))
        }
        "Deque::new" | "Deque.new" | "VecDeque::new" | "VecDeque.new" => {
            Some(alias("deque.new_deque", Some("std.deque")))
        }
        "to_string" | "str" | "String::from" => match arg_type.map(str::trim) {
            Some("Int") => Some(alias("int_to_string", Some("std.string"))),
            Some("Float" | "Float64") => Some(alias("float_to_string", Some("std.string"))),
            Some("Bool") => Some(alias("bool_to_string", Some("std.string"))),
            _ => None,
        },
        "parseInt" | "parse_int" | "atoi" => Some(alias("parse_int", Some("std.string"))),
        _ => None,
    }
}

/// Known guesses for method calls on a receiver whose base type name is
/// `receiver`. For `Int.to_string` the replacement is a free function; see
/// [`StdMethodAlias::Function`].
pub fn std_method_alias(receiver: &str, method: &str) -> Option<StdMethodAlias> {
    use StdMethodAlias::{Function, Help, Method};
    let string = Some("std.string");
    match (receiver, method) {
        ("String", "to_uppercase" | "upper" | "toUpperCase") => Some(Method("to_upper", string)),
        ("String", "to_lowercase" | "lower" | "toLowerCase") => Some(Method("to_lower", string)),
        ("String", "length" | "size" | "count") => Some(Method("len", string)),
        ("String", "strip") => Some(Method("trim", string)),
        ("String", "startsWith") => Some(Method("starts_with", string)),
        ("String", "endsWith") => Some(Method("ends_with", string)),
        ("String", "includes" | "contains_str") => Some(Method("contains", string)),
        ("String", "parse" | "parse_i64") => Some(Method("parse_int", string)),
        ("Vec", "length" | "size" | "count") => Some(Method("len", Some("std.vec"))),
        ("Vec", "push_back" | "append_one" | "add") => Some(Method("push", Some("std.vec"))),
        ("Vec", "includes") => Some(Method("contains", Some("std.vec"))),
        ("Vec", "at") => Some(Method("get", Some("std.vec"))),
        ("Map" | "Set" | "Deque", "length" | "size" | "count") => Some(Method("len", None)),
        ("Int", "to_string" | "toString") => Some(Function("int_to_string", string)),
        ("Float" | "Float64", "to_string" | "toString") => {
            Some(Function("float_to_string", string))
        }
        ("Bool", "to_string" | "toString") => Some(Function("bool_to_string", string)),
        ("Option", "unwrap" | "expect") => Some(Help(
            "`Option` has no `unwrap`; use `unwrap_or(fallback)` or `match` on `Some`/`None`",
        )),
        ("Result", "unwrap" | "expect") => Some(Help(
            "`Result` has no `unwrap`; use `unwrap_or(fallback)`, `?` or `match` on `Ok`/`Err`",
        )),
        _ => None,
    }
}

/// Replacement for a guessed method name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StdMethodAlias {
    /// Call this method instead (same receiver and arguments).
    Method(&'static str, Option<&'static str>),
    /// Call this free function with the receiver as its only argument.
    Function(&'static str, Option<&'static str>),
    /// No direct replacement; this help explains what to do.
    Help(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_distance_counts_insertions_deletions_and_substitutions() {
        assert_eq!(edit_distance("", ""), 0);
        assert_eq!(edit_distance("age", "agee"), 1);
        assert_eq!(edit_distance("count", "countr"), 1);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
        assert_eq!(edit_distance("tset", "test"), 1);
        assert_eq!(edit_distance("abcd", "badc"), 2);
        assert_eq!(edit_distance("é", "e"), 1);
    }

    #[test]
    fn both_names_of_float64_get_the_same_help() {
        for float in ["Float", "Float64"] {
            assert!(std_callable_alias("println", Some(float)).is_none());
            let print = std_callable_alias("print", Some(float)).expect("print");
            assert_eq!(print.replacement, "print_float");
            assert!(std_method_alias(float, "to_string").is_some());
        }
    }

    #[test]
    fn closest_name_respects_the_length_limit_and_breaks_ties_by_name() {
        assert_eq!(
            closest_name("agee", ["name", "age"].iter().copied()),
            Some("age".to_string())
        );
        assert_eq!(closest_name("xyz", ["name", "age"].iter().copied()), None);
        // Equal distance, a swap is one edit too: the smaller name wins.
        assert_eq!(
            closest_name("cat", ["bat", "act", "cut"].iter().copied()),
            Some("act".to_string())
        );
        // Case-insensitive exact match wins over a closer-looking name.
        assert_eq!(
            closest_name("Count", ["count", "Coun"].iter().copied()),
            Some("count".to_string())
        );
        // The name itself is never suggested.
        assert_eq!(closest_name("age", ["age"].iter().copied()), None);
    }

    #[test]
    fn callable_aliases_pick_the_print_variant_from_the_argument_type() {
        assert_eq!(
            std_callable_alias("println", Some("String")).map(|a| a.replacement),
            Some("println_str")
        );
        assert_eq!(
            std_callable_alias("println", Some("Int")).map(|a| a.replacement),
            Some("println_int")
        );
        assert_eq!(
            std_callable_alias("print", Some("Bool")).map(|a| a.replacement),
            Some("print_bool")
        );
        assert_eq!(
            std_callable_alias("Vec::new", None).map(|a| a.replacement),
            Some("vec.new_vec")
        );
        assert_eq!(
            std_callable_alias("Box::new", None).map(|a| a.replacement),
            Some("box.new_box")
        );
        assert_eq!(std_callable_alias("to_string", Some("Vec[Int]")), None);
        assert_eq!(std_callable_alias("frobnicate", None), None);
    }

    #[test]
    fn method_aliases_cover_common_guesses() {
        assert_eq!(
            std_method_alias("String", "to_uppercase"),
            Some(StdMethodAlias::Method("to_upper", Some("std.string")))
        );
        assert_eq!(
            std_method_alias("Int", "to_string"),
            Some(StdMethodAlias::Function(
                "int_to_string",
                Some("std.string")
            ))
        );
        assert!(matches!(
            std_method_alias("Option", "unwrap"),
            Some(StdMethodAlias::Help(_))
        ));
        assert_eq!(std_method_alias("Int", "to_upper"), None);
    }
}
