use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::ast::{self, BinOp};
use crate::contracts::{self, old::old_value};
use crate::cost;
use crate::driver::FrontendOutput;
use crate::effect_docs::declarations;
use crate::field_names;
use crate::fn_effects::{in_source_form, result_in_source_form};
use crate::ir;
use crate::loop_clauses::{self, condition, measure};
use crate::ownership::ParameterMode;
use crate::package_workflow::is_hidden;
use crate::program_tests;
use crate::project_root::project_dir;
use crate::quantifiers::quantifier;
use crate::source_files::is_source;
use crate::std_policy::find_deprecated_api;
use crate::type_names::{shown, shown_in, written};
use crate::unstable;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocFormat {
    All,
    Html,
    Markdown,
    Json,
}

impl DocFormat {
    fn wants_markdown(self) -> bool {
        matches!(self, DocFormat::All | DocFormat::Markdown)
    }

    fn wants_html(self) -> bool {
        matches!(self, DocFormat::All | DocFormat::Html)
    }

    fn wants_json(self) -> bool {
        matches!(self, DocFormat::All | DocFormat::Json)
    }
}

#[derive(Debug, Clone)]
pub struct DocOutput {
    pub output_dir: PathBuf,
    pub index_path: Option<PathBuf>,
    pub html_path: Option<PathBuf>,
    pub api_json_path: Option<PathBuf>,
    pub primary_path: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
struct DocIndex {
    schema_version: u32,
    modules: Vec<DocModule>,
}

#[derive(Debug, Clone, Serialize)]
struct DocModule {
    module: String,
    items: Vec<DocItem>,
}

#[derive(Debug, Clone, Serialize)]
struct DocItem {
    kind: String,
    name: String,
    /// The name in links, which no other item of its kind has.
    #[serde(skip)]
    link_name: String,
    signature: String,
    summary: Option<String>,
    doc: Option<String>,
    examples: Vec<String>,
    effects: Vec<String>,
    requires: Option<String>,
    ensures: Option<String>,
    invariant: Option<String>,
    return_type: Option<String>,
    return_type_link: Option<String>,
    source_path: Option<String>,
    source_line: Option<usize>,
    deprecated: Option<DocDeprecated>,
    /// The item has `#[unstable]`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    unstable: bool,
    /// What a function does with each parameter that is not plain.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    parameters: Vec<ParameterMode>,
    /// What the effects mean that the program declares.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    declared_effects: Vec<DocEffect>,
}

/// `effect db;` for a function, a trait or an `impl` that names the effect.
#[derive(Debug, Clone, Serialize)]
struct DocEffect {
    name: String,
    module: String,
    summary: Option<String>,
    link: String,
}

#[derive(Debug, Clone, Serialize)]
struct DocDeprecated {
    replacement: String,
    since: String,
    note: String,
}

#[derive(Debug, Clone, Default)]
struct SourceDocMeta {
    doc: Option<String>,
    summary: Option<String>,
    examples: Vec<String>,
    source_path: String,
    source_line: usize,
}

/// The texts of the types of a program.
pub(crate) fn type_texts(program: &ir::Program) -> BTreeMap<ir::TypeId, String> {
    let types = program.types.iter();
    let mut texts: BTreeMap<_, _> = types.map(|ty| (ty.id, ty.repr.clone())).collect();
    texts.extend(program.types_with_effects.clone());
    texts
}

pub fn generate_docs(
    front: &FrontendOutput,
    output_dir: &Path,
    input_path: &Path,
    format: DocFormat,
) -> anyhow::Result<DocOutput> {
    fs::create_dir_all(output_dir)?;

    let type_map = type_texts(&front.ir);
    let source_meta = collect_source_doc_meta(input_path)?;
    let mut parameter_modes = front.parameter_modes().unwrap_or_default();

    let intrinsics = front.ir.items.iter().filter_map(|item| match item {
        ir::Item::Function(func) if func.is_intrinsic => Some((func.symbol, func)),
        _ => None,
    });
    let intrinsics = intrinsics.collect::<BTreeMap<_, _>>();

    let mut modules = BTreeMap::<String, Vec<DocItem>>::new();

    for (idx, item) in front.ir.items.iter().enumerate() {
        // The trait shows the contracts of its methods, and which have a default body.
        if matches!(item, ir::Item::Function(func) if func.default_method.is_function_of_trait()) {
            continue;
        }
        // Only the tests can call it (see `program_tests`).
        if matches!(item, ir::Item::Function(func) if program_tests::is_added(&func.name)) {
            continue;
        }
        let module = module_of_item(front, idx);

        let mut doc_item = match item {
            ir::Item::Function(func) => {
                let ret_type = type_map
                    .get(&func.ret_type)
                    .cloned()
                    .unwrap_or_else(|| "<?>".to_string());
                let effects = func.effects.clone();
                let requires = func.requires.as_ref().map(render_expr);
                let of_c_code = || ensures_of_intrinsic(func, &intrinsics);
                let ensures = func.ensures.as_ref().map(render_expr).or_else(of_c_code);
                let deprecated =
                    find_deprecated_api(&module, &func.name).map(|entry| DocDeprecated {
                        replacement: entry.replacement.to_string(),
                        since: entry.since.to_string(),
                        note: entry.note.to_string(),
                    });
                let meta = source_meta
                    .get(&(
                        module.clone(),
                        "fn".to_string(),
                        written(&func.name).into_owned(),
                    ))
                    .cloned()
                    .unwrap_or_default();
                // The compiler keeps an alias and a constant as a function.
                let alias = crate::ast::decode_internal_type_alias(&func.name);
                let constant = crate::ast::decode_internal_const(&func.name);
                let (kind, name) = match (alias, constant) {
                    (Some(name), _) => ("type", name),
                    (None, Some(name)) => ("const", name),
                    (None, None) => ("fn", func.name.as_str()),
                };
                let of_condition = crate::ir_builder::is_generated_try_new(func, &front.ir)
                    .then(|| try_new_text(&func.name));
                DocItem {
                    kind: kind.to_string(),
                    name: name.to_string(),
                    link_name: String::new(),
                    signature: render_function_signature(func, &type_map),
                    summary: meta.summary.or(of_condition),
                    doc: meta.doc,
                    examples: meta.examples,
                    effects,
                    requires,
                    ensures,
                    invariant: None,
                    return_type: (kind == "fn").then_some(ret_type),
                    return_type_link: None,
                    source_path: if meta.source_path.is_empty() {
                        None
                    } else {
                        Some(meta.source_path)
                    },
                    source_line: if meta.source_line == 0 {
                        None
                    } else {
                        Some(meta.source_line)
                    },
                    deprecated,
                    unstable: unstable::is_unstable(&func.attrs),
                    parameters: parameter_modes.remove(&func.symbol).unwrap_or_default(),
                    declared_effects: Vec::new(),
                }
            }
            ir::Item::Struct(strukt) => build_non_function_doc_item(
                &source_meta,
                &module,
                "struct",
                &strukt.name,
                render_struct_signature(strukt, &type_map),
                (strukt.invariant.as_ref())
                    .map(|clause| contracts::text::in_type(strukt, render_expr(clause))),
                &strukt.attrs,
            ),
            ir::Item::Enum(enm) => build_non_function_doc_item(
                &source_meta,
                &module,
                "enum",
                &enm.name,
                render_enum_signature(enm, &type_map),
                None,
                &enm.attrs,
            ),
            ir::Item::Trait(trait_def) => build_non_function_doc_item(
                &source_meta,
                &module,
                "trait",
                &trait_def.name,
                render_trait_signature(&front.ir, trait_def, &type_map),
                None,
                &trait_def.attrs,
            ),
            ir::Item::Impl(impl_def) => build_non_function_doc_item(
                &source_meta,
                &module,
                "impl",
                &impl_def.trait_name,
                render_impl_signature(impl_def, &type_map),
                None,
                &[],
            ),
            ir::Item::Effect(effect) => build_non_function_doc_item(
                &source_meta,
                &module,
                "effect",
                &effect.name,
                format!("effect {};", effect.name),
                None,
                &[],
            ),
        };

        doc_item.declared_effects = declarations(&front.ir, item.functions())
            .into_iter()
            .filter_map(|index| doc_effect(front, &source_meta, index, &module))
            .collect();
        modules.entry(module).or_default().push(doc_item);
    }

    for items in modules.values_mut() {
        items.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.name.cmp(&b.name)));
    }

    let mut module_docs = modules
        .into_iter()
        .map(|(module, items)| DocModule { module, items })
        .collect::<Vec<_>>();
    module_docs.sort_by(|a, b| a.module.cmp(&b.module));

    let known_types = module_docs
        .iter()
        .flat_map(|module| module.items.iter())
        .filter(|item| is_type_kind(&item.kind))
        .map(|item| item.name.clone())
        .collect::<BTreeSet<_>>();
    for module in &mut module_docs {
        for item in &mut module.items {
            if let Some(ret_ty) = &item.return_type {
                let base = base_type_name(ret_ty);
                if known_types.contains(base) {
                    item.return_type_link = Some(format!("#type-{}", anchor_token(&shown(base))));
                }
            }
            item.link_name = shown(&item.name).into_owned();
            let texts = [&mut item.name, &mut item.signature].into_iter();
            let optional = [
                &mut item.return_type,
                &mut item.requires,
                &mut item.ensures,
                &mut item.invariant,
            ];
            let texts = texts.chain(&mut item.effects);
            for text in texts.chain(optional.into_iter().flatten()) {
                *text = in_source_form(shown_in(text, Some(&module.module)).into_owned());
            }
        }
    }

    let doc_index = DocIndex {
        schema_version: 1,
        modules: module_docs,
    };

    let mut index_path = None;
    let mut html_path = None;
    let mut api_json_path = None;

    if format.wants_markdown() {
        let md_path = output_dir.join("index.md");
        fs::write(&md_path, render_markdown(&doc_index))?;
        index_path = Some(md_path);
    }
    if format.wants_html() {
        let html = output_dir.join("index.html");
        fs::write(&html, render_html(&doc_index))?;
        html_path = Some(html);
    }
    if format.wants_json() {
        let json_path = output_dir.join("api.json");
        fs::write(
            &json_path,
            format!("{}\n", serde_json::to_string_pretty(&doc_index)?),
        )?;
        api_json_path = Some(json_path);
    }

    let primary_path = match format {
        DocFormat::Html => html_path
            .clone()
            .unwrap_or_else(|| output_dir.join("index.html")),
        DocFormat::Markdown => index_path
            .clone()
            .unwrap_or_else(|| output_dir.join("index.md")),
        DocFormat::Json => api_json_path
            .clone()
            .unwrap_or_else(|| output_dir.join("api.json")),
        DocFormat::All => html_path
            .clone()
            .or_else(|| index_path.clone())
            .or_else(|| api_json_path.clone())
            .unwrap_or_else(|| output_dir.join("index.html")),
    };

    Ok(DocOutput {
        output_dir: output_dir.to_path_buf(),
        index_path,
        html_path,
        api_json_path,
        primary_path,
    })
}

