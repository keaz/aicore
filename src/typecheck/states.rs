//! A method of another state of a type: `send` is a method of `Conn[Open]`, and the value
//! is a `Conn[Closed]` (`E1214`). The error says so, and the help names the method that
//! leads to the right state.

use super::must_end::{name_of_method, takes_self};
use super::trait_methods::types_of_impl;
use super::*;
use crate::ownership::{names_with, with_article};

/// The longest way from one state to another that a help text shows.
const MAX_STEPS: usize = 3;

/// The most methods that a help text lists.
const MAX_METHODS: usize = 6;

/// The methods that lead from one state to another, and what the last one returns.
struct Way<'a> {
    methods: Vec<&'a ir::Function>,
    result: String,
}

/// The value that the caller gets out of the result of a method: `Conn[Open]` for
/// `Result[Conn[Open], String]`.
fn value_in(result: &str) -> String {
    let args = extract_generic_args(result).unwrap_or_default();
    match (base_type_name(result), args.into_iter().next()) {
        ("Option" | "Result", Some(value)) => value,
        _ => result.to_string(),
    }
}

fn is_same_type(a: &str, b: &str) -> bool {
    impl_type_key(a) == impl_type_key(b)
}

impl<'a> Checker<'a> {
    /// The words for an argument at `index` of `callee` that has the right type with
    /// other type arguments. `error` is the one for any other type.
    pub(super) fn explain_state(
        &self,
        error: Diagnostic,
        (callee, sig): (&str, &FnSig),
        (index, argument): (usize, &ir::Expr),
        expected: &str,
        found: &str,
    ) -> Diagnostic {
        let is_unclear = |ty: &str| {
            extract_generic_args(ty).is_none_or(|args| args.is_empty())
                || contains_unresolved_type(ty)
        };
        if base_type_name(expected) != base_type_name(found)
            || is_unclear(expected)
            || is_unclear(found)
        {
            return error;
        }
        let is_place = matches!(
            argument.kind,
            ir::ExprKind::Var(_) | ir::ExprKind::FieldAccess { .. }
        );
        let place = self.span_text(argument.span).filter(|_| is_place);
        let is_receiver = index == 0 && sig.param_names.first().is_some_and(|name| name == "self");
        let (true, Some((_, method))) = (is_receiver, callee.rsplit_once("::")) else {
            let wanted = [expected.to_string()];
            return match self.way_between(found, &wanted) {
                Some(way) => error.with_help(way.to_go(place)),
                None => error,
            };
        };
        let wanted = self.states_with(method, expected);
        let states: Vec<_> = wanted.iter().map(|ty| format!("'{ty}'")).collect();
        let value = place.map_or("this value".to_string(), |place| format!("'{place}'"));
        let message = format!(
            "'{method}' is a method of {}, and {value} is {}",
            states.join(" and "),
            with_article(found)
        );
        let error = Diagnostic::error("E1214", message, self.file, argument.span);
        match self.help_for_state(method, &wanted, found, place) {
            Some(help) => error.with_help(help),
            None => error,
        }
    }

    fn help_for_state(
        &self,
        method: &str,
        wanted: &[String],
        found: &str,
        place: Option<&str>,
    ) -> Option<String> {
        let state = wanted.first()?;
        if self.contains_type_variable(found) {
            return Some(format!(
                "a function for every '{found}' can only call the methods that each of them has: take {} instead",
                with_article(state)
            ));
        }
        if let Some(way) = self.way_between(found, wanted) {
            return Some(way.to_go(place));
        }
        let back = [found.to_string()];
        if let Some(way) = self.way_between(state, &back) {
            let leaves = name_of_method(way.methods.first()?);
            if leaves == method {
                return Some(format!(
                    "`{method}` turns {} into {}, so this value does not need it",
                    with_article(state),
                    with_article(found)
                ));
            }
            return Some(format!(
                "call '{method}' before `{leaves}`: no method of {} leads back to {}",
                with_article(found),
                with_article(state)
            ));
        }
        let methods = self.methods_of_state(found);
        let names: BTreeSet<_> = methods.iter().map(|it| name_of_method(it)).collect();
        let names: Vec<_> = names.into_iter().collect();
        let is_short = !names.is_empty() && names.len() <= MAX_METHODS;
        is_short.then(|| {
            format!(
                "{} has only {}",
                with_article(found),
                names_with("and", &names)
            )
        })
    }

