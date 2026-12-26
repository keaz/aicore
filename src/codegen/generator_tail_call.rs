//! Tail calls of functions with a large result.
//!
//! LLVM returns an aggregate that needs more registers than the target has
//! through memory of the caller. A `musttail` call cannot do that, and clang
//! then stops with an error. How many registers there are depends on the target
//! (one on wasm32, three on x86-64), so every function with such a result that
//! makes a tail call, or is the target of one, writes the result through a
//! pointer. The pointer is an argument, and the calls pass it on. A function
//! with the usual signature stays for all other callers.

use std::collections::BTreeSet;

use super::type_names;

/// The first parameter of a function that returns through memory.
const RESULT_PARAM: &str = "%tail_result";

/// Rewrites the functions of a module whose tail calls have a large result.
pub(super) fn return_tail_calls_through_memory(lines: &mut Vec<String>) {
    let mut functions = BTreeSet::new();
    let mut current = "";
    for line in lines.iter() {
        if let Some(head) = Head::of(line) {
            current = head.name;
        } else if let Some(call) = TailCall::of(line) {
            if is_large(call.ty) {
                functions.insert(current.to_string());
                functions.insert(call.callee.to_string());
            }
        }
    }
    if functions.is_empty() {
        return;
    }
    let mut out = Vec::with_capacity(lines.len() + functions.len() * 8);
    let mut result: Option<String> = None;
    for line in std::mem::take(lines) {
        if let Some(head) = Head::of(&line) {
            result = functions.contains(head.name).then(|| head.ty.to_string());
            if result.is_some() {
                out.extend(head.caller_for_other_calls());
                out.push(head.through_memory());
                continue;
            }
        }
        let Some(ty) = &result else {
            out.push(line);
            continue;
        };
        if let Some(call) = TailCall::of(&line) {
            out.push(call.through_memory());
            continue;
        }
        let value = line.strip_prefix("  ret ");
        let value = value.and_then(|rest| rest.strip_prefix(ty.as_str()));
        match value.and_then(|rest| rest.strip_prefix(' ')) {
            Some(value) => {
                let is_tail_call = out
                    .last()
                    .is_some_and(|last| last.contains("musttail call "));
                if !is_tail_call {
                    out.push(format!("  store {ty} {value}, {ty}* {RESULT_PARAM}"));
                }
                out.push("  ret void".to_string());
            }
            None => out.push(line),
        }
    }
    *lines = out;
}

/// Whether some target returns a `ty` through memory. One value fits into a
/// register everywhere.
fn is_large(ty: &str) -> bool {
    ty.contains(',') || ty.contains("i128") || type_names::has_name(ty)
}

fn through_memory_name(name: &str) -> String {
    format!("{name}.tail")
}

fn with_result_param(ty: &str, rest: &str) -> String {
    let separator = if rest.is_empty() { "" } else { ", " };
    format!("{ty}* {RESULT_PARAM}{separator}{rest}")
}

/// `define <ty> @<name>(<params>)<suffix>`.
struct Head<'l> {
    ty: &'l str,
    name: &'l str,
    params: &'l str,
    suffix: &'l str,
}

impl<'l> Head<'l> {
    fn of(line: &'l str) -> Option<Self> {
        let (ty, rest) = line.strip_prefix("define ")?.split_once(" @")?;
        let (name, rest) = rest.split_once('(')?;
        let (params, suffix) = rest.rsplit_once(')')?;
        Some(Self {
            ty,
            name,
            params,
            suffix,
        })
    }

    fn through_memory(&self) -> String {
        format!(
            "define internal void @{}({}){}",
            through_memory_name(self.name),
            with_result_param(self.ty, self.params),
            self.suffix
        )
    }

    fn caller_for_other_calls(&self) -> [String; 8] {
        let Self {
            ty, name, params, ..
        } = self;
        [
            format!("define {ty} @{name}({params}) {{"),
            "entry:".to_string(),
            format!("  {RESULT_PARAM} = alloca {ty}"),
            format!(
                "  call void @{}({})",
                through_memory_name(name),
                with_result_param(ty, params)
            ),
            format!("  %result = load {ty}, {ty}* {RESULT_PARAM}"),
            format!("  ret {ty} %result"),
            "}".to_string(),
            String::new(),
        ]
    }
}

/// `  %t = musttail call <ty> @<callee>(<args>)`.
struct TailCall<'l> {
    ty: &'l str,
    callee: &'l str,
    args: &'l str,
}

impl<'l> TailCall<'l> {
    fn of(line: &'l str) -> Option<Self> {
        let (_, call) = line.split_once("musttail call ")?;
        let (ty, rest) = call.split_once(" @")?;
        let (callee, rest) = rest.split_once('(')?;
        let (args, _) = rest.rsplit_once(')')?;
        Some(Self { ty, callee, args })
    }

    fn through_memory(&self) -> String {
        format!(
            "  musttail call void @{}({})",
            through_memory_name(self.callee),
            with_result_param(self.ty, self.args)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rewrite(text: &str) -> String {
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        return_tail_calls_through_memory(&mut lines);
        lines.join("\n")
    }

    #[test]
    fn a_large_result_of_a_tail_call_goes_through_memory() {
        let text = "\
define { i32, i64 } @aic_f(i64 %arg0) !dbg !4 {
entry:
  br i1 %c, label %a, label %b
a:
  ret { i32, i64 } %v
b:
  %t1 = musttail call { i32, i64 } @aic_f(i64 %n)
  ret { i32, i64 } %t1
}";
        assert_eq!(
            rewrite(text),
            "\
define { i32, i64 } @aic_f(i64 %arg0) {
entry:
  %tail_result = alloca { i32, i64 }
  call void @aic_f.tail({ i32, i64 }* %tail_result, i64 %arg0)
  %result = load { i32, i64 }, { i32, i64 }* %tail_result
  ret { i32, i64 } %result
}

define internal void @aic_f.tail({ i32, i64 }* %tail_result, i64 %arg0) !dbg !4 {
entry:
  br i1 %c, label %a, label %b
a:
  store { i32, i64 } %v, { i32, i64 }* %tail_result
  ret void
b:
  musttail call void @aic_f.tail({ i32, i64 }* %tail_result, i64 %n)
  ret void
}"
        );
    }

    #[test]
    fn a_result_in_a_register_stays_there() {
        let text = "\
define i64 @aic_f() {
entry:
  %t1 = musttail call i64 @aic_f()
  ret i64 %t1
}
define { i32, i64 } @aic_g() {
entry:
  ret { i32, i64 } %v
}";
        assert_eq!(rewrite(text), text);
    }
}
