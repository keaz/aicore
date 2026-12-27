use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context};
use serde::Serialize;
use serde_json::{json, Value};

use crate::ast::{self, BinOp, Expr, ExprKind, Pattern, PatternKind, Stmt, TypeExpr, TypeKind};
use crate::cost;
use crate::loop_clauses::{self, written_condition, written_measure};
use crate::machine_paths;
use crate::ownership::{ParameterMode, ShareEntry};
use crate::panic_setting;
use crate::parameter_modes::{changes_without_lending, ModeIndex};
use crate::parser;
use crate::quantifiers::written_quantifier;
use crate::resolver::effective_visibility;

mod conditions;
mod members;
mod ownership;
pub(crate) mod project;
mod types;

use members::{Item, ItemKey, Place};
use types::TypeItem;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SemanticDiffReport {
    pub changes: Vec<SemanticChange>,
    pub summary: SemanticDiffSummary,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
pub struct SemanticDiffSummary {
    pub breaking: usize,
    pub non_breaking: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SemanticChange {
    pub kind: String,
    pub module: String,
    /// The function or method. Empty for a change of something else.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub function: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
    /// The constant, associated type, trait or `impl`, or the struct, enum or type alias, a
    /// field (`Point.x`) or a variant (`Shape::Dot`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    pub breaking: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct FunctionKey {
    module: String,
    function: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FunctionSignature {
    generics: Vec<String>,
    params: Vec<String>,
    return_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FunctionSemantic {
    visibility: ast::Visibility,
    signature: FunctionSignature,
    effects: Vec<String>,
    capabilities: Vec<String>,
    /// The promises about costs, such as `no_alloc`.
    cost_contracts: Vec<String>,
    /// Each `#[may_panic(..)]`, as `overflow: the reason`.
    accepted_places: Vec<String>,
    requires: Option<String>,
    ensures: Option<String>,
    /// The parameters with a `Map` or `Set` that changes for the caller, although the
    /// signature does not have `RefMut`. `None` when the program does not compile.
    changes: Option<Vec<String>>,
    /// What the function does with its parameters, and the values that get a second
    /// owner in it. `None` when the program does not compile.
    modes: Option<Vec<ParameterMode>>,
    shares: Option<Vec<ShareEntry>>,
    place: Place,
    file: String,
    /// Where the function starts in the file.
    start: usize,
}

/// What the files of a program declare.
#[derive(Debug, Default)]
struct Declarations {
    functions: BTreeMap<FunctionKey, FunctionSemantic>,
    /// The effects that another module can name: module, name and visibility.
    effects: BTreeMap<(String, String), &'static str>,
    items: BTreeMap<ItemKey, Item>,
    /// The structs, enums and type aliases: module and name.
    types: BTreeMap<(String, String), TypeItem>,
    modes: ModeIndex,
    /// The values with a second owner, by file. `None` when the program does not compile.
    shares: Option<BTreeMap<String, Vec<ShareEntry>>>,
    /// The file whose items are added now.
    file: String,
}

pub fn diff_files(old_file: &Path, new_file: &Path) -> anyhow::Result<SemanticDiffReport> {
    Ok(compare(
        &collect_declarations(old_file)?,
        &collect_declarations(new_file)?,
    ))
}

fn collect_declarations(entry_file: &Path) -> anyhow::Result<Declarations> {
    let mut visited = BTreeSet::new();
    let mut declarations = Declarations::default();
    declarations.add_ownership(entry_file);
    collect_declarations_recursive(entry_file, &mut visited, &mut declarations)?;
    declarations.join_struct_variants();
    Ok(declarations)
}

fn collect_declarations_recursive(
    path: &Path,
    visited: &mut BTreeSet<PathBuf>,
    declarations: &mut Declarations,
) -> anyhow::Result<()> {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !visited.insert(canonical.clone()) {
        return Ok(());
    }

    let source = fs::read_to_string(&canonical)
        .with_context(|| format!("failed to read {}", canonical.display()))?;
    let file_label = canonical.to_string_lossy().to_string();
    let (program, diagnostics) = parser::parse(&source, &file_label);
    if diagnostics.iter().any(|diag| diag.is_error()) {
        let details = diagnostics
            .iter()
            .map(|diag| format!("{}:{}", diag.code, diag.message))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(anyhow!(
            "failed to parse {} for semantic diff: {}",
            canonical.display(),
            details
        ));
    }

    let Some(mut program) = program else {
        return Err(anyhow!(
            "failed to build AST for semantic diff from {}",
            canonical.display()
        ));
    };

    let module = program
        .module
        .as_ref()
        .map(|module| module.path.join("."))
        .unwrap_or_else(|| "<root>".to_string());

    let imports = std::mem::take(&mut program.imports);
    declarations.add_file(&canonical, &module, program);

    let base_dir = canonical.parent().unwrap_or_else(|| Path::new("."));
    for import in imports {
        if let Some(import_path) = resolve_import_path(base_dir, &import.path) {
            collect_declarations_recursive(&import_path, visited, declarations)?;
        }
    }

    Ok(())
}

fn resolve_import_path(base_dir: &Path, import_path: &[String]) -> Option<PathBuf> {
    if import_path.is_empty() {
        return None;
    }

    let nested = import_path.iter().fold(PathBuf::new(), |mut acc, segment| {
        acc.push(segment);
        acc
    });

    let mut cursor = Some(base_dir);
    while let Some(dir) = cursor {
        let candidate = dir.join(&nested).with_extension("aic");
        if candidate.exists() {
            return Some(candidate);
        }
        let sibling = dir.join(format!("{}.aic", import_path.last()?));
        if sibling.exists() {
            return Some(sibling);
        }
        cursor = dir.parent();
    }

    None
}

impl Declarations {
    /// Adds what `program` declares, which is the text of `file`.
    fn add_file(&mut self, file: &Path, module: &str, program: ast::Program) {
        let values = conditions::allowed_values(&program);
        self.file = machine_paths::canonical_machine_path(file);
        for item in program.items {
            match item {
                ast::Item::Function(function) => {
                    if let Some(name) = ast::decode_internal_const(&function.name) {
                        let name = name.to_string();
                        self.add_constant(module, name, &function, Place::Own);
                        continue;
                    }
                    if let Some(name) = ast::decode_internal_type_alias(&function.name) {
                        self.add_alias(module, name, &function);
                        continue;
                    }
                    let key = FunctionKey {
                        module: module.to_string(),
                        function: function.name.clone(),
                    };
                    let semantic = self.function_semantic(module, &function);
                    self.functions.insert(key, semantic);
                }
                ast::Item::Effect(effect) => {
                    let visibility = match effect.visibility {
                        ast::Visibility::Public => "pub",
                        ast::Visibility::Crate => "pub(crate)",
                        ast::Visibility::Private => continue,
                    };
                    let key = (module.to_string(), effect.name);
                    self.effects.insert(key, visibility);
                }
                ast::Item::Trait(def) => self.add_trait(module, &def),
                ast::Item::Impl(def) => self.add_impl(module, &def),
                ast::Item::Struct(def) => {
                    self.add_struct(module, &def, &values);
                    self.add_derives(module, &def.name, &def.attrs);
                }
                ast::Item::Enum(def) => {
                    self.add_enum(module, &def);
                    self.add_derives(module, &def.name, &def.attrs);
                }
            }
        }
    }

    fn function_semantic(&self, module: &str, function: &ast::Function) -> FunctionSemantic {
        let modes = (self.modes).get(&self.file, function.span.start, &function.name);
        FunctionSemantic {
            changes: modes.map(|modes| changes_without_lending(function, modes)),
            modes: modes.cloned(),
            shares: self.shares_of(function),
            start: function.span.start,
            file: self.file.clone(),
            ..build_function_semantic(module, function)
        }
    }
}

fn build_function_semantic(module: &str, function: &ast::Function) -> FunctionSemantic {
    let sorted = |names: &[String]| {
        let names: BTreeSet<_> = names.iter().cloned().collect();
        Vec::from_iter(names)
    };

    FunctionSemantic {
        visibility: effective_visibility(module, function.visibility, &function.name),
        signature: FunctionSignature {
            generics: (function.generics.iter().map(render_generic_param))
                .chain((function.effect_variables.iter()).map(|it| format!("effect {}", it.name)))
                .collect(),
            params: function
                .params
                .iter()
                .map(|param| format!("{}: {}", param.name, render_type(&param.ty)))
                .collect(),
            return_type: ast::return_type_text(&function.ret_type, render_type),
        },
        effects: sorted(&function.effects),
        capabilities: sorted(&function.capabilities),
        cost_contracts: cost::contracts::all_names(&function.attrs).collect(),
        accepted_places: panic_setting::accepted_places(&function.attrs).collect(),
        requires: function.requires.as_ref().map(render_expr),
        ensures: function.ensures.as_ref().map(render_expr),
        changes: None,
        modes: None,
        shares: None,
        place: Place::Own,
        file: String::new(),
        start: 0,
    }
}

/// The changes of the effects that another module can name. One that becomes
/// private is gone for the callers.
fn effect_changes(old: &Declarations, new: &Declarations) -> Vec<SemanticChange> {
    let keys: BTreeSet<_> = old.effects.keys().chain(new.effects.keys()).collect();
    let mut changes = Vec::new();
    for key in keys {
        let (before, after) = (old.effects.get(key), new.effects.get(key));
        let (kind, breaking) = match (before, after) {
            (None, _) => ("effect_added", false),
            (_, None) => ("effect_removed", true),
            (Some(before), Some(after)) if before == after => continue,
            (_, Some(after)) => ("effect_visibility_changed", *after != "pub"),
        };
        let (module, effect) = key.clone();
        changes.push(SemanticChange {
            kind: kind.to_string(),
            module,
            function: String::new(),
            effect: Some(effect),
            item: None,
            breaking,
            old: before.map(|visibility| json!({ "visibility": visibility })),
            new: after.map(|visibility| json!({ "visibility": visibility })),
            detail: None,
        });
    }
    changes
}

fn compare(old: &Declarations, new: &Declarations) -> SemanticDiffReport {
    let (old_functions, new_functions) = (&old.functions, &new.functions);
    let mut changes = effect_changes(old, new);
    changes.extend(members::item_changes(old, new));
    changes.extend(types::type_changes(old, new));
    let keys = old_functions
        .keys()
        .chain(new_functions.keys())
        .cloned()
        .collect::<BTreeSet<_>>();

    for key in keys {
        match (old_functions.get(&key), new_functions.get(&key)) {
            (Some(old_function), None) => {
                let is_of_impl = matches!(old_function.place, Place::Impl(_));
                if is_of_impl && old.is_new_block(&key.module, &old_function.place, new) {
                    continue;
                }
                // Without its own method, the `impl` has the default body of the trait.
                push_change(
                    &mut changes,
                    "function_removed",
                    &key,
                    !is_of_impl,
                    Some(function_payload(old_function)),
                    None,
                    None,
                );
            }
            (None, Some(new_function)) => {
                let is_new = new.is_new_block(&key.module, &new_function.place, old);
                if is_new && matches!(new_function.place, Place::Impl(_)) {
                    continue;
                }
                // Each `impl` of the trait needs the method.
                let is_missing = matches!(new_function.place, Place::Trait(_, false)) && !is_new;
                push_change(
                    &mut changes,
                    "function_added",
                    &key,
                    is_missing,
                    None,
                    Some(function_payload(new_function)),
                    None,
                );
            }
            (Some(old_function), Some(new_function)) => {
                if let (Place::Trait(_, had_body), Place::Trait(_, has_body)) =
                    (&old_function.place, &new_function.place)
                {
                    if had_body != has_body {
                        push_change(
                            &mut changes,
                            "default_changed",
                            &key,
                            !has_body,
                            Some(json!(had_body)),
                            Some(json!(has_body)),
                            None,
                        );
                    }
                }
                // The methods of a trait and of its `impl` blocks have no modifier.
                let (before, after) = (old_function.visibility, new_function.visibility);
                if before != after {
                    push_change(
                        &mut changes,
                        "visibility_changed",
                        &key,
                        types::reach(after) < types::reach(before),
                        Some(json!(types::visibility_name(before))),
                        Some(json!(types::visibility_name(after))),
                        None,
                    );
                }
                if old_function.signature.generics != new_function.signature.generics {
                    push_change(
                        &mut changes,
                        "generics_changed",
                        &key,
                        true,
                        Some(json!(&old_function.signature.generics)),
                        Some(json!(&new_function.signature.generics)),
                        None,
                    );
                }

                if old_function.signature.params != new_function.signature.params {
                    push_change(
                        &mut changes,
                        "params_changed",
                        &key,
                        true,
                        Some(json!(&old_function.signature.params)),
                        Some(json!(&new_function.signature.params)),
                        None,
                    );
                }

                if old_function.signature.return_type != new_function.signature.return_type {
                    push_change(
                        &mut changes,
                        "return_changed",
                        &key,
                        true,
                        Some(json!(&old_function.signature.return_type)),
                        Some(json!(&new_function.signature.return_type)),
                        None,
                    );
                }

                let is_of_trait = matches!(new_function.place, Place::Trait(..));
                let clauses = [
                    (
                        "effects_changed",
                        &old_function.effects,
                        &new_function.effects,
                    ),
                    (
                        "capabilities_changed",
                        &old_function.capabilities,
                        &new_function.capabilities,
                    ),
                ];
                for (kind, before, after) in clauses {
                    let added = missing_in(before, after);
                    let removed = missing_in(after, before);
                    if added.is_empty() && removed.is_empty() {
                        continue;
                    }
                    // An `impl` cannot have more of them than the trait.
                    push_change(
                        &mut changes,
                        kind,
                        &key,
                        !added.is_empty() || is_of_trait,
                        Some(json!(before)),
                        Some(json!(after)),
                        Some(json!({ "added": added, "removed": removed })),
                    );
                }

                let promises = (&old_function.cost_contracts, &new_function.cost_contracts);
                if promises.0 != promises.1 {
                    let removed = missing_in(promises.1, promises.0);
                    push_change(
                        &mut changes,
                        "cost_contracts_changed",
                        &key,
                        !removed.is_empty(),
                        Some(json!(promises.0)),
                        Some(json!(promises.1)),
                        Some(json!({
                            "added": missing_in(promises.0, promises.1),
                            "removed": removed,
                        })),
                    );
                }

                let accepted = (&old_function.accepted_places, &new_function.accepted_places);
                if accepted.0 != accepted.1 {
                    // The function takes and gives the same as before. It can stop where the
                    // old one had a proof.
                    push_change(
                        &mut changes,
                        "accepted_places_changed",
                        &key,
                        false,
                        Some(json!(accepted.0)),
                        Some(json!(accepted.1)),
                        Some(json!({
                            "added": missing_in(accepted.0, accepted.1),
                            "removed": missing_in(accepted.1, accepted.0),
                        })),
                    );
                }

                if let (Some(before), Some(after)) = (&old_function.changes, &new_function.changes)
                {
                    let added = missing_in(before, after);
                    let removed = missing_in(after, before);
                    if !(added.is_empty() && removed.is_empty()) {
                        push_change(
                            &mut changes,
                            "changes_changed",
                            &key,
                            !added.is_empty(),
                            Some(json!(before)),
                            Some(json!(after)),
                            Some(json!({ "added": added, "removed": removed })),
                        );
                    }
                }

                for change in ownership::mode_changes(old_function, new_function) {
                    let [before, after] = change.values();
                    push_change(
                        &mut changes,
                        "parameter_mode_changed",
                        &key,
                        change.is_breaking(),
                        before,
                        after,
                        None,
                    );
                }
                for share in ownership::new_shares(old_function, new_function) {
                    push_change(
                        &mut changes,
                        "share_added",
                        &key,
                        false,
                        None,
                        Some(ownership::share_value(share)),
                        None,
                    );
                }

                if old_function.requires != new_function.requires {
                    let (breaking, classification) =
                        classify_requires_change(&old_function.requires, &new_function.requires);
                    push_change(
                        &mut changes,
                        "requires_changed",
                        &key,
                        // An `impl` cannot require more than the trait.
                        breaking || is_of_trait,
                        Some(json!(&old_function.requires)),
                        Some(json!(&new_function.requires)),
                        Some(json!({ "classification": classification })),
                    );
                }

                if old_function.ensures != new_function.ensures {
                    let (breaking, classification) =
                        classify_ensures_change(&old_function.ensures, &new_function.ensures);
                    push_change(
                        &mut changes,
                        "ensures_changed",
                        &key,
                        // Each `impl` has to fulfill the clause of the trait.
                        breaking || is_of_trait,
                        Some(json!(&old_function.ensures)),
                        Some(json!(&new_function.ensures)),
                        Some(json!({ "classification": classification })),
                    );
                }
            }
            (None, None) => {}
        }
    }

    let breaking = changes.iter().filter(|change| change.breaking).count();
    let non_breaking = changes.len().saturating_sub(breaking);

    SemanticDiffReport {
        changes,
        summary: SemanticDiffSummary {
            breaking,
            non_breaking,
        },
    }
}

/// The names of `list` that `other` does not have.
fn missing_in<'a>(other: &[String], list: &'a [String]) -> Vec<&'a String> {
    list.iter().filter(|name| !other.contains(name)).collect()
}

fn function_payload(function: &FunctionSemantic) -> Value {
    let mut payload = json!({
        "generics": &function.signature.generics,
        "params": &function.signature.params,
        "return": &function.signature.return_type,
        "effects": &function.effects,
        "capabilities": &function.capabilities,
        "requires": &function.requires,
        "ensures": &function.ensures
    });
    if !function.cost_contracts.is_empty() {
        payload["cost_contracts"] = json!(&function.cost_contracts);
    }
    if !function.accepted_places.is_empty() {
        payload["accepted_places"] = json!(&function.accepted_places);
    }
    match function.place {
        Place::Own => {
            payload["visibility"] = json!(types::visibility_name(function.visibility));
        }
        Place::Trait(_, has_body) => payload["default"] = json!(has_body),
        Place::Impl(_) => {}
    }
    payload
}

fn push_change(
    changes: &mut Vec<SemanticChange>,
    kind: &str,
    key: &FunctionKey,
    breaking: bool,
    old: Option<Value>,
    new: Option<Value>,
    detail: Option<Value>,
) {
    changes.push(SemanticChange {
        kind: kind.to_string(),
        module: key.module.clone(),
        function: key.function.clone(),
        effect: None,
        item: None,
        breaking,
        old,
        new,
        detail,
    });
}

fn classify_requires_change(old: &Option<String>, new: &Option<String>) -> (bool, &'static str) {
    match (old, new) {
        (None, Some(_)) => (true, "new_precondition"),
        (Some(_), None) => (false, "removed_precondition"),
        (Some(_), Some(_)) => (true, "precondition_changed"),
        (None, None) => (false, "unchanged"),
    }
}

fn classify_ensures_change(old: &Option<String>, new: &Option<String>) -> (bool, &'static str) {
    match (old, new) {
        (None, Some(_)) => (false, "new_postcondition"),
        (Some(_), None) => (true, "removed_postcondition"),
        (Some(_), Some(_)) => (true, "postcondition_changed"),
        (None, None) => (false, "unchanged"),
    }
}

fn render_generic_param(param: &ast::GenericParam) -> String {
    let where_clause = ast::where_clause(param.items.iter(), &render_type);
    ast::type_parameter_text(&param.name, &param.bounds, &param.items, &render_type) + &where_clause
}

pub(crate) fn render_type(ty: &TypeExpr) -> String {
    if let Some((owner, name)) = crate::ast::associated_type(ty) {
        return format!("{}::{name}", render_type(owner));
    }
    match &ty.kind {
        TypeKind::Unit => "()".to_string(),
        TypeKind::DynTrait { trait_name } => format!("dyn {trait_name}"),
        TypeKind::Named { name, args } if name == "Fn" => {
            let mut args = args.clone();
            // As in the clause of a function, the order of the effects changes nothing.
            if let Some(TypeKind::WithEffects { effects, .. }) =
                args.last_mut().map(|last| &mut last.kind)
            {
                effects.sort_by(|a, b| a.name.cmp(&b.name));
                effects.dedup_by(|a, b| a.name == b.name);
            }
            crate::ast::function_type_text(&args, render_type)
        }
        TypeKind::Named { name, args } => {
            if args.is_empty() {
                name.clone()
            } else {
                format!(
                    "{}[{}]",
                    name,
                    args.iter().map(render_type).collect::<Vec<_>>().join(", ")
                )
            }
        }
        TypeKind::Hole => "_".to_string(),
        TypeKind::WithEffects { result, .. } => render_type(result),
    }
}

pub(crate) fn render_expr(expr: &Expr) -> String {
    match &expr.kind {
        ExprKind::Int(value, ..) => value.to_string(),
        ExprKind::Float(value, ..) => render_float_literal(*value),
        ExprKind::Bool(value) => value.to_string(),
        ExprKind::Char(value) => format!("{:?}", value),
        ExprKind::String(value) => format!("{value:?}"),
        ExprKind::Unit => "()".to_string(),
        ExprKind::Var(name) => name.clone(),
        ExprKind::Call {
            callee,
            args,
            arg_names,
            ..
        } => {
            let rendered_args = args
                .iter()
                .enumerate()
                .map(|(idx, arg)| {
                    if let Some(name) = arg_names.get(idx).and_then(|name| name.as_deref()) {
                        format!("{}: {}", name, render_expr(arg))
                    } else {
                        render_expr(arg)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{}({rendered_args})", render_expr(callee))
        }
        ExprKind::TemplateLiteral { template, args } => render_template_literal(template, args),
        ExprKind::Closure {
            params,
            ret_type,
            body,
        } => {
            let rendered_params = params
                .iter()
                .map(|param| match &param.ty {
                    Some(ty) => format!("{}: {}", param.name, render_type(ty)),
                    None => param.name.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            match ret_type {
                Some(ret_type) => format!(
                    "|{rendered_params}| -> {} {}",
                    render_type(ret_type),
                    render_block(body)
                ),
                None => format!("|{rendered_params}| {}", render_block(body)),
            }
        }
        ExprKind::If {
            cond,
            then_block,
            else_block,
        } => format!(
            "if {} {} else {}",
            render_expr(cond),
            render_block(then_block),
            render_block(else_block)
        ),
        ExprKind::While { cond, body, .. } => {
            let (invariants, cond) = written_condition(cond);
            let clauses = loop_clauses::text(&invariants, written_measure(body), render_expr);
            format!(
                "while {}{clauses} {}",
                render_expr(cond),
                render_block(body)
            )
        }
        ExprKind::Loop { body, .. } => format!("loop {}", render_block(body)),
        ExprKind::Break { expr, .. } => match expr {
            Some(expr) => format!("break {}", render_expr(expr)),
            None => "break".to_string(),
        },
        ExprKind::Return { expr } => match expr {
            Some(expr) => format!("return {}", render_expr(expr)),
            None => "return".to_string(),
        },
        ExprKind::Continue { .. } => "continue".to_string(),
        ExprKind::Match { expr, arms } => {
            let rendered_arms = arms
                .iter()
                .map(|arm| {
                    let guard = arm
                        .guard
                        .as_ref()
                        .map(|guard| format!(" if {}", render_expr(guard)))
                        .unwrap_or_default();
                    format!(
                        "{}{} => {}",
                        render_pattern(&arm.pattern),
                        guard,
                        render_expr(&arm.body)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("match {} {{ {rendered_arms} }}", render_expr(expr))
        }
        ExprKind::Binary { op, lhs, rhs } => {
            format!(
                "({} {} {})",
                render_expr(lhs),
                render_binop(*op),
                render_expr(rhs)
            )
        }
        ExprKind::Unary { op, expr } => format!("{}{}", render_unary_op(*op), render_expr(expr)),
        ExprKind::Borrow { mutable, expr } => {
            if *mutable {
                format!("&mut {}", render_expr(expr))
            } else {
                format!("&{}", render_expr(expr))
            }
        }
        ExprKind::Await { expr } => format!("await {}", render_expr(expr)),
        ExprKind::Try { expr } => format!("{}?", render_expr(expr)),
        ExprKind::UnsafeBlock { block } => format!("unsafe {}", render_block(block)),
        ExprKind::Block { block } => match ast::old_value(expr) {
            Some(value) => format!("old({})", render_expr(value)),
            None => match written_quantifier(expr) {
                Some(parts) => parts.text(render_expr),
                None => render_block(block),
            },
        },
        ExprKind::StructInit { name, fields } => {
            let rendered_fields = fields
                .iter()
                .map(|(field, value, _)| format!("{field}: {}", render_expr(value)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{name} {{ {rendered_fields} }}")
        }
        ExprKind::FieldAccess { base, field } => {
            let deref = matches!(&base.kind, ExprKind::FieldAccess { field, .. }
                if ast::is_dereference(field));
            ast::render_field_access(&render_expr(base), deref, field)
        }
    }
}

fn render_template_literal(template: &str, args: &[Expr]) -> String {
    let mut out = String::from("f\"");
    for (idx, text) in crate::ast::template_texts(template).iter().enumerate() {
        push_escaped_template_segment(&mut out, text);
        if let Some(arg) = args.get(idx) {
            out.push('{');
            out.push_str(&render_expr(arg));
            out.push('}');
        }
    }
    out.push('"');
    out
}

fn push_escaped_template_segment(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            _ => out.push(ch),
        }
    }
}

fn render_block(block: &ast::Block) -> String {
    // The loop around the block has the measure.
    let measure = usize::from(written_measure(block).is_some());
    let stmts = block.stmts.iter().skip(measure);
    let mut parts = stmts.map(render_stmt).collect::<Vec<_>>();
    if let Some(tail) = &block.tail {
        parts.push(render_expr(tail));
    }
    if parts.is_empty() {
        "{ }".to_string()
    } else {
        format!("{{ {} }}", parts.join("; "))
    }
}

pub(crate) fn render_stmt(stmt: &Stmt) -> String {
    match stmt {
        Stmt::Let {
            name,
            mutable,
            ty,
            expr,
            ..
        } => {
            let mut_prefix = if *mutable { "mut " } else { "" };
            let rendered_ty = ty
                .as_ref()
                .map(|ty| format!(": {}", render_type(ty)))
                .unwrap_or_default();
            format!(
                "let {mut_prefix}{name}{rendered_ty} = {}",
                render_expr(expr)
            )
        }
        Stmt::Assign {
            target,
            path,
            op,
            expr,
            ..
        } => {
            let mut place = target.clone();
            let mut deref = false;
            for projection in path {
                match projection {
                    crate::ast::PlaceProjection::Field { name, .. } => {
                        place = ast::render_field_access(&place, deref, name);
                        deref = ast::is_dereference(name);
                    }
                    crate::ast::PlaceProjection::Index { index, .. } => {
                        if deref {
                            place = format!("({place})");
                            deref = false;
                        }
                        place.push('[');
                        place.push_str(&render_expr(index));
                        place.push(']');
                    }
                }
            }
            let assign_op = op.map(|op| format!("{}=", render_binop(op)));
            format!(
                "{place} {} {}",
                assign_op.as_deref().unwrap_or("="),
                render_expr(expr)
            )
        }
        Stmt::Expr { expr, .. } => render_expr(expr),
        Stmt::Return { expr, .. } => match expr {
            Some(expr) => format!("return {}", render_expr(expr)),
            None => "return".to_string(),
        },
        Stmt::Assert { expr, message, .. } => {
            format!("assert({}, {message:?})", render_expr(expr))
        }
    }
}

pub(crate) fn render_pattern(pattern: &Pattern) -> String {
    match &pattern.kind {
        PatternKind::Wildcard => "_".to_string(),
        PatternKind::Var(name) => name.clone(),
        PatternKind::Int(value, ..) => value.to_string(),
        PatternKind::Char(value) => format!("{value:?}"),
        PatternKind::String(value) => {
            format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
        }
        PatternKind::Bool(value) => value.to_string(),
        PatternKind::Unit => "()".to_string(),
        PatternKind::Float(value) => format!("{value:?}"),
        PatternKind::Range {
            start,
            end,
            inclusive,
        } => crate::ast::render_range_pattern(start.as_ref(), end.as_ref(), *inclusive),
        PatternKind::Binding { name, pattern } => format!("{name} @ {}", render_pattern(pattern)),
        PatternKind::Or { patterns } => patterns
            .iter()
            .map(render_pattern)
            .collect::<Vec<_>>()
            .join(" | "),
        PatternKind::Variant { name, args } => {
            if args.is_empty() {
                name.clone()
            } else {
                format!(
                    "{}({})",
                    name,
                    args.iter()
                        .map(render_pattern)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        PatternKind::Struct {
            name,
            fields,
            has_rest,
        } => {
            let mut parts = fields
                .iter()
                .map(|field| {
                    if matches!(&field.pattern.kind, PatternKind::Var(binding) if binding == &field.name)
                    {
                        field.name.clone()
                    } else {
                        format!("{}: {}", field.name, render_pattern(&field.pattern))
                    }
                })
                .collect::<Vec<_>>();
            if *has_rest {
                parts.push("..".to_string());
            }
            format!("{name} {{ {} }}", parts.join(", "))
        }
    }
}

fn render_float_literal(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_string()
    } else if value == f64::INFINITY {
        "inf".to_string()
    } else if value == f64::NEG_INFINITY {
        "-inf".to_string()
    } else {
        let mut text = format!("{value}");
        if !text.contains('.') && !text.contains('e') && !text.contains('E') {
            text.push_str(".0");
        }
        text
    }
}

fn render_binop(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Mod => "%",
        BinOp::BitAnd => "&",
        BinOp::BitOr => "|",
        BinOp::BitXor => "^",
        BinOp::Shl => "<<",
        BinOp::Shr => ">>",
        BinOp::Ushr => ">>>",
        BinOp::Eq => "==",
        BinOp::Ne => "!=",
        BinOp::Lt => "<",
        BinOp::Le => "<=",
        BinOp::Gt => ">",
        BinOp::Ge => ">=",
        BinOp::And => "&&",
        BinOp::Or => "||",
    }
}

fn render_unary_op(op: ast::UnaryOp) -> &'static str {
    match op {
        ast::UnaryOp::Neg => "-",
        ast::UnaryOp::Not => "!",
        ast::UnaryOp::BitNot => "~",
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::diff_files;

    #[test]
    fn diff_reports_signature_effect_and_contract_changes_deterministically() {
        let dir = tempdir().expect("tempdir");
        let old_path = dir.path().join("v1.aic");
        let new_path = dir.path().join("v2.aic");

        fs::write(
            &old_path,
            r#"module demo.main;
fn compute[T](x: T) -> Int effects { io } requires x == x ensures result >= 0 {
    1
}
fn removed() -> Int { 0 }
"#,
        )
        .expect("write old file");

        fs::write(
            &new_path,
            r#"module demo.main;
fn compute[T, U](x: T, y: U) -> Float effects { io, fs } requires x == x ensures result >= 0.0 {
    1.0
}
fn added() -> Int { 0 }
"#,
        )
        .expect("write new file");

        let first = diff_files(&old_path, &new_path).expect("first diff");
        let second = diff_files(&old_path, &new_path).expect("second diff");
        assert_eq!(
            serde_json::to_string(&first).expect("serialize first"),
            serde_json::to_string(&second).expect("serialize second")
        );

        assert_eq!(first.summary.breaking, 6);
        assert_eq!(first.summary.non_breaking, 1);

        let kinds = first
            .changes
            .iter()
            .map(|change| change.kind.as_str())
            .collect::<Vec<_>>();
        assert!(kinds.contains(&"function_removed"));
        assert!(kinds.contains(&"function_added"));
        assert!(kinds.contains(&"generics_changed"));
        assert!(kinds.contains(&"params_changed"));
        assert!(kinds.contains(&"return_changed"));
        assert!(kinds.contains(&"effects_changed"));
        assert!(kinds.contains(&"ensures_changed"));
    }

    #[test]
    fn diff_reports_the_effects_that_other_modules_can_name() {
        let dir = tempdir().expect("tempdir");
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            fs::write(&path, format!("module demo.main;\n{text}")).expect("write file");
            path
        };
        let old = write(
            "v1.aic",
            "pub effect db;\npub effect mail;\npub effect log;\neffect cache;\n",
        );
        let new = write(
            "v2.aic",
            "pub effect db;\neffect mail;\npub(crate) effect log;\npub effect pay;\n",
        );
        let report = diff_files(&old, &new).expect("diff");
        let changes: Vec<_> = (report.changes.iter())
            .map(|it| (it.kind.as_str(), it.effect.as_deref(), it.breaking))
            .collect();
        assert_eq!(
            changes,
            [
                ("effect_visibility_changed", Some("log"), true),
                ("effect_removed", Some("mail"), true),
                ("effect_added", Some("pay"), false),
            ]
        );
        let text = serde_json::to_string(&report).expect("json");
        assert!(!text.contains("function"), "{text}");
    }

    #[test]
    fn diff_includes_imported_modules_for_cross_module_changes() {
        let dir = tempdir().expect("tempdir");
        let old_root = dir.path().join("old");
        let new_root = dir.path().join("new");
        fs::create_dir_all(old_root.join("demo")).expect("mkdir old demo");
        fs::create_dir_all(new_root.join("demo")).expect("mkdir new demo");

        fs::write(
            old_root.join("main.aic"),
            "module demo.main;\nimport demo.util;\nfn main() -> Int { 0 }\n",
        )
        .expect("write old main");
        fs::write(
            new_root.join("main.aic"),
            "module demo.main;\nimport demo.util;\nfn main() -> Int { 0 }\n",
        )
        .expect("write new main");

        fs::write(
            old_root.join("demo/util.aic"),
            r#"module demo.util;
fn helper(x: Int) -> Int effects { io } requires x > 0 ensures result > 0 { x }
"#,
        )
        .expect("write old util");
        fs::write(
            new_root.join("demo/util.aic"),
            r#"module demo.util;
fn helper(x: Int) -> Int effects { io, fs } requires x >= 0 ensures result > 0 { x }
"#,
        )
        .expect("write new util");

        let report =
            diff_files(&old_root.join("main.aic"), &new_root.join("main.aic")).expect("report");

        assert!(report.changes.iter().any(|change| {
            change.module == "demo.util"
                && change.function == "helper"
                && change.kind == "effects_changed"
        }));
        assert!(report.changes.iter().any(|change| {
            change.module == "demo.util"
                && change.function == "helper"
                && change.kind == "requires_changed"
        }));
    }
}
