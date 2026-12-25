//! The effects in function types: `Fn(Int) -> Int effects { io }`.
//!
//! The effects of a closure are the ones that its body uses. They are a part of its
//! type, so they count where the closure is called and not where it is written. A
//! value with fewer effects fits where a type allows more. Inside of a type, as in
//! `Vec[Fn() -> Int]`, the effects must be equal, because the value there is not
//! converted.
//!
//! A function can have effect variables: `fn map_vec[T, U, effect E](v: Vec[T],
//! mapper: Fn(T) -> U effects { E }) -> Vec[U] effects { E }`. [`EffectVariables`]
//! finds what they stand for at a call.

use super::*;
use crate::ast::ItemBound;
use crate::fn_effects::{
    erase, has_effects, is_variable, map_effects, result_with, split_result, HOLE,
};

pub(super) type Effects = BTreeSet<String>;

/// The effects of a function type. Another type has none.
pub(super) fn effects_of(ty: &str) -> Effects {
    if base_type_name(ty) != "Fn" || !has_effects(ty) {
        return Effects::new();
    }
    let last = extract_generic_args(ty).and_then(|mut args| args.pop());
    let last = last.unwrap_or_default();
    split_result(&last)
        .1
        .into_iter()
        .map(String::from)
        .collect()
}

pub(super) fn is_function(ty: &str) -> bool {
    base_type_name(ty) == "Fn"
}

/// Whether the effects of a function type are not known yet.
fn is_open(effects: &Effects) -> bool {
    effects.contains(HOLE)
}

/// `ty`, a function type, with other effects.
pub(super) fn with_effects(ty: &str, effects: &Effects) -> String {
    match parse_fn_type(ty) {
        Some((params, ret)) => render_fn_type(&params, &ret, effects),
        None => ty.to_string(),
    }
}

/// Two function types with all effects of both, for a value that is one or the
/// other. `None` for other types and for equal effects.
fn with_all_effects(left: &str, right: &str) -> Option<(String, String)> {
    if !(is_function(left) && is_function(right)) {
        return None;
    }
    let (of_left, of_right) = (effects_of(left), effects_of(right));
    if of_left == of_right {
        return None;
    }
    let all = &of_left | &of_right;
    Some((with_effects(left, &all), with_effects(right, &all)))
}

/// What the results `a` and `b` of two function types have in common, as
/// [`merge_types`] says it. `None` when neither has effects.
pub(super) fn merge_results(a: &str, b: &str) -> Option<String> {
    let ((result_a, effects_a), (result_b, effects_b)) = (split_result(a), split_result(b));
    if effects_a.is_empty() && effects_b.is_empty() {
        return None;
    }
    let all: Effects = effects_a
        .into_iter()
        .chain(effects_b)
        .map(String::from)
        .collect();
    Some(result_with(&merge_types(result_a, result_b), &all))
}

/// The type of a closure whose body uses `own`, at a place that expects `expected`:
/// all effects that the place allows, when they are enough.
pub(super) fn closure_effects(expected: Option<&str>, own: Effects) -> Effects {
    let mut allowed = expected.map(effects_of).unwrap_or_default();
    if allowed.remove(HOLE) || own.is_subset(&allowed) {
        return &own | &allowed;
    }
    own
}

/// Gives the type arguments that the call writes, or that its place needs, their
/// effects back. The inference adds the effects of the arguments to them.
pub(super) fn keep_effects(
    written: &BTreeMap<String, String>,
    bindings: &mut BTreeMap<String, String>,
) {
    for (generic, ty) in written {
        let Some(bound) = bindings.get_mut(generic) else {
            continue;
        };
        if bound != ty && erase(bound) == erase(ty) {
            bound.clone_from(ty);
        }
    }
}

/// The arguments that decide the effects of the type parameters, with the types of
/// their parameters: `v: Vec[T]` for `T`. See [`Checker::keep_inner_effects`].
pub(super) type Holders<'e> = BTreeMap<String, (&'e ir::Expr, String)>;

