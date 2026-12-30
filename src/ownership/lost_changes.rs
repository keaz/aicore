//! Changes of a value with one owner that its owner would not see.
//!
//! `let mut mine = lease;` in a function that only borrows `lease` gives the value of the
//! caller a second name. A change of `mine` stays there, while the `drop` method, or the
//! end of a lock guard, runs with the parts that the owner has. So nobody can change a
//! value that belongs to somebody else:
//!
//! - A function that changes a parameter takes it over, or hands it back in its result.
//!   Both are in [`FnOwnership::changed`], and a caller that uses its value afterwards
//!   gets `E1277`.
//! - A name for a value that something else keeps cannot change it (`E1327`): an element
//!   of a `Vec`, a shared value, what is behind a reference.
//! - The box of a `dyn` value keeps the value in it. A type whose method changes `self`
//!   does not go into such a box, and the result of a method that returns `self` still
//!   belongs to the box (`E1327`).
//!
//! A new guard with the lock right of an old one counts as a change, too, because the end
//! of a guard stores the value that is next to the right.
//!
//! The handles of the runtime are different. Whoever has a `FileHandle` sees the changes
//! of its object, so only the parts of the program around a handle count here.

use super::*;

/// The owner of a value in a `dyn` value, for the text of an error.
const BOX_OWNER: &str = "the `dyn` value";

const BOX_HELP: &str =
    "use the value with its own type, or put the part that changes into a `Mutex`";

/// The most types that [`Walker::changeable_parts`] compares. Only a type that contains
/// itself with other type arguments has so many.
const MAX_CHANGEABLE_PARTS: usize = 200;

impl Callee {
    /// Whether the function changes this argument and returns it. Then the argument moves
    /// also when nothing keeps the result.
    pub(super) fn changes_and_returns(&self, index: usize) -> bool {
        self.summary.changed.contains(&index) && !self.summary.takes(index)
    }
}

impl Analysis<'_> {
    /// How a function that takes a parameter over only because it changes the value can
    /// leave the value `argument` with the caller.
    pub(super) fn how_to_show_change(&self, kept: KeptParam, argument: &str) -> Option<String> {
        let is_change = matches!(self.kept_at.get(&kept)?.how, KeptHow::Changed(_));
        if !is_change || !self.can_stop_keeping(kept) {
            return None;
        }
        let func = self.functions[&kept.function].func;
        let param = &func.params[kept.index];
        let name = &param.name;
        let called = method_name(&func.name);
        Some(if name == "self" {
            format!("When the caller should see the change, let '{called}' take `&mut self`")
        } else {
            let ty = crate::formatter::format_type_repr(&self.type_of_id(param.ty));
            format!("When the caller should see the change, write `{name}: RefMut[{ty}]` in '{called}', change '{name}' itself, and pass `&mut {argument}`")
        })
    }
}

impl<'w, 'a> Walker<'w, 'a> {
    /// The code changes `place`, or replaces it when `is_replaced`.
    pub(super) fn note_change(&mut self, place: &Place, is_replaced: bool, span: Span) {
        // Nobody uses the value after its `drop`.
        if self.info.drops || place.is_behind_reference() {
            return;
        }
        self.refuse_change_of_kept(place, is_replaced, span);
        for carried in self.carried_by(place) {
            let came_in = self.type_of_carried(&carried);
            if self.is_part_changed(place, is_replaced, came_in) {
                let how = KeptHow::Changed(self.roots[place.root].name.clone());
                let at = KeptAt { span, how };
                self.changed_params.entry(carried).or_insert(at);
            }
        }
    }

    /// A call changes this argument.
    pub(super) fn note_passed_to_changer(&mut self, flow: &Flow, how: MovedHow, span: Span) {
        let mut carried = flow.carried.clone();
        for place in flow.places.keys() {
            carried.extend(self.carried_by(place));
        }
        for carried in carried {
            let how = KeptHow::Moved(how.clone());
            let at = KeptAt { span, how };
            self.changed_params.entry(carried).or_insert(at);
        }
    }

    /// A new guard gets the lock right of an old one: `guard_set(guard, value)`. The end of
    /// the guard stores the value next to the right, so this changes the old guard. A type
    /// with a `drop` method needs no such rule, because nobody can take its parts.
    pub(super) fn note_rebuilt_guard(&mut self, right: &Flow, span: Span) {
        for carried in &right.carried {
            let name = self.info.func.params[carried.param].name.clone();
            let how = KeptHow::Changed(name);
            let at = KeptAt { span, how };
            self.changed_params.entry(carried.clone()).or_insert(at);
        }
    }

