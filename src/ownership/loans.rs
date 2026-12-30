//! References in the place model (ADR 0002, "References").
//!
//! `&place` and `&mut place` lend the place to a reference. The loan ends with
//! the last use of the reference, not with its scope. So an access that does
//! not go together with a loan is no error by itself: it breaks the references
//! that have the loan, and the error comes when one of them is used later. The
//! diagnostic points at the access, at the `&` and at that use.
//!
//! A reference is always a binding, a parameter or an operand, never a part of
//! another value (`E1332`), so the loans belong to roots. A closure that
//! captured a reference has its loans too. `r.*&` ([`REFERENCE_FIELD`]) is the
//! place behind the reference `r`; [`Walker::reached`] leads from there to the
//! places that `r` can refer to.

use super::*;
use crate::ast::REFERENCE_FIELD;

/// What one `&` lends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Loan {
    span: Span,
    mutable: bool,
    /// The operand `&place` of a call. The call gets the address after all
    /// arguments have their values.
    is_operand: bool,
}

/// The places that a reference can refer to, with the `&` that lent them.
pub(super) type Loans = BTreeMap<Place, Loan>;

pub(super) fn join_loans(loans: &mut Loans, more: Loans) {
    for (place, loan) in more {
        let known = loans.entry(place).or_insert(loan);
        known.mutable |= loan.mutable;
    }
}

/// What happens to a place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Access {
    Read,
    Borrow,
    /// `&mut place`, or a call of a `&mut self` method.
    BorrowMut,
    Assign,
    /// The value moves out. It does so only if one of these type parameters is
    /// bound to a unique type.
    Move(OnlyIf),
    /// The scope of the owner ends.
    End,
    /// The frame can be in another place, on another thread, after an `await`.
    Await,
}

impl Access {
    /// Whether the access also breaks references that only read.
    fn is_exclusive(&self) -> bool {
        !matches!(self, Access::Read | Access::Borrow)
    }
}

/// Why a reference must not be used any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Broken {
    how: Access,
    span: Span,
    /// The place of the access, as the program names it.
    place: String,
    /// The place that the reference refers to, and its loan.
    lent: Option<(String, Loan)>,
    /// Why a moved value has one owner, when its type does not show it.
    reason: Option<String>,
    /// Another part of the same box or vector changes, see
    /// [`Place::copied_storage`].
    in_storage: bool,
    /// One error for one access is enough.
    is_reported: bool,
}

/// A reference in an argument, which the call uses.
pub(super) struct Held {
    root: RootId,
    mutable: bool,
    span: Span,
}

impl Place {
    /// Whether the place is in a value behind a reference.
    pub(super) fn is_behind_reference(&self) -> bool {
        self.path.iter().any(|step| step == REFERENCE_FIELD)
    }

    /// Whether an access to `self` concerns a reference to `lent`. An access to
    /// a reference itself does not concern the value behind it.
    fn concerns(&self, lent: &Place) -> bool {
        let is_behind = |place: &Place| {
            let rest = &place.path[self.path.len()..];
            rest.iter().any(|step| step == REFERENCE_FIELD)
        };
        self.is_within(lent) || (lent.is_within(self) && !is_behind(lent))
    }
}

/// Whether two places, as the program names them, are elements of one vector,
/// or parts of such elements.
fn shares_vector(first: &str, second: &str) -> bool {
    let step = render_field_access("", false, ELEMENT_STEP);
    let vector = |place: &str| Some(place.split_once(&step)?.0.to_string());
    vector(first).is_some_and(|vec| vector(second) == Some(vec))
}

/// Whether `ty` is a `Ref` or a `RefMut`; `expanded` is without aliases.
pub(super) fn is_reference(expanded: &str) -> bool {
    matches!(short_name(expanded), "Ref" | "RefMut")
}

impl Analysis<'_> {
    pub(super) fn is_reference(&self, ty: &str) -> bool {
        // Nearly every type of a program ends here.
        (self.alias_hides_reference || ty.contains("Ref")) && is_reference(&self.expand(ty))
    }

    /// Whether the function has a reference in it.
    pub(super) fn touches_references(&self, func: &ir::Function) -> bool {
        let is_param = |param: &ir::Param| self.is_reference(&self.type_of_id(param.ty));
        let mut found = func.params.iter().any(is_param);
        visit_block(&func.body, &mut |expr| {
            found |= matches!(expr.kind, ir::ExprKind::Borrow { .. });
        });
        found
    }
}

