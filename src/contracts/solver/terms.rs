//! The formulas that the solver gets, and its answers.
//!
//! Each part of a formula has a name, so that a value that a program uses twice
//! is written once. Integers are mathematical integers here: the walk adds the
//! limits of their types.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use crate::ast::{BinOp, IntPatternValue as ExactInt};
use crate::condition_ranges::Range;
use crate::const_eval::IntKind;

/// Settings that make an answer the same in each run and on each machine. The
/// solver counts its steps instead of the time.
const SETTINGS: &str = "(set-option :rlimit 2000000)
(set-option :smt.random_seed 0)
(set-option :sat.random_seed 0)
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sort {
    Int,
    Bool,
}

/// A value in a formula.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Term {
    Int(ExactInt),
    Bool(bool),
    Name(usize),
}

/// The values that a free name can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Domain {
    Bool,
    Int(IntKind),
    /// The number of a variant of an enum with so many variants.
    Variant(usize),
}

/// A value of the program that the walk knows nothing about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Unknown {
    /// The reason for a reader: "the solver does not know the value of `x`".
    pub(super) why: String,
}

struct Name {
    sort: Sort,
    kind: NameKind,
}

enum NameKind {
    /// An argument of the function, or an unknown value.
    Free {
        domain: Domain,
        /// Other values are not possible. Empty when the domain says everything.
        ranges: Vec<Range>,
        unknown: Option<Unknown>,
    },
    Defined(Operation),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Operation {
    operator: &'static str,
    args: Vec<Term>,
}

/// All names of the formulas about one function.
#[derive(Default)]
pub(super) struct Terms {
    names: Vec<Name>,
    definitions: HashMap<Operation, usize>,
    /// The names of the values in quantifiers, by how many quantifiers are around
    /// them. So two quantifiers with the same text are the same formula.
    in_quantifiers: BTreeMap<(usize, bool, u8), usize>,
}

/// A formula for each value of its first argument.
const FOR_ALL: &str = "forall";

impl Terms {
    /// An argument, or a value that the walk does not know.
    pub(super) fn free(&mut self, domain: Domain, unknown: Option<Unknown>) -> Term {
        self.free_in(domain, Vec::new(), unknown)
    }

    /// The same for a value that is in one of `ranges`.
    pub(super) fn free_in(
        &mut self,
        domain: Domain,
        ranges: Vec<Range>,
        unknown: Option<Unknown>,
    ) -> Term {
        let sort = match domain {
            Domain::Bool => Sort::Bool,
            Domain::Int(_) | Domain::Variant(_) => Sort::Int,
        };
        let kind = NameKind::Free {
            domain,
            ranges,
            unknown,
        };
        self.names.push(Name { sort, kind });
        Term::Name(self.names.len() - 1)
    }

    fn define(&mut self, sort: Sort, operator: &'static str, args: &[Term]) -> Term {
        let args = args.to_vec();
        let operation = Operation { operator, args };
        if let Some(name) = self.definitions.get(&operation) {
            return Term::Name(*name);
        }
        let name = self.names.len();
        self.definitions.insert(operation.clone(), name);
        let kind = NameKind::Defined(operation);
        self.names.push(Name { sort, kind });
        Term::Name(name)
    }

    /// The arguments of `term` when it is defined with `operator`.
    fn args_of(&self, term: Term, operator: &str) -> Option<&[Term]> {
        let Term::Name(name) = term else {
            return None;
        };
        match &self.names[name].kind {
            NameKind::Defined(it) if it.operator == operator => Some(&it.args),
            _ => None,
        }
    }

    pub(super) fn not(&mut self, term: Term) -> Term {
        match term {
            Term::Bool(value) => Term::Bool(!value),
            _ => match self.args_of(term, "not") {
                Some(args) => args[0],
                None => self.define(Sort::Bool, "not", &[term]),
            },
        }
    }

