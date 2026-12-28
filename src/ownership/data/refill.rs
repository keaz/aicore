//! Values that a statement uses up and replaces: `v[i] = change(v[i], x);` and
//! `*r = change(*r);`.
//!
//! Nothing takes a value out of an element or from behind a reference, because
//! the `Vec` or the caller still has it. A statement that gives the same place a
//! new value is different: the old one can go into the new one. Without this,
//! `change` gets a second owner of the value and copies all of it.
//!
//! [`Lowering::refill_of`] describes the place that an assignment fills.
//! [`Lowering::find_refilled`] then walks the steps of the new value backwards.
//! A kept value from the same place moves out when nothing reads the place
//! between there and the end of the statement, and when no way leaves the
//! statement before the place has its new value. The place is empty in that
//! time, which only a panic can show.
//!
//! The generated code compares the indexes of the two places once more before it
//! takes an element (`gen_refilled` in `src/codegen/generator_refill.rs`).

use super::*;

/// The place that an assignment fills with a new value.
#[derive(Debug, Clone)]
pub(super) struct Refill {
    root: RootId,
    steps: Vec<PlaceStep>,
    /// The same place for [`Step`]s, where each element of a `Vec` stands for
    /// all of them.
    place: Place,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PlaceStep {
    Field(String),
    Element(Index),
}

/// An index that has the same value again as long as nothing in it changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Index {
    Int(u128),
    Constant(String),
    Place(Place),
    /// The length of the `Vec` in this place.
    Len(Place),
    Unary(UnaryOp, Box<Index>),
    Binary(BinOp, Box<[Index; 2]>),
}

impl Index {
    fn reads(&self, changed: &impl Fn(&Place) -> bool) -> bool {
        match self {
            Index::Int(_) | Index::Constant(_) => false,
            Index::Place(place) | Index::Len(place) => changed(place),
            Index::Unary(_, operand) => operand.reads(changed),
            Index::Binary(_, operands) => operands.iter().any(|operand| operand.reads(changed)),
        }
    }
}

/// What came before the steps of an assigned value.
pub(super) struct Before {
    keeps: usize,
    changes: usize,
    new_targets: usize,
}