impl Walker<'_, '_> {
    /// The places with the value that `place` names: also those that a pattern
    /// binding stands for, and those that a reference refers to. The second set
    /// has the references on the way there.
    pub(super) fn reached(&self, place: &Place) -> (BTreeSet<Place>, BTreeSet<RootId>) {
        let mut places = BTreeSet::new();
        let mut through = BTreeSet::new();
        let mut open = vec![place.clone()];
        while let Some(place) = open.pop() {
            if !places.insert(place.clone()) {
                continue;
            }
            let origins = self.roots[place.root].origins.keys();
            open.extend(origins.map(|origin| origin.join(&place.path)));
            if place
                .path
                .first()
                .is_some_and(|step| step == REFERENCE_FIELD)
            {
                through.insert(place.root);
                let lent = self.state.loans.get(&place.root).into_iter().flatten();
                open.extend(lent.map(|(lent, _)| lent.join(&place.path[1..])));
            }
        }
        (places, through)
    }

    /// The owners of the value in `place`, which is behind a reference.
    pub(super) fn lenders_of(&self, place: &Place) -> impl Iterator<Item = Place> + '_ {
        let is_last = |place: &Place| {
            let lent = self.state.loans.get(&place.root);
            !place.is_behind_reference() || lent.is_none_or(Loans::is_empty)
        };
        self.reached(place).0.into_iter().filter(is_last)
    }

    /// The loans of a new reference to `place`.
    fn loans_on(&self, place: &Place, mutable: bool, span: Span) -> Loans {
        let known = self.state.loans.get(&place.root);
        self.reached(place)
            .0
            .into_iter()
            .map(|mut lent| {
                // A copy of a reference shows where the borrow began.
                let first = known.and_then(|known| known.get(&lent));
                let loan = first.filter(|_| !mutable).map_or(span, |first| first.span);
                // A reference that walks through a list in a loop has paths
                // without end. A shorter one stands for all of them.
                lent.path.truncate(MAX_SUMMARY_PATH);
                let loan = Loan {
                    span: loan,
                    mutable,
                    is_operand: false,
                };
                (lent, loan)
            })
            .collect()
    }

    /// `&place` or `&mut place`.
    pub(super) fn eval_borrow(&mut self, inner: &ir::Expr, mutable: bool, span: Span) -> Flow {
        let Some(place) = self.place_of(inner) else {
            // A constant needs no owner, and nothing changes it.
            self.eval(inner, Want::Value);
            return Flow::default();
        };
        self.eval_indexes(inner);
        self.here = span;
        let is_usable = self.use_loans(place.root, inner.span);
        self.use_place(&place, inner.span);
        if !is_usable {
            return Flow::default();
        }
        let how = if mutable {
            Access::BorrowMut
        } else {
            Access::Borrow
        };
        self.access(&place, how, span);
        Flow {
            borrows: self.loans_on(&place, mutable, span),
            ..Flow::default()
        }
    }

    /// The value of the reference in `place`. A copy of a `RefMut` borrows from
    /// it: the first one can be used again after the last use of the copy.
    pub(super) fn eval_reference(&mut self, place: &Place, ty: &str, span: Span) -> Flow {
        let mutable = short_name(&self.analysis.expand(ty)) == "RefMut";
        let target = place.child(REFERENCE_FIELD);
        let targets = self.with_origins(&target);
        let is_missing = |moved: &Place| targets.iter().any(|target| target.overlaps(moved));
        if self.state.moved.keys().any(is_missing) {
            self.use_place(&target, span);
        }
        if mutable {
            self.access(&target, Access::BorrowMut, span);
        }
        Flow {
            borrows: self.loans_on(&target, mutable, span),
            ..Flow::default()
        }
    }

    /// What a closure lends when it captures the reference `root`. A closure
    /// that only reads through a `RefMut` lends as with a `Ref`.
    pub(super) fn capture_reference(&mut self, root: RootId, changes: bool, span: Span) -> Loans {
        if !self.use_loans(root, span) {
            return Loans::new();
        }
        self.analysis.captures_references.set(true);
        let ty = self.roots[root].ty.clone();
        let place = Place::root(root);
        if changes {
            return self.eval_reference(&place, &ty, span).borrows;
        }
        let target = place.child(REFERENCE_FIELD);
        self.use_place(&target, span);
        self.access(&target, Access::Borrow, span);
        self.loans_on(&target, false, span)
    }

    /// What a closure lends when it captures the variable `root`, which is no
    /// reference.
    pub(super) fn capture_loans(&mut self, root: RootId, span: Span) -> Loans {
        if !self.use_loans(root, span) {
            return Loans::new();
        }
        self.access(&Place::root(root), Access::Read, span);
        self.state.loans.get(&root).cloned().unwrap_or_default()
    }

    /// Something happens to `place`: the references that do not go together with
    /// that are broken. A reference on the way to the place is not.
    pub(super) fn access(&mut self, place: &Place, how: Access, span: Span) {
        if self.closures > 0 && how.is_exclusive() {
            let is_outside = |place: &Place| {
                place.is_behind_reference() && self.roots[place.root].kind == RootKind::Captured
            };
            let changed = self.reached(place).0.into_iter().filter(is_outside);
            let changed: Vec<RootId> = changed.map(|place| place.root).collect();
            self.changes_behind.extend(changed);
        }
        if self.state.unreachable {
            return;
        }
        let is_change = matches!(how, Access::BorrowMut | Access::Assign);
        if is_change {
            self.note_change(place, how == Access::Assign, span);
        }
        if self.state.loans.is_empty() {
            return;
        }
        let (places, except) = self.reached(place);
        // A change in a box can give the box a new content. A `RefMut` into the
        // box is the proof that nothing shares the content, so it stays valid.
        let storage = place.copied_storage().filter(|_| is_change);
        let copied = storage.map(|storage| self.reached(&storage).0);
        let copied = copied.unwrap_or_default();
        let named = place;
        let mut broken = Vec::new();
        for (root, loans) in &self.state.loans {
            if except.contains(root) || self.state.broken.contains_key(root) {
                continue;
            }
            // The argument `r` is still the reference `r` for whoever uses `r`.
            let is_same = self
                .passed_on
                .get(root)
                .is_some_and(|from| except.contains(from));
            let hit = loans.iter().find(|(lent, loan)| {
                let goes_together = (!loan.mutable || is_same) && !how.is_exclusive();
                let is_copied = !loan.mutable && !loan.is_operand;
                (!goes_together && places.iter().any(|place| place.concerns(lent)))
                    || (is_copied && copied.iter().any(|place| place.concerns(lent)))
            });
            if let Some((lent, loan)) = hit {
                let reason = match how {
                    Access::Move(_) => {
                        self.drop_reason(&self.place_type(named).unwrap_or_default())
                    }
                    _ => None,
                };
                let why = Broken {
                    how: how.clone(),
                    span,
                    place: self.describe(named),
                    lent: Some((self.describe(lent), *loan)),
                    reason,
                    in_storage: !places.iter().any(|place| place.concerns(lent)),
                    is_reported: false,
                };
                broken.push((*root, why));
            }
        }
        self.state.broken.extend(broken);
    }

    /// The bindings `ended` go away. References to them are broken.
    pub(super) fn end_loans(&self, ended: &[RootId], state: &mut State) {
        for (root, loans) in &mut state.loans {
            if ended.contains(root) {
                continue;
            }
            let hit = loans
                .iter()
                .find(|(lent, _)| ended.contains(&lent.root) && !lent.is_behind_reference());
            if let Some((lent, loan)) = hit {
                state.broken.entry(*root).or_insert_with(|| Broken {
                    how: Access::End,
                    span: self.here,
                    place: self.describe(&Place::root(lent.root)),
                    lent: Some((self.describe(lent), *loan)),
                    reason: None,
                    in_storage: false,
                    is_reported: false,
                });
            }
            loans.retain(|lent, _| !ended.contains(&lent.root));
        }
    }

    /// The value `flow` leaves the scope of the bindings `ended`.
    pub(super) fn leave_scope_of(&mut self, ended: &[RootId], flow: &mut Flow, span: Span) {
        let hit = flow
            .borrows
            .iter()
            .find(|(lent, _)| ended.contains(&lent.root) && !lent.is_behind_reference());
        if let Some((lent, loan)) = hit {
            let owner = self.describe(&Place::root(lent.root));
            let broken = Broken {
                how: Access::End,
                span,
                place: owner,
                lent: Some((self.describe(lent), *loan)),
                reason: None,
                in_storage: false,
                is_reported: false,
            };
            self.report_broken(&broken, None);
        }
        flow.borrows.retain(|lent, _| !ended.contains(&lent.root));
    }

    /// No reference stays valid over an `await`.
    pub(super) fn end_references(&mut self, span: Span) {
        let bindings = self.scopes.iter().flat_map(|scope| scope.values());
        let bindings = bindings.filter(|root| self.analysis.is_reference(&self.roots[**root].ty));
        let roots: BTreeSet<RootId> = bindings.chain(self.state.loans.keys()).copied().collect();
        for root in roots {
            let lent = self.state.loans.get(&root).and_then(|loans| {
                let owners = loans.iter().find(|(lent, _)| !lent.is_behind_reference());
                owners.or_else(|| loans.iter().next())
            });
            let broken = Broken {
                how: Access::Await,
                span,
                place: String::new(),
                lent: lent.map(|(lent, loan)| (self.describe(lent), *loan)),
                reason: None,
                in_storage: false,
                is_reported: false,
            };
            self.state.broken.entry(root).or_insert(broken);
        }
    }

    /// The binding `root` gets a new value with these loans, or a part of it
    /// does.
    pub(super) fn assign_loans(&mut self, root: RootId, is_whole: bool, mut loans: Loans) {
        if is_whole {
            self.state.loans.remove(&root);
            self.state.broken.remove(&root);
            // From here on, `r.*&` is another place.
            loans.retain(|lent, _| lent.root != root || !lent.is_behind_reference());
            if self.analysis.is_reference(&self.roots[root].ty) {
                for others in self.state.loans.values_mut() {
                    others.retain(|lent, _| lent.root != root);
                }
            }
        }
        if !loans.is_empty() {
            join_loans(self.state.loans.entry(root).or_default(), loans);
        }
    }

    // ---- arguments ----

    /// Keeps the references in an argument until the call. The arguments after
    /// `&mut place` can still read the place: the call gets the address, and
    /// changes the place, when all of them have their values. A reference that
    /// was made before is an address already. Only somebody who uses that
    /// reference can still read the place.
    pub(super) fn hold_loans(&mut self, flow: &Flow, operand: &ir::Expr) -> Option<Held> {
        if flow.borrows.is_empty() {
            return None;
        }
        let root = self.new_root(
            (6, operand.node.0),
            "<borrow>",
            "()".to_string(),
            RootKind::Temporary,
            Places::new(),
        );
        let mutable = flow.borrows.values().any(|loan| loan.mutable);
        let (place, is_new) = match &operand.kind {
            ir::ExprKind::Borrow { expr, .. } => (self.place_of(expr), true),
            _ => (self.place_of(operand), false),
        };
        let through = place.filter(|place| !is_new || place.is_behind_reference());
        let is_reserved = is_new && through.is_none();
        if let Some(place) = through {
            self.passed_on.insert(root, place.root);
        }
        let lend = |(lent, loan): (&Place, &Loan)| {
            let mutable = loan.mutable && !is_reserved;
            let loan = Loan {
                mutable,
                is_operand: is_new,
                ..*loan
            };
            (lent.clone(), loan)
        };
        self.state
            .loans
            .insert(root, flow.borrows.iter().map(lend).collect());
        Some(Held {
            root,
            mutable,
            span: operand.span,
        })
    }

    /// The call at `span` runs with these references.
    pub(super) fn use_held(&mut self, held: Vec<Held>, span: Span) {
        for (index, second) in held.iter().enumerate() {
            let first = held[..index].iter().find(|first| {
                (first.mutable || second.mutable) && self.shares_place(first.root, second.root)
            });
            if first.is_none() || self.state.unreachable {
                continue;
            }
            let how = if second.mutable {
                Access::BorrowMut
            } else {
                Access::Borrow
            };
            let first = first.map(|first| first.root).and_then(|root| {
                let (lent, loan) = self.state.loans.get(&root)?.iter().next()?;
                Some((self.describe(lent), *loan))
            });
            let named = self.state.loans.get(&second.root);
            let named = named.and_then(|loans| loans.keys().next()).cloned();
            let broken = Broken {
                how,
                span: second.span,
                place: named.map(|named| self.describe(&named)).unwrap_or_default(),
                lent: first,
                reason: None,
                in_storage: false,
                is_reported: false,
            };
            self.report_broken(&broken, Some(span));
            self.state.broken.remove(&second.root);
        }
        for held in &held {
            if self.use_loans(held.root, span) && held.mutable {
                // The call can replace any part of the value.
                let lent = self.state.loans.get(&held.root).into_iter().flatten();
                let lent: Vec<Place> = lent.map(|(lent, _)| lent.clone()).collect();
                for place in &lent {
                    self.lose_names(place, span);
                }
                self.replaced
                    .extend(lent.into_iter().map(|lent| (lent, span)));
            }
        }
        for held in held {
            self.state.loans.remove(&held.root);
            self.state.broken.remove(&held.root);
            self.passed_on.remove(&held.root);
        }
    }

    /// An argument whose value stays in a place that the call changes through a
    /// `RefMut`. Numbers and other plain values are copied.
    pub(super) fn refuse_overlap(&mut self, held: &[Held], operands: &[&ir::Expr]) {
        // An argument that moves out of the place is reported already.
        let is_usable = |held: &&Held| {
            let broken = self.state.broken.get(&held.root);
            broken.is_none_or(|broken| matches!(broken.how, Access::Move(Some(_))))
        };
        let changing = held.iter().filter(|held| held.mutable).filter(is_usable);
        let changing: Vec<(Span, Loans)> = changing
            .filter_map(|held| Some((held.span, self.state.loans.get(&held.root)?.clone())))
            .collect();
        if changing.is_empty() {
            return;
        }
        for operand in operands {
            let mut stays = Vec::new();
            self.places_of_value(operand, &mut stays);
            let found = stays.iter().find_map(|(place, span)| {
                let (reached, _) = self.reached(place);
                changing.iter().find_map(|(changed_at, loans)| {
                    let mut lent = loans.keys();
                    let lent = lent.find(|lent| reached.iter().any(|at| at.overlaps(lent)))?;
                    Some((
                        self.describe(place),
                        *span,
                        *changed_at,
                        self.describe(lent),
                    ))
                })
            });
            let Some((name, span, changed_at, lent)) = found else {
                continue;
            };
            let message =
                format!("argument '{name}' overlaps with a `RefMut` argument of the same call");
            let help = format!("read the value before the call: `let value = {name};`");
            let file = self.info.file.clone();
            let diagnostic = self.error("E1333", message, span, help);
            let label = format!("the call can change '{lent}' through this reference");
            Self::note(diagnostic, &file, changed_at, label);
        }
    }

    /// Notes the arguments, all of them in `staying`, whose owner is in a place that the
    /// same call can change. See [`super::Ownership::overlaps`].
    pub(super) fn note_overlaps(
        &mut self,
        callee: &Callee,
        held: &[Held],
        operands: &[&ir::Expr],
        flows: &[Flow],
        staying: impl Iterator<Item = usize>,
    ) {
        let mut changing = BTreeSet::new();
        for held in held.iter().filter(|held| held.mutable) {
            let lent = self.state.loans.get(&held.root).into_iter().flatten();
            changing.extend(lent.map(|(place, _)| place.clone()));
        }
        if let (true, Some(flow)) = (callee.mutable_receiver, flows.first()) {
            let places = flow.places.keys().cloned();
            for place in places.chain(self.place_of(operands[0])) {
                changing.extend(self.reached(&place).0);
            }
        }
        if changing.is_empty() {
            return;
        }
        for index in staying {
            let is_receiver = index == 0 && callee.mutable_receiver;
            if is_receiver || !self.holds(&self.expr_type(operands[index])).any() {
                continue;
            }
            let mut open: Vec<Place> = flows[index].places.keys().cloned().collect();
            let mut seen = BTreeSet::new();
            while let Some(place) = open.pop() {
                if !seen.insert(place.clone()) {
                    continue;
                }
                open.extend(self.reached(&place).0);
                let owners = self.views_of(&place).into_iter();
                open.extend(owners.filter_map(|(owner, _)| match owner {
                    Owner::Place(place) => Some(place),
                    Owner::Closure | Owner::Stored | Owner::Other(_) => None,
                }));
            }
            let is_changed = |place: &Place| changing.iter().any(|other| place.overlaps(other));
            if seen.iter().any(is_changed) {
                self.overlaps.insert(operands[index].node);
            }
        }
    }

    /// The places that the value of `expr` can be in, when it is not plain.
    fn places_of_value(&self, expr: &ir::Expr, out: &mut Vec<(Place, Span)>) {
        let mut tail = |block: &ir::Block| {
            if let Some(tail) = &block.tail {
                self.places_of_value(tail, out);
            }
        };
        match &expr.kind {
            ir::ExprKind::If {
                then_block,
                else_block,
                ..
            } => {
                tail(then_block);
                tail(else_block);
            }
            ir::ExprKind::Block { block } | ir::ExprKind::UnsafeBlock { block } => tail(block),
            ir::ExprKind::Match { arms, .. } => {
                for arm in arms {
                    self.places_of_value(&arm.body, out);
                }
            }
            _ => {
                let ty = self.expr_type(expr);
                // The type checker leaves out the types of plain expressions.
                let is_plain = ty.is_empty() || self.analysis.is_plain(&ty, &mut Vec::new());
                let is_copied =
                    (is_plain && !self.holds(&ty).any()) || self.analysis.is_reference(&ty);
                if let Some(place) = self.place_of(expr).filter(|_| !is_copied) {
                    out.push((place, expr.span));
                }
            }
        }
    }

    fn shares_place(&self, first: RootId, second: RootId) -> bool {
        let places = |root| self.state.loans.get(&root).into_iter().flatten();
        places(first).any(|(first, _)| places(second).any(|(second, _)| first.overlaps(second)))
    }

    // ---- diagnostics ----

    /// The binding `root` is used at `span`: reports what broke it. Returns
    /// whether it can be used. What the program does with a broken reference
    /// says nothing about the others.
    pub(super) fn use_loans(&mut self, root: RootId, span: Span) -> bool {
        if self.state.unreachable {
            return true;
        }
        let Some(broken) = self.state.broken.get(&root).cloned() else {
            return !self.refers_to_lost_name(root, span);
        };
        if let Access::Move(Some(params)) = &broken.how {
            self.copies_type_params(params, broken.span);
            return false;
        }
        // Without this the function gets no second look, which reports.
        self.has_error = true;
        if self.report && !broken.is_reported {
            let broken = self.state.broken.get_mut(&root).expect("found before");
            broken.is_reported = true;
            let broken = broken.clone();
            self.report_broken(&broken, Some(span));
        }
        false
    }

    /// Whether `root` has a loan of a name whose value went away with its owner, as in
    /// `let x = v[0]; let r = &x; v[0] = other; use(*r);`. Nothing happened to `x` itself
    /// there, so the loan is not broken. Reports the use at `span`.
    fn refers_to_lost_name(&mut self, root: RootId, span: Span) -> bool {
        let lent = self.state.loans.get(&root).into_iter().flatten();
        let found = lent.map(|(lent, _)| lent).find_map(|lent| {
            let mut moved = self.state.moved.iter();
            let (moved, why) = moved.find(|(moved, why)| {
                matches!(why.how, MovedHow::OwnerGone(..) | MovedHow::MapChanged(_))
                    && moved.overlaps(lent)
            })?;
            Some((lent.clone(), moved.clone(), why.clone()))
        });
        let Some((lent, moved, why)) = found else {
            return false;
        };
        if let Some(params) = &why.only_if {
            self.copies_type_params(params, span);
            return true;
        }
        self.report_use_after_move(&lent, &lent, &moved, &why, span);
        if self.report {
            // One error for one name is enough.
            self.state.moved.remove(&moved);
        }
        true
    }

    fn report_broken(&mut self, broken: &Broken, used: Option<Span>) {
        let name = &broken.place;
        let lent = broken.lent.as_ref().map(|(lent, _)| lent.as_str());
        let lent = lent.unwrap_or("the value");
        let last_use = "a borrow ends with the last use of its reference";
        let (code, message, label, borrow, help) = match &broken.how {
            Access::BorrowMut => (
                "E1263",
                format!("cannot take mutable borrow of '{name}' because it is already borrowed"),
                "new mutable borrow".to_string(),
                format!("conflicting borrow of '{lent}' starts here"),
                format!("{last_use}: use it before the new borrow, or take the new borrow first"),
            ),
            Access::Borrow => (
                "E1264",
                format!("cannot take immutable borrow of '{name}' while a mutable borrow is active"),
                "new immutable borrow".to_string(),
                format!("active mutable borrow of '{lent}' starts here"),
                format!("{last_use}: use the `RefMut` for the last time before this borrow"),
            ),
            Access::Read => (
                "E1264",
                format!("cannot use '{name}' while a mutable borrow is active"),
                format!("'{name}' is read here"),
                format!("active mutable borrow of '{lent}' starts here"),
                format!("{last_use}: use the `RefMut` for the last time before this, or read the value through it"),
            ),
            Access::Assign => (
                "E1265",
                format!("cannot assign to '{name}' while it is actively borrowed"),
                "assignment while borrowed".to_string(),
                format!("active borrow of '{lent}' starts here"),
                format!("{last_use}: use it before the assignment, or borrow again after it"),
            ),
            Access::Move(_) => (
                "E1278",
                format!("cannot move '{name}' while it is borrowed as '{lent}'"),
                broken.reason.clone().unwrap_or_default(),
                "active borrow starts here".to_string(),
                "end the borrow before moving this value".to_string(),
            ),
            Access::End => (
                "E1334",
                format!("'{name}' goes out of scope while a reference to it is still in use"),
                String::new(),
                String::new(),
                format!("declare '{name}' before the reference, or use the value: a copy of it does not depend on '{name}'"),
            ),
            Access::Await => (
                "E1332",
                "a reference cannot be held across `await`".to_string(),
                "the reference is still in use after this `await`".to_string(),
                format!("the borrow of '{lent}' starts here"),
                "borrow again after the `await`, or read the value before it: `let value = *name`".to_string(),
            ),
        };
        let are_elements = shares_vector(name, lent) && !matches!(broken.how, Access::Move(_));
        let help = if broken.in_storage {
            "a change in a `Box` or in a `Vec` can copy all that is in there, so it concerns every reference into it: use the reference before the change".to_string()
        } else if are_elements {
            "all elements of a `Vec` count as one place, because the compiler does not know the indexes: use one reference after the other, or read the values first".to_string()
        } else {
            help
        };
        let is_end = broken.how == Access::End;
        let loan = broken.lent.as_ref().map(|(_, loan)| loan.span);
        let primary = loan.filter(|_| is_end).unwrap_or(broken.span);
        let is_next_turn = used.is_some_and(|used| used.start <= broken.span.start)
            && used.is_some_and(|used| used.end <= broken.span.start)
            && !self.loops.is_empty();
        let file = self.info.file.clone();
        let mut diagnostic = self.error(code, message, primary, help);
        if let Some(primary) = diagnostic
            .as_mut()
            .and_then(|found| found.spans.first_mut())
        {
            primary.label = Some(shown_string(label)).filter(|label| !label.is_empty());
        }
        let ended = match used {
            Some(_) => format!("'{name}' goes out of scope here"),
            None => format!("the reference leaves the scope of '{name}' here"),
        };
        if is_end {
            Self::note(diagnostic.as_deref_mut(), &file, broken.span, ended);
        } else if let Some(loan) = loan {
            Self::note(diagnostic.as_deref_mut(), &file, loan, borrow);
        }
        if let Some(used) = used {
            let is_call = used.start <= broken.span.start && broken.span.end <= used.end;
            let label = if is_call {
                "this call uses the reference"
            } else if is_next_turn {
                "the reference is used here, in the next iteration of the loop"
            } else {
                "the reference is used here"
            };
            Self::note(diagnostic, &file, used, label.to_string());
        }
    }
}
