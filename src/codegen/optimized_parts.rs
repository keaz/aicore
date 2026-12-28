//! A large program in parts behind the optimizer.
//!
//! The optimizer sees the whole program with the C runtime, so it puts the same functions
//! into their callers as before. Then only the machine code is left to make, which takes
//! most of the time. `clang` does this for each function by itself, so the parts get the
//! same code as the whole.
//!
//! `clang` writes the optimized program as text. This file knows what `clang` adds to the
//! text of the generator, and turns it into something that `parts.rs` can divide. When there
//! is something else, the program stays in one part.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;

use sha2::{Digest, Sha256};

use super::parts;
use super::reach::names_in;

/// Notes for the optimizer and for a linker that optimizes. Nothing needs them any more, and
/// some name functions.
const NOTES: [&str; 3] = [", !inline_history !", ", !callees !", ", !guid !"];
/// The functions that the optimizer must keep. It is done now, and `parts.rs` puts each
/// function into a part.
const KEPT: &str = "@llvm.compiler.used = ";
/// In place of a name in quotes: `@"\01_close"`, which has no underscore in front of it.
const QUOTED: &str = "aic.quoted.";
/// Words before the value of a global or the type of a function that change what a part is.
const NOT_KNOWN: [&str; 6] = [
    " alias ",
    " appending ",
    " available_externally ",
    " comdat",
    " ifunc ",
    " linkonce",
];

/// The text of each part, at most `number`. Nothing when the text has something that this
/// file does not know.
pub(super) fn divide(llvm_ir: &str, number: usize) -> Option<Vec<String>> {
    let mut program = Optimized::read(llvm_ir)?;
    let parts = parts::divide_optimized(&program.text, number)?;
    // The original text and the finished parts need not coexist.
    program.text = String::new();
    parts
        .into_iter()
        .map(|part| program.finished(&part))
        .collect()
}

/// The text as the generator could have written it, and what is not in it.
#[derive(Default)]
struct Optimized<'ir> {
    text: String,
    /// The lines about the target.
    target: Vec<&'ir str>,
    /// The groups of attributes, by their new numbers.
    attributes: BTreeMap<String, &'ir str>,
    /// The groups by the numbers in the text.
    numbers: BTreeMap<&'ir str, String>,
    /// The names with quotes, by the place in this list.
    quoted: Vec<&'ir str>,
}

impl<'ir> Optimized<'ir> {
    fn read(llvm_ir: &'ir str) -> Option<Self> {
        let mut program = Self {
            text: String::with_capacity(llvm_ir.len()),
            ..Self::default()
        };
        // The groups are at the end of the text, and the functions name them.
        for line in llvm_ir.lines() {
            let Some(group) = line.strip_prefix("attributes #") else {
                continue;
            };
            let (number, content) = group.split_once(" = ")?;
            let new = number_of(content);
            let other = program.attributes.insert(new.clone(), content);
            if other.is_some_and(|other| other != content) {
                return None;
            }
            program.numbers.insert(number, new);
        }
        let mut kept: Vec<&str> = Vec::new();
        let mut functions: HashSet<&str> = HashSet::new();
        let mut lines = llvm_ir.lines().peekable();
        while let Some(line) = lines.next() {
            if line.starts_with("target ") {
                program.target.push(line);
            } else if line.starts_with(KEPT) {
                kept.extend(names_in(line).skip(1));
            } else if line.is_empty() || line.starts_with(';') || line.starts_with("attributes #") {
                continue;
            } else {
                let is_head = line.starts_with("define ");
                let is_global = line.starts_with('@');
                let start = program.text.len();
                program.push(line)?;
                if is_head {
                    functions.extend(names_in(line).next());
                }
                if is_head || is_global {
                    let is_new = |text: &str| {
                        // A global with a note.
                        is_global && text.contains('!')
                            || NOT_KNOWN.iter().any(|word| text.contains(word))
                    };
                    // What is in quotes is no word.
                    if program.text[start..].split('"').step_by(2).any(is_new) {
                        return None;
                    }
                }
                let first = lines.peek().filter(|_| is_head);
                if let Some(label) = first.and_then(|first| label_before(line, first)) {
                    let _ = writeln!(program.text, "{label}:");
                }
            }
        }
        kept.iter()
            .all(|name| functions.contains(name))
            .then_some(program)
    }

