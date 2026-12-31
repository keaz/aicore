//! The text forms of results between two parts of the compiler, for the comparison with the
//! compiler that is written in Liyana: `liyana tokens`, `liyana syntax` and `liyana names`.
//!
//! Each form is JSON with one record in a line, without spaces, and starts with its name and
//! its version. `docs/selfhost/port-interfaces.md` lists these forms and those that other
//! commands write. A change of a form gets a new version, there and here.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::ast::{decode_internal_const, decode_internal_type_alias, StructShape, Visibility};
use crate::diagnostics::{attach_line_columns, shown_file, Diagnostic};
use crate::driver::{has_errors, FrontendOptions, NamedProgram};
use crate::ir;
use crate::lexer;
use crate::package_loader::{check_input, collect_aic_files};
use crate::parser;
use crate::resolver::{FunctionInfo, Resolution, ROOT_MODULE};
use crate::span::Span;
use crate::type_names::shown;

pub const TOKENS_VERSION: u32 = 1;
pub const SYNTAX_VERSION: u32 = 1;
pub const NAMES_VERSION: u32 = 1;

/// Writes the records of a form, one in each line.
struct Records<W> {
    out: W,
    has_errors: bool,
}

impl<W: Write> Records<W> {
    fn new(out: W, form: &str, version: u32) -> io::Result<Self> {
        #[derive(Serialize)]
        struct Header<'a> {
            form: &'a str,
            version: u32,
        }
        let mut records = Self {
            out,
            has_errors: false,
        };
        records.line(&Header { form, version })?;
        Ok(records)
    }

    fn line<T: Serialize>(&mut self, value: &T) -> io::Result<()> {
        serde_json::to_writer(&mut self.out, value)?;
        self.out.write_all(b"\n")
    }

    fn record<T: Serialize>(&mut self, kind: &str, value: &T) -> io::Result<()> {
        self.line(&BTreeMap::from([(kind, value)]))
    }

    /// Like [`Self::record`], for a value with names that the compiler made its own.
    fn named<T: Serialize>(&mut self, kind: &str, value: &T) -> io::Result<()> {
        let text = serde_json::to_string(&BTreeMap::from([(kind, value)]))?;
        writeln!(self.out, "{}", shown(&text))
    }

    fn diagnostics(&mut self, diagnostics: &[Diagnostic]) -> io::Result<()> {
        self.has_errors |= has_errors(diagnostics);
        diagnostics
            .iter()
            .try_for_each(|it| self.named("diagnostic", it))
    }

    /// Whether the form has no error.
    fn end(mut self) -> io::Result<bool> {
        self.out.flush()?;
        Ok(!self.has_errors)
    }
}

/// `input`, or each source below it in the order of the paths.
fn sources_of(input: &Path) -> anyhow::Result<Vec<(PathBuf, String)>> {
    check_input(input)?;
    let mut files = vec![input.to_path_buf()];
    if input.is_dir() {
        files.clear();
        collect_aic_files(input, &mut files);
    }
    let read = |file: PathBuf| Ok((file.clone(), fs::read_to_string(file)?));
    files.into_iter().map(read).collect()
}

/// The tokens of each source, with its comments and the errors of the lexer. An f-string is
/// one token. The tokens of its expressions follow it.
pub fn write_tokens(input: &Path, out: impl Write) -> anyhow::Result<bool> {
    let sources = sources_of(input)?;
    let mut records = Records::new(out, "tokens", TOKENS_VERSION)?;
    for (file, source) in sources {
        let label = file.to_string_lossy();
        records.record("file", &shown_file(&label))?;
        let (tokens, comments, mut diagnostics) = lexer::lex_with_comments(&source, &label);
        for token in &tokens {
            records.record("token", token)?;
            for inner in lexer::tokens_in_template(&source, token) {
                records.record("token_in_template", &inner)?;
            }
        }
        for comment in &comments {
            records.record("comment", comment)?;
        }
        attach_line_columns(&mut diagnostics);
        records.diagnostics(&diagnostics)?;
    }
    Ok(records.end()?)
}

/// The syntax tree of each source, with the errors of the lexer and the parser.
pub fn write_syntax(input: &Path, out: impl Write) -> anyhow::Result<bool> {
    let sources = sources_of(input)?;
    let mut records = Records::new(out, "syntax", SYNTAX_VERSION)?;
    for (file, source) in sources {
        let label = file.to_string_lossy();
        records.record("file", &shown_file(&label))?;
        let (program, mut diagnostics) = parser::parse(&source, &label);
        if let Some(program) = program {
            records.record("module", &program.module)?;
            for import in &program.imports {
                records.record("import", import)?;
            }
            for item in &program.items {
                records.record("item", item)?;
            }
            records.record("span", &program.span)?;
        }
        attach_line_columns(&mut diagnostics);
        records.diagnostics(&diagnostics)?;
    }
    Ok(records.end()?)
}