    pub(super) fn and(&mut self, a: Term, b: Term) -> Term {
        match (a, b) {
            (Term::Bool(false), _) | (_, Term::Bool(false)) => Term::Bool(false),
            (Term::Bool(true), other) | (other, Term::Bool(true)) => other,
            _ if a == b => a,
            _ => self.define(Sort::Bool, "and", &[a, b]),
        }
    }

    pub(super) fn or(&mut self, a: Term, b: Term) -> Term {
        match (a, b) {
            (Term::Bool(true), _) | (_, Term::Bool(true)) => Term::Bool(true),
            (Term::Bool(false), other) | (other, Term::Bool(false)) => other,
            _ if a == b => a,
            _ => match self.both_ways(a, b) {
                Some(before) => before,
                None => self.define(Sort::Bool, "or", &[a, b]),
            },
        }
    }

    /// The `p` in `p && c || p && !c`: the ways of an `if` meet again.
    fn both_ways(&mut self, a: Term, b: Term) -> Option<Term> {
        if self.not(a) == b {
            return Some(Term::Bool(true));
        }
        let (first, second) = (self.args_of(a, "and")?, self.args_of(b, "and")?);
        let (before, cond, other) = (first[0], first[1], second[1]);
        (before == second[0] && self.not(cond) == other).then_some(before)
    }

    /// `then` when `cond` is true, else `other`.
    pub(super) fn choose(&mut self, cond: Term, then: Term, other: Term) -> Term {
        match (cond, then, other) {
            (Term::Bool(true), ..) => then,
            (Term::Bool(false), ..) => other,
            _ if then == other => then,
            (_, Term::Bool(true), _) => self.or(cond, other),
            (_, _, Term::Bool(false)) => self.and(cond, then),
            (_, Term::Bool(false), _) => {
                let opposite = self.not(cond);
                self.and(opposite, other)
            }
            (_, _, Term::Bool(true)) => {
                let opposite = self.not(cond);
                self.or(opposite, then)
            }
            _ => {
                let sort = self.sort(then);
                self.define(sort, "ite", &[cond, then, other])
            }
        }
    }

    fn sort(&self, term: Term) -> Sort {
        match term {
            Term::Int(_) => Sort::Int,
            Term::Bool(_) => Sort::Bool,
            Term::Name(name) => self.names[name].sort,
        }
    }

    pub(super) fn equal(&mut self, a: Term, b: Term) -> Term {
        match (a, b) {
            _ if a == b => Term::Bool(true),
            (Term::Int(_), Term::Int(_)) | (Term::Bool(_), Term::Bool(_)) => Term::Bool(false),
            _ => self.define(Sort::Bool, "=", &[a, b]),
        }
    }

    /// `a op b` for two integers and the comparison `op`.
    pub(super) fn compare(&mut self, op: BinOp, a: Term, b: Term) -> Term {
        let equal = self.equal(a, b);
        match op {
            BinOp::Eq => return equal,
            BinOp::Ne => return self.not(equal),
            _ => {}
        }
        if let (Term::Int(a), Term::Int(b)) = (a, b) {
            return Term::Bool(ordered(op, a.cmp(&b)));
        }
        if a == b {
            return Term::Bool(ordered(op, Ordering::Equal));
        }
        self.define(Sort::Bool, crate::const_eval::binary_op_symbol(op), &[a, b])
    }

    /// `a op b` for `+`, `-`, `*`, `/` and `%`, without limits. `b` is not zero in
    /// a division.
    pub(super) fn arithmetic(&mut self, op: BinOp, a: Term, b: Term) -> Term {
        if let (Term::Int(a), Term::Int(b)) = (a, b) {
            if let Some(result) = a.checked_op(op, b) {
                return Term::Int(result);
            }
        }
        let operator = match op {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "div",
            _ => "mod",
        };
        if !matches!(op, BinOp::Div | BinOp::Mod) {
            return self.define(Sort::Int, operator, &[a, b]);
        }
        // The `div` and `mod` of the solver never leave a negative rest. A
        // program rounds to zero, and the rest has the sign of the left side.
        let zero = Term::Int(ExactInt::from(0u128));
        let is_positive = self.compare(BinOp::Ge, a, zero);
        let of_positive = self.define(Sort::Int, operator, &[a, b]);
        let opposite = self.arithmetic(BinOp::Sub, zero, a);
        let of_opposite = self.define(Sort::Int, operator, &[opposite, b]);
        let of_negative = self.arithmetic(BinOp::Sub, zero, of_opposite);
        self.choose(is_positive, of_positive, of_negative)
    }