    /// Adds `line` without its comment and with the new names.
    fn push(&mut self, line: &'ir str) -> Option<()> {
        let mut rest = line;
        while let Some(at) = rest.find(['"', ';', '#', '!']) {
            let (before, found) = rest.split_at(at);
            self.text.push_str(before);
            rest = &found[1..];
            match found.as_bytes()[0] {
                b';' => {
                    rest = "";
                    break;
                }
                b'"' => {
                    let end = rest.find('"')?;
                    let (name, after) = rest.split_at(end);
                    rest = &after[1..];
                    if before.ends_with('%') {
                        return None;
                    }
                    if before.ends_with('@') {
                        let known = self.quoted.iter().position(|it| *it == name);
                        let number = known.unwrap_or(self.quoted.len());
                        if known.is_none() {
                            self.quoted.push(name);
                        }
                        // No digits, because a number behind a name is one of the optimizer.
                        let _ = write!(self.text, "{QUOTED}{}", letters_of(number));
                        continue;
                    }
                    self.text.extend(["\"", name, "\""]);
                }
                b'#' => {
                    let end = rest.find(|c: char| !c.is_ascii_digit());
                    let (number, after) = rest.split_at(end.unwrap_or(rest.len()));
                    self.text.extend(["#", self.numbers.get(number)?.as_str()]);
                    rest = after;
                }
                _ => {
                    // The text ends with the comma, a space and nothing else.
                    let whole = &line[line.len() - found.len()..];
                    let note = NOTES.iter().find(|note| whole.starts_with(&note[2..]));
                    match note.filter(|_| self.text.ends_with(", ")) {
                        Some(note) => {
                            self.text.truncate(self.text.len() - 2);
                            rest = whole[note.len() - 2..]
                                .trim_start_matches(|c: char| c.is_ascii_digit());
                        }
                        None => self.text.push('!'),
                    }
                }
            }
        }
        self.text.push_str(rest);
        let end = self.text.trim_end_matches(' ').len();
        self.text.truncate(end);
        self.text.push('\n');
        Some(())
    }

    /// `part` with what is not in the text of the generator.
    fn finished(&self, part: &str) -> Option<String> {
        let target: usize = self.target.iter().map(|line| line.len() + 1).sum();
        let mut text = String::with_capacity(part.len() + target);
        for line in &self.target {
            text.extend([line, "\n"]);
        }
        let mut used = BTreeMap::new();
        for (index, quoted) in part.split('"').enumerate() {
            if index % 2 == 1 {
                text.extend(["\"", quoted, "\""]);
                continue;
            }
            let mut rest = quoted;
            while let Some(at) = rest.find(['#', '@']) {
                let (before, found) = rest.split_at(at + 1);
                text.push_str(before);
                rest = found;
                if before.ends_with('#') {
                    let end = found.find(|c: char| !c.is_ascii_digit());
                    let number = &found[..end.unwrap_or(found.len())];
                    used.insert(number, *self.attributes.get(number)?);
                } else if let Some(name) = found.strip_prefix(QUOTED) {
                    let end = name.find(|c: char| !c.is_ascii_lowercase());
                    let (letters, after) = name.split_at(end.unwrap_or(name.len()));
                    text.extend(["\"", self.quoted.get(letters.len() - 1)?, "\""]);
                    rest = after;
                }
            }
            text.push_str(rest);
        }
        let extra = used
            .iter()
            .map(|(n, c)| n.len() + c.len() + "attributes # = \n".len())
            .sum();
        text.reserve_exact(extra);
        for (number, content) in used {
            let _ = writeln!(text, "attributes #{number} = {content}");
        }
        Some(text)
    }
}

/// A name for the number: `a`, `aa`, `aaa`. A program has only some of them.
fn letters_of(number: usize) -> String {
    "a".repeat(number + 1)
}

/// A number that is the same in each build. LLVM reads 32 bits.
fn number_of(content: &str) -> String {
    let checksum = Sha256::digest(content);
    let start = checksum.iter().take(4);
    let number = start.fold(0u32, |number, byte| (number << 8) | u32::from(*byte));
    (number >> 1).to_string()
}