fn module_of_item(front: &FrontendOutput, index: usize) -> String {
    let module = front.item_modules.get(index).and_then(Option::as_ref);
    let module = module.or(front.ir.module.as_ref());
    module.map_or_else(|| "<entry>".to_string(), |path| path.join("."))
}

/// What `std` says about the result of an intrinsic function, when `func` only calls it: the
/// clauses stand at the intrinsic function, and people read about `func`.
fn ensures_of_intrinsic(
    func: &ir::Function,
    intrinsics: &BTreeMap<ir::SymbolId, &ir::Function>,
) -> Option<String> {
    let call = (func.body.tail.as_deref()).filter(|_| func.body.stmts.is_empty())?;
    let ir::ExprKind::Call { args, symbol, .. } = &call.kind else {
        return None;
    };
    let called = intrinsics.get(symbol.as_ref()?)?;
    let is_place = |arg: &ir::Expr| match &arg.kind {
        ir::ExprKind::Var(_) => true,
        ir::ExprKind::FieldAccess { base, .. } => matches!(base.kind, ir::ExprKind::Var(_)),
        _ => false,
    };
    if !args.iter().all(is_place) {
        return None;
    }
    let mut clause = called.ensures.clone()?;
    // An argument can have the name of another parameter, so each parameter first gets a name
    // that no program can write.
    let place = |index: usize| format!("${index}");
    ir::visit_expr_mut(&mut clause, &mut |expr| {
        if let ir::ExprKind::Var(name) = &mut expr.kind {
            let mut params = called.params.iter();
            if let Some(index) = params.position(|param| param.name == *name) {
                *name = place(index);
            }
        }
    });
    ir::visit_expr_mut(&mut clause, &mut |expr| {
        if let ir::ExprKind::Var(name) = &expr.kind {
            let mut args = args.iter().enumerate();
            if let Some((_, arg)) = args.find(|(index, _)| place(*index) == *name) {
                expr.kind = arg.kind.clone();
            }
        }
    });
    Some(render_expr(&clause))
}

