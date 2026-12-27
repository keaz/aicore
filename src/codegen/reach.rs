//! Names in the text of a module: what a function reaches, and who sees it.
//!
//! A name in the text of a function or of a global counts as a use of it, so the
//! answer is "yes" too often rather than too seldom.

use std::collections::{HashMap, HashSet, VecDeque};

/// The line before a function that C code can call, in an object file or a library, and
/// before a global that C code reads.
pub(super) const EXPORTED: &str = "; exported";

/// The line before each other function that the generator made for a function or closure
/// of the source, and not as a helper.
const OF_SOURCE_LINE: &str = "; of the source\n";

/// The names that the functions and globals of a module use.
#[derive(Default)]
struct Uses<'ir> {
    of: HashMap<&'ir str, Vec<&'ir str>>,
    /// `main` and what is exported.
    roots: Vec<&'ir str>,
}

impl<'ir> Uses<'ir> {
    fn in_lines(lines: impl Iterator<Item = &'ir str>) -> Self {
        let mut uses = Self {
            roots: vec!["main"],
            ..Self::default()
        };
        let mut function = None;
        let mut is_exported = false;
        for line in lines {
            if line == "}" {
                function = None;
            } else if line == EXPORTED {
                is_exported = true;
            } else if line.starts_with("define ") || line.starts_with('@') {
                let mut names = names_in(line);
                let Some(name) = names.next() else { continue };
                uses.of.entry(name).or_default().extend(names);
                if line.starts_with("define ") {
                    function = Some(name);
                }
                if std::mem::take(&mut is_exported) {
                    uses.roots.push(name);
                }
            } else if let Some(function) = function {
                let of_function = uses.of.entry(function).or_default();
                of_function.extend(names_in(line));
            }
        }
        uses
    }

    /// Follows the names from the roots. Gives each reached name with one that uses it;
    /// a root has none.
    fn reached(&self) -> impl Iterator<Item = (&'ir str, Option<&'ir str>)> + '_ {
        let mut seen: HashSet<&str> = self.roots.iter().copied().collect();
        let mut pending: VecDeque<_> = self.roots.iter().map(|root| (*root, None)).collect();
        std::iter::from_fn(move || {
            let next = pending.pop_front()?;
            for used in self.of.get(next.0).into_iter().flatten() {
                if seen.insert(used) {
                    pending.push_back((used, Some(next.0)));
                }
            }
            Some(next)
        })
    }
}

/// The functions that C code can call.
pub(super) fn exported(llvm_ir: &str) -> Vec<&str> {
    let mut roots = Uses::in_lines(llvm_ir.lines()).roots;
    roots.retain(|name| *name != "main");
    roots
}

/// The first function or global that names one of `wanted`.
pub(super) fn first_user_of<'ir>(llvm_ir: &'ir str, wanted: &[&str]) -> Option<&'ir str> {
    let uses = Uses::in_lines(llvm_ir.lines());
    let mut reached = uses.reached();
    reached.find_map(|(name, user)| user.filter(|_| wanted.contains(&name)))
}

/// The module without the functions and globals that nothing reaches. The generator can
/// make a routine for a value that turns out to need none.
pub(super) fn only_reached(llvm_ir: &str) -> String {
    let uses = Uses::in_lines(llvm_ir.lines());
    let reached: HashSet<&str> = uses.reached().map(|(name, _)| name).collect();
    let is_reached = |line: &str| {
        names_in(line)
            .next()
            .is_none_or(|name| reached.contains(name))
    };
    let mut text = String::with_capacity(llvm_ir.len());
    let mut is_in_unused = false;
    for line in llvm_ir.split_inclusive('\n') {
        if line.starts_with("define ") {
            is_in_unused = !is_reached(line);
            if is_in_unused && text.ends_with(OF_SOURCE_LINE) {
                text.truncate(text.len() - OF_SOURCE_LINE.len());
            }
        }
        if !is_in_unused && (!line.starts_with('@') || is_reached(line)) {
            text.push_str(line);
        }
        is_in_unused &= line.trim_end() != "}";
    }
    text
}

