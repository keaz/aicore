//! Values that the program has to end: a type with `#[must_end(commit, rollback)]`
//! (`E2025`, `E2026`).
//!
//! Such a value has one owner. A listed method uses the value up, whatever its body
//! does, and every other way to lose the value is an error: the end of its scope,
//! `return`, `?`, `break`, a new value in its place. A function that takes the value
//! over has the duty then.
//!
//! The walk keeps the duties in `State::owed`. A place in it holds, on some path, a
//! value that must be ended. A struct or a tuple is there with its parts, everything
//! else as a whole: an `Option`, an enum and a `Vec` get apart only in a pattern or a
//! loop. `Flow::owes` has the same for a new value that is in no place yet.
//!
//! In a generic function a value of type `T` can be such a value. If the function
//! loses it, a call with such a type for `T` is the error (`E2026`), as is every
//! other way to where nobody can follow the value: a closure, a `dyn` value, a task,
//! a channel, a lock.
//!
//! The attribute changes nothing in the generated code. [`Analysis::holds_handle`]
//! answers for the code generator, without it.

use super::*;
use crate::ast::Attribute;
use crate::package_loader::source_text;
use crate::parser::is_destructured_temporary;
use crate::type_params;

/// The attribute, without `#[` and `(..)]`.
pub const MUST_END: &str = "must_end";

/// The attribute of a function that the runner of `liyana test` calls with values that it
/// makes.
const PROPERTY_TEST: &str = "property";

/// The most methods in a row that a help text shows for the end of one value.
const MAX_ENDINGS: usize = 3;

/// The longest expression that a help text repeats.
const MAX_SHOWN_EXPRESSION: usize = 80;

/// The methods that `#[must_end(..)]` in `attrs` lists.
pub fn ending_methods(attrs: &[Attribute]) -> impl Iterator<Item = (&str, Span)> {
    let marked = attrs.iter().filter(|attr| attr.name == MUST_END);
    marked
        .flat_map(|attr| &attr.args)
        .filter_map(|arg| match arg {
            crate::ast::AttributeArg::Positional(value) => match &value.kind {
                crate::ast::AttributeValueKind::Ident(name) => Some((name.as_str(), value.span)),
                _ => None,
            },
            crate::ast::AttributeArg::Named { .. } => None,
        })
}

/// The parts of a value that must be ended, as paths of fields.
pub(super) type Duties = BTreeSet<Vec<String>>;

/// A value in a place that must be ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Owed {
    /// Where the place got the value.
    since: Span,
    only_if: OnlyIf,
}

/// A type with `#[must_end(..)]`.
#[derive(Default)]
pub(super) struct Protocol {
    /// The methods, in the order of the list.
    listed: Vec<String>,
    endings: Vec<Ending>,
}

/// A method that ends a value.
pub(super) struct Ending {
    method: String,
    symbol: ir::SymbolId,
    /// The type arguments in the head of its `impl`, and the type parameters there.
    args: Vec<String>,
    params: BTreeSet<String>,
    returns: String,
    takes_only_self: bool,
    is_async: bool,
}

impl Ending {
    /// The call on `place`, as in `await conn.close()`.
    fn call(&self, place: &str) -> String {
        let receiver = as_receiver(place);
        let arguments = if self.takes_only_self { "" } else { ".." };
        let word = if self.is_async { "await " } else { "" };
        format!("{word}{receiver}.{}({arguments})", self.method)
    }
}

/// How a function owns one of its parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OwnedParam {
    No,
    Whole,
    /// Only these parts, because it returns them.
    Parts(BTreeSet<Vec<String>>),
}

impl OwnedParam {
    /// Whether the function owns the part `path` of the parameter, or something in it.
    fn owns(&self, path: &[String]) -> bool {
        match self {
            OwnedParam::No => false,
            OwnedParam::Whole => true,
            OwnedParam::Parts(parts) => {
                let mut parts = parts.iter();
                parts.any(|part| part.starts_with(path) || path.starts_with(part))
            }
        }
    }
}

/// Where code loses a value.
#[derive(Clone, Copy)]
pub(super) enum Exit<'e> {
    /// The end of a block or of the function.
    End(Span),
    /// The end of a `match` arm.
    Arm(Span),
    Return(Span),
    /// This `?`.
    Try(&'e ir::Expr),
    /// A `break` or a `continue`, with the index of the loop in `Walker::loops`.
    Break(Span, usize),
    Continue(Span, usize),
    /// An assignment over the value.
    Assigned(Span),
}

impl Exit<'_> {
    fn span(&self) -> Span {
        match self {
            Exit::Try(expr) => expr.span,
            Exit::End(span)
            | Exit::Arm(span)
            | Exit::Return(span)
            | Exit::Break(span, _)
            | Exit::Continue(span, _)
            | Exit::Assigned(span) => *span,
        }
    }

    /// The word for the way out in the program, in backticks.
    fn keyword(&self) -> Option<&'static str> {
        match self {
            Exit::Return(_) => Some("`return`"),
            Exit::Try(_) => Some("`?`"),
            Exit::Break(..) => Some("`break`"),
            Exit::Continue(..) => Some("`continue`"),
            Exit::End(_) | Exit::Arm(_) | Exit::Assigned(_) => None,
        }
    }
}

/// An operand that an expression has taken already, while it computes the next one: `t`
/// in `transfer(t, begin(db)?)`. No place has the value now.
#[derive(Debug, Clone)]
pub(super) struct InFlight {
    /// The places that had it.
    units: Vec<(Place, Owed)>,
    /// The duties of a new value.
    new: Duties,
    ty: String,
    span: Span,
}

impl<'a> Analysis<'a> {
    /// Finds the types with the attribute and the methods that end their values.
    pub(super) fn collect_protocols(&mut self, program: &'a ir::Program) {
        for item in &program.items {
            let (name, attrs) = match item {
                ir::Item::Struct(def) => (&def.name, &def.attrs),
                ir::Item::Enum(def) => (&def.name, &def.attrs),
                _ => continue,
            };
            let listed: Vec<_> = ending_methods(attrs)
                .map(|(name, _)| name.to_string())
                .collect();
            if !listed.is_empty() {
                let protocol = Protocol {
                    listed,
                    endings: Vec::new(),
                };
                self.protocols.insert(name.clone(), protocol);
            }
        }
        if self.protocols.is_empty() {
            return;
        }
        for item in &program.items {
            let ir::Item::Impl(def) = item else {
                continue;
            };
            let target = def.target.or_else(|| def.trait_args.first().copied());
            let Some(target) = target.and_then(|ty| self.types.get(&ty)) else {
                continue;
            };
            let target = self.expand(target);
            let name = last_segment(base_of(&target)).to_string();
            let Some(protocol) = self.protocols.get(&name) else {
                continue;
            };
            let mut found = Vec::new();
            for method in &def.methods {
                let name = method_name(&method.name);
                let receiver = method.params.first();
                let takes_self =
                    receiver.is_some_and(|param| param.name == "self" && !param.mutable_receiver);
                if takes_self && protocol.listed.iter().any(|listed| listed == name) {
                    found.push(Ending {
                        method: name.to_string(),
                        symbol: method.symbol,
                        args: type_args(&target),
                        params: generic_names(&def.generics).into_iter().collect(),
                        returns: self.type_of_id(method.ret_type),
                        takes_only_self: method.params.len() == 1,
                        is_async: method.is_async,
                    });
                }
            }
            let protocol = self.protocols.get_mut(&name).expect("protocol exists");
            protocol.endings.extend(found);
        }
    }

    /// Whether the function is a listed method.
    pub(super) fn is_ending(&self, symbol: ir::SymbolId) -> bool {
        let mut endings = self.protocols.values().flat_map(|it| &it.endings);
        endings.any(|ending| ending.symbol == symbol)
    }

    /// Whether the function that has this parameter is a listed method.
    pub(super) fn ends_param(&self, kept: KeptParam) -> bool {
        let at = self.kept_at.get(&kept);
        at.is_some_and(|at| at.how == KeptHow::Ends)
    }

    /// The methods that end a value of `ty`, in the order of the list. None for a type
    /// without the attribute, and for a state without such a method, as in
    /// `Conn[Done]`.
    fn endings_of(&self, ty: &str, generics: &BTreeSet<String>) -> Vec<&Ending> {
        if self.protocols.is_empty() {
            return Vec::new();
        }
        let ty = self.expand(ty);
        let Some(protocol) = self.protocols.get(last_segment(base_of(&ty))) else {
            return Vec::new();
        };
        let args = type_args(&ty);
        let ending_named = |name: &String| {
            protocol.endings.iter().find(|ending| {
                ending.method == *name
                    && self.args_match(
                        &ending.args,
                        &ending.params,
                        &mut BTreeMap::new(),
                        &args,
                        generics,
                    )
            })
        };
        protocol.listed.iter().filter_map(ending_named).collect()
    }

    /// What the method `ending` returns for a value of type `ty`.
    fn returned_by(&self, ending: &Ending, ty: &str, generics: &BTreeSet<String>) -> String {
        let args = type_args(&self.expand(ty));
        let mut found = BTreeMap::new();
        self.args_match(&ending.args, &ending.params, &mut found, &args, generics);
        let (params, args): (Vec<_>, Vec<_>) = found.into_iter().unzip();
        self.substitute(&ending.returns, &params, &args)
    }

    /// Whether a value of `ty` itself must be ended, not only a part of it.
    pub(super) fn must_be_ended(&self, ty: &str, generics: &BTreeSet<String>) -> bool {
        !self.endings_of(ty, generics).is_empty()
    }