/// Collects the types that stand for the type parameters `generics` inside of `found`.
fn inner_types(
    declared: &str,
    found: &str,
    generics: &BTreeMap<String, String>,
    is_inside: bool,
    types: &mut Vec<(String, String)>,
) {
    if generics.contains_key(declared) {
        if is_inside && !contains_unresolved_type(found) {
            types.push((declared.to_string(), found.to_string()));
        }
        return;
    }
    let (declared, found) = (split_result(declared).0, split_result(found).0);
    let base = base_type_name(declared);
    let args = extract_generic_args(declared).zip(extract_generic_args(found));
    let args = args.filter(|(left, right)| left.len() == right.len());
    if base != base_type_name(found) {
        return;
    }
    for (declared, found) in args
        .into_iter()
        .flat_map(|(left, right)| left.into_iter().zip(right))
    {
        // A function behind a `&` can have fewer effects, as the function itself.
        let is_inside = is_inside || base != "Ref";
        inner_types(&declared, &found, generics, is_inside, types);
    }
}

pub(super) fn erase_in_place(ty: &mut String) {
    if let Cow::Owned(new) = erase(ty) {
        *ty = new;
    }
}

/// Takes the effects out of `types` and returns the types that had some.
pub(super) fn erase_all(types: &mut BTreeMap<ir::NodeId, String>) -> BTreeMap<ir::NodeId, String> {
    let mut with_effects = BTreeMap::new();
    for (node, ty) in types {
        if let Cow::Owned(new) = erase(ty) {
            with_effects.insert(*node, std::mem::replace(ty, new));
        }
    }
    with_effects
}

/// How the effects of two function types must agree.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    /// A value goes to a place with a type: it can have fewer effects.
    Value,
    /// Inside of a type.
    Inside,
}

/// Whether a function with the effects `found` can stand where `expected` are
/// allowed.
fn effects_fit(expected: &Effects, found: &Effects, place: Place) -> bool {
    is_open(expected)
        || is_open(found)
        || match place {
            Place::Value => found.is_subset(expected),
            Place::Inside => found == expected,
        }
}

/// One function type in the parameters of a call that names effect variables, with
/// what the argument has there.
struct Demand {
    /// The variables that can take the effects.
    variables: Vec<String>,
    /// The effects of the argument, without the ones that stand beside the variables.
    effects: Effects,
    place: Place,
    /// The type of the whole argument, for a message.
    argument: String,
    /// The argument, or the call for a bound. A generated call has one place for all.
    source: ir::NodeId,
}

impl Demand {
    /// Whether it leaves only one value for its variable.
    fn is_exact(&self) -> bool {
        self.place == Place::Inside && self.variables.len() == 1
    }
}

/// The effect variables of the callee of one call.
pub(super) struct EffectVariables {
    variables: Effects,
    demands: Vec<Demand>,
}

impl EffectVariables {
    /// `None` when the function has no effect variables. Only its parameters and the
    /// associated types in its bounds can say what a variable is (`E2020`), so each of
    /// them is in `params` or in `items`.
    pub(super) fn of(params: &[String], items: &[ItemBound<String>]) -> Option<Self> {
        let mut variables = Effects::new();
        let of_items = items.iter().flat_map(|it| &it.equal).map(|it| &it.ty);
        for ty in params.iter().chain(of_items).filter(|ty| has_effects(ty)) {
            map_effects(ty, |effects| {
                variables.extend(effects.iter().filter(|it| is_variable(it)).cloned());
                effects
            });
        }
        (!variables.is_empty()).then(|| Self {
            variables,
            demands: Vec::new(),
        })
    }

    /// The type that an argument for `param` is checked against, before the variables
    /// are known. A closure gets the types of its parameters from here, so the effects
    /// inside of them are the ones that the arguments before it need. So does a
    /// literal such as `Some(|| 1)`, when an argument before it leaves only one value.
    pub(super) fn hint(&self, param: &str) -> String {
        let (known, decided) = self.values_and_decided();
        self.hint_with(param, &known, &decided, false)
    }

    fn hint_with(
        &self,
        ty: &str,
        known: &BTreeMap<String, Effects>,
        decided: &Effects,
        is_param: bool,
    ) -> String {
        if !has_effects(ty) {
            return ty.to_string();
        }
        let Some(args) = extract_generic_args(ty) else {
            return ty.to_string();
        };
        let Some((params, ret)) = parse_fn_type(ty) else {
            let args = args
                .iter()
                .map(|arg| self.hint_with(arg, known, decided, is_param));
            let args: Vec<_> = args.collect();
            return format!("{}[{}]", base_type_name(ty), args.join(", "));
        };
        let params = params
            .iter()
            .map(|param| self.hint_with(param, known, decided, true));
        let params: Vec<_> = params.collect();
        let ret = self.hint_with(&ret, known, decided, is_param);
        let mut effects = effects_of(ty);
        let is_open = |it: &String| self.variables.contains(it) && !decided.contains(it);
        if is_param || !effects.iter().any(is_open) {
            effects = self.replace(&effects, known);
        } else {
            effects.retain(|it| !self.variables.contains(it));
            effects.insert(HOLE.to_string());
        }
        render_fn_type(&params, &ret, &effects)
    }

