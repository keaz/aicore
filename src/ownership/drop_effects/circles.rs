//! Circles of calls that go through a `drop` method.
//!
//! The end of a value runs its `drop` method, and no call names it. For a `total`
//! function it counts like a call: the method has to be `total` (`E2013`), and it must not
//! lead back to the function (`E2014`). A `decreases` clause does not help there, because
//! only a call by name hands a measure over. So in a circle with such a clause it is an
//! error too (`E4011`).
//!
//! The search is the one for the effects of `drop` methods. But here each written method
//! counts, and a `dyn` value and a closure have the methods of the values that they can
//! hide.

use super::*;
use crate::loop_clauses::measure;
use crate::totality::shortest_path;

/// Finds these circles in a program without errors.
pub fn check_drop_circles(
    program: &ir::Program,
    checked: &TypecheckOutput,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
) -> Vec<Diagnostic> {
    if !can_have_one(program, item_modules) {
        return Vec::new();
    }
    let analysis = Analysis::new(program, checked, file, item_modules, module_files);
    let ends = ends_in_functions(&analysis, program);
    let mut ways = calls_by_name(&analysis);
    for (symbol, points) in &ends {
        let methods = points.iter().map(|point| point.method);
        ways.entry(*symbol).or_default().extend(methods);
    }
    let measured = analysis.functions.values().map(|info| info.func);
    let measured = measured.filter(|func| measure(&func.body).is_some());
    let measured: Vec<_> = measured.map(|func| func.symbol).collect();
    let mut found = Vec::new();
    for (symbol, points) in &ends {
        let info = &analysis.functions[symbol];
        let mut seen = BTreeSet::new();
        for point in points {
            if !seen.insert(point.method) {
                continue;
            }
            let end = EndOfValue {
                info,
                point,
                ways: &ways,
                analysis: &analysis,
            };
            found.extend(match info.func.is_total {
                true => end.in_total_function(),
                false => end.in_circle_with(&measured),
            });
        }
    }
    found
}

/// Whether the program has a `drop` method, and outside of `std` a function that promises
/// to end.
fn can_have_one(program: &ir::Program, item_modules: Option<&[Option<Vec<String>>]>) -> bool {
    let is_std = |index: usize| {
        let module = item_modules.and_then(|modules| modules.get(index)?.as_ref());
        module.is_some_and(|module| module.first().is_some_and(|it| it == "std"))
    };
    let promises = |func: &ir::Function| func.is_total || measure(&func.body).is_some();
    let mut items = program.items.iter().enumerate();
    let has_drop = program
        .items
        .iter()
        .any(|item| matches!(item, ir::Item::Impl(def) if last_segment(&def.trait_name) == "Drop"));
    has_drop
        && items.any(|(index, item)| {
            !is_std(index)
                && match item {
                    ir::Item::Function(func) => promises(func),
                    ir::Item::Impl(def) => def.methods.iter().any(promises),
                    _ => false,
                }
        })
}

/// The `drop` methods that run in each function. For a `total` function, the ones in the
/// bodies of its closures do not count, because it cannot call a closure.
fn ends_in_functions(
    analysis: &Analysis<'_>,
    program: &ir::Program,
) -> BTreeMap<ir::SymbolId, BTreeSet<DropPoint>> {
    let mut hidden = BTreeMap::new();
    loop {
        let mut search = Search::new(analysis, program, |_| true);
        search.hidden = hidden;
        search.hide_in_dyn_values(program);
        search.solve();
        let mut ends = BTreeMap::new();
        let mut captured = BTreeSet::new();
        for symbol in &search.followed {
            let info = &analysis.functions[symbol];
            let walked = search.walk(info);
            let mut points = walked.points;
            for point in walked.closures.into_values().flatten() {
                match point.ending {
                    Ending::Captured(_) => {
                        captured.insert(point.method);
                    }
                    _ if info.func.is_total => {}
                    _ => {
                        points.insert(point);
                    }
                }
            }
            if !points.is_empty() {
                ends.insert(*symbol, points);
            }
        }
        hidden = search.hidden;
        let in_closures = hidden.entry("Fn".to_string()).or_default();
        let count = in_closures.len();
        in_closures.extend(captured);
        if in_closures.len() == count {
            return ends;
        }
    }
}