    /// Whether the integer `term` fits `kind`.
    pub(super) fn fits(&mut self, term: Term, kind: IntKind) -> Term {
        let (min, max) = kind.limits();
        let lower = self.compare(BinOp::Le, Term::Int(min), term);
        let upper = self.compare(BinOp::Le, term, Term::Int(max));
        self.and(lower, upper)
    }

    /// The value of a quantifier with `depth` other ones around it.
    pub(super) fn in_quantifier(&mut self, depth: usize, kind: IntKind) -> Term {
        let key = (depth, kind.signed, kind.bits);
        if let Some(name) = self.in_quantifiers.get(&key) {
            return Term::Name(*name);
        }
        let term = self.free(Domain::Int(kind), None);
        self.in_quantifiers.insert(key, self.names.len() - 1);
        term
    }

    /// Whether `body` is true for each `value` of a quantifier.
    pub(super) fn for_all(&mut self, value: Term, body: Term) -> Term {
        match body {
            Term::Name(_) => self.define(Sort::Bool, FOR_ALL, &[value, body]),
            _ => body,
        }
    }

    /// How many names there are.
    pub(super) fn count(&self) -> usize {
        self.names.len()
    }

    /// Whether `terms` are about a free name that is newer than the first `count` ones
    /// and no value of a quantifier.
    pub(super) fn has_free_since(&self, count: usize, terms: &[Term]) -> bool {
        let mut names = self.names_in(terms).into_iter();
        names.any(|name| {
            let is_free = matches!(self.names[name].kind, NameKind::Free { .. });
            let mut values = self.in_quantifiers.values();
            name >= count && is_free && !values.any(|value| *value == name)
        })
    }

    /// For each of `names` the values of quantifiers that it is about, without those
    /// that it binds itself.
    fn parameters(&self, names: &[usize]) -> BTreeMap<usize, BTreeSet<usize>> {
        let values = self.in_quantifiers.values().copied();
        let values = values.collect::<BTreeSet<_>>();
        let mut parameters = BTreeMap::<usize, BTreeSet<usize>>::new();
        // A definition comes after the names in it.
        for name in names {
            let mut own = BTreeSet::new();
            match &self.names[*name].kind {
                NameKind::Free { .. } => own.extend(values.get(name)),
                NameKind::Defined(Operation { operator, args }) => {
                    for arg in args {
                        if let Term::Name(arg) = arg {
                            own.extend(&parameters[arg]);
                        }
                    }
                    if let (&FOR_ALL, Some(Term::Name(bound))) = (operator, args.first()) {
                        own.remove(bound);
                    }
                }
            }
            parameters.insert(*name, own);
        }
        parameters
    }

    /// The names that `terms` are about.
    fn names_in(&self, terms: &[Term]) -> BTreeSet<usize> {
        let mut names = BTreeSet::new();
        let mut open = terms.to_vec();
        while let Some(term) = open.pop() {
            let Term::Name(name) = term else {
                continue;
            };
            if names.insert(name) {
                if let NameKind::Defined(operation) = &self.names[name].kind {
                    open.extend(&operation.args);
                }
            }
        }
        names
    }

    /// The unknown values that `term` is about, in the order of the program.
    pub(super) fn unknowns_in(&self, term: Term) -> impl Iterator<Item = &Unknown> {
        let names = self.names_in(&[term]).into_iter();
        names.filter_map(|name| match &self.names[name].kind {
            NameKind::Free { unknown, .. } => unknown.as_ref(),
            NameKind::Defined(_) => None,
        })
    }

