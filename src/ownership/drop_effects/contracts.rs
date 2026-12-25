//! The values that go away in a contract (`E2002`).
//!
//! A contract is pure: it runs at each call, but not when the verifier proves it. So no
//! `drop` method with effects can run in `requires`, `ensures`, the `invariant` of a
//! struct or a loop, and `decreases`. A clause only reads the parameters and `result`,
//! and does not let them go. What goes away is a value that the clause makes itself.
//!
//! A generic function does not know these values, so the error is at the call that
//! decides the type. For a generic struct, that is the place which makes the value.

use super::*;

/// The invariant of a struct.
pub(super) struct Invariant {
    generics: Vec<ir::GenericParam>,
    fields: Vec<(String, ir::TypeId, Span)>,
    /// It names the fields without `self`.
    pub(super) clause: ir::Expr,
    pub(super) file: String,
    pub(super) span: Span,
}

pub(super) fn invariants(
    program: &ir::Program,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
) -> BTreeMap<String, Invariant> {
    let invariants = program
        .items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let ir::Item::Struct(def) = item else {
                return None;
            };
            let mut clause = def.invariant.clone()?;
            let names: Vec<_> = def.fields.iter().map(|field| field.name.clone()).collect();
            ir::resolve_invariant_self(&mut clause, def.shape, &names);
            let module = item_modules.and_then(|modules| modules.get(index)?.as_ref());
            let module = module.or(program.module.as_ref());
            let of_module = module.and_then(|module| module_files?.get(&module.join(".")));
            let fields = def.fields.iter();
            let invariant = Invariant {
                generics: def.generics.clone(),
                fields: fields.map(|it| (it.name.clone(), it.ty, it.span)).collect(),
                clause,
                file: of_module.map_or_else(|| file.to_string(), String::clone),
                span: def.span,
            };
            Some((def.name.clone(), invariant))
        });
    invariants.collect()
}

impl TypesWithDrops<'_> {
    /// Whether the invariant can make a value with such a `drop` method.
    pub(super) fn are_in_clause(&self, invariant: &Invariant) -> bool {
        let mut found = !invariant.generics.is_empty();
        visit_expr(&invariant.clause, &mut |expr| {
            let checked = self.search.analysis.checked;
            let ty = checked.expr_types.get(&expr.node);
            found = found || ty.is_some_and(|ty| self.is_named_in(ty));
        });
        found
    }
}

impl<'a> Search<'a> {
    /// The functions that the clause calls.
    pub(super) fn callees_in(&self, clause: &ir::Expr) -> Vec<ir::SymbolId> {
        let mut found = Vec::new();
        visit_expr(clause, &mut |expr| {
            found.extend(self.analysis.reached_by(expr))
        });
        found
    }

    pub(super) fn walk_invariant(&self, invariant: &Invariant) -> Walked {
        let mut walker = DropWalker::new(self, &invariant.generics, &invariant.file);
        let fields = invariant.fields.iter();
        let fields = fields.map(|(name, ty, span)| (name.as_str(), *ty, *span));
        walker.run_clause(&invariant.clause, fields);
        walker.found
    }

    /// Whether there is something new.
    pub(super) fn solve_invariants(&mut self) -> bool {
        let generic = self.invariants.iter();
        let generic = generic.filter(|(_, it)| !it.generics.is_empty());
        let found: Vec<_> = generic
            .map(|(name, it)| (name.clone(), self.walk_invariant(it).contract_ends))
            .collect();
        let mut is_new = false;
        for (name, ends) in found {
            is_new |= self.invariant_ends.entry(name).or_default().join(&ends);
        }
        is_new
    }
}

impl<'s, 'a> DropWalker<'s, 'a> {
    /// The clauses of the function, and the ones that a method has from its trait.
    pub(super) fn run_contract(&mut self, info: &FnInfo) {
        let func = info.func;
        let search = self.search;
        let inherited = search.program.inherited_contracts.get(&func.symbol);
        let of_trait = inherited.and_then(|it| self.analysis.functions.get(&it.of?));
        let file_of_trait = of_trait.map(|it| it.file.as_str());
        let from_trait = inherited.map_or((false, 0), |it| (it.has_requires, it.ensures_count));
        let own_file = self.file;
        let requires = func.requires.iter().map(|it| (it, from_trait.0, None));
        let ensures = func.ensures_clauses().into_iter().enumerate();
        let ensures = ensures.map(|(index, it)| (it, index < from_trait.1, Some(func.ret_type)));
        for (clause, is_from_trait, ret) in requires.chain(ensures) {
            self.file = file_of_trait.filter(|_| is_from_trait).unwrap_or(own_file);
            let params = func.params.iter();
            let params = params.map(|param| (param.name.as_str(), param.ty, param.span));
            let result = ret.map(|ty| ("result", ty, clause.span));
            self.run_clause(clause, params.chain(result));
        }
        self.file = own_file;
    }

    /// `names` belong to the code around the clause.
    fn run_clause<'n>(
        &mut self,
        clause: &ir::Expr,
        names: impl Iterator<Item = (&'n str, ir::TypeId, Span)>,
    ) {
        self.state = Owned::default();
        self.scopes.push(DropScope::default());
        for (name, ty, span) in names {
            self.bind(name, self.analysis.type_of_id(ty), span);
        }
        self.with_contract(true, |it| it.look_at(clause));
        self.scopes.pop();
    }

    pub(super) fn with_contract<T>(
        &mut self,
        in_contract: bool,
        walk: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let outer = std::mem::replace(&mut self.in_contract, in_contract);
        let result = walk(self);
        self.in_contract = outer;
        result
    }

    /// The [`Ends`] of the clauses or of the body, wherever the code is.
    pub(super) fn ends(&mut self) -> &mut Ends {
        match self.in_contract {
            true => &mut self.found.contract_ends,
            false => &mut self.found.ends,
        }
    }

    pub(super) fn refuse_in_contract(&mut self, points: Vec<DropPoint>) {
        for point in points {
            let effects = point.effects.iter().map(String::as_str);
            let message = format!(
                "contracts must be pure: {}, and the `drop` method of '{}' has the effects {}",
                point.ending.describe(),
                point.ty,
                effects.collect::<Vec<_>>().join(", ")
            );
            let error = Diagnostic::error("E2002", &message, self.file, point.span).with_help(
                "a contract only reads: use a parameter, or a function that needs no such value",
            );
            let place = (point.span.start, message);
            self.found.diagnostics.insert(place, error);
        }
    }

    /// `expr` makes a value of the struct type `ty`, and its invariant runs.
    pub(super) fn end_in_invariant(&mut self, expr: &ir::Expr, ty: &str) {
        let ty = self.analysis.expand(ty);
        let search = self.search;
        let ends = search.invariant_ends.get_key_value(base_of(&ty));
        let Some((name, ends)) = ends.filter(|(_, ends)| !ends.is_empty()) else {
            return;
        };
        let generics = generic_names(&search.invariants[name].generics);
        let bindings = generics.iter().cloned().zip(type_args(&ty)).collect();
        let generics = generics.into_iter().collect();
        let in_struct = self.replaced(&generics, &bindings);
        let ending = Ending::InContract(name.clone());
        self.with_contract(true, |it| {
            it.count(expr.span, ends, &in_struct, None, &ending)
        });
    }
}
