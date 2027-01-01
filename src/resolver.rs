use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{
    decode_internal_const, decode_internal_type_alias, ItemBound, Supertrait, Visibility,
};
use crate::diagnostics::Diagnostic;
use crate::ir;
use crate::ir_builder::TRY_NEW;

pub(crate) const ROOT_MODULE: &str = "<root>";

#[derive(Debug, Clone)]
pub struct Resolution {
    pub functions: BTreeMap<String, FunctionInfo>,
    pub module_function_infos: BTreeMap<(String, String), FunctionInfo>,
    pub module_struct_infos: BTreeMap<(String, String), StructInfo>,
    pub module_enum_infos: BTreeMap<(String, String), EnumInfo>,
    pub structs: BTreeMap<String, StructInfo>,
    pub enums: BTreeMap<String, EnumInfo>,
    pub traits: BTreeMap<String, TraitInfo>,
    pub trait_impls: BTreeMap<String, BTreeSet<String>>,
    pub imports: BTreeSet<String>,
    pub module_imports: BTreeMap<String, BTreeSet<String>>,
    pub entry_module: Option<String>,
    pub function_modules: BTreeMap<String, BTreeSet<String>>,
    pub struct_modules: BTreeMap<String, BTreeSet<String>>,
    pub enum_modules: BTreeMap<String, BTreeSet<String>>,
    pub module_functions: BTreeMap<String, BTreeSet<String>>,
    pub module_exported_functions: BTreeMap<String, BTreeSet<String>>,
    pub module_exported_structs: BTreeMap<String, BTreeSet<String>>,
    pub module_exported_enums: BTreeMap<String, BTreeSet<String>>,
    pub visible_functions: BTreeSet<String>,
    pub import_aliases: BTreeMap<String, String>,
    pub ambiguous_import_aliases: BTreeSet<String>,
    pub module_import_aliases: BTreeMap<String, BTreeMap<String, String>>,
    pub module_ambiguous_import_aliases: BTreeMap<String, BTreeSet<String>>,
    /// Package name of each loaded non-std module (see
    /// `PackageLoadResult::module_packages`). A `pub(crate)` item is visible
    /// only to modules of the same package. Empty when the program was not
    /// loaded as a package (a single parsed program is one package).
    pub module_packages: BTreeMap<String, String>,
    /// The file of each module, for debug information. The spans of a function
    /// are offsets in the file of its module.
    pub module_files: BTreeMap<String, String>,
}

impl Resolution {
    /// Whether `module` belongs to the package of the entry file. `std` and
    /// the packages that it depends on do not.
    pub fn is_module_of_entry_package(&self, module: &str) -> bool {
        let package = |module: &str| self.module_packages.get(module);
        let entry = self.entry_module.as_deref().unwrap_or("<root>");
        module == entry
            || !module.starts_with("std.") && module != "std" && package(module) == package(entry)
    }

    /// The `main` of the entry module, which starts the program. The one of an
    /// imported module is a function like the others.
    pub fn entry_main(&self) -> Option<ir::SymbolId> {
        let module = self.entry_module.as_deref().unwrap_or("<root>");
        let main = (module.to_string(), "main".to_string());
        let info = self.module_function_infos.get(&main);
        info.map(|info| info.symbol)
    }
}

#[derive(Debug, Clone)]
pub struct FunctionInfo {
    pub symbol: ir::SymbolId,
    pub visibility: Visibility,
    pub is_async: bool,
    pub is_unsafe: bool,
    pub is_extern: bool,
    pub extern_abi: Option<String>,
    pub generics: Vec<String>,
    pub generic_bounds: BTreeMap<String, Vec<String>>,
    /// What the bounds say about associated types.
    pub item_bounds: Vec<ItemBound<ir::TypeId>>,
    pub param_names: Vec<String>,
    pub param_types: Vec<ir::TypeId>,
    /// The first parameter is a `&mut self` receiver.
    pub mutable_receiver: bool,
    /// An associated constant.
    pub is_const: bool,
    /// A trait method with a default body, or a constant of a trait with a value.
    pub has_default: bool,
    pub ret_type: ir::TypeId,
    pub effects: BTreeSet<String>,
    /// The effect variables in their order, see `ir::Function::effect_variables`.
    pub effect_variables: Vec<String>,
    pub capabilities: BTreeSet<String>,
    pub span: crate::span::Span,
}

#[derive(Debug, Clone)]
pub struct StructInfo {
    pub symbol: ir::SymbolId,
    pub module: String,
    pub visibility: Visibility,
    pub generics: Vec<String>,
    /// Trait bounds written on each generic parameter (`struct S[T: Show]`),
    /// in the order of `generics`.
    pub generic_bounds: Vec<Vec<String>>,
    /// See [`FunctionInfo::item_bounds`].
    pub item_bounds: Vec<ItemBound<ir::TypeId>>,
    pub fields: BTreeMap<String, ir::TypeId>,
    pub field_visibility: BTreeMap<String, Visibility>,
    pub default_fields: BTreeSet<String>,
    pub invariant: Option<ir::Expr>,
    pub span: crate::span::Span,
    /// Named, tuple (`struct S(Int);`) or unit (`struct S;`).
    pub shape: crate::ast::StructShape,
}