    /// Whether the value of `term` is the same for all values of the unknown names
    /// in it. The other names decide this too: `x < 0 && unknown` is false for a
    /// positive `x`.
    pub(super) fn is_known(&mut self, term: Term) -> Term {
        let mut known = HashMap::<usize, Term>::new();
        // A definition comes after the names in it.
        for name in self.names_in(&[term]) {
            let is_known = match &self.names[name].kind {
                NameKind::Free { unknown, .. } => Term::Bool(unknown.is_none()),
                NameKind::Defined(operation) => {
                    let Operation { operator, args } = operation.clone();
                    let parts = args.iter().map(|arg| match arg {
                        Term::Name(name) => known[name],
                        _ => Term::Bool(true),
                    });
                    let parts = parts.collect::<Vec<_>>();
                    self.is_known_operation(operator, &args, &parts)
                }
            };
            known.insert(name, is_known);
        }
        match term {
            Term::Name(name) => known[&name],
            _ => Term::Bool(true),
        }
    }

    /// [`Self::is_known`] for `(operator args..)`, with the answers for `args`.
    fn is_known_operation(&mut self, operator: &str, args: &[Term], known: &[Term]) -> Term {
        let all = |terms: &mut Self| {
            let parts = known.iter().copied();
            parts.fold(Term::Bool(true), |all, part| terms.and(all, part))
        };
        match operator {
            "and" | "or" => {
                let mut result = all(self);
                for (arg, known) in args.iter().zip(known) {
                    // One side can decide alone.
                    let decides = match operator {
                        "and" => self.not(*arg),
                        _ => *arg,
                    };
                    let alone = self.and(*known, decides);
                    result = self.or(result, alone);
                }
                result
            }
            "ite" => {
                let chosen = self.choose(args[0], known[1], known[2]);
                self.and(known[0], chosen)
            }
            // The answer for the body can be about the value in the quantifier.
            FOR_ALL => Term::Bool(self.unknowns_in(args[1]).next().is_none()),
            _ => all(self),
        }
    }