#[derive(Serialize)]
struct Module<'a> {
    name: &'a str,
    file: Option<String>,
    package: Option<&'a String>,
    imports: Option<&'a BTreeSet<String>>,
    aliases: Option<&'a BTreeMap<String, String>>,
    ambiguous_aliases: Option<&'a BTreeSet<String>>,
    exported_functions: Vec<&'a String>,
    exported_structs: Option<&'a BTreeSet<String>>,
    exported_enums: Option<&'a BTreeSet<String>>,
}

/// A constant, an alias of a type or an effect.
#[derive(Serialize)]
struct Plain<'a> {
    module: &'a str,
    name: &'a str,
    visibility: Visibility,
    span: Span,
}

#[derive(Serialize)]
struct Function<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    module: Option<&'a str>,
    name: &'a str,
    visibility: Visibility,
    is_async: bool,
    is_unsafe: bool,
    extern_abi: Option<&'a String>,
    is_const: bool,
    has_default: bool,
    generics: &'a [String],
    bounds: &'a BTreeMap<String, Vec<String>>,
    parameters: Vec<(&'a String, &'a str)>,
    mutable_receiver: bool,
    result: &'a str,
    effects: &'a BTreeSet<String>,
    effect_variables: &'a [String],
    capabilities: &'a BTreeSet<String>,
    span: Span,
}

#[derive(Serialize)]
struct Struct<'a> {
    module: &'a str,
    name: &'a str,
    visibility: Visibility,
    shape: StructShape,
    generics: &'a [String],
    bounds: &'a [Vec<String>],
    fields: Vec<StructField<'a>>,
    span: Span,
}

#[derive(Serialize)]
struct StructField<'a> {
    name: &'a String,
    #[serde(rename = "type")]
    ty: &'a str,
    visibility: Visibility,
    has_default: bool,
}

#[derive(Serialize)]
struct Enum<'a> {
    module: &'a str,
    name: &'a str,
    visibility: Visibility,
    generics: &'a [String],
    bounds: &'a [Vec<String>],
    variants: Vec<(&'a String, Option<&'a str>)>,
    span: Span,
}

#[derive(Serialize)]
struct Trait<'a> {
    module: &'a str,
    name: &'a str,
    visibility: Visibility,
    generics: &'a [String],
    bounds: &'a [Vec<String>],
    supertraits: Vec<(&'a String, Vec<&'a str>)>,
    types: &'a BTreeMap<String, Vec<String>>,
    methods: Vec<Function<'a>>,
    span: Span,
}

/// The modules of a program in the order in which they are loaded, what each name of them
/// stands for, and the errors of the loader and of the names. The errors about types are not
/// in it. The compiler also makes functions of its own for the methods of a trait: they are
/// left out, because the source has no such name.
pub fn write_names(
    input: &Path,
    options: FrontendOptions,
    out: impl Write,
) -> anyhow::Result<bool> {
    let program = NamedProgram::read(input, options)?;
    let mut records = Records::new(out, "names", NAMES_VERSION)?;
    if let Some((ir, resolution)) = &program.names {
        let names = Names::new(ir, resolution);
        records.record("entry_module", &resolution.entry_module)?;
        names.write_modules(&program.module_order, &mut records)?;
        names.write_plain(&program.item_modules, &mut records)?;
        names.write_functions(&mut records)?;
        names.write_types(&mut records)?;
        records.named(
            "visible_functions",
            &names.written(&resolution.visible_functions),
        )?;
    }
    records.diagnostics(&program.diagnostics)?;
    Ok(records.end()?)
}

struct Names<'a> {
    ir: &'a ir::Program,
    resolution: &'a Resolution,
    types: BTreeMap<ir::TypeId, &'a str>,
    /// The functions that the IR builder made for the methods of traits.
    made: BTreeSet<ir::SymbolId>,
    made_names: BTreeSet<&'a str>,
}

impl<'a> Names<'a> {
    fn new(ir: &'a ir::Program, resolution: &'a Resolution) -> Self {
        let functions = ir.items.iter().flat_map(|item| item.functions());
        let made: Vec<_> = functions
            .filter(|it| {
                matches!(
                    it.default_method,
                    ir::DefaultMethod::Body
                        | ir::DefaultMethod::Contract
                        | ir::DefaultMethod::Inherited
                )
            })
            .collect();
        Self {
            ir,
            resolution,
            types: ir
                .types
                .iter()
                .map(|it| (it.id, it.repr.as_str()))
                .collect(),
            made: made.iter().map(|it| it.symbol).collect(),
            made_names: made.iter().map(|it| it.name.as_str()).collect(),
        }
    }