#[derive(Debug, Clone)]
pub struct EnumInfo {
    pub symbol: ir::SymbolId,
    pub module: String,
    pub visibility: Visibility,
    pub generics: Vec<String>,
    /// Trait bounds written on each generic parameter (`enum E[T: Show]`),
    /// in the order of `generics`.
    pub generic_bounds: Vec<Vec<String>>,
    /// See [`FunctionInfo::item_bounds`].
    pub item_bounds: Vec<ItemBound<ir::TypeId>>,
    pub variants: BTreeMap<String, Option<ir::TypeId>>,
    pub span: crate::span::Span,
}

#[derive(Debug, Clone)]
pub struct TraitInfo {
    pub symbol: ir::SymbolId,
    pub module: String,
    pub visibility: Visibility,
    pub generics: Vec<String>,
    /// The bounds of each type parameter, in the order of `generics`. Those of the
    /// first one are in `supertraits` too.
    pub generic_bounds: Vec<Vec<String>>,
    /// The traits that a type with this one has too: those after the `:`, then the
    /// bounds of the first type parameter.
    pub supertraits: Vec<Supertrait<ir::TypeId>>,
    /// The bounds of each associated type.
    pub types: BTreeMap<String, Vec<String>>,
    /// What the bounds of the type parameters say about associated types. A type with
    /// this trait has them too.
    pub item_bounds: Vec<ItemBound<ir::TypeId>>,
    pub methods: BTreeMap<String, FunctionInfo>,
    pub span: crate::span::Span,
}

impl TraitInfo {
    fn new(
        def: &ir::TraitDef,
        module: String,
        visibility: Visibility,
        methods: BTreeMap<String, FunctionInfo>,
    ) -> Self {
        let bounds = def.generics.first().into_iter().flat_map(|it| &it.bounds);
        let bounds = bounds.map(|bound| Supertrait {
            name: bound.clone(),
            args: Vec::new(),
            span: def.span,
        });
        Self {
            symbol: def.symbol,
            module,
            visibility,
            generics: def.generics.iter().map(|it| it.name.clone()).collect(),
            generic_bounds: def.generics.iter().map(|it| it.bounds.clone()).collect(),
            supertraits: def.supertraits.iter().cloned().chain(bounds).collect(),
            types: (def.types.iter())
                .map(|it| (it.name.clone(), it.bounds.clone()))
                .collect(),
            item_bounds: item_bounds_of(&def.generics),
            methods,
            span: def.span,
        }
    }
}

fn item_bounds_of(generics: &[ir::GenericParam]) -> Vec<ItemBound<ir::TypeId>> {
    generics.iter().flat_map(|it| it.items.clone()).collect()
}

fn function_info_for(f: &ir::Function) -> FunctionInfo {
    FunctionInfo {
        symbol: f.symbol,
        visibility: f.visibility,
        is_async: f.is_async,
        is_unsafe: f.is_unsafe,
        is_extern: f.is_extern,
        extern_abi: f.extern_abi.clone(),
        generics: f.generics.iter().map(|g| g.name.clone()).collect(),
        generic_bounds: f
            .generics
            .iter()
            .map(|g| (g.name.clone(), g.bounds.clone()))
            .collect(),
        item_bounds: item_bounds_of(&f.generics),
        param_names: f.params.iter().map(|p| p.name.clone()).collect(),
        param_types: f.params.iter().map(|p| p.ty).collect(),
        mutable_receiver: f.params.first().is_some_and(|p| p.mutable_receiver),
        is_const: f.is_const,
        has_default: f.default_method.is_of_trait(),
        ret_type: f.ret_type,
        effects: f.effects.iter().cloned().collect(),
        effect_variables: f.effect_variables.clone(),
        capabilities: f.capabilities.iter().cloned().collect(),
        span: f.span,
    }
}

/// The items of `std` without a modifier are public.
pub(crate) fn effective_visibility(
    module_name: &str,
    declared: Visibility,
    symbol_name: &str,
) -> Visibility {
    if declared != Visibility::Private {
        return declared;
    }
    if module_name.starts_with("std.") && !symbol_name.starts_with("aic_") {
        return Visibility::Public;
    }
    Visibility::Private
}

/// Which structs of a program have a condition, by module and name.
struct WithCondition(BTreeMap<(String, String), bool>);

impl WithCondition {
    fn of(program: &ir::Program, item_modules: Option<&[Option<Vec<String>>]>) -> Self {
        let items = program.items.iter().enumerate();
        let structs = items.filter_map(|(index, item)| match item {
            ir::Item::Struct(def) => {
                let module = module_for_item(program, item_modules, index);
                let has_condition = def.shape.is_one_value() && def.invariant.is_some();
                Some(((module, def.name.clone()), has_condition))
            }
            _ => None,
        });
        Self(structs.collect())
    }

    /// Whether `method` of the type `ty` has the name of the function that the compiler
    /// makes for the type. A type of the own module comes before the others.
    fn has_try_new(&self, module: &str, ty: &str, method: &ir::Function) -> bool {
        if method_name_key(&method.name) != TRY_NEW {
            return false;
        }
        let own = self.0.get(&(module.to_string(), ty.to_string()));
        own.copied().unwrap_or_else(|| {
            let mut others = self.0.iter().filter(|((_, name), _)| name == ty);
            others.any(|(_, has_condition)| *has_condition)
        })
    }
}