    /// Notes what `found`, the type of the argument for `param`, needs.
    pub(super) fn learn(&mut self, param: &str, found: &str, source: ir::NodeId) {
        self.learn_at(param, found, Place::Value, found, source);
    }

    /// Forgets what the argument `source` needs, because it is checked again.
    pub(super) fn forget(&mut self, source: ir::NodeId) {
        self.demands.retain(|demand| demand.source != source);
    }

    fn learn_at(
        &mut self,
        param: &str,
        found: &str,
        place: Place,
        argument: &str,
        source: ir::NodeId,
    ) {
        if !has_effects(param) || base_type_name(param) != base_type_name(found) {
            return;
        }
        if let (Some(param_fn), Some(found_fn)) = (parse_fn_type(param), parse_fn_type(found)) {
            if param_fn.0.len() != found_fn.0.len() {
                return;
            }
            let inside = (param_fn.0.iter().zip(&found_fn.0)).chain([(&param_fn.1, &found_fn.1)]);
            for (param, found) in inside {
                self.learn_at(param, found, Place::Inside, argument, source);
            }
            let (wanted, found) = (effects_of(param), effects_of(found));
            let variables: Vec<_> = wanted.intersection(&self.variables).cloned().collect();
            let fixed = &wanted - &self.variables;
            if !variables.is_empty() && !is_open(&found) {
                self.demands.push(Demand {
                    variables,
                    effects: &found - &fixed,
                    place,
                    argument: argument.to_string(),
                    source,
                });
            }
            return;
        }
        let params = extract_generic_args(param).unwrap_or_default();
        let args = extract_generic_args(found).unwrap_or_default();
        // A reference to a function lets nobody change the function.
        let place = match base_type_name(param) {
            "Ref" => place,
            _ => Place::Inside,
        };
        for (param, found) in params.iter().zip(&args) {
            self.learn_at(param, found, place, argument, source);
        }
    }

    /// The least effects that fit all arguments so far.
    fn values(&self) -> BTreeMap<String, Effects> {
        self.values_and_decided().0
    }

    /// The values, and the variables that a place inside of a type decided alone,
    /// because it fits only one value.
    fn values_and_decided(&self) -> (BTreeMap<String, Effects>, Effects) {
        let mut values: BTreeMap<_, _> = (self.variables.iter())
            .map(|variable| (variable.clone(), Effects::new()))
            .collect();
        let mut decided = Effects::new();
        for demand in self.demands.iter().filter(|demand| demand.is_exact()) {
            let variable = &demand.variables[0];
            let value = values.entry(variable.clone()).or_default();
            value.extend(demand.effects.iter().cloned());
            decided.insert(variable.clone());
        }
        // Where two variables stand together, the ones that stand alone somewhere
        // take their effects first, and the first one takes the rest.
        let (alone, together): (Vec<_>, Vec<_>) =
            (self.demands.iter()).partition(|demand| demand.variables.len() == 1);
        let is_free = |variable: &&String| !decided.contains(*variable);
        for demand in alone.into_iter().chain(together) {
            let mut rest = demand.effects.clone();
            for variable in &demand.variables {
                rest.retain(|it| !values[variable].contains(it));
            }
            if let Some(variable) = demand.variables.iter().find(is_free) {
                values.entry(variable.clone()).or_default().extend(rest);
            }
        }
        (values, decided)
    }

    fn replace(&self, effects: &Effects, values: &BTreeMap<String, Effects>) -> Effects {
        let one = |name: &String| match values.get(name) {
            Some(value) => value.clone(),
            None => Effects::from([name.clone()]),
        };
        effects.iter().flat_map(one).collect()
    }

    /// `ty` with the values of the variables so far.
    pub(super) fn fill(&self, ty: &str) -> String {
        let values = self.values();
        map_effects(ty, |effects| self.replace(&effects, &values)).into_owned()
    }