    fn type_text(&self, id: ir::TypeId) -> &'a str {
        self.types.get(&id).copied().unwrap_or("<?>")
    }

    fn written(&self, names: &'a BTreeSet<String>) -> Vec<&'a String> {
        let is_written = |it: &&String| !self.made_names.contains(it.as_str());
        names.iter().filter(is_written).collect()
    }

    fn write_modules(
        &self,
        order: &[Vec<String>],
        records: &mut Records<impl Write>,
    ) -> io::Result<()> {
        let of = self.resolution;
        let mut left: BTreeSet<String> = of.module_imports.keys().cloned().collect();
        let mut names: Vec<String> = order.iter().map(|it| it.join(".")).collect();
        names.retain(|name| left.remove(name));
        for name in names.iter().chain(&left) {
            let exported = of.module_exported_functions.get(name);
            let module = Module {
                name,
                file: of
                    .module_files
                    .get(name)
                    .map(|it| shown_file(it).into_owned()),
                package: of.module_packages.get(name),
                imports: of.module_imports.get(name),
                aliases: of.module_import_aliases.get(name),
                ambiguous_aliases: of.module_ambiguous_import_aliases.get(name),
                exported_functions: exported.map_or(Vec::new(), |it| self.written(it)),
                exported_structs: of.module_exported_structs.get(name),
                exported_enums: of.module_exported_enums.get(name),
            };
            records.named("module", &module)?;
        }
        Ok(())
    }

    /// The names that the resolver only counts.
    fn write_plain(
        &self,
        item_modules: &[Option<Vec<String>>],
        records: &mut Records<impl Write>,
    ) -> io::Result<()> {
        let mut found = Vec::new();
        for (item, module) in self.ir.items.iter().zip(item_modules) {
            let (kind, name, visibility, span) = match item {
                ir::Item::Function(it) => {
                    let constant = decode_internal_const(&it.name).map(|name| ("constant", name));
                    let alias = || decode_internal_type_alias(&it.name).map(|name| ("alias", name));
                    match constant.or_else(alias) {
                        Some((kind, name)) => (kind, name, it.visibility, it.span),
                        None => continue,
                    }
                }
                ir::Item::Effect(it) => ("effect", it.name.as_str(), it.visibility, it.span),
                _ => continue,
            };
            let module = module.as_ref().map(|it| it.join("."));
            let module = module.unwrap_or_else(|| ROOT_MODULE.to_string());
            found.push((kind, module, name, visibility, span));
        }
        found.sort_by(|a, b| (a.0, &a.1, a.2, a.4).cmp(&(b.0, &b.1, b.2, b.4)));
        for (kind, module, name, visibility, span) in &found {
            let plain = Plain {
                module,
                name,
                visibility: *visibility,
                span: *span,
            };
            records.named(kind, &plain)?;
        }
        Ok(())
    }

    fn function(
        &self,
        module: Option<&'a str>,
        name: &'a str,
        info: &'a FunctionInfo,
    ) -> Function<'a> {
        let types = info.param_types.iter().map(|it| self.type_text(*it));
        Function {
            module,
            name,
            visibility: info.visibility,
            is_async: info.is_async,
            is_unsafe: info.is_unsafe,
            extern_abi: info.extern_abi.as_ref(),
            is_const: info.is_const,
            has_default: info.has_default,
            generics: &info.generics,
            bounds: &info.generic_bounds,
            parameters: info.param_names.iter().zip(types).collect(),
            mutable_receiver: info.mutable_receiver,
            result: self.type_text(info.ret_type),
            effects: &info.effects,
            effect_variables: &info.effect_variables,
            capabilities: &info.capabilities,
            span: info.span,
        }
    }

    fn write_functions(&self, records: &mut Records<impl Write>) -> io::Result<()> {
        for ((module, name), info) in &self.resolution.module_function_infos {
            if !self.made.contains(&info.symbol) {
                records.named("function", &self.function(Some(module), name, info))?;
            }
        }
        Ok(())
    }

    fn write_types(&self, records: &mut Records<impl Write>) -> io::Result<()> {
        let of = self.resolution;
        for ((module, name), info) in &of.module_struct_infos {
            let fields = info.fields.iter().map(|(name, ty)| StructField {
                name,
                ty: self.type_text(*ty),
                visibility: info.field_visibility[name],
                has_default: info.default_fields.contains(name),
            });
            let shown = Struct {
                module,
                name,
                visibility: info.visibility,
                shape: info.shape,
                generics: &info.generics,
                bounds: &info.generic_bounds,
                fields: fields.collect(),
                span: info.span,
            };
            records.named("struct", &shown)?;
        }
        for ((module, name), info) in &of.module_enum_infos {
            let variants = info.variants.iter();
            let shown = Enum {
                module,
                name,
                visibility: info.visibility,
                generics: &info.generics,
                bounds: &info.generic_bounds,
                variants: variants
                    .map(|(name, ty)| (name, ty.map(|ty| self.type_text(ty))))
                    .collect(),
                span: info.span,
            };
            records.named("enum", &shown)?;
        }
        for (name, info) in &of.traits {
            let supertraits = info.supertraits.iter().map(|it| {
                let args = it.args.iter().map(|arg| self.type_text(*arg));
                (&it.name, args.collect())
            });
            let methods = info.methods.iter();
            let shown = Trait {
                module: &info.module,
                name,
                visibility: info.visibility,
                generics: &info.generics,
                bounds: &info.generic_bounds,
                supertraits: supertraits.collect(),
                types: &info.types,
                methods: methods
                    .map(|(name, info)| self.function(None, name, info))
                    .collect(),
                span: info.span,
            };
            records.named("trait", &shown)?;
        }
        for (name, targets) in &of.trait_impls {
            records.named("impls", &(name, targets))?;
        }
        Ok(())
    }
}
