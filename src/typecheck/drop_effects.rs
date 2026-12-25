//! Counts the effects of `drop` methods like the effects of calls.
//!
//! The ownership analysis finds the places where they run
//! ([`crate::ownership::drop_effects`]), and it needs a checked program. So a program
//! with such a method is checked a second time with these places. The second check takes
//! what the first one found in the functions without such a place ([`FirstCheck`]). When
//! every clause has the effects already, nothing changes and there is no second check.

use super::*;
use crate::ownership::{DropEffects, DropPoint, Ending};
use crate::span::Span;

/// The program around a check, see [`check_with_context`].
#[derive(Clone, Copy)]
pub struct Surroundings<'c> {
    pub resolution: &'c Resolution,
    pub file: &'c str,
    pub item_modules: Option<&'c [Option<Vec<String>>]>,
    pub module_files: Option<&'c BTreeMap<String, String>>,
    pub sources: &'c Sources,
}

/// Adds the effects of `drop` methods to `output`, the check of `program`. `applied` is
/// the program with this output, after the ownership analysis found `errors` in it. The
/// result has the errors that are not about a clause.
pub fn add_drop_effects(
    output: &mut TypecheckOutput,
    program: &ir::Program,
    applied: &ir::Program,
    around: Surroundings<'_>,
    errors: &[Diagnostic],
) -> Vec<Diagnostic> {
    let errors: Vec<_> = output.diagnostics.iter().chain(errors).collect();
    let mut drops = crate::ownership::drop_effects(
        applied,
        output,
        around.file,
        around.item_modules,
        around.module_files,
        &errors,
    );
    let found = std::mem::take(&mut drops.diagnostics);
    let has_errors = output.diagnostics.iter().any(Diagnostic::is_error);
    let types = &output.hole_types;
    let has_holes = !output.holes.is_empty()
        || !types.fn_params.is_empty()
        || !types.fn_returns.is_empty()
        || !types.struct_fields.is_empty();
    let first = output.first_check.take();
    let mut first = first
        .filter(|_| !has_errors && !has_holes)
        .map(|mut first| {
            first.warnings = std::mem::take(&mut output.diagnostics);
            let uses = first.value_uses.iter();
            let uses = uses.filter(|(symbol, _)| drops.values.contains_key(symbol));
            first.with_values = uses.map(|(_, function)| function.clone()).collect();
            first
        });
    let is_declared = drops.are_declared(program, output);
    if let Some(first) = first.take_if(|_| is_declared) {
        first.add_calls_of(&drops, program, around.resolution, output);
    } else if !drops.is_empty() {
        let mut checker = Checker::new(
            program,
            around.resolution,
            around.file,
            around.item_modules,
            around.module_files,
            around.sources,
        );
        checker.drops.first = first;
        checker.drops.effects = drops;
        checker.run();
        let second = checker.finish();
        // Nothing else depends on effects.
        output.diagnostics = second.diagnostics;
        crate::contracts::operations::drop_proved(
            applied,
            &second.open_operations,
            &mut output.diagnostics,
        );
        output.function_effect_usage = second.function_effect_usage;
        output.function_effect_reasons = second.function_effect_reasons;
        output.capability_usage = second.capability_usage;
        output.call_graph = second.call_graph;
        output.types_with_effects.extend(second.types_with_effects);
    }
    found
}

/// What the first check found in the functions of a program.
#[derive(Debug, Clone, Default)]
pub(crate) struct FirstCheck {
    calls: BTreeMap<String, Vec<CallEdge>>,
    effects: BTreeMap<String, Effects>,
    capability_uses: BTreeMap<ir::SymbolId, Vec<capabilities::Use>>,
    match_arm_panic_sites: BTreeMap<String, Vec<(String, String, Span)>>,
    /// The functions that the program uses as values, and where.
    value_uses: BTreeSet<(ir::SymbolId, String)>,
    /// The functions that use one with an entry in [`DropEffects::values`].
    with_values: BTreeSet<String>,
    warnings: Vec<Diagnostic>,
}