    /// Asks whether all `facts` can be true together. `limit` keeps each free
    /// integer of the program between `-limit` and `limit`.
    pub(super) fn query(&self, facts: &[Term], limit: Option<u32>) -> Query {
        // The numbers of the names depend only on this question, so a change
        // elsewhere in the function does not change the text.
        let names = self.names_in(facts).into_iter().collect::<Vec<_>>();
        let numbers = names.iter().enumerate();
        let numbers = numbers.map(|(number, name)| (*name, number));
        let numbers = numbers.collect::<BTreeMap<_, _>>();
        let parameters = self.parameters(&names);
        let written = |term| match term {
            Term::Int(value) => integer(value),
            Term::Bool(value) => value.to_string(),
            Term::Name(name) => {
                let number = numbers[&name];
                let is_defined = matches!(self.names[name].kind, NameKind::Defined(_));
                let values = parameters[&name].iter().map(|value| numbers[value]);
                let values = values.map(|value| format!(" v{value}")).collect::<String>();
                match values.is_empty() || !is_defined {
                    true => format!("v{number}"),
                    false => format!("(v{number}{values})"),
                }
            }
        };
        let mut text = SETTINGS.to_string();
        let mut free = Vec::new();
        for name in names {
            let number = numbers[&name];
            match &self.names[name].kind {
                NameKind::Free { domain, ranges, .. } => {
                    free.push(name);
                    let (min, max) = match domain {
                        Domain::Bool => {
                            writeln!(text, "(declare-const v{number} Bool)").expect("text");
                            continue;
                        }
                        Domain::Int(kind) => kind.limits(),
                        Domain::Variant(count) => {
                            let last = count.saturating_sub(1) as u128;
                            (ExactInt::from(0u128), ExactInt::from(last))
                        }
                    };
                    let (min, max) = (integer(min), integer(max));
                    writeln!(text, "(declare-const v{number} Int)").expect("text");
                    writeln!(text, "(assert (<= {min} v{number} {max}))").expect("text");
                    let ranges = ranges.iter().map(|(low, high)| {
                        format!(" (<= {} v{number} {})", integer(*low), integer(*high))
                    });
                    let ranges = ranges.collect::<String>();
                    if !ranges.is_empty() {
                        writeln!(text, "(assert (or{ranges}))").expect("text");
                    }
                    if let (Domain::Int(_), Some(limit)) = (domain, limit) {
                        writeln!(text, "(assert (<= (- {limit}) v{number} {limit}))")
                            .expect("text");
                    }
                }
                NameKind::Defined(Operation { operator, args }) => {
                    let sort = match self.names[name].sort {
                        Sort::Int => "Int",
                        Sort::Bool => "Bool",
                    };
                    let mut args = args.iter().map(|arg| written(*arg)).collect::<Vec<_>>();
                    if *operator == FOR_ALL {
                        args[0] = format!("(({} Int))", args[0]);
                    }
                    let args = args.join(" ");
                    // A definition about the value of a quantifier is a function of it.
                    let parameters = parameters[&name].iter();
                    let parameters = parameters.map(|value| format!("(v{} Int)", numbers[value]));
                    let parameters = parameters.collect::<Vec<_>>().join(" ");
                    writeln!(
                        text,
                        "(define-fun v{number} ({parameters}) {sort} ({operator} {args}))"
                    )
                    .expect("text");
                }
            }
        }
        for fact in facts {
            writeln!(text, "(assert {})", written(*fact)).expect("text");
        }
        text.push_str("(check-sat)\n");
        if !free.is_empty() {
            let names = free.iter().map(|name| format!("v{}", numbers[name]));
            let names = names.collect::<Vec<_>>().join(" ");
            writeln!(text, "(get-value ({names}))").expect("text");
        }
        Query { text, free }
    }
}

fn ordered(op: BinOp, ordering: Ordering) -> bool {
    match op {
        BinOp::Lt => ordering.is_lt(),
        BinOp::Le => ordering.is_le(),
        BinOp::Gt => ordering.is_gt(),
        _ => ordering.is_ge(),
    }
}

/// An integer in the text for the solver, which has no negative literals.
fn integer(value: ExactInt) -> String {
    match value.is_negative() {
        true => format!("(- {})", value.magnitude()),
        false => value.magnitude().to_string(),
    }
}

/// A question for the solver.
pub(super) struct Query {
    pub(super) text: String,
    /// The names whose values the answer has.
    free: Vec<usize>,
}

/// What the solver says about the facts of a question.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    /// They are never true together.
    Never,
    /// They are true with these values of the free names. A name that is missing
    /// has no part in them.
    Example(Example),
    /// The solver gave up.
    Unknown,
}

/// Values for the free names of a function.
pub(super) type Example = BTreeMap<usize, Term>;

impl Query {
    /// Reads what the solver wrote. `None` when it is not an answer.
    pub(super) fn read_answer(&self, output: &str) -> Option<Answer> {
        let (verdict, values) = output.split_once('\n').unwrap_or((output, ""));
        match verdict.trim() {
            "unsat" => Some(Answer::Never),
            "unknown" => Some(Answer::Unknown),
            "sat" if self.free.is_empty() => Some(Answer::Example(Example::new())),
            "sat" => {
                let values = read_values(values)?;
                let is_complete = values.len() == self.free.len();
                let values = self.free.iter().copied().zip(values);
                is_complete.then(|| Answer::Example(values.collect()))
            }
            _ => None,
        }
    }
}

/// The values in `((v0 (- 5)) (v3 true))`, in this order.
fn read_values(text: &str) -> Option<Vec<Term>> {
    let text = text.replace(['(', ')'], " ");
    let mut words = text.split_whitespace();
    let mut values = Vec::new();
    while let Some(name) = words.next() {
        name.strip_prefix('v')?;
        let integer = |is_negative, word: &str| {
            let magnitude = word.parse::<u128>().ok()?;
            Some(Term::Int(ExactInt::new(is_negative, magnitude)))
        };
        values.push(match words.next()? {
            "true" => Term::Bool(true),
            "false" => Term::Bool(false),
            "-" => integer(true, words.next()?)?,
            word => integer(false, word)?,
        });
    }
    Some(values)
}