/// The effect that the item `index` declares, for an item of the module
/// `seen_from`.
fn doc_effect(
    front: &FrontendOutput,
    source_meta: &BTreeMap<(String, String, String), SourceDocMeta>,
    index: usize,
    seen_from: &str,
) -> Option<DocEffect> {
    let ir::Item::Effect(def) = &front.ir.items[index] else {
        return None;
    };
    let module = module_of_item(front, index);
    let name = written(&def.name).into_owned();
    let meta = source_meta.get(&(module.clone(), "effect".to_string(), name));
    Some(DocEffect {
        name: shown_in(&def.name, Some(seen_from)).into_owned(),
        summary: meta.and_then(|meta| meta.summary.clone()),
        link: format!("#{}", anchor_of("effect", &shown(&def.name))),
        module,
    })
}

fn render_markdown(index: &DocIndex) -> String {
    let mut out = String::new();
    out.push_str("# Liyana API Documentation\n\n");
    for module in &index.modules {
        out.push_str(&format!("## {}\n\n", module.module));
        for item in &module.items {
            let anchor = item_anchor(item);
            out.push_str(&format!("<a id=\"{anchor}\"></a>\n"));
            out.push_str(&format!("### {} {}\n\n", item.kind, item.name));
            out.push_str("```liyana\n");
            out.push_str(&item.signature);
            out.push_str("\n```\n\n");
            if let Some(summary) = &item.summary {
                out.push_str(summary);
                out.push_str("\n\n");
            }
            if let Some(doc) = &item.doc {
                out.push_str(doc);
                out.push_str("\n\n");
            }
            if let Some(source_path) = &item.source_path {
                if let Some(source_line) = item.source_line {
                    out.push_str(&format!("- Source: `{}:{}`\n", source_path, source_line));
                } else {
                    out.push_str(&format!("- Source: `{}`\n", source_path));
                }
            }
            if let Some(ret) = &item.return_type {
                if let Some(link) = &item.return_type_link {
                    out.push_str(&format!("- Returns: [{}]({})\n", ret, link));
                } else {
                    out.push_str(&format!("- Returns: `{}`\n", ret));
                }
            }
            for param in &item.parameters {
                out.push_str(&format!(
                    "- Parameter `{}` {}\n",
                    param.name,
                    param.describe()
                ));
            }
            if !item.effects.is_empty() {
                out.push_str(&format!("- Effects: `{}`\n", item.effects.join(", ")));
            }
            for effect in &item.declared_effects {
                out.push_str(&format!("- Effect [{}]({})", effect.name, effect.link));
                if let Some(summary) = &effect.summary {
                    out.push_str(&format!(": {summary}"));
                }
                out.push('\n');
            }
            if let Some(requires) = &item.requires {
                out.push_str(&format!("- Requires: `{}`\n", requires));
            }
            if let Some(ensures) = &item.ensures {
                out.push_str(&format!("- Ensures: `{}`\n", ensures));
            }
            if let Some(invariant) = &item.invariant {
                out.push_str(&format!("- Invariant: `{}`\n", invariant));
            }
            if item.unstable {
                out.push_str(&format!("- Unstable: {}\n", unstable::MEANING));
            }
            if let Some(deprecated) = &item.deprecated {
                out.push_str(&format!(
                    "- Deprecated: since `{}`; use `{}` ({})\n",
                    deprecated.since, deprecated.replacement, deprecated.note
                ));
            }
            if !item.examples.is_empty() {
                out.push_str("- Examples:\n");
                for example in &item.examples {
                    out.push_str("```liyana\n");
                    out.push_str(example);
                    out.push_str("\n```\n");
                }
            }
            out.push('\n');
        }
    }
    out
}

fn build_non_function_doc_item(
    source_meta: &BTreeMap<(String, String, String), SourceDocMeta>,
    module: &str,
    kind: &str,
    name: &str,
    signature: String,
    invariant: Option<String>,
    attrs: &[ast::Attribute],
) -> DocItem {
    let meta = source_meta
        .get(&(
            module.to_string(),
            kind.to_string(),
            written(name).into_owned(),
        ))
        .cloned()
        .unwrap_or_default();
    DocItem {
        kind: kind.to_string(),
        name: name.to_string(),
        link_name: String::new(),
        signature: unstable::written_before_signature(attrs) + &signature,
        summary: meta.summary,
        doc: meta.doc,
        examples: meta.examples,
        effects: Vec::new(),
        requires: None,
        ensures: None,
        invariant,
        return_type: None,
        return_type_link: None,
        source_path: if meta.source_path.is_empty() {
            None
        } else {
            Some(meta.source_path)
        },
        source_line: if meta.source_line == 0 {
            None
        } else {
            Some(meta.source_line)
        },
        deprecated: None,
        unstable: unstable::is_unstable(attrs),
        parameters: Vec::new(),
        declared_effects: Vec::new(),
    }
}