impl Search<'_> {
    /// Adds the methods that the end of a `dyn` value can run: the ones of each type that
    /// implements the trait.
    fn hide_in_dyn_values(&mut self, program: &ir::Program) {
        loop {
            let mut is_new = false;
            for item in &program.items {
                let ir::Item::Impl(def) = item else {
                    continue;
                };
                let implementer = def.target.or_else(|| def.trait_args.first().copied());
                let Some(ty) = implementer.filter(|_| !def.trait_name.is_empty()) else {
                    continue;
                };
                let generics = generic_names(&def.generics).into_iter().collect();
                let facts = self.facts(&self.analysis.type_of_id(ty), &generics);
                let mut methods = facts.methods;
                if !facts.params.is_empty() {
                    let all = self.drops.values().flatten();
                    methods.extend(all.map(|method| method.symbol));
                }
                if methods.is_empty() {
                    continue;
                }
                let name = last_segment(&def.trait_name).to_string();
                let known = self.hidden.entry(name).or_default();
                let count = known.len();
                known.extend(methods);
                is_new |= known.len() > count;
            }
            if !is_new {
                return;
            }
            self.known_facts.borrow_mut().clear();
        }
    }
}

type Ways = BTreeMap<ir::SymbolId, Vec<ir::SymbolId>>;

/// The functions that each function calls by name, also in its closures.
fn calls_by_name(analysis: &Analysis<'_>) -> Ways {
    let functions = analysis.functions.iter().map(|(symbol, info)| {
        let mut callees = Vec::new();
        visit_block(&info.func.body, &mut |expr| {
            if let ir::ExprKind::Call {
                symbol: Some(callee),
                ..
            } = &expr.kind
            {
                if !analysis.trait_methods.contains_key(callee) {
                    callees.push(*callee);
                }
            }
        });
        (*symbol, callees)
    });
    functions.collect()
}

/// A value that goes away in a function.
struct EndOfValue<'c, 'a> {
    info: &'c FnInfo<'a>,
    point: &'c DropPoint,
    ways: &'c Ways,
    analysis: &'c Analysis<'a>,
}

impl EndOfValue<'_, '_> {
    fn in_total_function(&self) -> Option<Diagnostic> {
        let name = &self.info.func.name;
        let (what, ty) = (self.point.ending.describe(), &self.point.ty);
        let back = shortest_path(self.ways, self.point.method, self.info.func.symbol);
        if let Some(back) = back {
            let message = format!(
                "total function '{name}' may not terminate: {what}, and the `drop` method of \
                 '{ty}' leads back to '{name}' ({name} -> {})",
                self.names(&back)
            );
            return Some(self.error("E2014", message).with_help(
                "give the value to the caller, call none of these functions in `drop`, or remove \
                 `total`; a `decreases` clause does not count for the end of a value",
            ));
        }
        let method = self.analysis.functions[&self.point.method].func;
        let message = format!(
            "total function '{name}' runs something that is not `total`: {what}, and the `drop` \
             method of '{ty}' is not `total`"
        );
        (!method.is_total).then(|| {
            self.error("E2013", message).with_help(
                "write `total fn drop` if the method always returns, give the value to the \
                 caller, or remove `total`",
            )
        })
    }

    /// The circle through this end and one of the functions `measured`.
    fn in_circle_with(&self, measured: &[ir::SymbolId]) -> Option<Diagnostic> {
        let here = self.info.func.symbol;
        let circle = measured.iter().find_map(|function| {
            let to_function = shortest_path(self.ways, self.point.method, *function)?;
            let mut circle = shortest_path(self.ways, *function, here)?;
            circle.extend(to_function);
            Some(circle)
        })?;
        let message = format!(
            "{}, and the `drop` method of '{}' leads back to '{}' without its measure ({})",
            self.point.ending.describe(),
            self.point.ty,
            self.analysis.functions[&circle[0]].func.name,
            self.names(&circle)
        );
        Some(self.error("E4011", message).with_help(
            "only a call by name compares the measures of `decreases` clauses, so this circle can \
             run without end; let the value go outside of it, or call none of these functions in \
             `drop`",
        ))
    }

    fn names(&self, circle: &[ir::SymbolId]) -> String {
        let functions = circle.iter().map(|it| self.analysis.functions[it].func);
        let names: Vec<_> = functions.map(|func| func.name.as_str()).collect();
        names.join(" -> ")
    }

    fn error(&self, code: &str, message: String) -> Diagnostic {
        Diagnostic::error(code, message, &self.info.file, self.point.span)
    }
}
