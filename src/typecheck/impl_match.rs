//! Which `impl` blocks are for a type.
//!
//! The head of an `impl` is a pattern: `impl[T: Show] Show[Stack[T]]` is for each
//! `Stack[X]` whose `X` has `Show`. Three questions follow from it:
//!
//! - whether a type has a trait ([`Checker::has_trait`]),
//! - whether two `impl` blocks are for one type ([`Checker::find_overlaps`]),
//! - which `impl` is for a type, once the checker has accepted the program. Code
//!   generation asks this, and it does not know the bounds. When two heads fit a type
//!   of an accepted program, a bound of one of them holds for no type in the common
//!   part, so [`ImplTable::is_out`] tells which one to drop.
//!
//! The compiler sees all modules, so a trait that no `impl` gives to a type is one
//! that the type does not have.

use super::core_traits::impl_type_key;
use super::*;
use crate::ast::ItemBound;

/// The type of a value that the checker does not know yet.
const UNKNOWN: &str = "<?>";

/// The part of a function type that has its effects.
const EFFECTS: &str = "effects";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Type {
    /// A type that is still open, by its number in [`Vars`].
    Var(usize),
    /// `<?>`: some type that nothing more is known about.
    Unknown,
    /// A type parameter of the code that is being checked.
    Param(String),
    Named(String, Vec<Type>),
}

impl Type {
    /// Reads a normalized type. `name_of` gives the names that are not types.
    fn read(ty: &str, name_of: &dyn Fn(&str) -> Option<Type>) -> Self {
        let ty = ty.trim();
        if ty == UNKNOWN {
            return Type::Unknown;
        }
        if let Some(found) = name_of(ty) {
            return found;
        }
        if let Some((params, ret)) = parse_fn_type(ty) {
            // The effects are a part of their own, so that `Fn() -> R` is only a
            // function without effects.
            let effects = effects_of(ty).into_iter();
            let effects = effects.map(|name| Type::Named(name, Vec::new())).collect();
            let parts = params.iter().chain([&ret]);
            let parts = parts.map(|part| Type::read(part, name_of));
            let effects = Type::Named(EFFECTS.to_string(), effects);
            return Type::Named("Fn".to_string(), parts.chain([effects]).collect());
        }
        match extract_generic_args(ty).filter(|_| parse_dyn_trait_name(ty).is_none()) {
            Some(args) => {
                let args = args.iter().map(|arg| Type::read(arg, name_of)).collect();
                let base = Checker::unqualified_name(base_type_name(ty));
                Type::Named(base.to_string(), args)
            }
            None => Type::Named(impl_type_key(ty), Vec::new()),
        }
    }

    /// The type as text, with `open` for each open type.
    fn text(&self, open: &dyn Fn(usize) -> String) -> String {
        match self {
            Type::Var(var) => open(*var),
            Type::Unknown => UNKNOWN.to_string(),
            Type::Param(name) => name.clone(),
            Type::Named(name, args) if args.is_empty() => name.clone(),
            Type::Named(name, args) if name == "Fn" => {
                let mut args: Vec<_> = args.iter().map(|arg| arg.text(open)).collect();
                let effects = args.pop().unwrap_or_default();
                let effects = extract_generic_args(&effects).unwrap_or_default();
                let ret = args.pop().unwrap_or_default();
                render_fn_type(&args, &ret, &effects.into_iter().collect())
            }
            Type::Named(name, args) => {
                let args: Vec<_> = args.iter().map(|arg| arg.text(open)).collect();
                format!("{name}[{}]", args.join(", "))
            }
        }
    }

    /// The type that code generation sees, where functions have no effects.
    fn without_effects(&self) -> Type {
        match self {
            Type::Named(name, _) if name == EFFECTS => Type::Named(name.clone(), Vec::new()),
            Type::Named(name, args) => {
                let args = args.iter().map(Type::without_effects).collect();
                Type::Named(name.clone(), args)
            }
            other => other.clone(),
        }
    }

    fn has_open(&self) -> bool {
        match self {
            Type::Var(_) | Type::Unknown => true,
            Type::Param(_) => false,
            Type::Named(_, args) => args.iter().any(Type::has_open),
        }
    }

    /// The type with other numbers for its open types.
    fn moved(&self, by: usize) -> Self {
        match self {
            Type::Var(var) => Type::Var(var + by),
            Type::Named(name, args) => {
                Type::Named(name.clone(), args.iter().map(|arg| arg.moved(by)).collect())
            }
            other => other.clone(),
        }
    }
}