fn collect_source_doc_meta(
    input_path: &Path,
) -> anyhow::Result<BTreeMap<(String, String, String), SourceDocMeta>> {
    let mut files = Vec::new();
    let root = doc_source_root(input_path);
    collect_sources(&root, &mut files)?;
    files.sort();

    let mut meta = BTreeMap::<(String, String, String), SourceDocMeta>::new();
    for file in files {
        let source = match fs::read_to_string(&file) {
            Ok(source) => source,
            Err(_) => continue,
        };
        let (program, diagnostics) = crate::parser::parse(&source, &file.to_string_lossy());
        if diagnostics.iter().any(|d| d.is_error()) {
            continue;
        }
        let Some(program) = program else {
            continue;
        };
        let module = program
            .module
            .as_ref()
            .map(|module| module.path.join("."))
            .unwrap_or_else(|| "<entry>".to_string());
        let docs_by_line = collect_decl_doc_map_by_line(&source);

        for item in program.items {
            let (kind, name, span_start) = match item {
                crate::ast::Item::Function(func) => ("fn".to_string(), func.name, func.span.start),
                crate::ast::Item::Struct(strukt) => {
                    ("struct".to_string(), strukt.name, strukt.span.start)
                }
                crate::ast::Item::Enum(enm) => ("enum".to_string(), enm.name, enm.span.start),
                crate::ast::Item::Trait(trait_def) => {
                    ("trait".to_string(), trait_def.name, trait_def.span.start)
                }
                crate::ast::Item::Impl(impl_def) => {
                    ("impl".to_string(), impl_def.trait_name, impl_def.span.start)
                }
                crate::ast::Item::Effect(effect) => {
                    ("effect".to_string(), effect.name, effect.span.start)
                }
            };
            let line = offset_to_line_number(&source, span_start);
            let doc = docs_by_line.get(&line).cloned();
            let summary = doc
                .as_ref()
                .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
                .map(|line| line.trim().to_string());
            let examples = doc
                .as_ref()
                .map(|text| extract_doc_examples(text))
                .unwrap_or_default();

            meta.insert(
                (module.clone(), kind, name),
                SourceDocMeta {
                    doc,
                    summary,
                    examples,
                    source_path: file.to_string_lossy().to_string(),
                    source_line: line,
                },
            );
        }
    }

    Ok(meta)
}

fn doc_source_root(input_path: &Path) -> PathBuf {
    if input_path.is_dir() {
        input_path.to_path_buf()
    } else {
        input_path
            .parent()
            .map(|parent| project_dir(parent).to_path_buf())
            .unwrap_or_else(|| input_path.to_path_buf())
    }
}

fn collect_sources(root: &Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    if root.is_file() {
        if is_source(root) {
            out.push(root.to_path_buf());
        }
        return Ok(());
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if is_hidden(&path) {
            continue;
        }
        if path.is_dir() {
            collect_sources(&path, out)?;
            continue;
        }
        if is_source(&path) {
            out.push(path);
        }
    }
    Ok(())
}

fn collect_decl_doc_map_by_line(source: &str) -> BTreeMap<usize, String> {
    let mut map = BTreeMap::new();
    let mut pending = Vec::<String>::new();

    for (index, raw_line) in source.lines().enumerate() {
        let trimmed = raw_line.trim_start();
        if let Some(doc) = trimmed.strip_prefix("///") {
            pending.push(doc.trim_start().to_string());
            continue;
        }
        if trimmed.starts_with("#[") {
            continue;
        }
        if is_declaration_line(trimmed) {
            if !pending.is_empty() {
                map.insert(index + 1, pending.join("\n"));
                pending.clear();
            }
            continue;
        }
        pending.clear();
    }

    map
}

fn is_declaration_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let stripped = if let Some(rest) = trimmed.strip_prefix("pub(crate)") {
        rest.trim_start()
    } else if let Some(rest) = trimmed.strip_prefix("pub") {
        rest.trim_start()
    } else {
        trimmed
    };
    stripped.starts_with("fn ")
        || stripped.starts_with("async fn ")
        || stripped.starts_with("unsafe fn ")
        || stripped.starts_with("intrinsic fn ")
        || stripped.starts_with("extern ")
        || stripped.starts_with("struct ")
        || stripped.starts_with("enum ")
        || stripped.starts_with("trait ")
        || stripped.starts_with("impl ")
        || stripped.starts_with("module ")
        || stripped.starts_with("const ")
        || stripped.starts_with("type ")
        || stripped.starts_with("effect ")
        || stripped.starts_with("newtype ")
}

fn offset_to_line_number(source: &str, offset: usize) -> usize {
    let upto = source.len().min(offset);
    source[..upto].bytes().filter(|byte| *byte == b'\n').count() + 1
}

fn extract_doc_examples(doc: &str) -> Vec<String> {
    let mut examples = Vec::new();
    let mut in_block = false;
    let mut current = Vec::<String>::new();
    for line in doc.lines() {
        let trimmed = line.trim_start();
        let is_source = ["```liyana", "```aic"]
            .iter()
            .any(|start| trimmed.starts_with(start));
        if !in_block && (is_source || trimmed == "```") {
            in_block = true;
            current.clear();
            continue;
        }
        if in_block && trimmed.starts_with("```") {
            let example = current.join("\n").trim().to_string();
            if !example.is_empty() {
                examples.push(example);
            }
            in_block = false;
            current.clear();
            continue;
        }
        if in_block {
            current.push(line.to_string());
        }
    }
    examples
}

fn base_type_name(ty: &str) -> &str {
    ty.split_once('[')
        .map(|(base, _)| base.trim())
        .unwrap_or_else(|| ty.trim())
}