    /// [`Analysis::holds`] for the generated code, which knows nothing of the
    /// attribute: whether a value of `ty` holds a handle or a part with a `drop`
    /// method.
    pub(super) fn holds_handle(&self, ty: &str, generics: &BTreeSet<String>) -> Holds {
        if self.protocols.is_empty() {
            return self.holds(ty, generics);
        }
        self.holds_at(ty, generics, Counted::NotMustEnd, &mut Vec::new())
    }

    /// Whether a value of `ty` holds one that must be ended.
    pub(super) fn duty(&self, ty: &str, generics: &BTreeSet<String>) -> Holds {
        let known = self.known_duties.borrow();
        let types = known.get(generics);
        if let Some(duty) = types.and_then(|types| types.get(ty)) {
            return duty.clone();
        }
        drop(known);
        let duty = self.duty_at(ty, generics, &mut Vec::new());
        let mut known = self.known_duties.borrow_mut();
        let types = known.entry(generics.clone()).or_default();
        types.insert(ty.to_string(), duty.clone());
        duty
    }

    fn duty_at(&self, ty: &str, generics: &BTreeSet<String>, open: &mut Vec<String>) -> Holds {
        let ty = ty.trim();
        if projection::is_projection(ty) {
            return Holds::Generic(BTreeSet::from([ty.to_string()]));
        }
        let base = base_of(ty);
        if generics.contains(base) {
            return Holds::Generic(BTreeSet::from([base.to_string()]));
        }
        let short = short_name(ty);
        // What a task, a channel or a lock keeps is refused where it is made, see
        // `hidden_duty`. A `drop` method has to end the parts itself.
        if self.category_of_name(short).is_some() || self.has_drop(ty, generics) {
            return Holds::No;
        }
        if self.must_be_ended(ty, generics) {
            return Holds::Yes;
        }
        if open.iter().any(|seen| seen == ty) || open.len() > 24 {
            return Holds::No;
        }
        open.push(ty.to_string());
        let args = type_args(ty);
        let parts = match short {
            "Vec" | "Tuple" | "Option" | "Result" => args,
            _ => self.declared_parts(short, &args),
        };
        let duty = parts.iter().fold(Holds::No, |found, part| {
            found.join(self.duty_at(part, generics, open))
        });
        open.pop();
        duty
    }

    /// The type of the first value in a value of `ty` that must be ended.
    fn first_to_end(
        &self,
        ty: &str,
        generics: &BTreeSet<String>,
        open: &mut Vec<String>,
    ) -> Option<String> {
        if self.duty(ty, generics) != Holds::Yes || open.len() > 24 {
            return None;
        }
        let ty = self.expand(ty);
        if self.must_be_ended(&ty, generics) {
            return Some(ty);
        }
        if open.contains(&ty) {
            return None;
        }
        let args = type_args(&ty);
        let parts = match short_name(&ty) {
            "Vec" | "Tuple" | "Option" | "Result" => args,
            short => self.declared_parts(short, &args),
        };
        open.push(ty);
        let found = parts
            .iter()
            .find_map(|part| self.first_to_end(part, generics, open));
        open.pop();
        found
    }

    /// The fields of a struct or the elements of a tuple; `None` for a type that stays
    /// one piece until a pattern or a loop takes it apart.
    pub(super) fn fields_of(&self, ty: &str) -> Option<Vec<(String, String)>> {
        let ty = self.expand(ty);
        let args = type_args(&ty);
        let short = last_segment(base_of(&ty));
        if short == TUPLE_PATTERN {
            let elements = args.into_iter().enumerate();
            return Some(elements.map(|(at, ty)| (at.to_string(), ty)).collect());
        }
        // `std` declares it as a struct, but its elements are in no field.
        if short == "Vec" {
            return None;
        }
        let def = self.structs.get(short)?.first()?;
        let fields = def.fields.iter();
        let fields = fields.map(|(name, field)| {
            let ty = self.substitute(field, &def.generics, &args);
            (name.clone(), ty)
        });
        Some(fields.collect())
    }

    /// The variants of an enum with their payloads.
    fn variants_of(&self, ty: &str) -> Vec<(String, Option<String>)> {
        let ty = self.expand(ty);
        let names: Vec<String> = match last_segment(base_of(&ty)) {
            "Option" => vec!["Some".to_string(), "None".to_string()],
            "Result" => vec!["Ok".to_string(), "Err".to_string()],
            short => {
                let defs = self.enums.get(short).into_iter().flatten();
                defs.flat_map(|def| def.variants.iter().map(|(name, _)| name.clone()))
                    .collect()
            }
        };
        let with_payload = |name: String| {
            let payload = self.payload_type(&ty, &name);
            (name, payload)
        };
        names.into_iter().map(with_payload).collect()
    }

    /// The part of `ty` that keeps a value which must be ended where nobody sees it:
    /// `Task[Transaction]`. A `Map` refuses such a value itself (`E1362`).
    fn hidden_duty(&self, ty: &str, generics: &BTreeSet<String>) -> Option<(String, Holds)> {
        let ty = self.expand(ty);
        let short = short_name(&ty);
        let args = type_args(&ty);
        if HANDLE_TYPES.contains(&short) || COUNTED_TYPES.contains(&short) {
            if matches!(short, "Map" | "Set") || self.structs_of_program(short) {
                return None;
            }
            let duty = args
                .iter()
                .fold(Holds::No, |found, arg| found.join(self.duty(arg, generics)));
            return duty.any().then_some((ty, duty));
        }
        let is_container = matches!(short, "Vec" | "Tuple" | "Option" | "Result");
        let mut parts = args.iter().filter(|_| is_container);
        parts.find_map(|arg| self.hidden_duty(arg, generics))
    }

    /// Whether an iterator of this type has nothing left when `next` returns no item: a
    /// `Vec` or a `Deque`, or the `iter()` of one. `take` and `zip` can stop earlier.
    fn is_empty_after_loop(&self, ty: &str) -> bool {
        let ty = self.expand(ty);
        match (short_name(&ty), type_args(&ty).as_slice()) {
            ("LazyIter", [_, state]) => self.is_sequence(&self.expand(state)),
            _ => self.is_sequence(&ty),
        }
    }

    fn is_sequence(&self, ty: &str) -> bool {
        match short_name(ty) {
            "Vec" => true,
            // Not a type of the program with this name.
            "Deque" => self.structs.get("Deque").is_some_and(|defs| {
                defs.iter().all(|def| {
                    let fields = def.fields.iter().map(|(name, _)| name.as_str());
                    fields.eq(["front", "back"])
                })
            }),
            _ => false,
        }
    }

    /// Whether the program declares a type with the name of a type of `std`.
    fn structs_of_program(&self, short: &str) -> bool {
        self.structs.get(short).is_some_and(|defs| {
            let is_handle = |def: &StructFacts| def.fields.iter().any(|(name, _)| name == "handle");
            !defs.iter().any(is_handle)
        })
    }

    /// The implementations of the trait method that `symbol` implements, with it; for
    /// another function only itself.
    fn implementations_beside(&self, symbol: ir::SymbolId) -> Vec<ir::SymbolId> {
        let mut methods = self.trait_methods.values();
        let of_trait = methods.find(|it| it.contains(&symbol));
        of_trait.cloned().unwrap_or_else(|| vec![symbol])
    }