/// The name of the first block, when `first` does not say it. It is the number behind those
/// of the parameters, and others can name it.
fn label_before(head: &str, first: &str) -> Option<usize> {
    let is_name = |c: char| c.is_ascii_alphanumeric() || "-$._".contains(c);
    let label = first.split(':').next().unwrap_or_default();
    if first.contains(':') && label.chars().all(is_name) {
        return None;
    }
    let name = head.find('@')?;
    let start = name + head[name..].find('(')? + 1;
    let parameters = parts::arguments_from(head, start);
    let is_number = |parameter: &&std::ops::Range<usize>| {
        let name = head[(*parameter).clone()].rsplit_once(" %");
        name.is_some_and(|(_, name)| name.bytes().all(|it| it.is_ascii_digit()))
    };
    Some(parameters.iter().filter(is_number).count())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `clang -S -emit-llvm` writes for an optimized program.
    fn optimized(first: usize) -> String {
        let [a, b, c] = [first, first + 1, first + 2];
        format!(
            r##"; ModuleID = 'main.ll'
source_filename = "main.ll"
target datalayout = "e-m:o"
target triple = "arm64-apple-macosx27.2.0"

%struct.a = type {{ i64, ptr }}

@.str.4.{a} = private unnamed_addr constant [4 x i8] c"#1;\00", align 1
@aic_rt_state.{b} = internal unnamed_addr global i64 0, align 8, !guid !{c}
@switch.table.aic_f.{c} = private unnamed_addr constant [2 x i8] c"\01\02", align 8

; Function Attrs: nounwind
define internal fastcc range(i64 0, 9) i64 @aic_f(ptr noalias noundef readonly captures(none) %0, i64 %arg0) unnamed_addr #{a} {{
  %2 = load i64, ptr %0, align 8, !tbaa !{b}
  %.not.i = icmp eq i64 %2, 0
  br i1 %.not.i, label %6, label %3, !inline_history !{c}

3:                                                ; preds = %1, %3
  %4 = phi i64 [ 0, %1 ], [ %5, %3 ]
  %5 = add i64 %4, 1
  store i64 %5, ptr @aic_rt_state.{b}, align 8
  br i1 false, label %3, label %6, !llvm.loop !{a}

6:
  ret i64 %2
}}

define noundef i32 @main() local_unnamed_addr #{b} personality ptr @__gcc_personality_v0 {{
entry:
  %call.i = tail call fastcc i64 @aic_f(ptr @.str.4.{a}, i64 1) #{c}
  %t{a} = tail call i32 @"\01_close"(i32 1) #{c}, !callees !{c}
  ret i32 %t{a}
}}

declare i32 @__gcc_personality_v0(...)

declare i32 @"\01_close"(i32 noundef) local_unnamed_addr #{b}

attributes #{a} = {{ nounwind "frame-pointer"="non-leaf" }}
attributes #{b} = {{ ssp }}
attributes #{c} = {{ nounwind }}

!llvm.module.flags = !{{!{flags}}}
!llvm.errno.tbaa = !{{!{b}}}