fn anchor_token(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn item_anchor(item: &DocItem) -> String {
    anchor_of(&item.kind, &item.link_name)
}

fn anchor_of(kind: &str, name: &str) -> String {
    if is_type_kind(kind) {
        return format!("type-{}", anchor_token(name));
    }
    format!("item-{}-{}", anchor_token(kind), anchor_token(name))
}

fn render_html(index: &DocIndex) -> String {
    let mut out = String::new();
    out.push_str("<!doctype html><html><head><meta charset=\"utf-8\"/>");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"/>");
    out.push_str("<title>Liyana API Documentation</title>");
    out.push_str("<style>body{font-family:ui-sans-serif,system-ui,sans-serif;margin:2rem;line-height:1.4;}code,pre{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;}pre{background:#f6f8fa;padding:0.75rem;border-radius:6px;overflow:auto;}article{border:1px solid #e5e7eb;border-radius:8px;padding:1rem;margin:0.75rem 0;}input{width:100%;max-width:32rem;padding:0.5rem;margin:0.75rem 0;}h2{margin-top:2rem;}</style>");
    out.push_str("</head><body>");
    out.push_str("<h1>Liyana API Documentation</h1>");
    out.push_str("<p><input id=\"searchBox\" type=\"search\" placeholder=\"Search modules, symbols, signatures, docs...\" /></p>");
    for module in &index.modules {
        out.push_str(&format!(
            "<section><h2>{}</h2>",
            escape_html(&module.module)
        ));
        for item in &module.items {
            let search_blob = format!(
                "{} {} {} {}",
                item.kind,
                item.name,
                item.signature,
                item.doc.clone().unwrap_or_default()
            );
            let anchor = item_anchor(item);
            out.push_str(&format!(
                "<article id=\"{}\" class=\"doc-item\" data-search=\"{}\">",
                escape_html_attr(&anchor),
                escape_html_attr(&search_blob.to_ascii_lowercase())
            ));
            out.push_str(&format!(
                "<h3>{} {}</h3>",
                escape_html(&item.kind),
                escape_html(&item.name)
            ));
            out.push_str("<pre><code>");
            out.push_str(&escape_html(&item.signature));
            out.push_str("</code></pre>");
            if item.unstable {
                let text = escape_html(unstable::MEANING);
                out.push_str(&format!("<p><strong>Unstable.</strong> {text}</p>"));
            }
            if let Some(summary) = &item.summary {
                out.push_str(&format!("<p>{}</p>", escape_html(summary)));
            }
            if let Some(doc) = &item.doc {
                out.push_str("<pre><code>");
                out.push_str(&escape_html(doc));
                out.push_str("</code></pre>");
            }
            if let Some(source_path) = &item.source_path {
                if let Some(source_line) = item.source_line {
                    out.push_str(&format!(
                        "<p>Source: <a href=\"{}#L{}\">{}:{}</a></p>",
                        escape_html_attr(source_path),
                        source_line,
                        escape_html(source_path),
                        source_line
                    ));
                } else {
                    out.push_str(&format!(
                        "<p>Source: <a href=\"{}\">{}</a></p>",
                        escape_html_attr(source_path),
                        escape_html(source_path)
                    ));
                }
            }
            if let Some(ret) = &item.return_type {
                if let Some(link) = &item.return_type_link {
                    out.push_str(&format!(
                        "<p>Returns: <a href=\"{}\">{}</a></p>",
                        escape_html_attr(link),
                        escape_html(ret)
                    ));
                } else {
                    out.push_str(&format!(
                        "<p>Returns: <code>{}</code></p>",
                        escape_html(ret)
                    ));
                }
            }
            for param in &item.parameters {
                out.push_str(&format!(
                    "<p>Parameter <code>{}</code> {}</p>",
                    escape_html(&param.name),
                    escape_html(&param.describe())
                ));
            }
            if !item.effects.is_empty() {
                out.push_str(&format!(
                    "<p>Effects: <code>{}</code></p>",
                    escape_html(&item.effects.join(", "))
                ));
            }
            for effect in &item.declared_effects {
                let summary = effect.summary.iter().map(|text| format!(": {text}"));
                out.push_str(&format!(
                    "<p>Effect <a href=\"{}\">{}</a>{}</p>",
                    escape_html_attr(&effect.link),
                    escape_html(&effect.name),
                    escape_html(&summary.collect::<String>())
                ));
            }
            if let Some(requires) = &item.requires {
                out.push_str(&format!(
                    "<p>Requires: <code>{}</code></p>",
                    escape_html(requires)
                ));
            }
            if let Some(ensures) = &item.ensures {
                out.push_str(&format!(
                    "<p>Ensures: <code>{}</code></p>",
                    escape_html(ensures)
                ));
            }
            if let Some(invariant) = &item.invariant {
                out.push_str(&format!(
                    "<p>Invariant: <code>{}</code></p>",
                    escape_html(invariant)
                ));
            }
            if !item.examples.is_empty() {
                out.push_str("<h4>Examples</h4>");
                for example in &item.examples {
                    out.push_str("<pre><code class=\"language-liyana\">");
                    out.push_str(&escape_html(example));
                    out.push_str("</code></pre>");
                }
            }
            out.push_str("</article>");
        }
        out.push_str("</section>");
    }
    out.push_str("<script>const box=document.getElementById('searchBox');const items=[...document.querySelectorAll('.doc-item')];box?.addEventListener('input',()=>{const q=(box.value||'').toLowerCase().trim();for(const item of items){const hay=(item.dataset.search||'');item.style.display=(!q||hay.includes(q))?'block':'none';}});</script>");
    out.push_str("</body></html>");
    out
}