impl DropEffects {
    /// Whether all functions and closures have the effects of the `drop` methods in them,
    /// and the functions their capabilities.
    fn are_declared(&self, program: &ir::Program, checked: &TypecheckOutput) -> bool {
        let has_all = |effects: &dyn Fn(&String) -> bool, points: &[DropPoint]| {
            let mut found = points.iter().flat_map(|point| &point.effects);
            found.all(effects)
        };
        let in_closures = self.closures.iter().all(|(closure, points)| {
            let ty = checked.types_with_effects.get(closure);
            let effects = ty.map(|ty| fn_effects::effects_of(ty)).unwrap_or_default();
            has_all(&|effect| effects.contains(effect), points)
        });
        in_closures
            && functions_of(program).all(|func| {
                let in_body = self.functions.get(&func.symbol);
                let as_value = self.values.get(&func.symbol);
                let is_declared = |effect: &String| func.effects.contains(effect);
                let closures = self.around_closures.get(&func.symbol).into_iter().flatten();
                let closures = closures.filter_map(|closure| self.closures.get(closure));
                let all = in_body
                    .into_iter()
                    .chain(as_value)
                    .chain(closures)
                    .flatten();
                let mut capabilities = all.flat_map(|point| &point.capabilities);
                in_body.is_none_or(|points| !func.is_total && has_all(&is_declared, points))
                    && as_value.is_none_or(|points| has_all(&is_declared, points))
                    && capabilities.all(|it| func.capabilities.contains(it))
            })
    }
}

fn functions_of(program: &ir::Program) -> impl Iterator<Item = &ir::Function> {
    program.items.iter().flat_map(|item| match item {
        ir::Item::Function(func) => std::slice::from_ref(func),
        ir::Item::Impl(def) => def.methods.as_slice(),
        _ => &[],
    })
}

impl FirstCheck {
    /// Adds the calls of `drops` to `output`, when they change no effect of a function.
    fn add_calls_of(
        mut self,
        drops: &DropEffects,
        program: &ir::Program,
        resolution: &Resolution,
        output: &mut TypecheckOutput,
    ) {
        output.diagnostics = self.warnings;
        if drops.is_empty() {
            return;
        }
        let modules = resolution.module_function_infos.iter();
        let modules: BTreeMap<_, _> = modules
            .map(|((module, _), info)| (info.symbol, module.as_str()))
            .collect();
        let entry = resolution.entry_module.as_deref().unwrap_or("<root>");
        let key_of = |func: &ir::Function| {
            let module = modules.get(&func.symbol).copied().unwrap_or(entry);
            Checker::qualified_function_key(module, &func.name)
        };
        let key_of_drop = |point: &DropPoint| {
            let module = modules.get(&point.method).copied().unwrap_or("<root>");
            Checker::qualified_function_key(module, &point.name)
        };
        let mut new_effects = Effects::new();
        for func in functions_of(program) {
            let in_body = drops.functions.get(&func.symbol);
            let closures = drops.around_closures.get(&func.symbol);
            if in_body.is_none() && closures.is_none() {
                continue;
            }
            let key = key_of(func);
            let closures = closures.into_iter().flatten();
            let in_closures: Vec<_> = closures
                .filter_map(|closure| drops.closures.get(closure))
                .flatten()
                .collect();
            let capabilities = output.capability_usage.entry(func.symbol).or_default();
            let points = in_closures.iter().copied();
            for point in points.chain(in_body.into_iter().flatten()) {
                for capability in &point.capabilities {
                    let way = || vec![key.clone(), key_of_drop(point)];
                    capabilities.entry(capability.clone()).or_insert_with(way);
                }
            }
            let calls = output.call_graph.entry(key.clone()).or_default();
            calls.extend(in_closures.into_iter().map(key_of_drop));
            calls.extend(in_body.into_iter().flatten().map(key_of_drop));
            calls.sort();
            calls.dedup();
            let edges = self.calls.entry(key.clone()).or_default();
            let effects = output.function_effect_usage.entry(key).or_default();
            for point in in_body.into_iter().flatten() {
                edges.push(CallEdge {
                    callee: key_of_drop(point),
                    effects: point.effects.clone(),
                    is_value: false,
                    in_closure: false,
                    file: String::new(),
                    span: point.span,
                });
                effects.extend(point.effects.iter().cloned());
                new_effects.extend(point.effects.iter().cloned());
            }
        }
        // The shortest way to an effect can be a new one.
        for (key, reasons) in &mut output.function_effect_reasons {
            for (effect, way) in reasons {
                if !new_effects.contains(effect) {
                    continue;
                }
                if let Some(path) = find_effect_path(&self.calls, resolution, key, effect) {
                    *way = path.nodes;
                }
            }
        }
    }
}

/// The `drop` methods that run in the functions of the program.
#[derive(Default)]
pub(super) struct DropsInCheck {
    pub(super) effects: DropEffects,
    /// The ones in the closures and function values of the current function.
    in_closures: Vec<DropPoint>,
    /// See [`FirstCheck::value_uses`].
    value_uses: BTreeSet<(ir::SymbolId, String)>,
    /// In the second check, the result of the first one. It is only there when the first
    /// check has no errors and no type holes. Then a function says nothing about another
    /// one except by its signature.
    pub(super) first: Option<FirstCheck>,
}