    /// At the end of the function: whether it takes the changed parameters over, or hands
    /// them back.
    pub(super) fn keep_changed_params(&mut self) {
        for (Carried { param, path }, at) in std::mem::take(&mut self.changed_params) {
            let returned = self.summary.returned.get(&param);
            if !returned.is_some_and(|parts| parts.iter().any(|part| path.starts_with(part))) {
                self.summary.take(param);
            }
            self.summary.changed.insert(param);
            self.keep_param(param, at.span, at.how);
        }
    }

    /// `place` is in a variable that is only a name for the value of another owner.
    fn refuse_change_of_kept(&mut self, place: &Place, is_replaced: bool, span: Span) {
        for alias in self.with_origins(place) {
            let Some(views) = self.state.views.get(&alias.root).cloned() else {
                continue;
            };
            let ty = self.roots[alias.root].ty.clone();
            if !self.is_part_changed(&alias, is_replaced, Some(ty.clone())) {
                continue;
            }
            let name = self.describe(&Place::root(alias.root));
            for (owner, only_if) in views {
                self.report_changed(&name, &ty, &owner, span, &only_if);
            }
        }
    }

    fn report_changed(
        &mut self,
        name: &str,
        ty: &str,
        owner: &Owner,
        span: Span,
        only_if: &OnlyIf,
    ) {
        if let Some(params) = only_if {
            self.copies_type_params(params, span);
            return;
        }
        let of = self.describe_owner(owner);
        let message = format!("cannot change '{name}': its value belongs to {of}, which keeps it");
        let is_vec = matches!(owner, Owner::Place(place)
            if self.place_type(place).is_some_and(|ty| short_name(&ty) == "Vec"));
        let help = match owner {
            Owner::Place(place) if is_vec => {
                let vec = self.describe(place);
                format!("change the element in its place, as `{vec}[index]`, or take it out: `vec.take_at` and `vec.swap_remove` return the element and the `Vec` without it")
            }
            Owner::Place(_) => format!("change the value in its place, in {of}"),
            Owner::Other(what) if what == BOX_OWNER => BOX_HELP.to_string(),
            Owner::Closure | Owner::Stored | Owner::Other(_) => {
                "put the part that changes into a `Mutex` or a `RwLock`".to_string()
            }
        };
        self.unique_error("E1327", message, span, help, ty);
    }

    fn type_of_carried(&self, carried: &Carried) -> Option<String> {
        let mut roots = self.roots.iter();
        let root = roots.position(|root| root.kind == RootKind::Param(carried.param))?;
        let path = carried.path.clone();
        self.place_type(&Place { root, path })
    }

    /// Whether a change of `place` can change a value of type `kept` that is somewhere in
    /// the variable. The types decide, because nothing says where the value is. A new
    /// value for the whole of it does not change the old one.
    fn is_part_changed(&self, place: &Place, is_replaced: bool, kept: Option<String>) -> bool {
        let Some(kept) = kept.and_then(|ty| self.changeable_parts(&ty)) else {
            return true;
        };
        let type_at = |length: usize| {
            let path = place.path[..length].to_vec();
            self.place_type(&Place {
                root: place.root,
                path,
            })
        };
        let mut around = 0..place.path.len() + usize::from(!is_replaced);
        let is_around = around.any(|length| {
            type_at(length).is_none_or(|ty| kept.contains(&self.analysis.expand(&ty)))
        });
        // A `RefMut` can change every part of the place.
        let is_inside = || {
            let parts = type_at(place.path.len()).and_then(|ty| self.changeable_parts(&ty));
            parts.is_none_or(|parts| !parts.is_disjoint(&kept))
        };
        is_around || (!is_replaced && is_inside())
    }

    /// The types with one owner in a value of type `ty`, without the handles of the
    /// runtime. None when the type has too many parts.
    fn changeable_parts(&self, ty: &str) -> Option<BTreeSet<String>> {
        let analysis = self.analysis;
        let mut found = BTreeSet::new();
        let mut open = vec![ty.to_string()];
        while let Some(ty) = open.pop() {
            let ty = analysis.expand(&ty);
            let short = short_name(&ty);
            if !self.holds(&ty).any()
                || analysis.category_of_name(short) == Some(ValueCategory::Unique)
                || !found.insert(ty.clone())
            {
                continue;
            }
            if found.len() > MAX_CHANGEABLE_PARTS {
                return None;
            }
            let args = type_args(&ty);
            open.extend(analysis.declared_parts(short, &args));
            open.extend(args);
        }
        Some(found)
    }