    /// Another implementation of the same trait method that takes the parameter at
    /// `index` over, when this one does not.
    fn taker_beside(&self, symbol: ir::SymbolId, index: usize) -> Option<&FnInfo<'a>> {
        let takes = |symbol: &ir::SymbolId| {
            let summary = self.summaries.get(symbol);
            summary.is_some_and(|it| it.takes(index) || it.returned.contains_key(&index))
        };
        if takes(&symbol) {
            return None;
        }
        let siblings = self.implementations_beside(symbol);
        let taker = siblings.iter().find(|it| takes(it))?;
        self.functions.get(taker)
    }

    /// How the function owns its parameters: a method of a trait owns those that any
    /// implementation takes, because a call through the trait gives them away.
    fn owned_params(&self, info: &FnInfo) -> Vec<OwnedParam> {
        let func = info.func;
        let siblings = self.implementations_beside(func.symbol);
        let is_property = func.attrs.iter().any(|attr| attr.name == PROPERTY_TEST);
        let owns_all = func.is_async || info.drops || is_property;
        let owned = |index: usize| {
            let summaries = || siblings.iter().filter_map(|it| self.summaries.get(it));
            if owns_all || summaries().any(|summary| summary.takes(index)) {
                return OwnedParam::Whole;
            }
            let returned = summaries().filter_map(|summary| summary.returned.get(&index));
            let parts: BTreeSet<_> = returned.flatten().map(|it| path_of_fields(it)).collect();
            match parts.is_empty() {
                true => OwnedParam::No,
                false => OwnedParam::Parts(parts),
            }
        };
        (0..func.params.len()).map(owned).collect()
    }

    /// Whether the function has anything to do with a value that must be ended.
    fn touches_duties(&self, func: &ir::Function) -> bool {
        let generics: BTreeSet<_> = func.generics.iter().map(|g| g.name.clone()).collect();
        if !generics.is_empty() {
            return true;
        }
        let has_duty =
            |ty: &str| self.duty(ty, &generics).any() || self.hidden_duty(ty, &generics).is_some();
        // A `drop` method has to end what is in `self`.
        let whole = func.params.first().map(|param| self.type_of_id(param.ty));
        let parts = whole.and_then(|ty| self.fields_of(&ty)).unwrap_or_default();
        if parts.iter().any(|(_, ty)| has_duty(ty)) {
            return true;
        }
        let has_param = |func: &ir::Function| {
            let mut params = func.params.iter();
            params.any(|param| self.types.get(&param.ty).is_some_and(|ty| has_duty(ty)))
        };
        if has_param(func) {
            return true;
        }
        let mut found = false;
        visit_block(&func.body, &mut |expr| {
            let ty = self.checked.expr_types.get(&expr.node);
            let value = || self.function_value(expr);
            found = found
                || ty.is_some_and(|ty| has_duty(ty))
                || value().is_some_and(|value| has_param(value.func));
        });
        found
    }

    /// The function that `expr` names without a call.
    fn function_value(&self, expr: &ir::Expr) -> Option<&FnInfo<'a>> {
        let symbol = self.checked.value_symbols.get(&expr.node)?;
        self.functions.get(symbol)
    }

    /// Follows the duties, after the summaries are final: finds the functions with an
    /// error, and the type parameters whose values a function loses. A function is
    /// looked at again when it calls one that loses more than before.
    pub(super) fn solve_duties(&mut self) {
        // After an error in the types, a call that ends a value can be missing.
        let has_error = self.checked.diagnostics.iter().any(Diagnostic::is_error);
        if self.protocols.is_empty() || has_error {
            return;
        }
        self.follows_duties = true;
        let order = self.call_order();
        let followed = self.functions.iter().filter(|(_, info)| {
            let func = info.func;
            let has_body = !func.is_intrinsic && !func.is_extern;
            has_body && known_summary(&func.name).is_none() && self.touches_duties(func)
        });
        let followed: Vec<_> = followed.map(|(symbol, _)| *symbol).collect();
        // One that only names a function with such a parameter was not looked at before.
        let known: BTreeSet<_> = self.tracked.iter().copied().collect();
        let new = followed.iter().filter(|symbol| !known.contains(symbol));
        self.tracked.extend(new);
        let followed = followed.into_iter();
        let mut pending: BTreeSet<_> = followed
            .map(|symbol| (order.group_of(symbol), symbol))
            .collect();
        let mut readers: BTreeMap<ir::SymbolId, BTreeSet<ir::SymbolId>> = BTreeMap::new();
        self.summaries_read.take();
        while let Some((_, symbol)) = pending.pop_first() {
            let walked = Walker::analyze(self, &self.functions[&symbol], false);
            let (lost, has_error) = (walked.lost_type_params, walked.has_error);
            if has_error {
                self.moves_without_error.remove(&symbol);
            }
            for callee in self.summaries_read.take() {
                readers.entry(callee).or_default().insert(symbol);
            }
            let known = self.lost_type_params.entry(symbol).or_default();
            let before = known.len();
            for (param, reason) in lost {
                known.entry(param).or_insert(reason);
            }
            if known.len() != before {
                let again = readers.get(&symbol).into_iter().flatten();
                pending.extend(again.map(|reader| (order.group_of(*reader), *reader)));
            }
        }
    }
}

/// Whether the pattern matches every value.
fn is_irrefutable(pattern: &ir::Pattern) -> bool {
    match &pattern.kind {
        ir::PatternKind::Wildcard | ir::PatternKind::Var(_) => true,
        ir::PatternKind::Binding { pattern, .. } => is_irrefutable(pattern),
        ir::PatternKind::Or { patterns } => patterns.iter().any(is_irrefutable),
        ir::PatternKind::Variant { name, args } => {
            name == TUPLE_PATTERN && args.iter().all(is_irrefutable)
        }
        ir::PatternKind::Struct { fields, .. } => {
            fields.iter().all(|field| is_irrefutable(&field.pattern))
        }
        _ => false,
    }
}

/// The alternatives of these patterns, without the names around them.
fn alternatives<'p>(patterns: &[&'p ir::Pattern]) -> Vec<&'p ir::Pattern> {
    let mut found = Vec::new();
    for pattern in patterns {
        match &pattern.kind {
            ir::PatternKind::Binding { pattern, .. } => found.extend(alternatives(&[pattern])),
            ir::PatternKind::Or { patterns } => {
                found.extend(alternatives(&patterns.iter().collect::<Vec<_>>()));
            }
            _ => found.push(*pattern),
        }
    }
    found
}

/// What the patterns `earlier` say about the payload of `variant`, for a payload of
/// one part.
fn payloads<'p>(earlier: &[&'p ir::Pattern], variant: &str) -> Vec<&'p ir::Pattern> {
    let of_variant = earlier.iter().filter_map(|pattern| match &pattern.kind {
        ir::PatternKind::Variant { name, args } if last_segment(name) == variant => Some(args),
        _ => None,
    });
    let single = of_variant.filter_map(|args| match args.as_slice() {
        [arg] => Some(arg),
        // Several parts that match everything are as good as one.
        [first, ..] if args.iter().all(is_irrefutable) => Some(first),
        _ => None,
    });
    single.collect()
}

/// What the patterns `earlier` say about the element `index` of a tuple. A pattern
/// counts only when it takes every value of the other elements.
fn elements<'p>(earlier: &[&'p ir::Pattern], index: usize) -> Vec<&'p ir::Pattern> {
    let of_tuples = earlier.iter().filter_map(|pattern| match &pattern.kind {
        ir::PatternKind::Variant { name, args } if name == TUPLE_PATTERN => Some(args),
        _ => None,
    });
    let decided = of_tuples.filter_map(|args| {
        let mut others = args.iter().enumerate().filter(|(at, _)| *at != index);
        others
            .all(|(_, arg)| is_irrefutable(arg))
            .then(|| args.get(index))
            .flatten()
    });
    decided.collect()
}

fn joined_path(path: &[String], step: impl Into<String>) -> Vec<String> {
    let mut joined = path.to_vec();
    joined.push(step.into());
    joined
}

/// The duties of the value around the part `step`.
pub(super) fn duties_in(step: &str, part: &Duties) -> Duties {
    let whole = part
        .iter()
        .map(|path| [&[step.to_string()], &path[..]].concat());
    whole.collect()
}

/// `commit` or `rollback`, each in backticks.
fn names_of(endings: &[&Ending]) -> String {
    let names: Vec<_> = endings.iter().map(|it| it.method.as_str()).collect();
    names_with("or", &names)
}