    /// Fills in the variables of the signature.
    pub(super) fn fill_signature(
        &self,
        params: &mut [String],
        ret: &mut String,
        effects: &mut Effects,
    ) {
        let values = self.values();
        for ty in params.iter_mut().chain([ret]) {
            if let Cow::Owned(new) = map_effects(ty, |effects| self.replace(&effects, &values)) {
                *ty = new;
            }
        }
        *effects = self.replace(effects, &values);
    }

    /// The bounds of a call with the values of the variables.
    pub(super) fn fill_items(&self, items: &mut [ItemBound<String>]) {
        let equal = items.iter_mut().flat_map(|it| &mut it.equal);
        for equal in equal.filter(|it| has_effects(&it.ty)) {
            equal.ty = self.fill(&equal.ty);
        }
    }

    /// Two arguments that need different effects of one variable, at places that
    /// allow no smaller set.
    fn contradiction(&self) -> Option<(&Demand, &Demand)> {
        let demands: Vec<_> = (self.demands.iter())
            .filter(|demand| demand.is_exact())
            .collect();
        demands.iter().enumerate().find_map(|(index, second)| {
            let first = demands[..index].iter().find(|first| {
                first.variables == second.variables && first.effects != second.effects
            })?;
            Some((*first, *second))
        })
    }

    pub(super) fn has_contradiction(&self) -> bool {
        self.contradiction().is_some()
    }
}

/// `{ fs, io }`
fn braces(effects: &Effects) -> String {
    match effects.is_empty() {
        true => "{ }".to_string(),
        false => {
            let names: Vec<_> = effects.iter().map(String::as_str).collect();
            format!("{{ {} }}", names.join(", "))
        }
    }
}