    /// Whether a part of the value belongs to another owner, which keeps it.
    pub(super) fn is_lent(&self, flow: &Flow) -> bool {
        !flow.views.is_empty() || flow.places.keys().any(|place| self.is_kept(place))
    }

    /// The parts of the argument `operand` that `result` can contain move there, also when
    /// nothing keeps the result.
    pub(super) fn move_into_result(
        &mut self,
        operand: &ir::Expr,
        how: &MovedHow,
        result: &mut Flow,
    ) {
        let (places, others): (Places, Places) = std::mem::take(&mut result.places)
            .into_iter()
            .partition(|(_, sources)| sources.iter().any(|source| source.node == operand.node));
        result.places = others;
        let moved = Flow {
            places,
            ..Flow::default()
        };
        let moved = self.take(moved, operand.span, how);
        result.carried.extend(moved.carried);
    }

    // ---- `dyn` values ----

    /// The box around a value, when the call can return a value out of it.
    pub(super) fn box_of_result(&self, callee: &Callee, operands: &[&ir::Expr]) -> Option<Owner> {
        let mut returned = callee.summary.returned.keys();
        let is_from_box = returned.any(|index| {
            let operand = operands.get(*index);
            operand.is_some_and(|operand| self.is_dyn(&self.expr_type(operand)))
        });
        is_from_box.then(|| Owner::Other(BOX_OWNER.to_string()))
    }

    fn is_dyn(&self, ty: &str) -> bool {
        self.analysis.expand(ty).starts_with("dyn ")
    }

    /// A generic function can put its argument into a box: `vec.push(shapes, square)`.
    pub(super) fn refuse_changes_in_boxes(
        &mut self,
        callee: &Callee,
        types: &[String],
        result: &str,
        span: Span,
    ) {
        if !types.iter().any(|ty| ty.contains("dyn ")) && !result.contains("dyn ") {
            return;
        }
        for target in &callee.targets {
            let Some(info) = self.analysis.functions.get(target) else {
                continue;
            };
            for bound in self.bound_types(info, types, result).values() {
                let boxed = bound.iter().find(|ty| self.is_dyn(ty));
                let mut values = bound.iter().filter(|ty| self.holds(ty).any());
                if let (Some(boxed), Some(value)) = (boxed, values.next()) {
                    self.refuse_change_in_box(value, boxed, span);
                }
            }
        }
    }

    /// A value of type `ty` goes into a value of the `dyn` type `to`.
    pub(super) fn refuse_change_in_box(&mut self, ty: &str, to: &str, span: Span) {
        let boxed = self.analysis.expand(to);
        let name = last_segment(base_of(boxed.trim_start_matches("dyn "))).to_string();
        let declared = self.analysis.traits.get(&name);
        let declared: Vec<_> = declared
            .into_iter()
            .flat_map(|methods| methods.symbols.values().flatten().copied())
            .collect();
        for method in declared {
            for target in self.analysis.targets_of(method) {
                self.refuse_method_in_box(target, ty, &boxed, span);
            }
        }
    }

    fn refuse_method_in_box(&mut self, method: ir::SymbolId, ty: &str, to: &str, span: Span) {
        if !self.analysis.join_summaries(&[method]).changed.contains(&0) {
            return;
        }
        let func = self.analysis.functions[&method].func;
        let own = func.params.first().map(|own| self.type_of_id(own.ty));
        let own = own.map_or_else(String::new, |own| self.analysis.expand(&own));
        let ty = self.analysis.expand(ty);
        match self.holds(&ty) {
            Holds::Generic(params) => return self.copies_type_params(&params, span),
            _ if generic_names(&func.generics).iter().any(|it| *it == own) => {}
            _ if base_of(&own) != base_of(&ty) => return,
            _ => {}
        }
        let called = method_name(&func.name);
        let message = format!(
            "cannot put a '{ty}' into a '{to}': '{called}' changes the value, and the `dyn` value keeps the old one"
        );
        let analysis = self.analysis;
        let kept = analysis.kept_param(&[method], 0, false);
        let error = self.unique_error("E1327", message, span, BOX_HELP.to_string(), &ty);
        if let Some(kept) = kept {
            let (file, at, label) = analysis.note_of_kept_param(kept, kept);
            Self::note(error, &file, at, label);
        }
    }
}