fn own_try_new_error(ty: &str, method: &ir::Function, file: &str) -> Diagnostic {
    let message = format!(
        "'{ty}' has the function '{TRY_NEW}' already: the compiler makes it for a type with a \
         condition"
    );
    Diagnostic::error("E1369", message, file, method.span)
        .with_help("give this function another name, such as `parse` or `from_config`")
}

fn register_function_item(
    module_name: &str,
    f: &ir::Function,
    file: &str,
    value_decl_kind_by_module_name: &mut BTreeMap<(String, String), &'static str>,
    type_decl_kind_by_module_name: &mut BTreeMap<(String, String), &'static str>,
    diagnostics: &mut Vec<Diagnostic>,
    module_functions: &mut BTreeMap<String, BTreeSet<String>>,
    module_exported_functions: &mut BTreeMap<String, BTreeSet<String>>,
    function_modules: &mut BTreeMap<String, BTreeSet<String>>,
    module_function_infos: &mut BTreeMap<(String, String), FunctionInfo>,
    functions: &mut BTreeMap<String, FunctionInfo>,
) {
    if let Some(alias_name) = decode_internal_type_alias(&f.name) {
        if let Some(existing_kind) = type_decl_kind_by_module_name
            .insert((module_name.to_string(), alias_name.to_string()), "type")
        {
            diagnostics.push(
                Diagnostic::error(
                    "E1100",
                    format!(
                        "duplicate symbol '{}', kinds '{}' and 'type'",
                        alias_name, existing_kind
                    ),
                    file,
                    f.span,
                )
                .with_help("rename one declaration to keep symbol names unique per module"),
            );
        }
        return;
    }

    if let Some(const_name) = decode_internal_const(&f.name) {
        if let Some(existing_kind) = value_decl_kind_by_module_name
            .insert((module_name.to_string(), const_name.to_string()), "const")
        {
            diagnostics.push(
                Diagnostic::error(
                    "E1100",
                    format!(
                        "duplicate symbol '{}', kinds '{}' and 'const'",
                        const_name, existing_kind
                    ),
                    file,
                    f.span,
                )
                .with_help("rename one declaration to keep symbol names unique per module"),
            );
        }
        return;
    }

    let kind = if f.is_const { "const" } else { "fn" };
    if let Some(existing_kind) =
        value_decl_kind_by_module_name.insert((module_name.to_string(), f.name.clone()), kind)
    {
        diagnostics.push(
            Diagnostic::error(
                "E1100",
                format!(
                    "duplicate symbol '{}', kinds '{}' and '{kind}'",
                    f.name, existing_kind
                ),
                file,
                f.span,
            )
            .with_help("rename one declaration to keep symbol names unique per module"),
        );
        return;
    }

    module_functions
        .entry(module_name.to_string())
        .or_default()
        .insert(f.name.clone());
    function_modules
        .entry(f.name.clone())
        .or_default()
        .insert(module_name.to_string());

    let mut info = function_info_for(f);
    info.visibility = effective_visibility(module_name, info.visibility, &f.name);
    if info.visibility != Visibility::Private {
        module_exported_functions
            .entry(module_name.to_string())
            .or_default()
            .insert(f.name.clone());
    }

    module_function_infos.insert((module_name.to_string(), f.name.clone()), info.clone());
    functions.entry(f.name.clone()).or_insert_with(|| info);
}

pub fn resolve(program: &ir::Program, file: &str) -> (Resolution, Vec<Diagnostic>) {
    resolve_with_item_modules(program, file, None)
}

pub fn resolve_with_item_modules(
    program: &ir::Program,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
) -> (Resolution, Vec<Diagnostic>) {
    resolve_with_item_modules_and_imports(program, file, item_modules, None)
}

pub fn resolve_with_item_modules_and_imports(
    program: &ir::Program,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_imports: Option<&BTreeMap<String, BTreeSet<String>>>,
) -> (Resolution, Vec<Diagnostic>) {
    resolve_with_item_modules_imports_and_files(program, file, item_modules, module_imports, None)
}

pub fn resolve_with_item_modules_imports_and_files(
    program: &ir::Program,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_imports: Option<&BTreeMap<String, BTreeSet<String>>>,
    module_files: Option<&BTreeMap<String, String>>,
) -> (Resolution, Vec<Diagnostic>) {
    resolve_with_package_context(
        program,
        file,
        item_modules,
        module_imports,
        module_files,
        None,
    )
}