/// What the open types stand for.
#[derive(Debug, Clone, Default)]
pub(super) struct Vars(Vec<Option<Type>>);

impl Vars {
    /// Adds `count` open types and returns the number of the first one.
    fn add(&mut self, count: usize) -> usize {
        let first = self.0.len();
        self.0.resize(first + count, None);
        first
    }

    /// `ty` with everything that is known about its open types.
    fn resolve(&self, ty: &Type) -> Type {
        match ty {
            Type::Var(var) => match &self.0[*var] {
                Some(known) => self.resolve(known),
                None => ty.clone(),
            },
            Type::Named(name, args) => {
                let args = args.iter().map(|arg| self.resolve(arg)).collect();
                Type::Named(name.clone(), args)
            }
            _ => ty.clone(),
        }
    }

    /// Makes both types one. `false` when no type is both.
    fn unify(&mut self, a: &Type, b: &Type) -> bool {
        let (a, b) = (self.resolve(a), self.resolve(b));
        match (&a, &b) {
            (Type::Unknown, _) | (_, Type::Unknown) => true,
            (Type::Var(a), Type::Var(b)) if a == b => true,
            // The newer one gets the value, so that a question about a type binds
            // nothing in it as long as the `impl` is for all of its forms.
            (Type::Var(old), Type::Var(new)) if new > old => self.bind(*new, &a),
            (Type::Var(var), other) | (other, Type::Var(var)) => self.bind(*var, other),
            (Type::Param(a), Type::Param(b)) => a == b,
            (Type::Named(a, a_args), Type::Named(b, b_args)) => {
                a == b
                    && a_args.len() == b_args.len()
                    && a_args.iter().zip(b_args).all(|(a, b)| self.unify(a, b))
            }
            _ => false,
        }
    }

    fn bind(&mut self, var: usize, ty: &Type) -> bool {
        fn contains(ty: &Type, var: usize) -> bool {
            match ty {
                Type::Var(other) => *other == var,
                Type::Named(_, args) => args.iter().any(|arg| contains(arg, var)),
                _ => false,
            }
        }
        // `T` is never `Vec[T]`.
        if contains(ty, var) {
            return false;
        }
        self.0[var] = Some(ty.clone());
        true
    }
}

/// The head of an `impl` block.
#[derive(Debug, Clone)]
pub(super) struct ImplHead {
    /// The index of the `impl` in the program.
    pub(super) item: usize,
    /// `None` for an inherent `impl`.
    pub(super) trait_name: Option<String>,
    /// The type parameters of the `impl` with their bounds. The parameter with the
    /// index `n` is `Type::Var(n)` in `types`.
    params: Vec<(String, Vec<String>)>,
    /// What the bounds say about associated types, with the names of the parameters.
    items: Vec<ItemBound<String>>,
    /// The type arguments of the trait, or the type of an inherent `impl`.
    types: Vec<Type>,
}

impl ImplHead {
    /// The indices of the type parameters that the head names.
    pub(super) fn named_params(&self) -> BTreeSet<usize> {
        fn collect(ty: &Type, found: &mut BTreeSet<usize>) {
            match ty {
                Type::Var(var) => {
                    found.insert(*var);
                }
                Type::Named(_, args) => args.iter().for_each(|arg| collect(arg, found)),
                _ => {}
            }
        }
        let mut found = BTreeSet::new();
        self.types.iter().for_each(|ty| collect(ty, &mut found));
        found
    }

    /// Whether the first type is the struct or enum `base` with any type arguments.
    pub(super) fn is_for(&self, base: &str) -> bool {
        matches!(self.types.first(), Some(Type::Named(name, _)) if name == base)
    }

    /// Whether it is an `impl[T] Trait[T]`, for types of all kinds.
    pub(super) fn is_blanket(&self) -> bool {
        self.trait_name.is_some() && matches!(self.types.first(), Some(Type::Var(_)))
    }
}

/// The question whether some type arguments have a trait.
pub(super) type Goal = (String, Vec<Type>);

/// Two `impl` blocks for one type.
#[derive(Debug, Clone)]
pub(super) struct Overlap {
    pub(super) first: usize,
    pub(super) second: usize,
    /// The common type arguments of both, such as `Stack[T], Int`.
    pub(super) types: String,
}