/// Adds the lines of the functions to the text of the module. Only `main` and the
/// exported functions are visible outside of it, so LLVM can put the others into
/// their callers and leave them out.
pub(super) fn push_with_linkage(lines: &[String], text: &mut String) {
    let mut is_visible = false;
    for line in lines {
        let definition = line.strip_prefix("define ").filter(|rest| {
            let has_linkage = rest.starts_with("internal ");
            !has_linkage && !is_visible && names_in(rest).next() != Some("main")
        });
        match definition {
            Some(rest) => text.extend([OF_SOURCE_LINE, "define internal ", rest]),
            None => text.push_str(line),
        }
        text.push('\n');
        is_visible = line == EXPORTED;
    }
}

/// Lets `clang` optimize the module, but not across the calls between functions of the
/// source. So a stack trace has a line for each of them. Helpers still go into their
/// callers. A `musttail` call stays one.
pub(super) fn keep_calls(llvm_ir: &str) -> String {
    const ATTRIBUTES: &str = r#" noinline "disable-tail-calls"="true""#;
    let mut text = String::with_capacity(llvm_ir.len() + llvm_ir.len() / 32);
    let mut is_of_source = false;
    for line in llvm_ir.split_inclusive('\n') {
        if !line.starts_with("define ") {
            is_of_source = line == OF_SOURCE_LINE || line.trim_end() == EXPORTED;
            text.push_str(line);
            continue;
        }
        let end = line.find(" personality ").or_else(|| line.rfind(" {"));
        match end.filter(|_| is_of_source) {
            Some(end) => text.extend([&line[..end], ATTRIBUTES, &line[end..]]),
            None => text.push_str(line),
        }
    }
    text
}

/// The names of functions and globals in a text, without the `@`. The text of a
/// constant has no names.
pub(super) fn names_in(line: &str) -> impl Iterator<Item = &str> {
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
    use super::{first_user_of, keep_calls, names_in, only_reached, push_with_linkage};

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

    #[test]
    fn a_module_keeps_what_main_reaches() {
        let text =
            format!("{MODULE}define i32 @main() {{\n  %f = load void ()*, void ()** @table\n}}\n");
        let kept = only_reached(&text);
        assert!(kept.contains("@table = ") && kept.contains("define void @entry()"));
        assert!(!kept.contains("@unused = ") && !kept.contains("define void @other()"));
        assert_eq!(kept.matches("\n}\n").count(), 2, "{kept}");
        // A declaration is no code.
        assert!(kept.contains("declare void @wanted()"));

        // The mark of a function that goes away does not stay for the next one.
        let marked = text.replace("define void", "; of the source\ndefine void");
        assert_eq!(
            only_reached(&marked).matches("; of the source\n").count(),
            1
        );

        let marked = MODULE.replace("define void @other", "; exported\ndefine void @other");
        let kept = only_reached(&marked);
        assert!(kept.contains("define void @other()") && !kept.contains("@entry"));

        let marked = MODULE.replace("@unused = ", "; exported\n@unused = ");
        assert!(only_reached(&marked).contains("@unused = "));
    }

    #[test]
    fn only_main_and_exported_functions_are_visible() {
        let lines = [
            "define i64 @helper() {",
            "}",
            "; exported",
            "define i64 @api() {",
            "}",
            "define internal i64 @glue() {",
            "}",
            "define i32 @main() {",
            "}",
        ];
        let mut text = String::new();
        push_with_linkage(&lines.map(str::to_string), &mut text);
        // The two functions of the source stay functions of their own at each level.
        let kept = keep_calls(&text);
        let kept = kept.lines().filter(|line| line.contains(" noinline "));
        let kept = kept.map(|line| names_in(line).next().expect("a name"));
        assert_eq!(kept.collect::<Vec<_>>(), ["helper", "api"]);
        let defined = text.lines().filter(|line| line.starts_with("define "));
        assert_eq!(
            defined.collect::<Vec<_>>(),
            [
                "define internal i64 @helper() {",
                "define i64 @api() {",
                "define internal i64 @glue() {",
                "define i32 @main() {",
            ]
        );
    }
}