/// Resolves a program loaded by `package_loader`, with the package of every
/// module so that `pub(crate)` stops at the package boundary.
pub fn resolve_with_package_context(
    program: &ir::Program,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_imports: Option<&BTreeMap<String, BTreeSet<String>>>,
    module_files: Option<&BTreeMap<String, String>>,
    module_packages: Option<&BTreeMap<String, String>>,
) -> (Resolution, Vec<Diagnostic>) {
    let mut diagnostics = Vec::new();

    let mut functions = BTreeMap::new();
    let mut module_function_infos = BTreeMap::new();
    let mut module_struct_infos = BTreeMap::new();
    let mut module_enum_infos = BTreeMap::new();
    let mut structs = BTreeMap::new();
    let mut enums = BTreeMap::new();
    let mut traits = BTreeMap::new();
    let mut trait_impls: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let type_repr_by_id = program
        .types
        .iter()
        .map(|ty| (ty.id, ty.repr.clone()))
        .collect::<BTreeMap<_, _>>();

    let mut imports_from_program = BTreeSet::new();
    for path in &program.imports {
        imports_from_program.insert(path.join("."));
    }

    let entry_module = program.module.as_ref().map(|m| m.join("."));
    let mut module_imports_map = module_imports.cloned().unwrap_or_default();
    let entry_module_name = entry_module
        .clone()
        .unwrap_or_else(|| ROOT_MODULE.to_string());
    let imports = module_imports_map
        .get(&entry_module_name)
        .cloned()
        .unwrap_or(imports_from_program);
    module_imports_map
        .entry(entry_module_name)
        .or_insert_with(|| imports.clone());

    let (import_aliases, ambiguous_import_aliases) = alias_maps_for_imports(&imports);
    let mut module_import_aliases = BTreeMap::new();
    let mut module_ambiguous_import_aliases = BTreeMap::new();
    for (module_name, module_import_set) in &module_imports_map {
        let (aliases, ambiguous) = alias_maps_for_imports(module_import_set);
        module_import_aliases.insert(module_name.clone(), aliases);
        module_ambiguous_import_aliases.insert(module_name.clone(), ambiguous);
    }

    let mut function_modules: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut struct_modules: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut enum_modules: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut module_functions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut module_exported_functions: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut module_exported_structs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut module_exported_enums: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    // Namespace model:
    // - Value namespace: functions
    // - Type namespace: structs, enums
    // - Module namespace: import aliases (tracked separately)
    let mut value_decl_kind_by_module_name: BTreeMap<(String, String), &'static str> =
        BTreeMap::new();
    let mut type_decl_kind_by_module_name: BTreeMap<(String, String), &'static str> =
        BTreeMap::new();

    let mut declared_effects = BTreeSet::new();
    let with_condition = WithCondition::of(program, item_modules);
    for (index, item) in program.items.iter().enumerate() {
        let module_name = module_for_item(program, item_modules, index);
        let item_file = file_for_module(module_files, &module_name, file);

        match item {
            ir::Item::Function(f) => register_function_item(
                &module_name,
                f,
                item_file,
                &mut value_decl_kind_by_module_name,
                &mut type_decl_kind_by_module_name,
                &mut diagnostics,
                &mut module_functions,
                &mut module_exported_functions,
                &mut function_modules,
                &mut module_function_infos,
                &mut functions,
            ),
            ir::Item::Struct(s) => {
                if let Some(existing_kind) = type_decl_kind_by_module_name
                    .insert((module_name.clone(), s.name.clone()), "struct")
                {
                    diagnostics.push(
                        Diagnostic::error(
                            "E1100",
                            format!(
                                "duplicate symbol '{}', kinds '{}' and 'struct'",
                                s.name, existing_kind
                            ),
                            item_file,
                            s.span,
                        )
                        .with_help("rename one declaration to keep symbol names unique per module"),
                    );
                    continue;
                }

                let mut fields = BTreeMap::new();
                let mut field_visibility = BTreeMap::new();
                let mut default_fields = BTreeSet::new();
                for field in &s.fields {
                    if fields.insert(field.name.clone(), field.ty).is_some() {
                        diagnostics.push(Diagnostic::error(
                            "E1101",
                            format!("duplicate struct field '{}.{}'", s.name, field.name),
                            item_file,
                            field.span,
                        ));
                    }
                    let effective_field_visibility =
                        effective_visibility(&module_name, field.visibility, &field.name);
                    field_visibility.insert(field.name.clone(), effective_field_visibility);
                    if field.default_value.is_some() {
                        default_fields.insert(field.name.clone());
                    }
                }

                let struct_visibility = effective_visibility(&module_name, s.visibility, &s.name);
                let info = StructInfo {
                    symbol: s.symbol,
                    module: module_name.clone(),
                    visibility: struct_visibility,
                    generics: s.generics.iter().map(|g| g.name.clone()).collect(),
                    generic_bounds: s.generics.iter().map(|g| g.bounds.clone()).collect(),
                    item_bounds: item_bounds_of(&s.generics),
                    fields,
                    field_visibility,
                    default_fields,
                    invariant: s.invariant.clone(),
                    span: s.span,
                    shape: s.shape,
                };
                struct_modules
                    .entry(s.name.clone())
                    .or_default()
                    .insert(module_name.clone());
                if struct_visibility != Visibility::Private {
                    module_exported_structs
                        .entry(module_name.clone())
                        .or_default()
                        .insert(s.name.clone());
                }
                module_struct_infos.insert((module_name.clone(), s.name.clone()), info.clone());
                structs.entry(s.name.clone()).or_insert(info);
            }
            ir::Item::Enum(e) => {
                if let Some(existing_kind) = type_decl_kind_by_module_name
                    .insert((module_name.clone(), e.name.clone()), "enum")
                {
                    diagnostics.push(
                        Diagnostic::error(
                            "E1100",
                            format!(
                                "duplicate symbol '{}', kinds '{}' and 'enum'",
                                e.name, existing_kind
                            ),
                            item_file,
                            e.span,
                        )
                        .with_help("rename one declaration to keep symbol names unique per module"),
                    );
                    continue;
                }

                let mut variants = BTreeMap::new();
                for variant in &e.variants {
                    if variants
                        .insert(variant.name.clone(), variant.payload)
                        .is_some()
                    {
                        diagnostics.push(Diagnostic::error(
                            "E1102",
                            format!("duplicate enum variant '{}.{}'", e.name, variant.name),
                            item_file,
                            variant.span,
                        ));
                    }
                }

                let enum_visibility = effective_visibility(&module_name, e.visibility, &e.name);
                let info = EnumInfo {
                    symbol: e.symbol,
                    module: module_name.clone(),
                    visibility: enum_visibility,
                    generics: e.generics.iter().map(|g| g.name.clone()).collect(),
                    generic_bounds: e.generics.iter().map(|g| g.bounds.clone()).collect(),
                    item_bounds: item_bounds_of(&e.generics),
                    variants,
                    span: e.span,
                };
                enum_modules
                    .entry(e.name.clone())
                    .or_default()
                    .insert(module_name.clone());
                if enum_visibility != Visibility::Private {
                    module_exported_enums
                        .entry(module_name.clone())
                        .or_default()
                        .insert(e.name.clone());
                }
                module_enum_infos.insert((module_name.clone(), e.name.clone()), info.clone());
                enums.entry(e.name.clone()).or_insert(info);
            }
            ir::Item::Trait(t) => {
                if let Some(existing_kind) = type_decl_kind_by_module_name
                    .insert((module_name.clone(), t.name.clone()), "trait")
                {
                    diagnostics.push(
                        Diagnostic::error(
                            "E1100",
                            format!(
                                "duplicate symbol '{}', kinds '{}' and 'trait'",
                                t.name, existing_kind
                            ),
                            item_file,
                            t.span,
                        )
                        .with_help("rename one declaration to keep symbol names unique per module"),
                    );
                    continue;
                }
                let mut methods = BTreeMap::new();
                for method in &t.methods {
                    let method_key = method_name_key(&method.name).to_string();
                    let mut info = function_info_for(method);
                    info.visibility =
                        effective_visibility(&module_name, info.visibility, &method.name);
                    if let Some(other) = methods.insert(method_key.clone(), info) {
                        diagnostics.push(if method.is_const || other.is_const {
                            Diagnostic::error(
                                "E1345",
                                format!("trait '{}' declares '{method_key}' twice", t.name),
                                item_file,
                                method.span,
                            )
                            .with_help("give each constant and method of a trait its own name")
                        } else {
                            Diagnostic::error(
                                "E1107",
                                format!("duplicate trait method '{}.{}'", t.name, method_key),
                                item_file,
                                method.span,
                            )
                            .with_help("keep exactly one signature per trait method name")
                        });
                    }
                }
                let trait_visibility = effective_visibility(&module_name, t.visibility, &t.name);
                traits.entry(t.name.clone()).or_insert_with(|| {
                    TraitInfo::new(t, module_name.clone(), trait_visibility, methods)
                });
            }
            ir::Item::Effect(effect) => {
                if !declared_effects.insert((module_name.clone(), effect.name.clone())) {
                    diagnostics.push(
                        Diagnostic::error(
                            "E1100",
                            format!(
                                "duplicate symbol '{}', kinds 'effect' and 'effect'",
                                effect.name
                            ),
                            item_file,
                            effect.span,
                        )
                        .with_help("keep one declaration of the effect"),
                    );
                }
            }
            ir::Item::Impl(impl_def) => {
                if impl_def.is_inherent {
                    let target_repr = impl_def
                        .target
                        .and_then(|id| type_repr_by_id.get(&id).cloned())
                        .unwrap_or_else(|| impl_def.trait_name.clone());
                    let target_name = base_type_name(&target_repr).to_string();
                    let known_target = structs.contains_key(&target_name)
                        || enums.contains_key(&target_name)
                        || program.items.iter().any(|item| {
                            matches!(item, ir::Item::Struct(def) if def.name == target_name)
                                || matches!(item, ir::Item::Enum(def) if def.name == target_name)
                        });
                    let is_param = impl_def.generics.iter().any(|it| it.name == target_name);
                    if is_param {
                        diagnostics.push(
                            Diagnostic::error(
                                "E1106",
                                format!("methods for all types need a trait: '{target_name}' is a type parameter of the `impl`"),
                                item_file,
                                impl_def.span,
                            )
                            .with_help(format!(
                                "declare a trait with the methods and write `impl[{target_name}] Trait[{target_name}] {{ .. }}`"
                            )),
                        );
                    } else if !known_target {
                        diagnostics.push(Diagnostic::error(
                            "E1106",
                            format!("unknown type '{}' in inherent impl", target_name),
                            item_file,
                            impl_def.span,
                        ));
                    }
                    for method in &impl_def.methods {
                        if with_condition.has_try_new(&module_name, &target_name, method) {
                            diagnostics.push(own_try_new_error(&target_name, method, item_file));
                            continue;
                        }
                        register_function_item(
                            &module_name,
                            method,
                            item_file,
                            &mut value_decl_kind_by_module_name,
                            &mut type_decl_kind_by_module_name,
                            &mut diagnostics,
                            &mut module_functions,
                            &mut module_exported_functions,
                            &mut function_modules,
                            &mut module_function_infos,
                            &mut functions,
                        );
                    }
                    continue;
                }

                let trait_info = traits.get(&impl_def.trait_name).cloned().or_else(|| {
                    program.items.iter().find_map(|item| match item {
                        ir::Item::Trait(t) if t.name == impl_def.trait_name => {
                            let methods = (t.methods.iter())
                                .map(|method| {
                                    let mut info = function_info_for(method);
                                    info.visibility = effective_visibility(
                                        ROOT_MODULE,
                                        info.visibility,
                                        &method.name,
                                    );
                                    (method_name_key(&method.name).to_string(), info)
                                })
                                .collect();
                            let visibility =
                                effective_visibility(ROOT_MODULE, t.visibility, &t.name);
                            Some(TraitInfo::new(
                                t,
                                ROOT_MODULE.to_string(),
                                visibility,
                                methods,
                            ))
                        }
                        _ => None,
                    })
                });

                let Some(trait_info) = trait_info else {
                    let name = &impl_def.trait_name;
                    let is_type = structs.contains_key(name) || enums.contains_key(name);
                    // `impl Stakc[T] { .. }` can be for a type too, but not
                    // `impl Stakc[T];`.
                    let mut error = Diagnostic::error(
                        "E1103",
                        if impl_def.methods.is_empty() {
                            format!("unknown trait '{name}' in impl")
                        } else {
                            format!("'{name}' is neither a trait nor a type")
                        },
                        item_file,
                        impl_def.span,
                    );
                    if is_type {
                        error = error.with_help(format!(
                            "'{name}' is a type; write the methods of a type in a block: `impl {name} {{ .. }}`"
                        ));
                    }
                    diagnostics.push(error);
                    continue;
                };
                let trait_arity = trait_info.generics.len();

                let impl_arg_count = impl_def.trait_args.len();
                let allow_non_generic_trait_target = trait_arity == 0 && impl_arg_count == 1;
                if impl_arg_count != trait_arity && !allow_non_generic_trait_target {
                    diagnostics.push(Diagnostic::error(
                        "E1104",
                        format!(
                            "impl for trait '{}' expects {} type arguments, found {}",
                            impl_def.trait_name, trait_arity, impl_arg_count
                        ),
                        item_file,
                        impl_def.span,
                    ));
                    continue;
                }

                let key = impl_def
                    .trait_args
                    .iter()
                    .map(|arg| {
                        type_repr_by_id
                            .get(arg)
                            .cloned()
                            .unwrap_or_else(|| "<?>".to_string())
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                // The checker compares the heads with type parameters (`E1351`).
                let is_new = !impl_def.generics.is_empty()
                    || (trait_impls.entry(impl_def.trait_name.clone()))
                        .or_default()
                        .insert(key.clone());
                if !is_new {
                    diagnostics.push(
                        Diagnostic::error(
                            "E1105",
                            format!(
                                "conflicting impl for trait '{}' with type arguments [{}]",
                                impl_def.trait_name, key
                            ),
                            item_file,
                            impl_def.span,
                        )
                        .with_help("remove duplicate impl or use a different concrete type"),
                    );
                }

                let mut impl_methods = BTreeMap::new();
                for method in &impl_def.methods {
                    let method_key = method_name_key(&method.name).to_string();
                    let other = impl_methods.insert(method_key.clone(), method as &ir::Function);
                    if let Some(other) = other {
                        diagnostics.push(if method.is_const || other.is_const {
                            Diagnostic::error(
                                "E1345",
                                format!(
                                    "the impl of '{}' has '{method_key}' twice",
                                    impl_def.trait_name
                                ),
                                item_file,
                                method.span,
                            )
                            .with_help("keep one of them")
                        } else {
                            Diagnostic::error(
                                "E1108",
                                format!(
                                    "duplicate method '{}.{}' in trait impl",
                                    impl_def.trait_name, method_key
                                ),
                                item_file,
                                method.span,
                            )
                            .with_help("keep one implementation per method in each trait impl")
                        });
                    }
                }

                let (missing_constants, missing): (Vec<_>, Vec<_>) = trait_info
                    .methods
                    .iter()
                    .filter(|(name, info)| !info.has_default && !impl_methods.contains_key(*name))
                    .partition(|(_, info)| info.is_const);
                for (name, info) in missing_constants {
                    let ty = type_repr_by_id.get(&info.ret_type);
                    // `const ZERO: T;` in `trait Zero[T]` is `Int` for `impl Zero[Int]`.
                    let param = trait_info.generics.iter().position(|it| Some(it) == ty);
                    let arg = param.and_then(|index| impl_def.trait_args.get(index));
                    let ty = arg.and_then(|arg| type_repr_by_id.get(arg)).or(ty);
                    let ty = ty.map_or("Type", String::as_str);
                    diagnostics.push(
                        Diagnostic::error(
                            "E1345",
                            format!(
                                "impl for trait '{}' is missing the constant '{name}'",
                                impl_def.trait_name
                            ),
                            item_file,
                            impl_def.span,
                        )
                        .with_help(format!("add `const {name}: {ty} = ..;` to the `impl`")),
                    );
                }
                let missing: Vec<_> = missing.into_iter().map(|(name, _)| name.clone()).collect();
                if !missing.is_empty() {
                    diagnostics.push(
                        Diagnostic::error(
                            "E1107",
                            format!(
                                "impl for trait '{}' is missing method(s): {}",
                                impl_def.trait_name,
                                missing.join(", ")
                            ),
                            item_file,
                            impl_def.span,
                        )
                        .with_help("implement every method that has no default body in the trait"),
                    );
                }

                for (method_name, method) in &impl_methods {
                    if method.default_method == ir::DefaultMethod::Inherited {
                        continue;
                    }
                    let trait_name = &impl_def.trait_name;
                    let declared = trait_info.methods.get(method_name);
                    if let Some(declared) = declared {
                        let kind = |is_const| if is_const { "constant" } else { "method" };
                        if declared.is_const != method.is_const {
                            let declared = kind(declared.is_const);
                            diagnostics.push(
                                Diagnostic::error(
                                    "E1345",
                                    format!(
                                        "'{method_name}' is a {declared} in trait '{trait_name}', and a {} in the impl",
                                        kind(method.is_const)
                                    ),
                                    item_file,
                                    method.span,
                                )
                                .with_help(format!("write '{method_name}' as a {declared}")),
                            );
                        }
                    } else if method.is_const {
                        diagnostics.push(
                            Diagnostic::error(
                                "E1345",
                                format!(
                                    "constant '{method_name}' is not declared by trait '{trait_name}'"
                                ),
                                item_file,
                                method.span,
                            )
                            .with_help("remove this constant, add it to the trait, or move it to an `impl` without a trait"),
                        );
                    } else {
                        diagnostics.push(
                            Diagnostic::error(
                                "E1109",
                                format!(
                                    "method '{}' is not declared by trait '{}'",
                                    method_name, impl_def.trait_name
                                ),
                                item_file,
                                method.span,
                            )
                            .with_help("remove this method or add it to the trait declaration"),
                        );
                    }
                }

                let target = impl_def.target.and_then(|ty| type_repr_by_id.get(&ty));
                let target = target.map_or("", |ty| ty.split('[').next().unwrap_or_default());
                for method in &impl_def.methods {
                    if with_condition.has_try_new(&module_name, target, method) {
                        diagnostics.push(own_try_new_error(target, method, item_file));
                        continue;
                    }
                    register_function_item(
                        &module_name,
                        method,
                        item_file,
                        &mut value_decl_kind_by_module_name,
                        &mut type_decl_kind_by_module_name,
                        &mut diagnostics,
                        &mut module_functions,
                        &mut module_exported_functions,
                        &mut function_modules,
                        &mut module_function_infos,
                        &mut functions,
                    );
                }
            }
        }
    }

    let mut visible_modules = BTreeSet::new();
    match &entry_module {
        Some(module) => {
            visible_modules.insert(module.clone());
        }
        None => {
            visible_modules.insert(ROOT_MODULE.to_string());
        }
    }
    visible_modules.extend(imports.iter().cloned());

    let own_module = entry_module
        .clone()
        .unwrap_or_else(|| ROOT_MODULE.to_string());
    let mut visible_functions = BTreeSet::new();
    for module in &visible_modules {
        let source = if module == &own_module {
            module_functions.get(module)
        } else {
            module_exported_functions.get(module)
        };
        if let Some(names) = source {
            visible_functions.extend(names.iter().cloned());
        }
    }
    for module_name in module_functions.keys() {
        module_imports_map.entry(module_name.clone()).or_default();
        module_import_aliases
            .entry(module_name.clone())
            .or_default();
        module_ambiguous_import_aliases
            .entry(module_name.clone())
            .or_default();
    }

    (
        Resolution {
            functions,
            module_function_infos,
            module_struct_infos,
            module_enum_infos,
            structs,
            enums,
            traits,
            trait_impls,
            imports,
            module_imports: module_imports_map,
            entry_module,
            function_modules,
            struct_modules,
            enum_modules,
            module_functions,
            module_exported_functions,
            module_exported_structs,
            module_exported_enums,
            visible_functions,
            import_aliases,
            ambiguous_import_aliases,
            module_import_aliases,
            module_ambiguous_import_aliases,
            module_packages: module_packages.cloned().unwrap_or_default(),
            module_files: module_files.cloned().unwrap_or_default(),
        },
        diagnostics,
    )
}

fn alias_maps_for_imports(
    imports: &BTreeSet<String>,
) -> (BTreeMap<String, String>, BTreeSet<String>) {
    let mut import_aliases = BTreeMap::new();
    let mut ambiguous_import_aliases = BTreeSet::new();
    for import in imports {
        let alias = import.rsplit('.').next().unwrap_or(import).to_string();
        if alias.is_empty() {
            continue;
        }
        if let Some(existing) = import_aliases.get(&alias) {
            if existing != import {
                ambiguous_import_aliases.insert(alias.clone());
                import_aliases.remove(&alias);
            }
        } else if !ambiguous_import_aliases.contains(&alias) {
            import_aliases.insert(alias, import.clone());
        }
    }
    (import_aliases, ambiguous_import_aliases)
}

fn module_for_item(
    program: &ir::Program,
    item_modules: Option<&[Option<Vec<String>>]>,
    index: usize,
) -> String {
    if let Some(module) = item_modules
        .and_then(|m| m.get(index))
        .and_then(|m| m.as_ref())
        .map(|m| m.join("."))
    {
        return module;
    }

    if let Some(module) = &program.module {
        return module.join(".");
    }

    ROOT_MODULE.to_string()
}

fn file_for_module<'a>(
    module_files: Option<&'a BTreeMap<String, String>>,
    module_name: &str,
    fallback: &'a str,
) -> &'a str {
    module_files
        .and_then(|files| files.get(module_name).map(|path| path.as_str()))
        .unwrap_or(fallback)
}