!{a} = distinct !{{!{a}, !{next}}}
!{b} = !{{!"int", i64 0}}
!{c} = distinct !{{null, ptr @aic_f}}
!{flags} = !{{i32 8, !"PIC Level", i32 2}}
!{next} = !{{!"llvm.loop.mustprogress"}}
"##,
            flags = c + 1,
            next = c + 2,
        )
    }

    #[test]
    fn a_part_is_a_whole_module() {
        let parts = divide(&optimized(20), 64).expect("parts");
        let part = |text: &str| {
            let found = parts.iter().find(|part| part.contains(text));
            found.unwrap_or_else(|| panic!("no {text} in {parts:#?}"))
        };
        let group = |content: &str| number_of(content);
        let flags = group("{ nounwind \"frame-pointer\"=\"non-leaf\" }");
        let state = part(" = hidden unnamed_addr global i64 0, align 8\n");
        let state = state.split("@").nth(1).expect("a name");
        let state = state.split(' ').next().expect("a name");
        assert_eq!(
            part("\ndefine hidden fastcc range"),
            &format!(
                r#"target datalayout = "e-m:o"
target triple = "arm64-apple-macosx27.2.0"
source_filename = "main.ll"
@{state} = external hidden global i64, align 8
define hidden fastcc range(i64 0, 9) i64 @aic_f(ptr noalias noundef readonly captures(none) %.0, i64 %arg.1) unnamed_addr #{flags} {{
.2:
  %.3 = load i64, ptr %.0, align 8, !tbaa !0
  %.not.i = icmp eq i64 %.3, 0
  br i1 %.not.i, label %.4, label %.5
.5:
  %.6 = phi i64 [ 0, %.2 ], [ %.7, %.5 ]
  %.7 = add i64 %.6, 1
  store i64 %.7, ptr @{state}, align 8
  br i1 false, label %.5, label %.4, !llvm.loop !1
.4:
  ret i64 %.3
}}
!llvm.module.flags = !{{!2}}
!llvm.errno.tbaa = !{{!0}}
!0 = !{{!"int", i64 0}}
!1 = distinct !{{!1, !3}}
!2 = !{{i32 8, !"PIC Level", i32 2}}
!3 = !{{!"llvm.loop.mustprogress"}}
attributes #{flags} = {{ nounwind "frame-pointer"="non-leaf" }}
"#
            )
        );
        let main = part("\ndefine noundef i32 @main()");
        for line in [
            &format!(
                "declare hidden fastcc range(i64 0, 9) i64 @aic_f(ptr noalias noundef readonly captures(none) %.0, i64 %arg.1) unnamed_addr #{flags}\n"
            ),
            &format!(
                "declare i32 @\"\\01_close\"(i32 noundef) local_unnamed_addr #{}\n",
                group("{ ssp }")
            ),
            "declare i32 @__gcc_personality_v0(...)\n",
            "constant [4 x i8] c\"#1;\\00\", align 1\n",
            &format!("@\"\\01_close\"(i32 1) #{}\n", group("{ nounwind }")),
            "\n!llvm.module.flags = !{!",
        ] {
            assert!(main.contains(line), "{line}{main}");
        }
        assert!(!main.contains("switch.table"), "{main}");
    }

    #[test]
    fn other_numbers_change_no_part() {
        assert_eq!(divide(&optimized(20), 64), divide(&optimized(75), 64));
    }

    /// The runtime for Linux has such a function: `clang` puts calls to it into the machine
    /// code. The list keeps it for the optimizer, which is done.
    #[test]
    fn a_list_of_functions_for_the_optimizer_is_left_out() {
        let list = "@llvm.compiler.used = appending global [1 x ptr] [ptr @__muloti4], section \"llvm.metadata\"\n";
        let function = "define internal i128 @__muloti4(i128 %0) {\n  ret i128 %0\n}\n";
        let parts = divide(&format!("{list}{}{function}", optimized(20)), 64).expect("parts");
        let text = parts.concat();
        assert!(!text.contains("llvm.compiler.used"), "{text}");
        assert_eq!(text.matches("define hidden i128 @__muloti4(").count(), 1);
        // A constant that nothing uses would be in no part.
        let constant = "@__muloti4 = private unnamed_addr constant [1 x i8] zeroinitializer\n";
        assert_eq!(
            divide(&format!("{list}{constant}{}", optimized(20)), 64),
            None
        );
    }

    /// Mach-O has no distance to something in another object file, so `clang` stopped for
    /// `x86_64-macos` (defect 239).
    #[test]
    fn a_table_of_distances_has_its_constants_in_the_same_part() {
        let far = |name: &str| {
            format!("i32 trunc (i64 sub (i64 ptrtoint (ptr {name} to i64), i64 ptrtoint (ptr @switch.table.aic_g.31.rel to i64)) to i32)")
        };
        let program = |constant: &str| {
            let table = [far("@.str.29"), far("@.str.30")].join(", ");
            format!(
                "@.str.29 = {constant} [2 x i8] c\"a\\00\"\n\
                 @.str.30 = private unnamed_addr constant [2 x i8] c\"b\\00\"\n\
                 @switch.table.aic_g.31.rel = private unnamed_addr constant [2 x i32] [{table}]\n\
                 {}\
                 define internal ptr @aic_g(i64 %arg0) {{\n  \
                 %p = call ptr @llvm.load.relative.i64(ptr @switch.table.aic_g.31.rel, i64 %arg0)\n  \
                 ret ptr %p\n}}\n\
                 define internal ptr @aic_h() {{\n  ret ptr @.str.29\n}}\n\
                 declare ptr @llvm.load.relative.i64(ptr, i64)\n",
                optimized(20)
            )
        };
        let parts = divide(&program("private constant"), 64).expect("parts");
        let with = |text: &'static str| parts.iter().filter(move |part| part.contains(text));
        assert_eq!(with(" trunc (i64 sub (").count(), 1);
        for part in with(" trunc (i64 sub (") {
            assert_eq!(part.matches(" = private constant [2 x i8] c\"a").count(), 1);
            assert_eq!(part.matches("constant [2 x i8] c\"b").count(), 1);
        }
        // Each function has a part of its own here, and the other one uses the text too.
        assert_eq!(with(" = private constant [2 x i8] c\"a").count(), 2);
        assert_eq!(
            with("@.str.")
                .filter(|part| part.contains("external"))
                .count(),
            0
        );
        // A global that a program can change has one place, so the table cannot have a copy.
        assert_eq!(divide(&program("internal global"), 64), None);
    }

    #[test]
    fn a_program_with_something_new_is_not_divided() {
        for more in [
            "@a = alias i64, ptr @b",
            "@llvm.used = appending global [1 x ptr] [ptr @main], section \"llvm.metadata\"",
            "$a = comdat any",
            "define linkonce_odr void @a() {\n  ret void\n}",
            "define internal void @a() {\n  %\"b c\" = add i64 1, 2\n  ret void\n}",
            "@a = internal global i64 0, !associated !20",
            "uselistorder ptr @a, { 1, 0 }",
        ] {
            let text = format!("{}{more}\n", optimized(20));
            assert_eq!(divide(&text, 64), None, "{more}");
        }
    }
}