/// The names in backticks, with `word` before the last one.
pub(crate) fn names_with(word: &str, names: &[&str]) -> String {
    let shown: Vec<_> = names.iter().map(|name| format!("`{name}`")).collect();
    match shown.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} {word} {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// `a 'Transaction'` or `an 'Order'`.
pub(crate) fn with_article(ty: &str) -> String {
    let short = last_segment(base_of(ty));
    let article = match short.starts_with(['A', 'E', 'I', 'O', 'U']) {
        true => "an",
        false => "a",
    };
    format!("{article} '{ty}'")
}

/// The place as the receiver of a method call: `(*b).commit()`.
fn as_receiver(place: &str) -> String {
    match place.starts_with('*') || place.starts_with("await ") {
        true => format!("({place})"),
        false => place.to_string(),
    }
}

/// Whether the compiler made the name.
fn is_hidden(name: &str) -> bool {
    name.contains('$')
        || name.starts_with('<')
        || name.starts_with(FOR_PREFIX)
        || is_destructured_temporary(name)
}

/// The names of the variables behind a `for` loop: `aic_for_iter_0` has the items that
/// the loop has not reached, `aic_for_step_0` the item of this round.
const FOR_PREFIX: &str = "aic_for_";
const FOR_ITER_PREFIX: &str = "aic_for_iter_";
const FOR_STEP_PREFIX: &str = "aic_for_step_";

/// The functions that return the `Vec` but let an element of it, or the new one, go.
fn loses_element(intrinsic: &str) -> bool {
    matches!(
        intrinsic,
        "aic_vec_clear_intrinsic"
            | "aic_vec_insert_intrinsic"
            | "aic_vec_pop_intrinsic"
            | "aic_vec_remove_at_intrinsic"
            | "aic_vec_set_intrinsic"
    )
}

impl Walker<'_, '_> {
    pub(super) fn duty(&self, ty: &str) -> Holds {
        match self.analysis.follows_duties {
            true => self.analysis.duty(ty, &self.generics),
            false => Holds::No,
        }
    }

    pub(super) fn must_be_ended(&self, ty: &str) -> bool {
        self.analysis.follows_duties && self.analysis.must_be_ended(ty, &self.generics)
    }

    /// The parts of a new value of type `ty` that must be ended.
    pub(super) fn duties_of(&self, ty: &str) -> Duties {
        let mut found = Duties::new();
        self.collect_duties(ty, &mut Vec::new(), &mut found);
        found
    }

    fn collect_duties(&self, ty: &str, path: &mut Vec<String>, found: &mut Duties) {
        if path.len() > MAX_SUMMARY_PATH || !self.duty(ty).any() {
            return;
        }
        match self.analysis.fields_of(ty) {
            Some(fields) if !self.must_be_ended(ty) => {
                self.collect_duties_of_fields(&fields, path, found);
            }
            _ => {
                found.insert(path.clone());
            }
        }
    }

    fn collect_duties_of_fields(
        &self,
        fields: &[(String, String)],
        path: &mut Vec<String>,
        found: &mut Duties,
    ) {
        for (name, ty) in fields {
            path.push(name.clone());
            self.collect_duties(ty, path, found);
            path.pop();
        }
    }

    /// The duties of a value that is built from parts with the duties `parts`: an
    /// `Option` around a value has one itself, a struct has those of its fields.
    pub(super) fn duties_of_new(&self, parts: &Duties, ty: &str) -> Duties {
        if self.must_be_ended(ty) {
            return Duties::from([Vec::new()]);
        }
        if parts.is_empty() || self.analysis.has_drop(ty, &self.generics) {
            return Duties::new();
        }
        let mut all = self.duties_of(ty);
        let is_met = |unit: &Vec<String>| {
            let mut parts = parts.iter();
            parts.any(|part| part.starts_with(unit) || unit.starts_with(part))
        };
        all.retain(is_met);
        all
    }

    /// The duties in the part `step` of a new value, which has the type `part_ty`.
    pub(super) fn duties_of_part(&self, duties: &Duties, step: &str, part_ty: &str) -> Duties {
        let mut found = Duties::new();
        for path in duties {
            match path.split_first() {
                None => found.extend(self.duties_of(part_ty)),
                Some((first, rest)) if first == step => {
                    found.insert(rest.to_vec());
                }
                Some(_) => {}
            }
        }
        found
    }

    /// `place` has a value now of which these parts must be ended.
    pub(super) fn owe(&mut self, place: &Place, duties: &Duties, since: Span) {
        for path in duties {
            let unit = place.join(path);
            let ty = self.place_type(&unit).unwrap_or_default();
            if let Some(only_if) = self.duty(&ty).only_if() {
                self.state.owed.insert(unit, Owed { since, only_if });
            }
        }
    }

    /// The parameters have their values. A method that ends the value, and a `drop`
    /// method, have to end the parts of `self` only.
    pub(super) fn begin_duties(&mut self) {
        let is_ending = self.analysis.is_ending(self.info.func.symbol);
        if is_ending {
            self.summary.take(0);
            self.keep_param(0, self.info.func.params[0].span, KeptHow::Ends);
        }
        if !self.analysis.follows_duties {
            return;
        }
        self.owned_params = self.analysis.owned_params(self.info);
        let ends_self = self.info.drops || is_ending;
        for (index, param) in self.info.func.params.iter().enumerate() {
            let Some(root) = self.lookup(&param.name) else {
                continue;
            };
            let ty = self.roots[root].ty.clone();
            let mut duties = Duties::new();
            match self.analysis.fields_of(&ty) {
                Some(fields) if index == 0 && ends_self => {
                    self.collect_duties_of_fields(&fields, &mut Vec::new(), &mut duties);
                }
                _ if index == 0 && ends_self => {}
                _ => duties = self.duties_of(&ty),
            }
            self.owe(&Place::root(root), &duties, param.span);
        }
    }

    /// Whether the code is a method that ends `self`, and `place` a part of it.
    pub(super) fn is_ending_self(&self, place: &Place) -> bool {
        self.roots[place.root].kind == RootKind::Param(0)
            && self.analysis.is_ending(self.info.func.symbol)
    }

    /// Why a value of type `ty` cannot be taken apart, and where it can.
    pub(super) fn needs_whole(&self, ty: &str) -> (String, String) {
        let names = names_of(&self.analysis.endings_of(ty, &self.generics));
        let why = format!("must be ended with {names}, which needs the whole value");
        (why, names)
    }

    /// The duties of a value that no argument of its call has: what a function returns
    /// from an argument stays there without the result.
    pub(super) fn unmet_duties(&self, flow: &Flow) -> Duties {
        let met = self.state.owed.keys().filter(|unit| {
            let mut places = flow
                .places
                .keys()
                .flat_map(|place| self.with_origins(place));
            places.any(|place| place.overlaps(unit))
        });
        match met.count() >= flow.owes.len() {
            true => Duties::new(),
            false => flow.owes.clone(),
        }
    }

    /// The value in `place` goes somewhere else. Returns the parts of it that must be
    /// ended there.
    pub(super) fn hand_over(&mut self, place: &Place) -> Duties {
        let mut duties = Duties::new();
        let units: Vec<Place> = self.state.owed.keys().cloned().collect();
        for unit in units {
            if unit.is_within(place) {
                duties.insert(unit.path[place.path.len()..].to_vec());
            } else if place.is_within(&unit) {
                // An element does not leave its `Vec`.
                if place.path[unit.path.len()..]
                    .iter()
                    .any(|it| it == ELEMENT_STEP)
                {
                    continue;
                }
                // The payload: the value around it had nothing else.
                let ty = self.place_type(place).unwrap_or_default();
                duties.extend(self.duties_of(&ty));
            } else {
                continue;
            }
            let owed = self.state.owed.remove(&unit);
            self.handed.extend(owed.map(|owed| (unit, owed)));
        }
        duties
    }

    /// Before the take of an operand. Returns the duties of the new value in it.
    pub(super) fn begin_flight(&mut self, flow: &Flow) -> Duties {
        self.handed.clear();
        self.unmet_duties(flow)
    }

    /// After the take of an operand: until the expression has all of its operands, a
    /// way out of it loses this one.
    pub(super) fn put_in_flight(&mut self, new: Duties, ty: &str, span: Span) {
        let units = std::mem::take(&mut self.handed);
        if !units.is_empty() || !new.is_empty() {
            let ty = ty.to_string();
            self.in_flight.push(InFlight {
                units,
                new,
                ty,
                span,
            });
        }
    }

    // ---- patterns ----

    /// In this arm the matched value is one that `pattern` takes and that no pattern in
    /// `earlier` takes: `None` has nothing to end.
    pub(super) fn narrow_duties(
        &mut self,
        flow: &Flow,
        pattern: &ir::Pattern,
        earlier: &[&ir::Pattern],
        ty: &str,
    ) {
        if self.state.owed.is_empty() {
            return;
        }
        let mut left = Duties::new();
        self.duties_in_pattern(pattern, earlier, ty, &[], &mut left);
        for matched in flow.places.keys() {
            for place in self.with_origins(matched) {
                let owed = self.state.owed.clone();
                for (unit, owed) in owed.iter().filter(|(unit, _)| unit.is_within(&place)) {
                    self.state.owed.remove(unit);
                    for part in &left {
                        let part = self.part_of(&place, part);
                        let kept = match unit.is_within(&part) {
                            true => unit.clone(),
                            false if part.is_within(unit) => part,
                            false => continue,
                        };
                        self.state.owed.insert(kept, owed.clone());
                    }
                }
            }
        }
        if let (ir::PatternKind::Variant { name, .. }, [place]) =
            (&pattern.kind, &flow.places.keys().collect::<Vec<_>>()[..])
        {
            self.end_loop_over(place, name);
        }
    }

    /// A `for` loop over a `Vec` ends after the last item, so the rest is empty.
    fn end_loop_over(&mut self, item: &Place, variant: &str) {
        let is_step = self.roots[item.root].name.starts_with(FOR_STEP_PREFIX);
        if !is_step || last_segment(variant) != "None" || item.path != ["item"] {
            return;
        }
        let rest = Place::root(item.root).child("iter");
        let ty = self.place_type(&rest).unwrap_or_default();
        if self.analysis.is_empty_after_loop(&ty) {
            self.state.owed.retain(|unit, _| !unit.is_within(&rest));
        }
    }

    fn duties_in_pattern(
        &self,
        pattern: &ir::Pattern,
        earlier: &[&ir::Pattern],
        ty: &str,
        path: &[String],
        found: &mut Duties,
    ) {
        if !self.duty(ty).any() || path.len() > MAX_SUMMARY_PATH {
            return;
        }
        let earlier = alternatives(earlier);
        if earlier.iter().any(|pattern| is_irrefutable(pattern)) {
            return;
        }
        if self.must_be_ended(ty) {
            found.insert(path.to_vec());
            return;
        }
        match &pattern.kind {
            ir::PatternKind::Binding { pattern, .. } => {
                self.duties_in_pattern(pattern, &earlier, ty, path, found);
            }
            ir::PatternKind::Or { patterns } => {
                for pattern in patterns {
                    self.duties_in_pattern(pattern, &earlier, ty, path, found);
                }
            }
            ir::PatternKind::Variant { name, args } if name == TUPLE_PATTERN => {
                self.duties_in_elements(args, &earlier, ty, path, found);
            }
            ir::PatternKind::Variant { name, args } => {
                let Some(payload) = self.analysis.payload_type(ty, name) else {
                    return;
                };
                let variant = last_segment(name);
                let path = joined_path(path, format!("{variant}.0"));
                match args.as_slice() {
                    [] => {}
                    [arg] => {
                        let earlier = payloads(&earlier, variant);
                        self.duties_in_pattern(arg, &earlier, &payload, &path, found);
                    }
                    args => self.duties_in_elements(args, &[], &payload, &path, found),
                }
            }
            ir::PatternKind::Struct { fields, .. } => {
                for (name, ty) in self.analysis.fields_of(ty).unwrap_or_default() {
                    let path = joined_path(path, name.clone());
                    match fields.iter().find(|field| field.name == name) {
                        Some(field) => {
                            self.duties_in_pattern(&field.pattern, &[], &ty, &path, found);
                        }
                        None => self.duties_left(&[], &ty, &path, found),
                    }
                }
            }
            _ => self.duties_left(&earlier, ty, path, found),
        }
    }

    fn duties_in_elements(
        &self,
        args: &[ir::Pattern],
        earlier: &[&ir::Pattern],
        ty: &str,
        path: &[String],
        found: &mut Duties,
    ) {
        for (index, arg) in args.iter().enumerate() {
            let step = index.to_string();
            let element_ty = self.analysis.field_type(ty, &step).unwrap_or_default();
            let earlier = elements(earlier, index);
            let path = joined_path(path, step);
            self.duties_in_pattern(arg, &earlier, &element_ty, &path, found);
        }
    }

    /// The duties of a value of type `ty` that none of the patterns takes.
    fn duties_left(&self, earlier: &[&ir::Pattern], ty: &str, path: &[String], found: &mut Duties) {
        if !self.duty(ty).any() || path.len() > MAX_SUMMARY_PATH {
            return;
        }
        let earlier = alternatives(earlier);
        if earlier.iter().any(|pattern| is_irrefutable(pattern)) {
            return;
        }
        let variants = self.analysis.variants_of(ty);
        if earlier.is_empty() || variants.is_empty() || self.must_be_ended(ty) {
            let whole = self.duties_of(ty).into_iter();
            found.extend(whole.map(|part| [path, &part].concat()));
            return;
        }
        for (variant, payload) in variants {
            let Some(payload) = payload else {
                continue;
            };
            let path = joined_path(path, format!("{variant}.0"));
            self.duties_left(&payloads(&earlier, &variant), &payload, &path, found);
        }
    }

    // ---- lost values ----

    fn owns_unit(&self, unit: &Place) -> bool {
        if unit.is_behind_reference() {
            return false;
        }
        match self.roots[unit.root].kind {
            RootKind::Local | RootKind::Temporary => true,
            RootKind::MutableSelf | RootKind::Captured => false,
            RootKind::Param(index) => {
                let owned = self.owned_params.get(index);
                owned.is_some_and(|owned| owned.owns(&unit.path))
            }
        }
    }

    /// The scopes from `depth` on end here. Reports the values in them that must be
    /// ended, except for those in `kept`, which go on.
    pub(super) fn lose_scopes(&mut self, depth: usize, exit: Exit<'_>, kept: &[Place]) {
        if self.state.unreachable {
            return;
        }
        if matches!(exit, Exit::Break(..)) && depth > 0 {
            // The scope around a `for` loop has the items that are left.
            let around = self.scope_roots[depth - 1].iter().copied();
            let is_iterator = |root: &RootId| self.roots[*root].name.starts_with(FOR_ITER_PREFIX);
            let ended: BTreeSet<RootId> = around.filter(is_iterator).collect();
            self.lose_where(exit, |unit| ended.contains(&unit.root));
        }
        let first_in_flight = match exit {
            Exit::Return(_) | Exit::Try(_) => 0,
            Exit::Break(_, index) | Exit::Continue(_, index) => self.loops[index].in_flight,
            Exit::End(_) | Exit::Arm(_) | Exit::Assigned(_) => self.in_flight.len(),
        };
        for value in self.in_flight[first_in_flight..].to_vec() {
            self.lose_in_flight(&value, exit);
        }
        if self.state.owed.is_empty() {
            return;
        }
        let ended = self.scope_roots[depth..].concat();
        let kept = kept.iter().flat_map(|kept| self.with_origins(kept));
        let kept: Vec<Place> = kept.collect();
        let owed = self.state.owed.iter().filter(|(unit, _)| {
            ended.contains(&unit.root)
                && self.owns_unit(unit)
                && !kept.iter().any(|kept| kept.overlaps(unit))
        });
        let lost: Vec<_> = owed
            .map(|(unit, owed)| (unit.clone(), owed.clone()))
            .collect();
        self.lose(&lost, exit);
    }

    /// The end of a statement: nothing can use its temporary values any more.
    pub(super) fn lose_temporaries(&mut self) {
        let Some(last) = self.scope_roots.len().checked_sub(1) else {
            return;
        };
        if self.state.owed.is_empty() {
            return;
        }
        let is_temporary = |root: &RootId| self.roots[*root].kind == RootKind::Temporary;
        let ended: BTreeSet<RootId> = (self.scope_roots[last].iter().copied())
            .filter(is_temporary)
            .collect();
        self.lose_where(Exit::End(self.here), |unit| ended.contains(&unit.root));
    }

    /// The end of a `match` arm: its names go away, and with them the matched value
    /// `flow`, if it is a temporary one or the item of a `for` loop.
    pub(super) fn lose_arm(&mut self, flow: &Flow, arm: Span) {
        if self.state.owed.is_empty() {
            return;
        }
        let exit = Exit::Arm(arm);
        self.lose_scopes(self.scopes.len() - 1, exit, &[]);
        let ended = flow.places.keys().filter(|place| {
            let root = &self.roots[place.root];
            root.kind == RootKind::Temporary || root.name.starts_with(FOR_STEP_PREFIX)
        });
        let ended: Vec<Place> = ended.cloned().collect();
        let is_loop = |place: &Place| self.roots[place.root].name.starts_with(FOR_STEP_PREFIX);
        let exit = match ended.iter().any(is_loop) {
            true => Exit::End(end_of(arm)),
            false => exit,
        };
        self.lose_where(exit, |unit| ended.iter().any(|place| unit.is_within(place)));
    }

    fn lose_where(&mut self, exit: Exit<'_>, is_lost: impl Fn(&Place) -> bool) {
        let owed = self.state.owed.iter();
        let lost: Vec<_> = owed
            .filter(|(unit, _)| is_lost(unit))
            .map(|(unit, owed)| (unit.clone(), owed.clone()))
            .collect();
        self.lose(&lost, exit);
        self.state.owed.retain(|unit, _| !is_lost(unit));
    }

    /// `place` gets a new value. The old one is lost if nothing took it.
    pub(super) fn lose_old_value(&mut self, place: &Place, span: Span) {
        let ty = self.place_type(place).unwrap_or_default();
        let Some(only_if) = self.duty(&ty).only_if() else {
            return;
        };
        if self.state.unreachable {
            return;
        }
        let is_inside = |unit: &Place| place.is_within(unit) && place != unit;
        let lost: Vec<_> =
            if self.state.owed.keys().any(is_inside) || place.vector_around().is_some() {
                // A field of a value that must be ended itself, or an element.
                let owed = Owed {
                    since: span,
                    only_if,
                };
                vec![(place.clone(), owed)]
            } else {
                let owed = self.state.owed.iter();
                let owed = owed.filter(|(unit, _)| unit.is_within(place));
                owed.map(|(unit, owed)| (unit.clone(), owed.clone()))
                    .collect()
            };
        // The caller keeps the value that it lent, when only the name is new.
        let is_lent = |unit: &Place| {
            place.path.is_empty()
                && matches!(self.roots[place.root].kind, RootKind::Param(_))
                && !self.owns_unit(unit)
        };
        let lost: Vec<_> = lost.into_iter().filter(|(it, _)| !is_lent(it)).collect();
        self.lose(&lost, Exit::Assigned(span));
        self.state.owed.retain(|unit, _| !unit.is_within(place));
    }

    /// Nothing keeps the value `flow` of `expr`.
    pub(super) fn discard(&mut self, flow: &Flow, expr: &ir::Expr) {
        let duties = self.unmet_duties(flow);
        self.lose_new_value(&duties, &self.expr_type(expr), expr.span);
    }

    pub(super) fn eval_and_discard(&mut self, expr: &ir::Expr) {
        let flow = self.eval(expr, Want::Value);
        self.discard(&flow, expr);
    }

    /// The code reads only the part `step` of the new value `flow` of `whole`.
    pub(super) fn lose_other_parts(&mut self, flow: &mut Flow, step: &str, whole: &ir::Expr) {
        if flow.owes.is_empty() {
            return;
        }
        let is_other = |path: &Vec<String>| path.first().is_none_or(|first| first != step);
        let mut others = self.unmet_duties(flow);
        others.retain(|path| is_other(path));
        self.lose_new_value(&others, &self.expr_type(whole), whole.span);
        flow.owes.retain(|path| !is_other(path));
    }

    /// The result of a call takes only the parts `kept` of the new value in an argument:
    /// `first((begin(1), begin(2)))`.
    pub(super) fn lose_parts_not_kept(
        &mut self,
        new: &Duties,
        kept: &MovedParts,
        ty: &str,
        span: Span,
    ) {
        let mut lost = new.clone();
        lost.retain(|path| {
            let mut kept = kept.iter();
            !kept.any(|kept| path.starts_with(kept) || kept.starts_with(path))
        });
        self.lose_new_value(&lost, ty, span);
    }

    /// Nothing keeps a new value of type `ty`, of which the parts `duties` must be ended.
    fn lose_new_value(&mut self, duties: &Duties, ty: &str, span: Span) {
        if self.state.unreachable {
            return;
        }
        for path in duties {
            let ty = self.type_of_part(ty, path);
            match self.duty(&ty) {
                Holds::No => {}
                Holds::Generic(params) => self.loses_type_params(&params, span),
                Holds::Yes => self.report_unnamed(&ty, !path.is_empty(), span),
            }
        }
    }

    fn type_of_part(&self, ty: &str, path: &[String]) -> String {
        let mut steps = path.iter();
        let part = steps.try_fold(ty.to_string(), |ty, step| self.step_type(&ty, step));
        part.unwrap_or_else(|| ty.to_string())
    }

    /// A way out of an expression that has taken `value` already.
    fn lose_in_flight(&mut self, value: &InFlight, exit: Exit<'_>) {
        let span = exit.span();
        let mut lost = Vec::new();
        for (unit, owed) in &value.units {
            let (name, ty) = match self.name_of(unit) {
                Some((name, ty)) => (Some(name), ty),
                None => (None, self.place_type(unit).unwrap_or_default()),
            };
            lost.push((name, ty, owed.only_if.clone()));
        }
        for path in &value.new {
            let ty = self.type_of_part(&value.ty, path);
            if let Some(only_if) = self.duty(&ty).only_if() {
                lost.push((None, ty, only_if));
            }
        }
        for (name, ty, only_if) in lost {
            if let Some(params) = only_if {
                self.loses_type_params(&params, span);
                continue;
            }
            let rule = self.rule_for(&ty);
            let name = name.map(|name| format!("'{name}'"));
            let shown = name.or_else(|| {
                self.shown_source(value.span)
                    .map(|it| format!("the value of `{it}`"))
            });
            let shown = shown.unwrap_or_else(|| "a value".to_string());
            let help = format!(
                "write the operands into variables before, so that this path can end {shown}"
            );
            let label = self.label_of(exit, &shown);
            let file = self.info.file.clone();
            let error = self.error("E2025", format!("{shown} is lost here: {rule}"), span, help);
            Self::label(error, label, |error| {
                let label = "the expression has taken this value already".to_string();
                Self::note(Some(error), &file, value.span, label);
            });
        }
    }

    /// Sets the label of the error itself, and lets `more` add notes.
    fn label(error: Option<&mut Diagnostic>, label: String, more: impl FnOnce(&mut Diagnostic)) {
        let Some(error) = error else {
            return;
        };
        if let Some(primary) = error.spans.first_mut() {
            primary.label = Some(shown_string(label));
        }
        more(error);
    }

    /// The body loses a value of these type parameters.
    fn loses_type_params(&mut self, params: &BTreeSet<String>, span: Span) {
        if self.state.unreachable {
            return;
        }
        for param in params {
            let reason = CopyReason {
                file: self.info.file.clone(),
                span,
            };
            let known = self.lost_type_params.entry(param.clone());
            known.or_insert(reason);
        }
    }

    /// The name that the program has for the value in `unit`: the one in a pattern, or
    /// that of the variable with the fields to it. Then the type of what has this name:
    /// `x` is an `Option`, also where only the value in it is left to end.
    fn name_of(&self, unit: &Place) -> Option<(String, String)> {
        let mut best: Option<(usize, RootId, Vec<String>)> = None;
        for root in self.scopes.iter().flat_map(|scope| scope.values()) {
            if is_hidden(&self.roots[*root].name) {
                continue;
            }
            for origin in self.with_origins(&Place::root(*root)) {
                if unit.is_within(&origin) {
                    let depth = origin.path.len();
                    if best.as_ref().is_none_or(|(known, ..)| depth >= *known) {
                        best = Some((depth, *root, unit.path[depth..].to_vec()));
                    }
                }
            }
        }
        let named = match best {
            Some((_, root, path)) => Place { root, path },
            None => unit.clone(),
        };
        if is_hidden(&self.roots[named.root].name) {
            return None;
        }
        let named = Place {
            root: named.root,
            path: path_of_fields(&named.path),
        };
        let ty = self.place_type(&named).unwrap_or_default();
        Some((self.describe(&named), ty))
    }

    /// `a 'Transaction' must be ended with `commit` or `rollback``, for a value of type
    /// `ty` or one that can hold it.
    fn rule_for(&self, ty: &str) -> String {
        let (part, endings) = self.endings_in(ty);
        let names = names_of(&endings);
        if part == self.analysis.expand(ty) {
            format!("{} must be ended with {names}", with_article(&part))
        } else {
            let part = with_article(&part);
            format!("it can hold {part}, which must be ended with {names}")
        }
    }

    /// The type of the value in one of type `ty` that must be ended, and its methods.
    fn endings_in(&self, ty: &str) -> (String, Vec<&Ending>) {
        let found = self
            .analysis
            .first_to_end(ty, &self.generics, &mut Vec::new());
        let part = found.unwrap_or_else(|| ty.to_string());
        let endings = self.analysis.endings_of(&part, &self.generics);
        (part, endings)
    }

    /// The code that ends the value `name` of type `ty`, with the last method of the
    /// list: the one that gives up by convention. After a method that returns a value
    /// to end, such as `open`, this one is next: `c.open().close();`.
    fn code_to_end(&self, name: &str, ty: &str) -> Option<String> {
        self.code_with_calls(name, ty, 1)
    }

    fn code_with_calls(&self, name: &str, ty: &str, count: usize) -> Option<String> {
        let ty = self.analysis.expand(ty);
        let endings = self.analysis.endings_of(&ty, &self.generics);
        if let Some(last) = endings.last() {
            if let Some(ending) = endings.iter().rev().find(|it| self.is_final(it, &ty)) {
                let call = ending.call(name);
                return Some(match ending.returns.as_str() {
                    "()" => format!("{call};"),
                    _ => format!("let _ = {call};"),
                });
            }
            let next = self.analysis.returned_by(last, &ty, &self.generics);
            let is_short = count < MAX_ENDINGS;
            return is_short
                .then(|| self.code_with_calls(&last.call(name), &next, count + 1))
                .flatten();
        }
        let args = type_args(&ty);
        match (short_name(&ty), args.as_slice()) {
            ("Option", [value]) => {
                let end = self.code_with_calls("value", value, count)?;
                let end = end.trim_end_matches(';');
                Some(match end.starts_with("let ") {
                    true => format!("match {name} {{ Some(value) => {{ {end}; }}, None => () }};"),
                    false => format!("match {name} {{ Some(value) => {end}, None => () }};"),
                })
            }
            ("Result", [value, error]) if !self.duty(error).any() => {
                let end = self.code_with_calls("value", value, count)?;
                let end = end.trim_end_matches(';');
                Some(match end.starts_with("let ") {
                    true => format!("match {name} {{ Ok(value) => {{ {end}; }}, Err(_) => () }};"),
                    false => format!("match {name} {{ Ok(value) => {end}, Err(_) => () }};"),
                })
            }
            ("Vec", [value]) => {
                let end = self.code_with_calls("value", value, count)?;
                Some(format!("for value in {name} {{ {end} }}"))
            }
            _ => None,
        }
    }

    /// Whether nothing is left to end after this method of a value of type `ty`.
    fn is_final(&self, ending: &Ending, ty: &str) -> bool {
        let returned = self.analysis.returned_by(ending, ty, &self.generics);
        self.duty(&returned) != Holds::Yes
    }

    fn lose(&mut self, lost: &[(Place, Owed)], exit: Exit<'_>) {
        if self.state.unreachable {
            return;
        }
        let span = exit.span();
        let mut named = Vec::new();
        for (unit, owed) in lost {
            if let Some(params) = &owed.only_if {
                self.loses_type_params(params, span);
                continue;
            }
            let ty = self.place_type(unit).unwrap_or_default();
            let root = &self.roots[unit.root].name;
            if let Some((name, ty)) = self.name_of(unit) {
                named.push((unit, owed, ty, name));
            } else if root.starts_with(FOR_ITER_PREFIX)
                || (root.starts_with(FOR_STEP_PREFIX)
                    && unit.path.starts_with(&["iter".to_string()]))
            {
                // The `break` after the last item is not in the program.
                let exit = match owed.since == span {
                    true => Exit::End(span),
                    false => exit,
                };
                self.report_items(&ty, exit, span);
            } else if root.starts_with(FOR_STEP_PREFIX) {
                self.report_unnamed_item(&ty, span);
            } else if matches!(exit, Exit::Arm(_)) {
                self.report_unnamed_in_arm(&ty, unit, owed.since, span);
            } else {
                self.report_unnamed(&ty, !unit.path.is_empty(), owed.since);
            }
        }
        // One `match` on the result can end all of them.
        let code = named
            .iter()
            .map(|(_, _, ty, name)| self.code_to_end(name, ty));
        let code: Option<Vec<String>> = code.collect();
        let code = code.map(|code| code.join(" "));
        for (unit, owed, ty, name) in named {
            self.report_lost(unit, owed, (&name, &ty), exit, code.as_deref());
        }
    }

    /// The function or closure that a way out leaves.
    fn body_name(&self) -> String {
        match self.closures {
            0 => format!("'{}'", self.info.func.name),
            _ => "the closure".to_string(),
        }
    }

    /// What happens to `name` at the way out.
    fn label_of(&self, exit: Exit<'_>, name: &str) -> String {
        let leaves = self.body_name();
        match exit {
            Exit::End(_) => format!("{name} goes out of scope here"),
            Exit::Arm(_) => format!("{name} goes out of scope after this arm"),
            Exit::Return(_) => format!("this `return` leaves {leaves}"),
            Exit::Try(expr) => {
                let when = match self.tries_option(expr) {
                    true => "there is no value",
                    false => "there is an error",
                };
                format!("this `?` leaves {leaves} when {when}")
            }
            Exit::Break(..) => format!("this `break` leaves the scope of {name}"),
            Exit::Continue(..) => format!("this `continue` leaves the scope of {name}"),
            Exit::Assigned(_) => "a new value takes its place here".to_string(),
        }
    }

    fn report_lost(
        &mut self,
        unit: &Place,
        owed: &Owed,
        (name, ty): (&str, &str),
        exit: Exit<'_>,
        code: Option<&str>,
    ) {
        let span = exit.span();
        let rule = self.rule_for(ty);
        let what = match exit {
            Exit::Assigned(_) => format!("the old value of '{name}'"),
            _ => format!("'{name}'"),
        };
        let label = self.label_of(exit, &format!("'{name}'"));
        let help = self.help_for_lost(unit, (name, ty), exit, code);
        let kind = self.roots[unit.root].kind;
        let since = match kind {
            RootKind::Param(index) => {
                let body = self.body_name();
                let symbol = self.info.func.symbol;
                match self.analysis.taker_beside(symbol, index) {
                    Some(taker) => format!(
                        "{body} has to end '{name}': '{}' takes it over, so a call through the trait gives it away",
                        taker.func.name
                    ),
                    None => format!("{body} takes '{name}' over"),
                }
            }
            _ => format!("'{name}' gets its value here"),
        };
        let ended = self.state.moved.iter().find(|(moved, _)| {
            let mut places = self.with_origins(unit).into_iter();
            places.any(|place| place.overlaps(moved))
        });
        let ended = ended.map(|(_, why)| why.span);
        let file = self.info.file.clone();
        let message = format!("{what} is lost here: {rule}");
        let error = self.error("E2025", message, span, help);
        Self::label(error, label, |error| {
            if owed.since != span && kind != RootKind::MutableSelf {
                Self::note(Some(error), &file, owed.since, since);
            }
            if let Some(at) = ended.filter(|at| *at != span) {
                let label = format!("another path takes '{name}' away here");
                Self::note(Some(error), &file, at, label);
            }
        });
    }

    fn tries_option(&self, expr: &ir::Expr) -> bool {
        let ir::ExprKind::Try { expr: inner } = &expr.kind else {
            return false;
        };
        let ty = self.analysis.expand(&self.expr_type(inner));
        last_segment(base_of(&ty)) == "Option"
    }

    fn help_for_lost(
        &self,
        unit: &Place,
        (name, ty): (&str, &str),
        exit: Exit<'_>,
        code: Option<&str>,
    ) -> String {
        // The variant of an enum that has the value.
        let variant = unit.path.iter().find_map(|step| step.strip_suffix(".0"));
        let is_element = unit.path.iter().any(|step| step == ELEMENT_STEP);
        let (_, endings) = self.endings_in(ty);
        let is_whole = self.must_be_ended(ty);
        let calls: Vec<_> = endings.iter().map(|it| it.call(name)).collect();
        let calls: Vec<_> = calls.iter().map(String::as_str).collect();
        let can_end = endings.iter().any(|it| self.is_final(it, ty));
        let how = match (is_whole, code) {
            (true, Some(code)) if !can_end => format!("write `{code}`"),
            (true, _) => format!("call {}", names_with("or", &calls)),
            (false, Some(code)) => format!("write `{code}`"),
            (false, None) => match variant {
                Some(variant) => format!("end the value in the `{variant}` of '{name}'"),
                None => format!("end each value in '{name}'"),
            },
        };
        match exit {
            Exit::Try(expr) => {
                let code = code.map_or_else(|| "..".to_string(), str::to_string);
                self.help_at_try(expr, name, &code)
            }
            Exit::Assigned(_) if is_element => {
                "an element stays in its `Vec`: take it out with `vec.take_at`, end it, and put the new one in with `vec.push`".to_string()
            }
            Exit::Assigned(_) => {
                let code = code.map_or(how, |code| format!("write `{code}`"));
                format!("end the old value before the assignment: {code}")
            }
            Exit::Break(..) => format!("{how} before the `break`"),
            Exit::Continue(..) => format!("{how} before the `continue`"),
            Exit::Return(_) => format!("{how} before the `return`, or return '{name}'"),
            Exit::End(_) | Exit::Arm(_) => {
                format!("{how} before, or give '{name}' to a function that ends it")
            }
        }
    }

    /// The `match` to write instead of a `?` that would lose a value.
    fn help_at_try(&self, expr: &ir::Expr, name: &str, end: &str) -> String {
        let ir::ExprKind::Try { expr: inner } = &expr.kind else {
            return String::new();
        };
        let (before, tried) = match self.shown_source(inner.span) {
            Some(text) => ("", text),
            None => (
                "put the result into `let result = ..;` and write ",
                "result".to_string(),
            ),
        };
        let arms = match self.tries_option(expr) {
            true => format!("Some(value) => value, None => {{ {end} return None; }}"),
            false => format!("Ok(value) => value, Err(error) => {{ {end} return Err(error); }}"),
        };
        format!("end '{name}' on this path too: {before}`match {tried} {{ {arms} }}`")
    }

    /// The text of an expression in one line, unless it is long.
    fn shown_source(&self, span: Span) -> Option<String> {
        if !self.report {
            return None;
        }
        let source = source_text(self.analysis.sources?, &self.info.file)?;
        let text = source.get(span.start..span.end)?;
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let is_short = line.chars().count() <= MAX_SHOWN_EXPRESSION;
        (is_short && !text.contains("//")).then_some(line)
    }

    /// A value without a name: nothing takes the result of a call, or only a part of it.
    fn report_unnamed(&mut self, ty: &str, is_part: bool, span: Span) {
        let rule = self.rule_for(ty);
        let what = match is_part {
            true => "a part of this value",
            false => "this value",
        };
        let names = names_of(&self.endings_in(ty).1);
        let help = format!("give it a name, `let value = ..;`, and end it with {names}");
        let error = self.error("E2025", format!("{what} is lost: {rule}"), span, help);
        Self::label(error, format!("nothing takes {what}"), |_| {});
    }

    /// An arm such as `Ok(_) => 1` or `_ => 1`, for the result of a call.
    fn report_unnamed_in_arm(&mut self, ty: &str, unit: &Place, since: Span, arm: Span) {
        let rule = self.rule_for(ty);
        let names = names_of(&self.endings_in(ty).1);
        // The variant that has the value: one in the matched value, or around it.
        let variants = self.analysis.variants_of(ty).into_iter();
        let mut with_duty = variants.filter(|(_, payload)| {
            let payload = payload.as_deref();
            payload.is_some_and(|payload| self.duty(payload).any())
        });
        let around = unit.path.iter().rev();
        let mut around = around.filter_map(|step| step.strip_suffix(".0"));
        let variant = with_duty.next().map(|(name, _)| name);
        let variant = variant.or_else(|| around.next().map(str::to_string));
        let help = match variant {
            Some(variant) => format!(
                "write an arm in which the pattern of `{variant}` gives the value a name, and end it there with {names}"
            ),
            None => format!("give the value a name in the pattern, and end it there with {names}"),
        };
        let message = format!("this arm loses a value: {rule}");
        let file = self.info.file.clone();
        let error = self.error("E2025", message, arm, help);
        let label = "the pattern gives the value no name".to_string();
        Self::label(error, label, |error| {
            let label = "the value is in here".to_string();
            Self::note(Some(error), &file, since, label);
        });
    }

    /// `for _ in items`.
    fn report_unnamed_item(&mut self, ty: &str, span: Span) {
        let rule = self.rule_for(ty);
        let names = names_of(&self.endings_in(ty).1);
        let help = format!("write `for item in ..`, and end each item with {names}");
        let error = self.error(
            "E2025",
            format!("the item of this round is lost here: {rule}"),
            span,
            help,
        );
        Self::label(error, "nothing takes the item".to_string(), |_| {});
    }

    /// A way out of a `for` loop, before its last item.
    fn report_items(&mut self, ty: &str, exit: Exit<'_>, span: Span) {
        let (part, endings) = self.endings_in(ty);
        let names = names_of(&endings);
        let message = format!(
            "the items that the loop has not reached are lost here: each '{part}' must be ended with {names}"
        );
        let (label, help) = match exit.keyword() {
            None => (
                "the loop drops its iterator after the last item".to_string(),
                "write the loop over a `Vec` or a `Deque`, which is empty then".to_string(),
            ),
            Some(word) => (
                format!("this {word} leaves the loop"),
                format!("take the items with `vec.take_at`, which returns the rest of them, or end every item before you leave: without {word} in the loop"),
            ),
        };
        let error = self.error("E2025", message, span, help);
        Self::label(error, label, |_| {});
    }

    // ---- where nobody can follow a value ----

    fn uncheckable(&mut self, ty: &str, message: String, span: Span, help: String) {
        match self.duty(ty) {
            Holds::No => {}
            Holds::Generic(params) => self.loses_type_params(&params, span),
            Holds::Yes => {
                let rule = self.rule_for(ty);
                self.error("E2026", format!("{message}: {rule}"), span, help);
            }
        }
    }

    /// A closure captured `name`, which has these duties.
    pub(super) fn refuse_captured(&mut self, name: &str, ty: &str, duties: &Duties, span: Span) {
        if duties.is_empty() {
            return;
        }
        self.refused_captures.insert(name.to_string());
        let message = format!("nobody can check that the closure ends '{name}'");
        let help = format!("end '{name}' outside of the closure, or make the value inside of it");
        self.uncheckable(ty, message, span, help);
    }

    /// A closure puts a value with these duties into a variable that it captured.
    pub(super) fn refuse_stored(&mut self, place: &Place, ty: &str, duties: &Duties, span: Span) {
        let is_captured = self.roots[place.root].kind == RootKind::Captured;
        if is_captured && !place.is_behind_reference() {
            self.refuse_captured(&self.describe(place), ty, duties, span);
        }
    }

    /// A value with these duties goes into a `dyn` value.
    pub(super) fn refuse_boxed(&mut self, ty: &str, to: &str, duties: &Duties, span: Span) {
        self.refuse_change_in_box(ty, to, span);
        if duties.is_empty() {
            return;
        }
        let message = format!("nobody can check that a '{to}' ends the value in it");
        let help = "use the value with its own type, or a type parameter with the trait as a bound";
        self.uncheckable(ty, message, span, help.to_string());
    }

    /// A call of a function without a body gets the argument at `index`, and has taken
    /// these duties with it.
    pub(super) fn refuse_intrinsic(
        &mut self,
        callee: &Callee,
        index: usize,
        ty: &str,
        duties: &Duties,
        result: &str,
        span: Span,
    ) {
        let is_loser = index == 0 && loses_element(&callee.name);
        if !self.analysis.follows_duties || (duties.is_empty() && !is_loser) {
            return;
        }
        let mut targets = callee.targets.iter();
        let has_body = targets.any(|target| {
            let func = self.analysis.functions.get(target).map(|info| info.func);
            func.is_some_and(|func| !func.is_intrinsic && !func.is_extern)
        });
        if has_body || (self.duty(result).any() && !is_loser) {
            return;
        }
        let message = format!("'{}' does not end the value that it gets", callee.name);
        let help = "end the value before the call".to_string();
        self.uncheckable(ty, message, span, help);
    }

    /// A call whose function loses a value of a type parameter, or whose result keeps a
    /// value where nobody can follow it. Returns whether that is an error.
    pub(super) fn refuse_lost_arguments(
        &mut self,
        expr: &ir::Expr,
        callee: &Callee,
        types: &[String],
        duties: &[Duties],
    ) -> bool {
        if !self.analysis.follows_duties || self.state.unreachable {
            return false;
        }
        let result = self.expr_type(expr);
        if self.refuse_future(expr, callee, &result, duties)
            || self.refuse_hidden(expr, callee, &result)
        {
            return true;
        }
        for target in &callee.targets {
            let Some(info) = self.analysis.functions.get(target) else {
                continue;
            };
            if self.refuse_boxed_arguments(info, types, &result, expr.span) {
                return true;
            }
            let Some(lost) = self.analysis.lost_type_params.get(target) else {
                continue;
            };
            let generics = generic_names(&info.func.generics);
            let mut bindings = BTreeMap::new();
            for (param, found) in info.func.params.iter().zip(types) {
                unify(&self.type_of_id(param.ty), found, &generics, &mut bindings);
            }
            let ret = self.type_of_id(info.func.ret_type);
            unify(&ret, &result, &generics, &mut bindings);
            for (param, reason) in lost.clone() {
                let bound = if projection::is_projection(&param) {
                    let (names, types): (Vec<_>, Vec<_>) = bindings.clone().into_iter().unzip();
                    Some(self.analysis.substitute(&param, &names, &types))
                } else {
                    bindings.get(&param).cloned()
                };
                let Some(bound) = bound else {
                    continue;
                };
                match self.duty(&bound) {
                    Holds::No => {}
                    Holds::Generic(params) => self.loses_type_params(&params, expr.span),
                    Holds::Yes => {
                        let rule = self.rule_for(&bound);
                        let message = format!(
                            "'{}' does not end every value of its type parameter '{param}': {rule}",
                            callee.name
                        );
                        let help = match info.module.as_deref() {
                            Some("std.option" | "std.result") => "write a `match` instead, which ends the value on every path",
                            Some(module) if module.starts_with("std.") => "take the values out with a `for` loop or `vec.take_at`, and end each of them",
                            _ => "end the value before the call, and pass on what the function needs, or let the function return the value",
                        };
                        let error = self.error("E2026", message, expr.span, help.to_string());
                        let label = format!("a value of type '{param}' is lost here");
                        Self::note(error, &reason.file, reason.span, label);
                        return true;
                    }
                }
            }
        }
        false
    }

    /// A method that has to end an argument, because another implementation of the
    /// trait does, has the error itself.
    pub(super) fn leave_to_methods(&mut self, callee: &Callee, types: &[String], flows: &[Flow]) {
        if self.state.owed.is_empty() {
            return;
        }
        for (index, flow) in flows.iter().enumerate() {
            let has_duty = types.get(index).is_some_and(|ty| self.duty(ty).any());
            let mut targets = callee.targets.iter();
            if has_duty
                && !callee.summary.takes(index)
                && targets.any(|target| self.analysis.taker_beside(*target, index).is_some())
            {
                self.forget_duties(std::slice::from_ref(flow));
            }
        }
    }

    /// One error is enough for the arguments of a call that `refuse_lost_arguments`
    /// reported.
    pub(super) fn forget_duties(&mut self, flows: &[Flow]) {
        let places: Vec<Place> = flows
            .iter()
            .flat_map(|flow| flow.places.keys().cloned())
            .collect();
        let places: Vec<Place> = places
            .iter()
            .flat_map(|place| self.with_origins(place))
            .collect();
        let is_part = |unit: &Place| places.iter().any(|place| place.overlaps(unit));
        self.state.owed.retain(|unit, _| !is_part(unit));
    }

    /// `vec.push(shapes, t)` puts `t` into a `dyn` value when `shapes` is a
    /// `Vec[dyn Shape]`.
    fn refuse_boxed_arguments(
        &mut self,
        info: &FnInfo,
        types: &[String],
        result: &str,
        span: Span,
    ) -> bool {
        for types in self.bound_types(info, types, result).values() {
            let boxed = types.iter().find(|ty| ty.starts_with("dyn "));
            let value = types.iter().find(|ty| self.duty(ty) == Holds::Yes);
            if let (Some(boxed), Some(value)) = (boxed, value) {
                self.refuse_boxed(value, boxed, &Duties::from([Vec::new()]), span);
                return true;
            }
        }
        false
    }

    /// The types that the arguments and the result of a call have for each type parameter
    /// of the function. They differ when an argument turns into a `dyn` value.
    pub(super) fn bound_types(
        &self,
        info: &FnInfo,
        types: &[String],
        result: &str,
    ) -> BTreeMap<String, Vec<String>> {
        let generics = generic_names(&info.func.generics);
        let declared = info.func.params.iter().map(|param| param.ty);
        let declared = declared.zip(types.iter().map(String::as_str));
        let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (param, ty) in declared.chain([(info.func.ret_type, result)]) {
            let mut bindings = BTreeMap::new();
            unify(&self.type_of_id(param), ty, &generics, &mut bindings);
            for (name, ty) in bindings {
                found.entry(name).or_default().push(ty);
            }
        }
        found
    }

    /// Whether the result of a generic function certainly holds no value of its type
    /// parameters, because the function gets none: `vec.new_vec()`.
    pub(super) fn makes_no_value(&self, callee: &Callee) -> bool {
        let [target] = callee.targets.as_slice() else {
            return false;
        };
        let Some(info) = self.analysis.functions.get(target) else {
            return false;
        };
        let params = &info.func.generics;
        if !params.iter().all(|param| param.bounds.is_empty()) {
            return false;
        }
        let generics = params.iter().map(|param| param.name.clone()).collect();
        let result = self.type_of_id(info.func.ret_type);
        let Holds::Generic(made) = self.analysis.duty(&result, &generics) else {
            return false;
        };
        let mut types = info.func.params.iter().map(|it| self.type_of_id(it.ty));
        !types.any(|ty| made.iter().any(|name| type_params::names(&ty, name)))
    }

    /// The future of an `async fn` that nothing awaits at once can go away.
    fn refuse_future(
        &mut self,
        expr: &ir::Expr,
        callee: &Callee,
        result: &str,
        duties: &[Duties],
    ) -> bool {
        let mut targets = callee.targets.iter();
        let is_async = targets.any(|target| {
            let info = self.analysis.functions.get(target);
            info.is_some_and(|info| info.func.is_async)
        });
        if !is_async {
            return false;
        }
        let of_result = type_args(result).into_iter().next().unwrap_or_default();
        let has_duty =
            duties.iter().any(|duties| !duties.is_empty()) || self.duty(&of_result).any();
        if self.awaited != Some(expr.node) && has_duty {
            let call = self.shown_source(expr.span);
            let call = call.unwrap_or_else(|| format!("{}(..)", callee.name));
            let message = format!(
                "the future of '{}' can go away before it ends its value: await the call at once",
                callee.name
            );
            self.error("E2026", message, expr.span, format!("write `await {call}`"));
        }
        true
    }

    fn refuse_hidden(&mut self, expr: &ir::Expr, callee: &Callee, result: &str) -> bool {
        let Some((keeper, duty)) = self.analysis.hidden_duty(result, &self.generics) else {
            return false;
        };
        if let Holds::Generic(params) = duty {
            self.loses_type_params(&params, expr.span);
            return false;
        }
        // The function that is called has the error itself.
        let mut targets = callee.targets.iter();
        let is_known = targets.any(|target| {
            let Some(info) = self.analysis.functions.get(target) else {
                return false;
            };
            let generics = generic_names(&info.func.generics).into_iter().collect();
            let declared = self.type_of_id(info.func.ret_type);
            let hidden = self.analysis.hidden_duty(&declared, &generics);
            hidden.is_some_and(|(_, duty)| duty == Holds::Yes)
        });
        if !is_known {
            let args = type_args(&keeper);
            let rule = args.iter().find(|arg| self.duty(arg).any());
            let rule = self.rule_for(rule.map_or("", String::as_str));
            let message = format!("nobody can check the end of a value in '{keeper}': {rule}");
            let help = "end the value where it is made, and pass on data, such as what the method that ends it returns";
            self.error("E2026", message, expr.span, help.to_string());
        }
        true
    }

    /// A function that is used as a value: a call through it gives every argument
    /// away, also one that the function only reads or of which it returns a part. The
    /// checker lets no generic function be a value.
    pub(super) fn refuse_function_value(&mut self, expr: &ir::Expr) {
        if !self.analysis.follows_duties {
            return;
        }
        let Some(info) = self.analysis.function_value(expr) else {
            return;
        };
        let owned = self.analysis.owned_params(info);
        for (param, owned) in info.func.params.iter().zip(owned) {
            let ty = self.type_of_id(param.ty);
            let mut left = self.duties_of(&ty);
            left.retain(|unit| !owned.owns(unit));
            if left.is_empty() || param.mutable_receiver {
                continue;
            }
            let (name, param) = (&info.func.name, &param.name);
            let message = format!(
                "'{name}' does not end its argument '{param}', and a call through a function value gives the argument away"
            );
            let help = format!("use a closure that calls '{name}' and ends the value");
            self.uncheckable(&ty, message, expr.span, help);
        }
    }

    /// The function returns a new value, but its result can also be a value that
    /// something else keeps, so a caller cannot end it.
    pub(super) fn refuse_unclear_result(&mut self, duties: &Duties, ty: &str, span: Span) {
        if duties.is_empty() || !self.analysis.follows_duties {
            return;
        }
        let summary = self.analysis.summaries.get(&self.info.func.symbol);
        if !summary.is_some_and(|it| it.borrowed_result || !it.viewed.is_empty()) {
            return;
        }
        let message = format!(
            "the result of '{}' can belong to somebody else on another path, so a caller cannot end it",
            self.info.func.name
        );
        let help = "return a value that belongs to the caller on every path".to_string();
        self.uncheckable(ty, message, span, help);
    }
}