impl Lowering<'_> {
    /// The place that `root.path = value` fills. `None` for a local and its
    /// fields, where [`Liveness`] sees that nothing reads the old value again,
    /// and for a place whose old value has to stay until the end.
    pub(super) fn refill_of(&self, root: RootId, path: &[ir::PlaceProjection]) -> Option<Refill> {
        let local = &self.locals[root];
        let is_owner = matches!(local.kind, LocalKind::Owned | LocalKind::MutableSelf)
            && local.origins.is_empty();
        if !is_owner && !local.is_reference {
            return None;
        }
        let mut ty = local.ty.clone();
        let mut place = Place::root(root);
        let mut steps = Vec::with_capacity(path.len());
        let mut is_element = false;
        for projection in path {
            // The `drop` method around the place needs all of it.
            if self.data.analysis.has_drop(&ty, &self.generics) {
                return None;
            }
            match projection {
                ir::PlaceProjection::Field { name, .. } => {
                    ty = self.step_type(&ty, name)?;
                    steps.push(PlaceStep::Field(name.clone()));
                    if !is_element {
                        place = place.child(name.clone());
                    }
                }
                ir::PlaceProjection::Index { binding, .. } => {
                    ty = type_args(&self.data.analysis.expand(&ty)).first()?.clone();
                    let index = self.place_indexes.get(binding)?;
                    steps.push(PlaceStep::Element(index.clone()));
                    if !is_element {
                        place = place.child(ELEMENT);
                    }
                    is_element = true;
                }
            }
        }
        (is_element || place.is_behind_reference()).then_some(Refill { root, steps, place })
    }

    /// See [`Index`]. `None` for an index that can be another one next time.
    pub(super) fn index_of(&self, expr: &ir::Expr) -> Option<Index> {
        let place = |expr: &ir::Expr| match ir::vector_around(expr) {
            Some(_) => None,
            None => self.place_of(expr),
        };
        Some(match &expr.kind {
            ir::ExprKind::Int(value, _) => Index::Int(*value),
            ir::ExprKind::Var(name) if self.lookup(name).is_none() => Index::Constant(name.clone()),
            ir::ExprKind::Var(_) | ir::ExprKind::FieldAccess { .. } => Index::Place(place(expr)?),
            ir::ExprKind::Call {
                callee,
                args,
                symbol: Some(symbol),
                ..
            } if self.is_vec_len(*symbol) => {
                // `v.len()` or `vec.vec_len(v)`.
                let vec = match (&callee.kind, args.as_slice()) {
                    (_, [vec]) => vec,
                    (ir::ExprKind::FieldAccess { base, .. }, []) => base,
                    _ => return None,
                };
                Index::Len(place(vec)?)
            }
            ir::ExprKind::Unary { op, expr } => Index::Unary(*op, Box::new(self.index_of(expr)?)),
            ir::ExprKind::Binary { op, lhs, rhs } => {
                Index::Binary(*op, Box::new([self.index_of(lhs)?, self.index_of(rhs)?]))
            }
            _ => return None,
        })
    }

    fn is_vec_len(&self, symbol: ir::SymbolId) -> bool {
        let info = self.data.analysis.functions.get(&symbol);
        info.is_some_and(|info| {
            info.module.as_deref() == Some("std.vec") && info.func.name == "vec_len"
        })
    }

    /// Whether `expr` names the place that the statement around it fills.
    pub(super) fn is_refilled(&self, expr: &ir::Expr) -> bool {
        let Some(refill) = &self.refilling else {
            return false;
        };
        let mut around: Vec<&ir::Expr> = ir::read_steps(expr).collect();
        let is_root = around.pop().is_some_and(|root| {
            matches!(&root.kind, ir::ExprKind::Var(name) if self.lookup(name) == Some(refill.root))
        });
        let is_as_deep = around.len() == refill.steps.len();
        let mut steps = around.into_iter().rev().zip(&refill.steps);
        is_root
            && is_as_deep
            && steps.all(|(expr, step)| match (step, &expr.kind) {
                (PlaceStep::Field(name), ir::ExprKind::FieldAccess { field, .. }) => name == field,
                (PlaceStep::Element(index), _) => ir::element_read(expr)
                    .and_then(|(_, at)| self.index_of(at))
                    .is_some_and(|at| at == *index),
                _ => false,
            })
    }

    pub(super) fn before_assigned(&self) -> Before {
        Before {
            keeps: self.keeps.len(),
            changes: self.changes.len(),
            new_targets: self.new_targets.len(),
        }
    }

    /// Lets the values that `steps`, the ones of the assigned value, keep from
    /// the place of `refill` move out of there if they can.
    pub(super) fn find_refilled(&mut self, refill: &Refill, steps: &[Step], before: Before) {
        let is_changed = |place: &Place| {
            let bases = self.bases(place);
            let mut changes = self.changes[before.changes..].iter();
            changes.any(|changed| bases.iter().any(|base| base.overlaps(changed)))
        };
        let is_same_place = !self.new_targets[before.new_targets..].contains(&refill.root)
            && !refill.steps.iter().any(|step| match step {
                PlaceStep::Field(_) => false,
                PlaceStep::Element(index) => index.reads(&is_changed),
            });
        let taken = if is_same_place {
            let mut walk = RefillWalk::new(self, refill);
            walk.run(steps, false);
            walk.taken
        } else {
            BTreeMap::new()
        };
        for (index, keep) in self.keeps.iter_mut().enumerate().skip(before.keeps) {
            let Some(refilled) = keep.refilled.take() else {
                continue;
            };
            if taken.get(&index) == Some(&true) {
                keep.refused = None;
                keep.is_refilled = true;
                self.borrows
                    .refilled
                    .insert(refilled.node, refilled.after_operands);
            }
        }
    }

    /// Whether the place that the statement fills has to keep its value while
    /// `steps` run.
    pub(super) fn refilled_is_needed_in(&self, steps: &[Step]) -> bool {
        let refill = self.refilling.as_ref();
        refill.is_some_and(|refill| RefillWalk::new(self, refill).run(steps, false))
    }
}