fn base_type_name(ty: &str) -> &str {
    ty.split('[').next().unwrap_or(ty)
}

pub(crate) fn method_name_key(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use crate::{ir_builder::build, parser::parse};

    use super::{resolve, resolve_with_item_modules_and_imports};

    #[test]
    fn resolves_top_level_symbols() {
        let src = "fn a() -> Int { 1 }\nstruct S { x: Int }\nenum E { A, B }";
        let (program, diags) = parse(src, "test.liy");
        assert!(diags.is_empty());
        let ir = build(&program.expect("program"));
        let (res, diags) = resolve(&ir, "test.liy");
        assert!(diags.is_empty());
        assert!(res.functions.contains_key("a"));
        assert!(res.structs.contains_key("S"));
        assert!(res.enums.contains_key("E"));
    }

    #[test]
    fn duplicate_symbol_is_diagnostic() {
        let src = "fn a() -> Int { 1 }\nfn a() -> Int { 2 }";
        let (program, d) = parse(src, "test.liy");
        assert!(d.is_empty());
        let ir = build(&program.expect("program"));
        let (_res, diags) = resolve(&ir, "test.liy");
        assert!(diags.iter().any(|d| d.code == "E1100"));
    }

    #[test]
    fn allows_type_and_value_name_shadowing() {
        let src = "struct Token { x: Int }\nfn Token(x: Int) -> Int { x }";
        let (program, d) = parse(src, "test.liy");
        assert!(d.is_empty());
        let ir = build(&program.expect("program"));
        let (_res, diags) = resolve(&ir, "test.liy");
        assert!(
            !diags.iter().any(|d| d.code == "E1100"),
            "diags={:#?}",
            diags
        );
    }

    #[test]
    fn duplicate_type_namespace_symbol_is_diagnostic() {
        let src = "struct Token { x: Int }\nenum Token { A }";
        let (program, d) = parse(src, "test.liy");
        assert!(d.is_empty());
        let ir = build(&program.expect("program"));
        let (_res, diags) = resolve(&ir, "test.liy");
        assert!(diags.iter().any(|d| d.code == "E1100"));
    }

    #[test]
    fn collects_trait_impl_capabilities() {
        let src = "trait Order[T]; impl Order[Int];";
        let (program, d) = parse(src, "test.liy");
        assert!(d.is_empty());
        let ir = build(&program.expect("program"));
        let (res, diags) = resolve(&ir, "test.liy");
        assert!(diags.is_empty(), "diags={diags:#?}");
        assert!(res.traits.contains_key("Order"));
        assert!(res
            .trait_impls
            .get("Order")
            .map(|impls| impls.contains("Int"))
            .unwrap_or(false));
    }

    #[test]
    fn conflicting_trait_impl_is_diagnostic() {
        let src = "trait Order[T]; impl Order[Int]; impl Order[Int];";
        let (program, d) = parse(src, "test.liy");
        assert!(d.is_empty());
        let ir = build(&program.expect("program"));
        let (_res, diags) = resolve(&ir, "test.liy");
        assert!(diags.iter().any(|d| d.code == "E1105"));
    }

    #[test]
    fn imports_sharing_a_last_segment_are_not_a_diagnostic() {
        // The checker reports E2104 only where the shared alias is used.
        let src = "import a.util;\nimport b.util;\nimport c.other;\nfn main() -> Int { 0 }";
        let (program, d) = parse(src, "test.liy");
        assert!(d.is_empty(), "diags={d:#?}");
        let ir = build(&program.expect("program"));
        let (res, diags) = resolve(&ir, "test.liy");
        assert!(diags.is_empty(), "diags={diags:#?}");
        assert!(res.ambiguous_import_aliases.contains("util"));
        assert!(!res.import_aliases.contains_key("util"));
        assert_eq!(
            res.import_aliases.get("other").map(String::as_str),
            Some("c.other")
        );
        assert!(res.imports.contains("a.util") && res.imports.contains("b.util"));
    }

    #[test]
    fn shared_last_segment_is_tracked_per_module() {
        // `c.mid` imports both `util` modules; the entry module only one.
        let src = "import a.util;\nfn main() -> Int { 0 }";
        let (program, d) = parse(src, "test.liy");
        assert!(d.is_empty(), "diags={d:#?}");
        let ir = build(&program.expect("program"));
        let module_imports = BTreeMap::from([
            ("<root>".to_string(), BTreeSet::from(["a.util".to_string()])),
            (
                "c.mid".to_string(),
                BTreeSet::from(["a.util".to_string(), "b.util".to_string()]),
            ),
        ]);
        let (res, diags) =
            resolve_with_item_modules_and_imports(&ir, "test.liy", None, Some(&module_imports));
        assert!(diags.is_empty(), "diags={diags:#?}");
        assert_eq!(
            res.import_aliases.get("util").map(String::as_str),
            Some("a.util")
        );
        assert!(res.ambiguous_import_aliases.is_empty());
        assert!(res.module_ambiguous_import_aliases["c.mid"].contains("util"));
        assert!(!res.module_import_aliases["c.mid"].contains_key("util"));
        assert!(res.module_ambiguous_import_aliases["<root>"].is_empty());
    }
}