impl Checker<'_> {
    /// Keeps what a second check needs, when there can be one.
    pub(super) fn remember_first_check(&mut self) {
        let is_first = self.drops.effects.is_empty();
        if is_first && crate::ownership::has_drop_with_effects(self.program) {
            let mut first = FirstCheck {
                calls: self.call_graph.clone(),
                effects: self.effect_usage.clone(),
                capability_uses: self.capability_uses.clone(),
                value_uses: std::mem::take(&mut self.drops.value_uses),
                ..FirstCheck::default()
            };
            for site in &self.match_arm_panic_sites {
                let sites = first.match_arm_panic_sites.entry(site.0.clone());
                sites.or_default().push(site.clone());
            }
            self.drops.first = Some(first);
        }
    }

    /// Takes the result of the first check for `func`, when the `drop` methods in it change
    /// no type and need no error.
    pub(super) fn repeat_first_check(&mut self, func: &ir::Function) -> bool {
        let drops = &self.drops.effects;
        let points = drops.functions.get(&func.symbol);
        let is_declared = |effect| !func.is_total && func.effects.contains(effect);
        let mut effects = points
            .into_iter()
            .flatten()
            .flat_map(|point| &point.effects);
        let is_changed =
            drops.around_closures.contains_key(&func.symbol) || !effects.all(is_declared);
        let Some(mut first) = self.drops.first.take_if(|_| !is_changed) else {
            return false;
        };
        let module = self.module_of_function(func.symbol);
        let previous = self.current_module.replace(module.clone());
        let key = self.current_function_key_for(&func.name);
        self.current_module = previous;
        self.activate_module_file(Some(&module));
        let is_inside = |warning: &Diagnostic| {
            let mut places = warning.spans.iter();
            places.all(|at| {
                at.file == self.file && func.span.start <= at.start && at.end <= func.span.end
            })
        };
        let is_same = !first.with_values.contains(&key) && !first.warnings.iter().any(is_inside);
        if is_same {
            let calls = first.calls.remove(&key).unwrap_or_default();
            self.call_graph
                .entry(key.clone())
                .or_default()
                .extend(calls);
            let mut effects = first.effects.remove(&key).unwrap_or_default();
            let uses = first.capability_uses.remove(&func.symbol);
            self.capability_uses
                .insert(func.symbol, uses.unwrap_or_default());
            let previous = self.current_function.replace(key.clone());
            self.current_symbol = Some(func.symbol);
            let points = self.drops.effects.functions.remove(&func.symbol);
            for point in points.into_iter().flatten() {
                self.record_drop(&point);
                effects.extend(point.effects);
            }
            self.current_function = previous;
            self.effect_usage.insert(key.clone(), effects);
            let sites = first.match_arm_panic_sites.remove(&key);
            self.match_arm_panic_sites
                .extend(sites.into_iter().flatten());
            let place = FunctionSpanInfo {
                file: self.file.to_string(),
                function_span: func.span,
                body_span: func.body.span,
            };
            self.function_spans.insert(key, place);
        }
        self.drops.first = Some(first);
        is_same
    }

    /// Counts the `drop` methods that run in the body of `func`.
    pub(super) fn use_drops_of_function(
        &mut self,
        func: &ir::Function,
        declared: &Effects,
        ctx: &mut ExprContext,
    ) {
        let points = self.drops.effects.functions.remove(&func.symbol);
        for point in points.into_iter().flatten() {
            self.record_drop(&point);
            ctx.effects_used.extend(point.effects.iter().cloned());
            let (control, missing): (Effects, Effects) = point
                .effects
                .difference(declared)
                .cloned()
                .partition(|it| func.is_total && crate::effects::is_control_effect(it));
            if !missing.is_empty() {
                self.report_drop(func, &point, &missing);
            }
            if let Some(effect) = control.first() {
                let consequence = match effect == "panic" {
                    true => "may panic",
                    false => "may never return",
                };
                let message = format!(
                    "total function '{}' runs the `drop` method of '{}', which {consequence} (effect '{effect}')",
                    func.name, point.ty
                );
                let help = "give the value to the caller, or remove `total`";
                let error = Diagnostic::error("E2012", message, self.file, point.span);
                self.diagnostics.push(error.with_help(help));
            }
        }
    }

    /// Adds the effects of the `drop` methods that run in the closure, and of the ones of
    /// the values that it captured.
    pub(super) fn use_drops_of_closure(&mut self, closure: ir::NodeId, effects: &mut Effects) {
        let points = self.drops.effects.closures.get(&closure);
        for point in points.cloned().into_iter().flatten() {
            self.record_drop(&point);
            effects.extend(point.effects.iter().cloned());
            if !self.drops.in_closures.contains(&point) {
                self.drops.in_closures.push(point);
            }
        }
    }

    /// The effects of a call through the function as a value at `span`.
    pub(super) fn effects_of_value(&mut self, sig: &FnSig, span: Span) -> Effects {
        let function = self.current_function.clone();
        self.drops.value_uses.extend(sig.symbol.zip(function));
        let mut effects = sig.effects.clone();
        let values = &self.drops.effects.values;
        let points = sig.symbol.and_then(|symbol| values.get(&symbol));
        for mut point in points.cloned().into_iter().flatten() {
            effects.extend(point.effects.iter().cloned());
            point.span = span;
            self.use_capabilities_of_drop(&point);
            self.drops.in_closures.push(point);
        }
        effects
    }

    pub(super) fn forget_drops_of_closures(&mut self) {
        self.drops.in_closures.clear();
    }

    /// Says for a value of a function type at `span` which of the effects `too_many` come
    /// from a `drop` method.
    pub(super) fn explain_drops(
        &self,
        mut diagnostic: Diagnostic,
        too_many: &Effects,
    ) -> Diagnostic {
        let at = diagnostic.spans.first().map(|it| (it.start, it.end));
        let points = self.drops.in_closures.iter();
        let points: Vec<_> = points
            .filter(|point| !point.effects.is_disjoint(too_many))
            .collect();
        let is_inside = |point: &&&DropPoint| {
            at.is_some_and(|(start, end)| start <= point.span.start && point.span.end <= end)
        };
        let inside: Vec<_> = points.iter().filter(is_inside).copied().collect();
        // The value can be a variable with the closure.
        for point in if inside.is_empty() { points } else { inside } {
            let effects = point.effects.iter().map(String::as_str);
            let effects = effects.collect::<Vec<_>>().join(", ");
            let help = match &point.ending {
                Ending::Captured(name) => format!(
                    "the closure owns '{name}', and the `drop` method of '{}' has the effects {effects}",
                    point.ty
                ),
                Ending::Argument(name) => format!(
                    "as a value, '{name}' owns its arguments, and the `drop` method of '{}' has the effects {effects}",
                    point.ty
                ),
                ending => format!(
                    "in the closure {}, and the `drop` method of '{}' has the effects {effects}",
                    ending.describe(),
                    point.ty
                ),
            };
            if !diagnostic.help.contains(&help) {
                diagnostic = diagnostic.with_help(help);
            }
        }
        diagnostic
    }

    fn record_drop(&mut self, point: &DropPoint) {
        let module = self.function_module_by_symbol.get(&point.method);
        let module = module.map_or("<root>", String::as_str);
        let key = Self::qualified_function_key(module, &point.name);
        self.record_call_edge(&key, &point.effects, false, point.span);
        self.use_capabilities_of_drop(point);
    }

    fn report_drop(&mut self, func: &ir::Function, point: &DropPoint, missing: &Effects) {
        let missing = self.effect_names(missing);
        if let Some(trait_name) = &self.inherited_from {
            let method = method_name_key(&func.name);
            let message = format!(
                "the default body of '{trait_name}::{method}' lets a value go in '{}', and the `drop` method of '{}' requires undeclared effects: {}",
                func.name,
                point.ty,
                missing.list_of_program()
            );
            let help = format!(
                "add `effects {{ {} }}` on '{method}' in the trait '{trait_name}'{}",
                missing.list(),
                missing.and_imports()
            );
            let error = Diagnostic::error("E2001", message, self.file, point.span);
            self.diagnostics.push(error.with_help(help));
            return;
        }
        let message = format!(
            "{} in '{}', and the `drop` method of '{}' requires undeclared effects: {}",
            point.ending.describe(),
            func.name,
            point.ty,
            missing.list_of_program()
        );
        let help = format!(
            "add `effects {{ {} }}` on the enclosing function{}",
            missing.list(),
            missing.and_imports()
        );
        let error = Diagnostic::error("E2001", message, self.file, point.span).with_help(help);
        self.diagnostics.push(match &point.ending {
            Ending::Variable(name) => error.with_help(format!(
                "or give '{name}' away, for example to the caller as the result"
            )),
            _ => error,
        });
    }
}