/// Walks the steps of an assigned value backwards.
struct RefillWalk<'w, 'l> {
    lowering: &'w Lowering<'l>,
    /// The names of the place.
    places: Vec<Place>,
    /// Whether anybody can read the place after a `return`.
    outlives_function: bool,
    /// For each open loop: whether the place is needed after it, and in its next
    /// turn.
    loops: BTreeMap<usize, (bool, bool)>,
    /// The values from the place, by their index in `Lowering::keeps`, with
    /// whether they can move out.
    taken: BTreeMap<usize, bool>,
}

impl<'w, 'l> RefillWalk<'w, 'l> {
    fn new(lowering: &'w Lowering<'l>, refill: &Refill) -> Self {
        let local = &lowering.locals[refill.root];
        let places = lowering.read_with(&refill.place).into_iter();
        RefillWalk {
            lowering,
            places: places.map(|(place, _)| place).collect(),
            outlives_function: local.is_reference || local.kind != LocalKind::Owned,
            loops: BTreeMap::new(),
            taken: BTreeMap::new(),
        }
    }

    /// Whether the place has to keep its value before `steps`, when `needed`
    /// tells that for after them.
    fn run(&mut self, steps: &[Step], mut needed: bool) -> bool {
        for step in steps.iter().rev() {
            match step {
                Step::Keep(index) => {
                    if self.lowering.keeps[*index].refilled.is_some() {
                        let can_move = self.taken.entry(*index).or_insert(true);
                        *can_move &= !needed;
                    }
                    needed |= self.reads(step);
                }
                Step::Choice(branches) => {
                    let mut before = false;
                    for branch in branches {
                        before |= self.run(branch, needed);
                    }
                    needed = before;
                }
                Step::Loop(number, body) => {
                    let in_next_turn = needed || body.iter().any(|step| self.reads(step));
                    self.loops.insert(*number, (needed, in_next_turn));
                    needed = self.run(body, in_next_turn) || in_next_turn;
                    self.loops.remove(number);
                }
                // A loop around the statement goes on with the old value.
                Step::Break(number) => {
                    needed = self.loops.get(number).is_none_or(|(after, _)| *after);
                }
                Step::Continue(number) => {
                    needed = self.loops.get(number).is_none_or(|(_, next)| *next);
                }
                Step::Return => needed = self.outlives_function,
                Step::Stop => needed = false,
                step => needed |= self.reads(step),
            }
        }
        needed
    }

    /// Whether `step` or a step inside it reads the place.
    fn reads(&self, step: &Step) -> bool {
        match step {
            Step::Read(place, _) | Step::Change(place, _) => self.is_in(place),
            Step::Keep(index) => {
                let mut kept = self.lowering.keeps[*index].places.iter();
                kept.any(|place| self.is_in(place))
            }
            Step::Move(places) => places.iter().any(|place| self.is_in(place)),
            Step::Source(root) => self.is_in(&Place::root(*root)),
            Step::Choice(branches) => branches.iter().flatten().any(|step| self.reads(step)),
            Step::Loop(_, body) => body.iter().any(|step| self.reads(step)),
            // What these put in a place does not need the old value.
            Step::Write(_) | Step::Begin(_) | Step::Elsewhere(..) => false,
            Step::Break(_) | Step::Continue(_) | Step::Return | Step::Stop => false,
        }
    }

    /// Whether a read of `read` can be one of the place.
    fn is_in(&self, read: &Place) -> bool {
        let read = self.lowering.read_with(read);
        read.iter()
            .any(|(read, _)| self.places.iter().any(|place| place.overlaps(read)))
    }
}