impl Checker<'_> {
    /// Code with `effects` runs at `span`, because `callee` is called there.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn use_effects(
        &mut self,
        callee: &str,
        effects: &Effects,
        span: crate::span::Span,
        allowed_effects: &Effects,
        ctx: &mut ExprContext,
        contract_mode: bool,
    ) {
        // The ownership analysis reports a change in a contract.
        let effects = &*super::change_effect::without_change(effects);
        if effects.is_empty() {
            return;
        }
        if contract_mode {
            let message = "contracts must be pure; effectful call found";
            let error = Diagnostic::error("E2002", message, self.file, span)
                .with_help("remove IO/time/rand/net/fs calls from requires/ensures/invariant");
            let error = self.explain_drops(error, effects);
            self.diagnostics.push(error);
        }
        ctx.effects_used.extend(effects.iter().cloned());
        if self.closure_depth > 0 {
            // They are a part of the type of the closure.
            return;
        }
        // In a total function E2012 reports `panic` and `diverge` callees instead.
        let in_total = self.total_active();
        let missing = effects
            .difference(allowed_effects)
            .filter(|effect| !(in_total && crate::effects::is_control_effect(effect)));
        let missing = self.effect_names(missing);
        if missing.names.is_empty() {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E2001",
                format!(
                    "calling '{callee}' requires undeclared effects: {}",
                    missing.list_of_program()
                ),
                self.file,
                span,
            )
            .with_help(format!(
                "add `effects {{ {} }}` on the enclosing function{}",
                missing.list(),
                missing.and_imports()
            )),
        );
    }

    /// Notes what the argument at `span`, of the type `found`, needs of the variables.
    pub(super) fn learn_effects(
        &self,
        variables: &mut EffectVariables,
        param: &str,
        found: &str,
        source: ir::NodeId,
    ) {
        let (param, found) = (self.normalize_type(param), self.normalize_type(found));
        variables.learn(&param, &found, source);
    }

    /// Notes what the associated types in the bounds `items` of the call `source` need,
    /// as far as the types in `bindings` are known: in `S: Source[Item = Fn() -> Int
    /// effects { E }]`, the type `S` says what `E` is.
    pub(super) fn learn_from_items(
        &self,
        variables: &mut EffectVariables,
        items: &[ItemBound<String>],
        params: &BTreeSet<String>,
        bindings: &BTreeMap<String, String>,
        source: ir::NodeId,
    ) {
        variables.forget(source);
        let equal = items.iter().flat_map(|it| &it.equal);
        for equal in equal.filter(|it| has_effects(&it.ty)) {
            let found = self.applied_type(&equal.item, bindings, params);
            let ty = self.normalize_declared(&equal.ty);
            variables.learn_at(&ty, &found, Place::Inside, &found, source);
        }
    }

    /// [`with_all_effects`] for types that can have other names.
    pub(super) fn with_all_effects(&self, left: &str, right: &str) -> Option<(String, String)> {
        with_all_effects(&self.normalize_type(left), &self.normalize_type(right))
    }

    /// Whether the function type `found` can stand where `expected` is needed. `None`
    /// when one of them is no function type.
    pub(super) fn function_types_fit(
        &self,
        expected: &str,
        found: &str,
        place: Place,
    ) -> Option<bool> {
        let (expected_params, expected_ret) = parse_fn_type(expected)?;
        let (found_params, found_ret) = parse_fn_type(found)?;
        let fit = expected_params.len() == found_params.len()
            && (expected_params.iter().zip(&found_params))
                .all(|(expected, found)| self.type_argument_compatible(expected, found))
            && self.type_argument_compatible(&expected_ret, &found_ret)
            && effects_fit(&effects_of(expected), &effects_of(found), place);
        Some(fit)
    }

    /// Gives a type parameter the effects that it has inside of the type of a value:
    /// with `v: Vec[Fn() -> Int]`, `T` is `Fn() -> Int` in `vec.push(v, f)`, also when
    /// `f` has effects. The inference adds the effects of all values. `values` are the
    /// arguments with the types of their parameters and their own; `written` has the
    /// type arguments that are fixed.
    pub(super) fn keep_inner_effects<'e, 'd>(
        &self,
        values: impl IntoIterator<Item = (&'e ir::Expr, &'d str, String)>,
        written: &BTreeMap<String, String>,
        bindings: &mut BTreeMap<String, String>,
    ) -> Holders<'e> {
        let mut holders = Holders::new();
        if !bindings.values().any(|ty| has_effects(ty)) {
            return holders;
        }
        keep_effects(written, bindings);
        for (value, declared, found) in values {
            let mut types = Vec::new();
            let (param, found) = (
                self.normalize_declared(declared),
                self.normalize_type(&found),
            );
            inner_types(&param, &found, bindings, false, &mut types);
            for (generic, ty) in types {
                let bound = bindings.get_mut(&generic).filter(|bound| {
                    has_effects(bound)
                        && !written.contains_key(&generic)
                        && !holders.contains_key(&generic)
                        && erase(bound) == erase(&ty)
                });
                if let Some(bound) = bound {
                    *bound = ty;
                    holders.insert(generic, (value, declared.to_string()));
                }
            }
        }
        holders
    }

    /// The place to name when a value of the type `found` does not fit the type parameter
    /// `param`, because another value decides the effects of it.
    pub(super) fn holder_place<'e>(
        &self,
        holders: &Holders<'e>,
        param: &str,
        found: &str,
        bindings: &BTreeMap<String, String>,
        generics: &BTreeSet<String>,
    ) -> Option<Declared<'e>> {
        let (value, declared) = holders.get(param)?;
        let (bound, found) = (bindings.get(param)?, self.normalize_type(found));
        let ty = match is_function(bound) {
            true => with_effects(bound, &(&effects_of(bound) | &effects_of(&found))),
            false => found,
        };
        let mut wider = bindings.clone();
        wider.insert(param.to_string(), ty);
        let ty = self.applied_type(declared, &wider, generics);
        Some(Declared::Holder { value, ty })
    }

    /// `E2017`: two arguments of the call at `span` need different effects of one
    /// variable, and neither can be converted. The variable gets the effects of both.
    pub(super) fn report_contradiction(
        &mut self,
        variables: &EffectVariables,
        callee: &str,
        span: crate::span::Span,
    ) -> bool {
        let Some((first, second)) = variables.contradiction() else {
            return false;
        };
        let name = &first.variables[0];
        let line = |demand: &Demand| {
            let ty = crate::formatter::format_type_repr(&demand.argument);
            format!("`{ty}` needs {name} = {}", braces(&demand.effects))
        };
        let both = &first.effects | &second.effects;
        self.diagnostics.push(
            Diagnostic::error(
                "E2017",
                format!("the effect variable '{name}' of '{callee}' has two values here"),
                self.file,
                span,
            )
            .with_help(line(first))
            .with_help(line(second))
            .with_help(format!(
                "give both arguments function types with the same effects, `effects {}`",
                braces(&both)
            )),
        );
        true
    }
}
