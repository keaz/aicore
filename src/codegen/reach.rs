//! Which functions a finished module can reach.
//!
//! A module has all functions of the modules that the program imports. A name
//! in the text of a function or of a global counts as a use of it, so the
//! answer is "yes" too often rather than too seldom.

use std::collections::{HashMap, HashSet, VecDeque};

/// The line before a function that C code can call, in an object file or a library.
pub(super) const EXPORTED: &str = "; exported";

/// Follows the names from `main` and the exported functions, and gives the
/// first function that names one of `wanted`.
pub(super) fn first_user_of<'ir>(llvm_ir: &'ir str, wanted: &[&str]) -> Option<&'ir str> {
    let mut uses: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut pending = VecDeque::from(["main"]);
    let mut function = None;
    let mut is_exported = false;
    for line in llvm_ir.lines() {
        if line == "}" {
            function = None;
        } else if line == EXPORTED {
            is_exported = true;
        } else if line.starts_with("define ") || line.starts_with('@') {
            let mut names = names_in(line);
            let Some(name) = names.next() else { continue };
            uses.entry(name).or_default().extend(names);
            if line.starts_with("define ") {
                function = Some(name);
                if std::mem::take(&mut is_exported) {
                    pending.push_back(name);
                }
            }
        } else if let Some(function) = function {
            let of_function = uses.entry(function).or_default();
            of_function.extend(names_in(line));
        }
    }
    let mut seen: HashSet<&str> = pending.iter().copied().collect();
    while let Some(name) = pending.pop_front() {
        for used in uses.get(name).into_iter().flatten() {
            if wanted.contains(used) {
                return Some(name);
            }
            if seen.insert(used) {
                pending.push_back(used);
            }
        }
    }
    None
}

/// The names of functions and globals in a line, without the `@`. The text of a
/// constant has no names.
fn names_in(line: &str) -> impl Iterator<Item = &str> {
    let mut rest = line;
    std::iter::from_fn(move || loop {
        let start = rest.find(['@', '"'])?;
        let is_name = rest.as_bytes()[start] == b'@';
        rest = &rest[start + 1..];
        let quoted = match is_name {
            true => rest.strip_prefix('"'),
            false => Some(rest),
        };
        let text = quoted.unwrap_or(rest);
        let end = text.find(|c: char| match quoted {
            Some(_) => c == '"',
            None => !(c.is_ascii_alphanumeric() || "-$._".contains(c)),
        });
        let name = &text[..end.unwrap_or(text.len())];
        rest = &text[name.len()..];
        if quoted.is_some() {
            rest = rest.strip_prefix('"').unwrap_or(rest);
        }
        if is_name {
            return Some(name);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{first_user_of, names_in};

    #[test]
    fn names_are_not_taken_from_the_text_of_constants() {
        let names = |line| names_in(line).collect::<Vec<_>>();
        assert_eq!(
            names(r#"@.str.1 = constant [9 x i8] c"a @b\22 @c\00", align 1"#),
            [".str.1"]
        );
        assert_eq!(
            names(r#"  call void @"a b"(i8* @c.d$-1, void ()* @e) ; "@f" @g"#),
            ["a b", "c.d$-1", "e", "g"]
        );
        assert_eq!(names("  ret i64 0"), [""; 0]);
    }

    const MODULE: &str = r#"
@table = constant [1 x void ()*] [void ()* @entry]
@unused = constant [1 x void ()*] [void ()* @other]
declare void @wanted()
define void @entry() {
  call void @wanted()
  ret void
}
define void @other() {
  call void @wanted()
  ret void
}
"#;

    #[test]
    fn a_function_in_a_table_is_reached_by_the_code_that_names_the_table() {
        let with = |main: &str| format!("{MODULE}define i32 @main() {{\n{main}\n  ret i32 0\n}}\n");
        let loads = with("  %f = load void ()*, void ()** @table");
        assert_eq!(first_user_of(&loads, &["wanted"]), Some("entry"));
        assert_eq!(first_user_of(&loads, &["unwanted"]), None);
        assert_eq!(first_user_of(&with("  ; nothing"), &["wanted"]), None);
        // A function can call itself.
        assert_eq!(
            first_user_of(&with("  call i32 @main()"), &["wanted"]),
            None
        );
    }

    #[test]
    fn a_library_starts_at_its_exported_functions() {
        assert_eq!(first_user_of(MODULE, &["wanted"]), None);
        let marked = MODULE.replace("define void @other", "; exported\ndefine void @other");
        assert_eq!(first_user_of(&marked, &["wanted"]), Some("other"));
        // Only the next function is marked.
        let marked = "; exported\ndefine void @first() {\n}\n".to_string() + MODULE;
        assert_eq!(first_user_of(&marked, &["wanted"]), None);
    }
}
