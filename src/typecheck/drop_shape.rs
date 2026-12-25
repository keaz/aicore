//! `drop` methods that the end of a value would not run (`E1342`).
//!
//! The compiler calls `drop` of the trait `Drop`, with the value and nothing else. So the
//! trait has to declare the method in this form. A method `drop` in an `impl` block of the
//! type alone is an ordinary method, and its name promises more than that.

use super::*;

const FORM: &str = "`trait Drop[T] { fn drop(self: T) -> (); }`";

impl Checker<'_> {
    /// Reports a trait `Drop` without the method that the compiler calls.
    pub(super) fn refuse_other_drop(&mut self, def: &ir::TraitDef) {
        if Self::unqualified_name(&def.name) != "Drop" {
            return;
        }
        let is_drop = |method: &&ir::Function| method_name_key(&method.name) == "drop";
        let (what, span) = match def.methods.iter().find(is_drop) {
            None => (
                "the trait `Drop` has no method `drop`".to_string(),
                def.span,
            ),
            Some(method) => match self.fault_of_drop(def, method) {
                None => return,
                Some(fault) => (format!("`drop` of the trait `Drop` {fault}"), method.span),
            },
        };
        let message = format!("{what}, so the end of a value cannot run it");
        let help = format!("declare it as {FORM}, or give the trait another name");
        let error = Diagnostic::error("E1342", message, self.file, span);
        self.diagnostics.push(error.with_help(help));
    }

    /// What is wrong with the signature of `drop` in the trait `Drop`.
    fn fault_of_drop(&self, def: &ir::TraitDef, method: &ir::Function) -> Option<&'static str> {
        let type_of = |ty: &ir::TypeId| self.types.get(ty).map_or("", String::as_str);
        let is_value = |param: &ir::Param| {
            let ty = type_of(&param.ty);
            ty == "Self" || def.generics.first().is_some_and(|it| it.name == ty)
        };
        if method.is_async {
            Some("is `async`")
        } else if !method.generics.is_empty() {
            Some("has type parameters of its own")
        } else if method.params.len() != 1 || !method.params.iter().all(is_value) {
            Some("does not take the value alone")
        } else if type_of(&method.ret_type) != "()" {
            Some("returns a value")
        } else {
            None
        }
    }

    /// Warns about a method `drop` that looks like the one of the trait, but is not.
    pub(super) fn warn_about_own_drop(&mut self, def: &ir::ImplDef) {
        let target = def.target.and_then(|ty| self.types.get(&ty));
        let target = target.cloned().unwrap_or_default();
        let params: Vec<_> = def.generics.iter().map(|it| it.name.as_str()).collect();
        let params = match params.is_empty() {
            true => String::new(),
            false => format!("[{}]", params.join(", ")),
        };
        let right = format!("impl{params} Drop[{target}]");
        for method in &def.methods {
            let has_only_self = matches!(&method.params[..], [param] if param.name == "self");
            let ret = self.types.get(&method.ret_type).map(String::as_str);
            let looks_right = has_only_self && ret == Some("()");
            if method_name_key(&method.name) != "drop" || !looks_right {
                continue;
            }
            let message = format!(
                "the end of a value does not run this method `drop`: it is not in an \
                 `{right}`"
            );
            let warning = Diagnostic::warning("E1342", message, self.file, method.span);
            self.diagnostics.push(
                warning
                    .with_help(format!(
                        "write `{right} {{ fn drop(self: {target}) -> () {{ .. }} }}` \
                         with {FORM}"
                    ))
                    .with_help(
                        "or give a method that the program calls another name, such as `close`",
                    ),
            );
        }
    }
}