/// The `impl` blocks of a program.
#[derive(Debug, Clone, Default)]
pub(super) struct ImplTable {
    heads: Vec<ImplHead>,
    /// The heads of each trait, by the name without the module.
    of_traits: BTreeMap<String, Vec<usize>>,
    /// The index of the head of an item.
    of_items: BTreeMap<usize, usize>,
    /// Pairs of items: the first one is for no type that the second one is for too.
    out: BTreeSet<(usize, usize)>,
}

impl ImplTable {
    pub(super) fn head(&self, item: usize) -> Option<&ImplHead> {
        Some(&self.heads[*self.of_items.get(&item)?])
    }

    /// Whether the `impl` with the index `item` is not the one for a type that the
    /// `impl` with the index `other` fits too.
    pub(super) fn is_out(&self, item: usize, other: usize) -> bool {
        self.out.contains(&(item, other))
    }

    /// Hides the `impl` with the index `item` from the questions about its trait, or
    /// shows it again.
    pub(super) fn set_hidden(&mut self, item: usize, is_hidden: bool) {
        let Some(index) = self.of_items.get(&item).copied() else {
            return;
        };
        let name = self.heads[index].trait_name.clone().unwrap_or_default();
        let found = self.of_traits.entry(name).or_default();
        match is_hidden {
            true => found.retain(|other| *other != index),
            false => found.insert(found.partition_point(|other| *other < index), index),
        }
    }

    /// The `impl` blocks of the trait `name`.
    pub(super) fn of_trait(&self, name: &str) -> impl Iterator<Item = &ImplHead> {
        let found = self.of_traits.get(Checker::unqualified_name(name));
        found.into_iter().flatten().map(|index| &self.heads[*index])
    }
}

/// An `impl` block as the one for a type.
pub(super) struct ImplFor {
    /// What its type parameters are.
    pub(super) params: BTreeMap<String, String>,
    /// The type arguments of its trait, or the type of an inherent `impl`.
    pub(super) types: Vec<String>,
    /// Whether its bounds hold.
    pub(super) holds: bool,
}

/// The answer to a question about a type that can have open parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Holds {
    /// For no type that takes the place of the open parts.
    No,
    Maybe,
    Yes,
}