fn escape_html(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_html_attr(raw: &str) -> String {
    escape_html(raw).replace('"', "&quot;")
}

/// Whether an item of this kind declares a type.
fn is_type_kind(kind: &str) -> bool {
    matches!(kind, "struct" | "enum" | "trait" | "type")
}

/// What the function `Port::try_new` does, which the compiler makes.
fn try_new_text(name: &str) -> String {
    let owner = name.rsplit_once("::").map_or(name, |(owner, _)| owner);
    let owner = written(owner);
    format!("Makes a value of `{owner}`, or gives `None` when the condition of the type is false.")
}

pub(crate) fn render_function_signature(
    func: &ir::Function,
    types: &BTreeMap<ir::TypeId, String>,
) -> String {
    let mark = unstable::written_before_signature(&func.attrs);
    mark + &render_signature(func, &func.generics, types)
}

fn render_signature(
    func: &ir::Function,
    generics: &[ir::GenericParam],
    types: &BTreeMap<ir::TypeId, String>,
) -> String {
    let ty = types.get(&func.ret_type).map_or("<?>", String::as_str);
    if let Some(name) = crate::ast::decode_internal_type_alias(&func.name) {
        let generics = render_generic_params(generics, types);
        return format!("type {name}{generics} = {}", in_source_form(ty.to_string()));
    }
    let constant = crate::ast::decode_internal_const(&func.name);
    if constant.is_some() || func.is_const {
        let name = func.name.rsplit("::").next().unwrap_or(&func.name);
        let name = constant.unwrap_or(name);
        return format!("const {name}: {}", in_source_form(ty.to_string()));
    }
    let where_clause = render_where_clause(generics, types);
    let mut generics = render_generic_params(generics, types);
    if !func.effect_variables.is_empty() {
        let before = generics.strip_suffix(']').map(|it| format!("{it}, "));
        let variables = func.effect_variables.iter();
        let variables: Vec<_> = variables.map(|name| format!("effect {name}")).collect();
        let before = before.unwrap_or_else(|| "[".to_string());
        generics = format!("{before}{}]", variables.join(", "));
    }

    let params = func
        .params
        .iter()
        .map(|param| {
            if param.mutable_receiver {
                return "&mut self".to_string();
            }
            let ty = types
                .get(&param.ty)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            format!("{}: {}", param.name, ty)
        })
        .collect::<Vec<_>>()
        .join(", ");

    let ret = types
        .get(&func.ret_type)
        .cloned()
        .unwrap_or_else(|| "<?>".to_string());
    let ret = result_in_source_form(ret);

    let effects = if func.effects.is_empty() {
        String::new()
    } else {
        format!(" effects {{ {} }}", func.effects.join(", "))
    };
    let capabilities = if func.capabilities.is_empty() {
        String::new()
    } else {
        format!(" capabilities {{ {} }}", func.capabilities.join(", "))
    };

    let promises = cost::contracts::written_before_signature(&func.attrs);
    let async_prefix = if func.is_async { "async " } else { "" };
    format!(
        "{promises}{}fn {}{}({}) -> {}{}{}{}",
        async_prefix, func.name, generics, params, ret, where_clause, effects, capabilities
    )
}

fn render_struct_signature(strukt: &ir::StructDef, types: &BTreeMap<ir::TypeId, String>) -> String {
    let generics = render_generic_params(&strukt.generics, types);
    let bounds = render_where_clause(&strukt.generics, types);
    let fields = strukt
        .fields
        .iter()
        .map(|field| {
            let ty = types
                .get(&field.ty)
                .cloned()
                .unwrap_or_else(|| "<?>".to_string());
            let written = field_names::written(&field.name, &field.attrs);
            let name = match written == field.name {
                true => field.name.clone(),
                false => format!("#[name(\"{}\")] {}", written.escape_debug(), field.name),
            };
            (name, ty)
        })
        .collect::<Vec<_>>();
    let text = ast::struct_text(strukt.shape, &strukt.name, &generics, &bounds, &fields);
    match &strukt.invariant {
        Some(clause) if strukt.shape.is_one_value() => {
            let clause = contracts::text::in_type(strukt, contracts::text::expr(clause));
            format!("{text} where {clause}")
        }
        _ => text,
    }
}

fn render_enum_signature(enm: &ir::EnumDef, types: &BTreeMap<ir::TypeId, String>) -> String {
    let mut generics = render_generic_params(&enm.generics, types);
    generics += &render_where_clause(&enm.generics, types);

    let variants = enm
        .variants
        .iter()
        .map(|variant| {
            if let Some(payload) = variant.payload {
                let ty = types
                    .get(&payload)
                    .cloned()
                    .unwrap_or_else(|| "<?>".to_string());
                format!("{}({})", variant.name, ty)
            } else {
                variant.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");

    format!("enum {}{} {{ {} }}", enm.name, generics, variants)
}

fn render_trait_signature(
    program: &ir::Program,
    trait_def: &ir::TraitDef,
    types: &BTreeMap<ir::TypeId, String>,
) -> String {
    let mut generics = render_generic_params(&trait_def.generics, types);
    generics += &crate::ast::supertrait_clause(&trait_def.supertraits, |ty| {
        types.get(ty).cloned().unwrap_or_else(|| "<?>".to_string())
    });
    generics += &render_where_clause(&trait_def.generics, types);
    if trait_def.methods.is_empty() && trait_def.types.is_empty() {
        return format!("trait {}{};", trait_def.name, generics);
    }
    let methods = trait_def.methods.iter().map(|method| {
        let end = match method.default_method.is_of_trait() {
            true if method.is_const => " = ..;",
            true => " { .. }",
            false => ";",
        };
        let contract = render_trait_contract(program, method);
        format!(
            "{}{contract}{end}",
            render_function_signature(method, types)
        )
    });
    let members = render_associated_types(&trait_def.types, types).chain(methods);
    let members = members.collect::<Vec<_>>().join(" ");
    format!("trait {}{} {{ {} }}", trait_def.name, generics, members)
}

/// The contract of a trait method: ` requires n > 0 ensures result >= n`.
fn render_trait_contract(program: &ir::Program, method: &ir::Function) -> String {
    let contract = program.trait_contracts.get(&method.symbol);
    let functions = program.items.iter().filter_map(|item| match item {
        ir::Item::Function(func) => Some(func),
        _ => None,
    });
    let func = contract.and_then(|symbol| functions.into_iter().find(|it| it.symbol == *symbol));
    let Some(func) = func else {
        return String::new();
    };
    let clauses = |word: &str, clauses: Vec<&ir::Expr>| {
        let clauses = clauses.into_iter();
        let clauses = clauses.map(|it| format!(" {word} {}", render_expr(it)));
        clauses.collect::<String>()
    };
    clauses("requires", func.requires_clauses()) + &clauses("ensures", func.ensures_clauses())
}

fn render_impl_signature(impl_def: &ir::ImplDef, types: &BTreeMap<ir::TypeId, String>) -> String {
    let generics = render_generic_params(&impl_def.generics, types);
    let where_clause = render_where_clause(&impl_def.generics, types);
    let methods = impl_def
        .methods
        .iter()
        .filter(|method| method.default_method.is_none())
        .map(|method| {
            let own = ir::own_generics(&impl_def.generics, method);
            format!("{};", render_signature(method, own, types))
        });
    let members = render_associated_types(&impl_def.types, types).chain(methods);
    let members = members.collect::<Vec<_>>().join(" ");
    if impl_def.is_inherent {
        let target = impl_def
            .target
            .and_then(|ty| types.get(&ty).cloned())
            .unwrap_or_else(|| impl_def.trait_name.clone());
        if members.is_empty() {
            return format!("impl{generics} {target}{where_clause} {{}}");
        }
        return format!("impl{generics} {target}{where_clause} {{ {members} }}");
    }

    let args = impl_def
        .trait_args
        .iter()
        .map(|ty| types.get(ty).cloned().unwrap_or_else(|| "<?>".to_string()))
        .collect::<Vec<_>>()
        .join(", ");
    if members.is_empty() {
        return format!(
            "impl{generics} {}[{args}]{where_clause};",
            impl_def.trait_name
        );
    }
    format!(
        "impl{generics} {}[{args}]{where_clause} {{ {members} }}",
        impl_def.trait_name
    )
}

/// `type Item: Show;` or `type Item = Int;`
fn render_associated_types<'a>(
    defs: &'a [crate::ast::AssociatedType<ir::TypeId>],
    types: &'a BTreeMap<ir::TypeId, String>,
) -> impl Iterator<Item = String> + 'a {
    defs.iter()
        .map(|def| crate::ast::associated_type_text(def, &|ty| type_text(ty, types)))
}

/// ` where I::Item: Show`
fn render_where_clause(
    generics: &[ir::GenericParam],
    types: &BTreeMap<ir::TypeId, String>,
) -> String {
    let items = generics.iter().flat_map(|it| &it.items);
    crate::ast::where_clause(items, &|ty| type_text(ty, types))
}

fn type_text(ty: &ir::TypeId, types: &BTreeMap<ir::TypeId, String>) -> String {
    types.get(ty).cloned().unwrap_or_else(|| "<?>".to_string())
}

fn render_generic_params(
    generics: &[ir::GenericParam],
    types: &BTreeMap<ir::TypeId, String>,
) -> String {
    if generics.is_empty() {
        return String::new();
    }
    let type_text = |ty: &ir::TypeId| type_text(ty, types);
    format!(
        "[{}]",
        generics
            .iter()
            .map(|it| crate::ast::type_parameter_text(&it.name, &it.bounds, &it.items, &type_text))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

pub(crate) fn render_expr(expr: &ir::Expr) -> String {
    match &expr.kind {
        ir::ExprKind::Int(v, ..) => v.to_string(),
        ir::ExprKind::Float(v, ..) => render_float_literal(*v),
        ir::ExprKind::Bool(v) => v.to_string(),
        ir::ExprKind::Char(v) => format!("{:?}", v),
        ir::ExprKind::String(s) => format!("\"{}\"", s),
        ir::ExprKind::Unit => "()".to_string(),
        // The field of a tuple struct in its invariant, see `ir::resolve_invariant_self`.
        ir::ExprKind::Var(name) if name.starts_with(|it: char| it.is_ascii_digit()) => {
            format!("self.{name}")
        }
        ir::ExprKind::Var(name) => name.clone(),
        ir::ExprKind::Call {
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
            format!("{}({})", render_expr(callee), rendered_args)
        }
        ir::ExprKind::TemplateLiteral { template, args } => render_template_literal(template, args),
        ir::ExprKind::Closure { params, .. } => {
            let rendered = params
                .iter()
                .map(|param| param.name.clone())
                .collect::<Vec<_>>()
                .join(", ");
            format!("|{}| -> ... {{ ... }}", rendered)
        }
        ir::ExprKind::If { cond, .. } => choice(expr, render_expr)
            .unwrap_or_else(|| format!("if {} {{ ... }} else {{ ... }}", render_expr(cond))),
        ir::ExprKind::While { cond, body, .. } => {
            let (invariants, cond) = condition(cond);
            let clauses = loop_clauses::text(&invariants, measure(body), render_expr);
            format!("while {}{clauses} {{ ... }}", render_expr(cond))
        }
        ir::ExprKind::Loop { .. } => "loop { ... }".to_string(),
        ir::ExprKind::Break { expr, .. } => {
            if let Some(expr) = expr {
                format!("break {}", render_expr(expr))
            } else {
                "break".to_string()
            }
        }
        ir::ExprKind::Return { expr } => {
            if let Some(expr) = expr {
                format!("return {}", render_expr(expr))
            } else {
                "return".to_string()
            }
        }
        ir::ExprKind::Continue { .. } => "continue".to_string(),
        ir::ExprKind::Match { expr: value, .. } => choice(expr, render_expr)
            .unwrap_or_else(|| format!("match {} {{ ... }}", render_expr(value))),
        ir::ExprKind::Binary { op, lhs, rhs } => {
            format!(
                "({} {} {})",
                render_expr(lhs),
                render_binop(*op),
                render_expr(rhs)
            )
        }
        ir::ExprKind::Unary { op, expr } => {
            let op = match op {
                crate::ast::UnaryOp::Neg => "-",
                crate::ast::UnaryOp::Not => "!",
                crate::ast::UnaryOp::BitNot => "~",
            };
            format!("{}{}", op, render_expr(expr))
        }
        ir::ExprKind::Borrow { mutable, expr } => {
            if *mutable {
                format!("&mut {}", render_expr(expr))
            } else {
                format!("&{}", render_expr(expr))
            }
        }
        ir::ExprKind::Await { expr } => format!("await {}", render_expr(expr)),
        ir::ExprKind::Try { expr } => format!("{}?", render_expr(expr)),
        ir::ExprKind::StructInit { name, fields } => {
            let rendered = fields
                .iter()
                .map(|(field, value, _)| format!("{}: {}", field, render_expr(value)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{} {{ {} }}", name, rendered)
        }
        ir::ExprKind::FieldAccess { base, .. } if ir::value_read_as_base(expr).is_some() => {
            render_expr(base)
        }
        ir::ExprKind::FieldAccess { base, field } => {
            let deref = matches!(&base.kind, ir::ExprKind::FieldAccess { field, .. }
                if crate::ast::is_dereference(field));
            crate::ast::render_field_access(&render_expr(base), deref, field)
        }
        ir::ExprKind::UnsafeBlock { .. } => "unsafe { ... }".to_string(),
        ir::ExprKind::Block { .. } => match old_value(expr) {
            Some(old) => format!("old({})", render_expr(old.value)),
            None => match quantifier(expr) {
                Some(parts) => parts.text(render_expr),
                None => "{ ... }".to_string(),
            },
        },
    }
}

/// A name, `_`, or a variant or a tuple of them.
fn short_pattern(pattern: &ir::Pattern) -> Option<String> {
    match &pattern.kind {
        ir::PatternKind::Wildcard => Some("_".to_string()),
        ir::PatternKind::Var(name) => Some(name.clone()),
        ir::PatternKind::Bool(value) => Some(value.to_string()),
        ir::PatternKind::Variant { name, args } if args.is_empty() => Some(name.clone()),
        ir::PatternKind::Variant { name, args } => {
            let args = args.iter().map(short_pattern);
            let args = args.collect::<Option<Vec<_>>>()?.join(", ");
            Some(match name.as_str() {
                "Tuple" => format!("({args})"),
                _ => format!("{name}({args})"),
            })
        }
        _ => None,
    }
}

/// `if a { b } else { c }` or a `match`, when each branch is only one expression and each
/// pattern is short.
pub(crate) fn choice(expr: &ir::Expr, render: fn(&ir::Expr) -> String) -> Option<String> {
    let block = |block: &ir::Block| {
        let tail = block.tail.as_deref().filter(|_| block.stmts.is_empty())?;
        Some(render(tail))
    };
    match &expr.kind {
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            let (yes, no) = (block(then_block)?, block(else_block)?);
            Some(format!("if {} {{ {yes} }} else {{ {no} }}", render(cond)))
        }
        ir::ExprKind::Match { expr, arms } => {
            let arm = |arm: &ir::MatchArm| {
                let body = match &arm.body.kind {
                    ir::ExprKind::Block { block: body } => block(body)?,
                    _ => render(&arm.body),
                };
                let guard = arm.guard.as_ref().map(render);
                let guard = guard.map_or_else(String::new, |guard| format!(" if {guard}"));
                Some(format!("{}{guard} => {body}", short_pattern(&arm.pattern)?))
            };
            let arms = arms.iter().map(arm).collect::<Option<Vec<_>>>()?;
            Some(format!("match {} {{ {} }}", render(expr), arms.join(", ")))
        }
        _ => None,
    }
}

fn render_template_literal(template: &str, args: &[ir::Expr]) -> String {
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

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use crate::driver::{has_errors, run_frontend};

    use super::{generate_docs, DocFormat};

    #[test]
    fn docgen_keeps_the_effects_of_function_types() {
        let dir = tempdir().expect("tempdir");
        let src = dir.path().join("main.aic");
        let signatures = [
            "fn apply[T, effect E](f: Fn(T) -> Int effects { E }, x: T) -> Int effects { E }",
            "fn loud() -> (Fn(Int) -> Int effects { io }) capabilities { io }",
            "struct Button { on_click: Fn() -> () effects { io } }",
        ];
        let [apply, loud, button] = signatures;
        let source = format!(
            "module app.main;\nimport std.io;\n{apply} {{ f(x) }}\n{loud} {{ |x| {{ print_int(x); x }} }}\n{button}\nfn main() -> Int {{ 0 }}\n"
        );
        fs::write(&src, source).expect("write source");
        let front = run_frontend(&src).expect("frontend");
        assert!(!has_errors(&front.diagnostics), "{:#?}", front.diagnostics);
        let output = dir.path().join("docs");
        generate_docs(&front, &output, &src, DocFormat::Markdown).expect("write the docs");
        let text = fs::read_to_string(output.join("index.md")).expect("read the docs");
        for signature in signatures {
            assert!(text.contains(signature), "{signature}\n{text}");
        }
    }

    #[test]
    fn docgen_emits_signatures_effects_and_contracts() {
        let dir = tempdir().expect("tempdir");
        let src = dir.path().join("main.aic");
        fs::write(
            &src,
            r#"module app.main;
import std.time;

/// Absolute value with contract guarantees.
///
/// ## Example
/// ```liyana
/// abs(1)
/// ```
///
/// Its name from before works too:
/// ```aic
/// abs(0 - 1)
/// ```
fn abs(x: Int) -> Int effects { time } capabilities { time } requires x >= 0 ensures result >= 0 {
    x
}

fn main() -> Int effects { time } capabilities { time } {
    now();
    abs(1)
}
"#,
        )
        .expect("write source");

        let front = run_frontend(&src).expect("frontend");
        assert!(
            !has_errors(&front.diagnostics),
            "diagnostics={:#?}",
            front.diagnostics
        );

        let out = generate_docs(&front, &dir.path().join("docs/api"), &src, DocFormat::All)
            .expect("docgen");
        let index = fs::read_to_string(out.index_path.expect("index path")).expect("read index");
        assert!(index.contains("fn abs(x: Int) -> Int effects { time } capabilities { time }"));
        assert!(index.contains("Requires: `(x >= 0)`"));
        assert!(index.contains("Ensures: `(result >= 0)`"));
        assert!(index.contains("Absolute value with contract guarantees."));
        for code in ["abs(1)", "abs(0 - 1)"] {
            let block = format!("```liyana\n{code}\n```\n");
            assert!(index.contains(&block), "{code}: {index}");
        }
        assert!(index.contains("```liyana\nfn abs("), "{index}");

        let html = fs::read_to_string(out.html_path.expect("html path")).expect("read html");
        assert!(html.contains("searchBox"));

        let json = fs::read_to_string(out.api_json_path.expect("json path")).expect("read json");
        assert!(json.contains("\"summary\""));
        assert!(json.contains("\"examples\""));
    }
}