    /// The types with this method: `expected`, and those of the other `impl` blocks for
    /// a type of its name.
    fn states_with(&self, method: &str, expected: &str) -> Vec<String> {
        let mut found = vec![expected.to_string()];
        for (def, target) in self.impls_of(expected) {
            let has_method = def.methods.iter().any(|it| name_of_method(it) == method);
            let fits = |ty: &String| {
                let ty = impl_type_key(ty);
                types_of_impl(&target, &def.generics, &ty).is_some()
            };
            if has_method && !found.iter().any(fits) {
                found.push(target);
            }
        }
        found
    }

    /// The `impl` blocks for a type with the name of `ty`, each with its type.
    fn impls_of(&self, ty: &str) -> Vec<(&'a ir::ImplDef, String)> {
        let base = Self::unqualified_name(base_type_name(ty)).to_string();
        let defs = self.program.items.iter().filter_map(|item| match item {
            ir::Item::Impl(def) => Some(def),
            _ => None,
        });
        let targets = defs.filter_map(|def| Some((def, self.target_of_impl(def)?)));
        targets
            .filter(|(_, target)| Self::unqualified_name(base_type_name(target)) == base)
            .collect()
    }

    /// The methods of the `impl` blocks for `ty` that this module can call.
    fn methods_of_state(&self, ty: &str) -> Vec<&'a ir::Function> {
        let key = impl_type_key(ty);
        let impls = self.impls_of(ty).into_iter().filter(|(def, target)| {
            def.is_inherent && types_of_impl(target, &def.generics, &key).is_some()
        });
        let methods = impls.flat_map(|(def, _)| &def.methods);
        methods
            .filter(|method| {
                let receiver = method.params.first();
                receiver.is_some_and(|param| param.name == "self")
                    && self.can_call_method(method.symbol, &method.name)
            })
            .collect()
    }

    /// The methods that use a value of type `ty` up, each with what it returns.
    fn next_states(&self, ty: &str) -> Vec<(&'a ir::Function, String)> {
        let key = impl_type_key(ty);
        let mut found = Vec::new();
        for (def, target) in self.impls_of(ty) {
            let Some(args) = types_of_impl(&target, &def.generics, &key) else {
                continue;
            };
            let names = def.generics.iter().map(|it| it.name.clone());
            let bindings: BTreeMap<_, _> = names.zip(args).collect();
            let params: BTreeSet<_> = bindings.keys().cloned().collect();
            for method in &def.methods {
                let own = method
                    .generics
                    .iter()
                    .filter(|it| !params.contains(&it.name));
                if !def.is_inherent
                    || own.count() > 0
                    || !takes_self(method)
                    || !self.can_call_method(method.symbol, &method.name)
                {
                    continue;
                }
                if let Some(result) = self.types.get(&method.ret_type) {
                    let result = self.normalize_type(result);
                    found.push((method, self.applied_type(&result, &bindings, &params)));
                }
            }
        }
        found
    }

    /// The shortest way from a value of type `from` to one of the types `to`.
    fn way_between(&self, from: &str, to: &[String]) -> Option<Way<'a>> {
        let mut seen = BTreeSet::from([impl_type_key(from)]);
        let mut states = vec![(from.to_string(), Vec::new())];
        for _ in 0..MAX_STEPS {
            let mut next = Vec::new();
            for (state, methods) in &states {
                for (method, result) in self.next_states(state) {
                    let value = value_in(&result);
                    let mut methods = methods.clone();
                    methods.push(method);
                    if to.iter().any(|ty| is_same_type(ty, &value)) {
                        return Some(Way { methods, result });
                    }
                    let is_state = base_type_name(&value) == base_type_name(from);
                    if is_state && seen.insert(impl_type_key(&value)) {
                        next.push((value, methods));
                    }
                }
            }
            states = next;
        }
        None
    }
}

impl Way<'_> {
    /// The help for a value in `place` that has to go this way.
    fn to_go(&self, place: Option<&str>) -> String {
        let result = with_article(&self.result);
        match (self.methods.as_slice(), place) {
            ([method], Some(place)) => {
                let word = if method.is_async { "await " } else { "" };
                let args = if method.params.len() > 1 { ".." } else { "" };
                let name = name_of_method(method);
                format!("call `{word}{place}.{name}({args})` first, which returns {result}")
            }
            (methods, _) => {
                let names: Vec<_> = methods
                    .iter()
                    .map(|it| format!("`{}`", name_of_method(it)))
                    .collect();
                format!(
                    "call {} first, which returns {result}",
                    names.join(" and then ")
                )
            }
        }
    }
}