impl Checker<'_> {
    pub(super) fn collect_impl_heads(&self) -> ImplTable {
        let mut table = ImplTable::default();
        for (item, found) in self.program.items.iter().enumerate() {
            let ir::Item::Impl(def) = found else {
                continue;
            };
            let params: Vec<_> = (def.generics.iter())
                .map(|param| (param.name.clone(), param.bounds.clone()))
                .collect();
            let name_of = |name: &str| {
                let index = params.iter().position(|(param, _)| param == name)?;
                Some(Type::Var(index))
            };
            let written = match def.is_inherent {
                true => def.target.as_slice(),
                false => &def.trait_args[..],
            };
            // Another number of type arguments is `E1104`.
            let info = self.resolution.traits.get(&def.trait_name);
            let count = info.map(|info| info.generics.len().max(1));
            if !def.is_inherent && count != Some(written.len()) {
                continue;
            }
            let types = written.iter().filter_map(|ty| self.types.get(ty));
            let types = types.map(|ty| Type::read(&self.normalize_type(ty), &name_of));
            let head = ImplHead {
                item,
                trait_name: (!def.is_inherent)
                    .then(|| Self::unqualified_name(&def.trait_name).to_string()),
                types: types.collect(),
                items: (def.generics.iter().flat_map(|it| &it.items))
                    .map(|it| it.map(|ty| self.type_text(*ty)))
                    .collect(),
                params,
            };
            let index = table.heads.len();
            table.of_items.insert(item, index);
            if let Some(name) = &head.trait_name {
                table.of_traits.entry(name.clone()).or_default().push(index);
            }
            table.heads.push(head);
        }
        table
    }

    /// Reads a type of the code that is being checked.
    fn read_type(&self, ty: &str) -> Type {
        let is_param = |name: &str| {
            let is_param = self.is_type_param(name);
            is_param.then(|| Type::Param(name.to_string()))
        };
        Type::read(&self.normalize_type(ty), &is_param)
    }

    /// Whether the type arguments `args` have the trait `name`, by an `impl`, by the
    /// bounds of a type parameter in scope, or by the rules of a trait of `std`. A
    /// part of a type that is not known yet does not count against it.
    pub(super) fn has_trait(&self, name: &str, args: &[String]) -> bool {
        let args: Vec<_> = args.iter().map(|ty| self.read_type(ty)).collect();
        self.trait_holds(name, &args, &Vars::default()) != Holds::No
    }

    /// Whether the type `ty` can have the trait `name`.
    pub(super) fn holds_for_text(&self, name: &str, ty: &str) -> Holds {
        self.trait_holds(name, &[self.read_type(ty)], &Vars::default())
    }

    /// How many `impl` blocks of the trait `name` can be for `args`, which can have parts
    /// that are not known yet.
    pub(super) fn count_impls(&self, name: &str, args: &[String]) -> usize {
        let args: Vec<_> = args.iter().map(|ty| self.read_type(ty)).collect();
        let heads = self.impl_table.of_trait(name);
        let fits = heads.filter_map(|head| self.head_holds(head, &args, &Vars::default()));
        fits.filter(|(_, holds)| *holds != Holds::No).count()
    }

    /// Whether `args` can have the trait `name`. `args` have no open type that `vars`
    /// knows more about.
    fn trait_holds(&self, name: &str, args: &[Type], vars: &Vars) -> Holds {
        let Some((name, _)) = self.lookup_trait_info(name) else {
            // An unknown trait has an error of its own (`E1259`).
            return Holds::Yes;
        };
        let Some(first) = args.first() else {
            return Holds::Yes;
        };
        if matches!(first, Type::Var(_) | Type::Unknown) {
            return Holds::Maybe;
        }
        let rules = Self::is_auto_marker_trait(&name) || self.core_trait_of(&name).is_some();
        let goal = (name, args.to_vec());
        if self.open_goals.borrow().contains(&goal) {
            // The rules look at the parts of a type, and a recursive type is in order.
            // An `impl` whose condition is itself gives nobody the trait.
            return if rules { Holds::Yes } else { Holds::No };
        }
        self.open_goals.borrow_mut().push(goal.clone());
        let holds = self.goal_holds(&goal.0, args, vars);
        self.open_goals.borrow_mut().pop();
        holds
    }

    fn goal_holds(&self, name: &str, args: &[Type], vars: &Vars) -> Holds {
        if let [ty] = args {
            let when = |is_so: bool| match (is_so, ty.has_open()) {
                (false, _) => Holds::No,
                (true, true) => Holds::Maybe,
                (true, false) => Holds::Yes,
            };
            if Self::is_auto_marker_trait(name) {
                // `Int` has both of them, so what fails then fails for all types.
                let text = ty.text(&|_| "Int".to_string());
                return when(self.marker_trait_failure_reason(name, &text).is_none());
            }
            if let Some(core) = self.core_trait_of(name) {
                if ty.has_open() && self.impls_hold(name, args, vars) != Holds::No {
                    return Holds::Maybe;
                }
                let text = ty.text(&|_| UNKNOWN.to_string());
                return when(self.core_trait_failure(core, &text).is_none());
            }
            if matches!(ty, Type::Param(param) if self.is_bounded_by(param, name)) {
                return Holds::Yes;
            }
        }
        self.impls_hold(name, args, vars)
    }

    /// Whether a bound of the type parameter `param` gives it the trait `name`.
    pub(super) fn is_bounded_by(&self, param: &str, name: &str) -> bool {
        let bounds = self.bounds_in_scope(param);
        bounds
            .iter()
            .any(|bound| Self::unqualified_name(bound) == Self::unqualified_name(name))
    }

    /// The best answer of the `impl` blocks of the trait `name`.
    fn impls_hold(&self, name: &str, args: &[Type], vars: &Vars) -> Holds {
        let mut best = Holds::No;
        for head in self.impl_table.of_trait(name) {
            if let Some((_, holds)) = self.head_holds(head, args, vars) {
                best = best.max(holds);
            }
            if best == Holds::Yes {
                break;
            }
        }
        best
    }

    /// Whether the bounds of `head` hold for the type arguments `args`, with what its
    /// type parameters are. `None` when the head is not for them.
    fn head_holds(
        &self,
        head: &ImplHead,
        args: &[Type],
        vars: &Vars,
    ) -> Option<(Vec<Type>, Holds)> {
        let mut known = vars.clone();
        let first = known.add(head.params.len());
        let is_for = head.types.len() == args.len()
            && (head.types.iter().zip(args)).all(|(ty, arg)| known.unify(&ty.moved(first), arg));
        if !is_for {
            return None;
        }
        let is_for_all = !args
            .iter()
            .any(|arg| arg.has_open() && known.resolve(arg) != *arg);
        let is_known = !args.iter().any(contains_unknown);
        let mut holds = match is_for_all && is_known {
            true => Holds::Yes,
            false => Holds::Maybe,
        };
        let mut found = Vec::new();
        for (index, (_, bounds)) in head.params.iter().enumerate() {
            let ty = known.resolve(&Type::Var(first + index));
            for bound in bounds {
                if holds != Holds::No {
                    holds = holds.min(self.trait_holds(bound, std::slice::from_ref(&ty), &known));
                }
            }
            found.push(ty);
        }
        if holds != Holds::No && !head.items.is_empty() {
            holds = holds.min(self.items_hold(head, &found, &mut None));
        }
        Some((found, holds))
    }

    /// The index of the `impl` of the trait `name` for the type arguments `args`, whose
    /// parts are all known. Its bounds hold.
    pub(super) fn impl_for(&self, name: &str, args: &[String]) -> Option<usize> {
        let args: Vec<_> = args.iter().map(|ty| self.read_type(ty)).collect();
        let vars = Vars::default();
        let holds = |head: &&ImplHead| {
            let found = self.head_holds(head, &args, &vars);
            found.is_some_and(|(_, holds)| holds == Holds::Yes)
        };
        self.impl_table
            .of_trait(name)
            .find(holds)
            .map(|head| head.item)
    }

    /// Whether the bounds of `head` about associated types hold for `types`, its type
    /// parameters.
    fn items_hold(
        &self,
        head: &ImplHead,
        types: &[Type],
        missing: &mut Option<(String, String)>,
    ) -> Holds {
        let names = head.params.iter().map(|(name, _)| name.clone());
        let types = types.iter().map(|ty| ty.text(&|_| UNKNOWN.to_string()));
        self.item_bounds_hold(&head.items, &names.zip(types).collect(), missing)
    }

    /// The `impl` with the index `item` as the one for the type `ty`. `None` when its
    /// head is for other types.
    pub(super) fn impl_for_type(&self, item: usize, ty: &str) -> Option<ImplFor> {
        let head = self.impl_table.head(item)?;
        let mut args = vec![self.read_type(ty)];
        args.resize(head.types.len().max(1), Type::Unknown);
        let (types, holds) = self.head_holds(head, &args, &Vars::default())?;
        let unknown = |_| UNKNOWN.to_string();
        let types: Vec<_> = types.iter().map(|ty| ty.text(&unknown)).collect();
        let text_of = |ty: &Type| ty.text(&|var| types[var].clone());
        Some(ImplFor {
            types: head.types.iter().map(text_of).collect(),
            params: (head.params.iter())
                .map(|(name, _)| name.clone())
                .zip(types.iter().cloned())
                .collect(),
            holds: holds != Holds::No,
        })
    }

    /// The bounds of the `impl` with the index `item` for a value of the type `ty`:
    /// `None` when its head is not for the type, and else the first bound that does
    /// not hold, with the type that misses it.
    pub(super) fn missing_bound_of_impl(
        &self,
        item: usize,
        ty: &str,
    ) -> Option<Option<(String, String)>> {
        let head = self.impl_table.head(item)?;
        let mut args = vec![self.read_type(ty)];
        args.resize(head.types.len().max(1), Type::Unknown);
        let vars = Vars::default();
        let (types, holds) = self.head_holds(head, &args, &vars)?;
        if holds != Holds::No {
            return Some(None);
        }
        let missing = (head.params.iter().zip(&types)).find_map(|((_, bounds), ty)| {
            let args = std::slice::from_ref(ty);
            let bound =
                (bounds.iter()).find(|bound| self.trait_holds(bound, args, &vars) == Holds::No)?;
            Some((ty.text(&|_| UNKNOWN.to_string()), bound.clone()))
        });
        let mut of_items = None;
        if missing.is_none() {
            self.items_hold(head, &types, &mut of_items);
        }
        Some(missing.or(of_items))
    }

    /// The `impl` blocks of the trait `name` whose heads are for the type `ty`, with
    /// the types that take the place of their type parameters.
    pub(super) fn impls_for(&self, name: &str, ty: &str) -> Vec<(usize, Vec<String>)> {
        let args = [self.read_type(ty)];
        let found = self.impl_table.of_trait(name).filter_map(|head| {
            let mut vars = Vars::default();
            vars.add(head.params.len());
            let is_for = head.types.len() == 1 && vars.unify(&head.types[0], &args[0]);
            let types = (0..head.params.len()).map(|param| {
                let ty = vars.resolve(&Type::Var(param));
                ty.text(&|_| UNKNOWN.to_string())
            });
            is_for.then(|| (head.item, types.collect()))
        });
        found.collect()
    }

    /// Finds the pairs of `impl` blocks that are for one type, and records for all
    /// other pairs with a common part which one is out there.
    pub(super) fn find_overlaps(&mut self) -> Vec<Overlap> {
        let mut overlaps = Vec::new();
        let mut out = BTreeSet::new();
        let table = &self.impl_table;
        let mut groups: Vec<Vec<usize>> = table.of_traits.values().cloned().collect();
        let mut inherent: BTreeMap<(String, &str), Vec<usize>> = BTreeMap::new();
        for (index, head) in table.heads.iter().enumerate() {
            if let (None, Some(Type::Named(name, _))) = (&head.trait_name, head.types.first()) {
                let key = (self.module_name_for_item(head.item), name.as_str());
                inherent.entry(key).or_default().push(index);
            }
        }
        groups.extend(inherent.into_values());
        for group in groups {
            for (position, second) in group.iter().enumerate() {
                for first in &group[..position] {
                    let (first, second) = (&table.heads[*first], &table.heads[*second]);
                    let Some((types, first_holds, second_holds)) = self.common_part(first, second)
                    else {
                        continue;
                    };
                    if first_holds == Holds::No {
                        out.insert((first.item, second.item));
                    }
                    if second_holds == Holds::No {
                        out.insert((second.item, first.item));
                    }
                    if first_holds.min(second_holds) != Holds::No {
                        overlaps.push(Overlap {
                            first: first.item,
                            second: second.item,
                            types,
                        });
                    }
                }
            }
        }
        self.impl_table.out = out;
        overlaps
    }

    /// The types that both heads fit, and whether the bounds of each can hold there.
    fn common_part(&self, first: &ImplHead, second: &ImplHead) -> Option<(String, Holds, Holds)> {
        let mut vars = Vars::default();
        vars.add(first.params.len());
        let moved = vars.add(second.params.len());
        // `impl Stack { .. }` stands for all types with the name.
        let is_name_only = |head: &ImplHead| {
            let is_name = |ty: &Type| matches!(ty, Type::Named(_, args) if args.is_empty());
            head.trait_name.is_none() && head.types.first().is_some_and(is_name)
        };
        let meets = is_name_only(first)
            || is_name_only(second)
            || first.types.len() == second.types.len()
                && (first.types.iter().zip(&second.types))
                    .map(|(a, b)| (a.without_effects(), b.without_effects()))
                    .all(|(a, b)| vars.unify(&a, &b.moved(moved)));
        if !meets {
            return None;
        }
        let holds = |head: &ImplHead, moved: usize| {
            let mut holds = Holds::Yes;
            let mut types = Vec::new();
            for (index, (_, bounds)) in head.params.iter().enumerate() {
                let ty = vars.resolve(&Type::Var(moved + index));
                for bound in bounds {
                    if holds != Holds::No {
                        let args = std::slice::from_ref(&ty);
                        holds = holds.min(self.trait_holds(bound, args, &vars));
                    }
                }
                types.push(ty);
            }
            if holds != Holds::No && !head.items.is_empty() {
                holds = holds.min(self.items_hold(head, &types, &mut None));
            }
            holds
        };
        let name_of = |var: usize| {
            let params = first.params.iter().chain(&second.params);
            let mut names = params.map(|(name, _)| name.clone());
            names.nth(var).unwrap_or_else(|| UNKNOWN.to_string())
        };
        let shown = match is_name_only(first) {
            true => second.types.iter().map(|ty| ty.moved(moved)).collect(),
            false => first.types.clone(),
        };
        let shown: Vec<_> = (shown.iter())
            .map(|ty| vars.resolve(ty).text(&name_of))
            .collect();
        Some((shown.join(", "), holds(first, 0), holds(second, moved)))
    }
}

fn contains_unknown(ty: &Type) -> bool {
    match ty {
        Type::Unknown => true,
        Type::Named(_, args) => args.iter().any(contains_unknown),
        Type::Var(_) | Type::Param(_) => false,
    }
}
