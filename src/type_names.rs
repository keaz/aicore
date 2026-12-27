//! One name for each type of a loaded program.
//!
//! The passes after the IR builder find a type by its short name. Two modules
//! can each declare a type `Id`, and a program can declare a type with a name
//! that the compiler knows, such as `Task`. [`separate`] gives such a type a
//! name of its own before the IR is built, where the module and the type
//! parameters in scope are known. Traits and constants with equal names get
//! names of their own in the same way. A program without equal names stays as it
//! is.
//!
//! A program can write the module in front of a name, as in `a.util.Id` or
//! `util.Id`. The pass replaces the path by the name of its own, so no later pass
//! has to know paths. A path that leads nowhere stays for the checker to report.
//! `src/type_names/effects.rs` has the rules for the names of effects.
//!
//! The new name is the written one, followed by the module between two letters
//! that no source name can have: `Idǀaǁutilǂ` for `Id` of the module `a.util`.
//! They are letters, so text that is split into words keeps the name in one
//! piece. [`shown`] turns the names in a text into `a.util.Id`, and [`written`]
//! into `Id`.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{
    self, decode_internal_const, decode_internal_type_alias, encode_internal_const,
    encode_internal_type_alias, struct_variant_payload_name,
};
use crate::diagnostics::Diagnostic;
use crate::package_loader::Sources;
use crate::projection;
use crate::span::Span;

mod effects;

use effects::Callers;

const OPEN: char = '\u{01C0}';
const SEPARATOR: char = '\u{01C1}';
const CLOSE: char = '\u{01C2}';

/// What a generated name has in place of a module. No module path is like this.
const GENERATED: &str = "\u{01C1}\u{01C1}";

const ROOT_MODULE: &str = "<root>";

/// Types that the syntax of the language names. A program cannot declare a type
/// with one of these names.
const LANGUAGE_TYPES: &[&str] = &[
    "Bool", "Char", "Float", "Float32", "Float64", "Fn", "ISize", "Int", "Int128", "Int16",
    "Int32", "Int64", "Int8", "Tuple", "UInt", "UInt128", "UInt16", "UInt32", "UInt64", "UInt8",
    "USize",
];

/// Types that every module can name without an import. A program can declare its
/// own.
const PRELUDE_TYPES: &[&str] = &["Async", "Option", "Ref", "RefMut", "Result", "String"];

/// The other types of `std` that the compiler finds by their name, besides the
/// handle types of [`crate::ownership`].
const KNOWN_TYPES: &[&str] = &[
    "AsyncAcceptOp",
    "AsyncFsBoolOp",
    "AsyncFsBytesOp",
    "AsyncFsTextOp",
    "AsyncIntOp",
    "AsyncRuntimePressure",
    "AsyncStringOp",
    "BigInt",
    "BigUInt",
    "Box",
    "BufferError",
    "Bytes",
    "ChainState",
    "ChannelError",
    "ChannelSelection",
    "ConcurrencyError",
    "CryptoError",
    "DateTime",
    "Decimal",
    "Deque",
    "EnumerateState",
    "EnvEntry",
    "EnvError",
    "FilterState",
    "FsAsyncRuntimePressure",
    "FsError",
    "GuardKind",
    "IoError",
    "IterStep",
    "JsonError",
    "JsonKind",
    "JsonValue",
    "LazyIter",
    "MapState",
    "MutexGuard",
    "NetError",
    "Ordering",
    "ProcError",
    "RandError",
    "Range",
    "Regex",
    "RegexError",
    "RegexMatch",
    "RunOptions",
    "Scope",
    "SignalError",
    "SkipState",
    "TcpReader",
    "TimeError",
    "TlsError",
    "Vec",
];

/// Types that every module can name without an import.
pub fn prelude_types() -> impl Iterator<Item = &'static str> {
    PRELUDE_TYPES.iter().copied()
}

/// Whether every module can name the type `name` without an import.
pub(crate) fn is_prelude_type(name: &str) -> bool {
    PRELUDE_TYPES.contains(&name) || LANGUAGE_TYPES.contains(&name)
}

/// The types of `std` and of the language that the compiler finds by their name,
/// and that a program can declare too.
pub fn known_types() -> impl Iterator<Item = &'static str> {
    let handles = crate::ownership::HANDLE_TYPES.iter();
    let handles = handles.chain(crate::ownership::COUNTED_TYPES);
    let others = PRELUDE_TYPES.iter().chain(KNOWN_TYPES);
    let all: BTreeSet<&str> = handles.chain(others).copied().collect();
    all.into_iter()
}

fn is_known(name: &str) -> bool {
    KNOWN_TYPES.contains(&name)
        || PRELUDE_TYPES.contains(&name)
        || crate::ownership::HANDLE_TYPES.contains(&name)
        || crate::ownership::COUNTED_TYPES.contains(&name)
}

/// Whether the syntax of the language names the type `name`.
pub(crate) fn is_language_type(name: &str) -> bool {
    LANGUAGE_TYPES.contains(&name)
}

/// Whether each trait with this name is the one that the compiler knows. A program
/// can declare it in more than one module. The core traits are not among them: an `Eq`
/// of the program is a trait of its own.
pub fn is_known_trait(name: &str) -> bool {
    matches!(name, "Drop" | "Send" | "Sync")
}

/// `text` with each name that [`separate`] made as a reader knows it: with the
/// module in front when another type of the program has the same name.
pub fn shown(text: &str) -> Cow<'_, str> {
    with_associated_types(text, |text| {
        decoded(text, |module, name| {
            match module.replace(SEPARATOR, ".").as_str() {
                // In a file without a module, and next to the type of another one.
                "." if has_word(text, name) => format!("{ROOT_MODULE}.{name}"),
                "" | "." => name.to_string(),
                module => format!("{module}.{name}"),
            }
        })
    })
}

/// `change` of `text` with its associated types as a program writes them.
fn with_associated_types(text: &str, change: impl Fn(&str) -> Cow<'_, str>) -> Cow<'_, str> {
    match projection::shown(text) {
        Cow::Borrowed(text) => change(text),
        Cow::Owned(text) => Cow::Owned(change(&text).into_owned()),
    }
}

/// Whether `name` is in the text as the name of a type that has no name of its
/// own.
fn has_word(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(start, _)| {
        let is_end = |c: Option<char>| !c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        is_end(text[..start].chars().next_back())
            && is_end(text[start + name.len()..].chars().next())
    })
}

/// `text` with each name that [`separate`] made as the source declares it.
pub fn written(text: &str) -> Cow<'_, str> {
    with_associated_types(text, |text| decoded(text, |_, name| name.to_string()))
}

/// Like [`shown`], for a text about the module `module`: its own types have no
/// module in front.
pub fn shown_in<'t>(text: &'t str, module: Option<&str>) -> Cow<'t, str> {
    with_associated_types(text, |text| {
        decoded(text, |found, name| {
            match found.replace(SEPARATOR, ".").trim_matches('.') {
                "" => name.to_string(),
                found if module == Some(found) => name.to_string(),
                found => format!("{found}.{name}"),
            }
        })
    })
}

/// [`shown`] for a text that nobody else needs.
pub fn shown_string(text: String) -> String {
    match shown(&text) {
        Cow::Owned(new) => new,
        Cow::Borrowed(_) => text,
    }
}

/// Text of a program can have the letters too, but not in this form.
fn decoded(text: &str, render: impl Fn(&str, &str) -> String) -> Cow<'_, str> {
    if !text.contains(OPEN) {
        return Cow::Borrowed(text);
    }
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(OPEN) {
        let name = before.trim_end_matches(is_part).len();
        let module = after.trim_start_matches(|c| is_part(c) || c == SEPARATOR);
        // A name from `separate` can have the mark of a generated one after it.
        let is_generated = after.starts_with(GENERATED);
        let is_name = module.starts_with(CLOSE) && (is_generated || name < before.len());
        if !is_name {
            out.push_str(before);
            out.push(OPEN);
            rest = after;
            continue;
        }
        out.push_str(&before[..name]);
        let found = &after[..after.len() - module.len()];
        match is_generated {
            true => out.push_str(&before[name..]),
            false => out.push_str(&render(found, &before[name..])),
        }
        rest = &module[CLOSE.len_utf8()..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// A letter of a name that [`separate`] made, for names in LLVM and in C. No
/// other name has a `$` there.
pub fn is_marker(c: char) -> bool {
    matches!(c, OPEN | SEPARATOR | CLOSE)
}

/// A name that the source cannot have, for something that the compiler makes and
/// that a reader knows as `name`. Two numbers give two names.
pub fn generated_name(name: &str, number: u32) -> String {
    format!("{name}{OPEN}{GENERATED}{number}{CLOSE}")
}

/// Whether a part of `name` is from [`generated_name`].
pub fn is_generated(name: &str) -> bool {
    generated_mark(name).is_some()
}

/// `name` with the names that [`generated_name`] got.
pub fn without_generated(name: &str) -> String {
    let mut name = name.to_string();
    while let Some(mark) = generated_mark(&name) {
        name.replace_range(mark, "");
    }
    name
}

fn generated_mark(name: &str) -> Option<std::ops::Range<usize>> {
    let start = name.find(&format!("{OPEN}{GENERATED}"))?;
    let end = name[start..].find(CLOSE)?;
    Some(start..start + end + CLOSE.len_utf8())
}

/// The module is empty when no other type of the program has the name.
pub(crate) fn separate_name(name: &str, module: &str) -> String {
    let module = match module {
        ROOT_MODULE => SEPARATOR.to_string(),
        module => module.replace('.', &SEPARATOR.to_string()),
    };
    format!("{name}{OPEN}{module}{CLOSE}")
}

/// Names of two groups never stand for each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Group {
    /// Structs, enums and aliases.
    Types,
    Traits,
    /// Constants, and the functions, which can hide a constant. A function keeps
    /// its name, because the checker finds functions by module.
    Values,
    Effects,
}

impl Group {
    fn noun(self) -> &'static str {
        match self {
            Group::Types => "type",
            Group::Traits => "trait",
            Group::Values => "constant",
            Group::Effects => "effect",
        }
    }
}

struct Declaration {
    /// The index of the item in the program.
    item: usize,
    module: String,
    group: Group,
    is_function: bool,
    /// A struct whose name is a value or a constructor: `Origin`, `Meters(5)`.
    is_positional: bool,
    /// The name of the type that an alias stands for, without a module.
    alias_of: Option<String>,
    visibility: ast::Visibility,
    /// Where the item starts in its file, after a `pub`.
    start: usize,
    /// Its own name, when it has one.
    renamed: Option<String>,
}

/// The declarations with one name that a module sees. None of the lists is empty.
enum Seen<'n> {
    Own(Vec<&'n Declaration>),
    Imported(Vec<&'n Declaration>),
    /// A module that the current one does not import declares it.
    Elsewhere(Vec<&'n Declaration>),
    Nothing,
}

/// What a written name stands for.
enum Meaning {
    /// A type parameter, a type of `std` or of the language, a type that no
    /// other shares its name with, or nothing.
    AsWritten,
    Renamed(String),
    /// A name for several types that the module sees, and which they are.
    Ambiguous {
        first: String,
        modules: Vec<String>,
        other: Option<&'static str>,
    },
}

/// The program with a name of its own for each type.
pub struct Separated {
    /// `None` when the program has no equal names.
    pub program: Option<ast::Program>,
    pub diagnostics: Vec<Diagnostic>,
}

/// What [`separate`] has to know about the loaded modules.
pub struct Modules<'a> {
    pub of_items: &'a [Option<Vec<String>>],
    pub imports: &'a BTreeMap<String, BTreeSet<String>>,
    pub packages: &'a BTreeMap<String, String>,
    pub files: &'a BTreeMap<String, String>,
    pub entry_file: &'a str,
}

/// Gives the types and traits of `program` that share a name with another one
/// a name of their own, everywhere in the program. The clauses for effects and
/// capabilities get the names that the checker knows, and `sources` has the text
/// for the fixes of wrong ones.
pub fn separate(program: &ast::Program, modules: &Modules, sources: &Sources) -> Separated {
    let mut names = Names::collect(program, modules);
    names.sources = Some(sources);
    names.choose(program);
    let mut items = names.items(program);
    if !names.wanted.is_empty() {
        // A type that a path names gets a name of its own too, so that nothing
        // else can stand for it.
        let wanted = std::mem::take(&mut names.wanted);
        names = Names::collect(program, modules);
        names.sources = Some(sources);
        names.wanted = wanted;
        names.choose(program);
        items = names.items(program);
    }
    let is_changed = names.has_paths
        || (names.declarations.values().flatten()).any(|found| found.renamed.is_some());
    let program = is_changed.then(|| {
        let mut program = program.clone();
        for (index, item) in items {
            program.items[index] = item;
        }
        program
    });
    Separated {
        program,
        diagnostics: names.diagnostics,
    }
}

/// What can see a field with the visibility `b` of a type with the visibility `a`.
fn least_visible(a: ast::Visibility, b: ast::Visibility) -> ast::Visibility {
    use ast::Visibility::*;
    match (a, b) {
        (Private, _) | (_, Private) => Private,
        (Crate, _) | (_, Crate) => Crate,
        (Public, Public) => Public,
    }
}

pub(crate) fn is_std(module: &str) -> bool {
    module == "std" || module.starts_with("std.")
}

/// The declarations of a program that have a name to find them by.
pub(crate) struct Names<'a> {
    modules: &'a Modules<'a>,
    entry_module: Option<Vec<String>>,
    /// The types and traits with one name, each in the order of the program.
    declarations: BTreeMap<String, Vec<Declaration>>,
    /// The struct behind `Variant { .. }` of an enum, with the enum and the
    /// variant.
    payloads: BTreeMap<(String, String), (String, String)>,
    /// The names of all variants.
    variants: BTreeSet<String>,
    current: String,
    /// The type parameters and the variables in scope.
    generics: Vec<String>,
    /// The effect variables in scope.
    effect_variables: Vec<String>,
    /// Who else can write the type that the pass is at, when others can.
    type_users: Option<Callers>,
    locals: Vec<String>,
    /// The declarations without a name of their own that a path names.
    wanted: BTreeSet<(String, String, Group)>,
    has_paths: bool,
    sources: Option<&'a Sources>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Names<'a> {
    pub(crate) fn collect(program: &ast::Program, modules: &'a Modules<'a>) -> Self {
        let mut names = Names {
            modules,
            entry_module: program.module.as_ref().map(|module| module.path.clone()),
            declarations: BTreeMap::new(),
            payloads: BTreeMap::new(),
            variants: BTreeSet::new(),
            current: String::new(),
            generics: Vec::new(),
            effect_variables: Vec::new(),
            type_users: None,
            locals: Vec::new(),
            wanted: BTreeSet::new(),
            has_paths: false,
            sources: None,
            diagnostics: Vec::new(),
        };
        for (index, item) in program.items.iter().enumerate() {
            let module = names.module_of(index);
            let (name, group, visibility) = match item {
                ast::Item::Struct(def) => (def.name.as_str(), Group::Types, def.visibility),
                ast::Item::Enum(def) => {
                    for variant in &def.variants {
                        names.variants.insert(variant.name.clone());
                        let payload = struct_variant_payload_name(&def.name, &variant.name);
                        let is_payload = variant.payload.as_ref().is_some_and(|ty| {
                            matches!(&ty.kind, ast::TypeKind::Named { name, .. } if *name == payload)
                        });
                        if is_payload {
                            names.payloads.insert(
                                (module.clone(), payload),
                                (def.name.clone(), variant.name.clone()),
                            );
                        }
                    }
                    (def.name.as_str(), Group::Types, def.visibility)
                }
                ast::Item::Trait(def) => (def.name.as_str(), Group::Traits, def.visibility),
                // An alias and a constant are visible wherever their module is
                // imported.
                ast::Item::Function(func) => {
                    let public = ast::Visibility::Public;
                    if let Some(name) = decode_internal_type_alias(&func.name) {
                        (name, Group::Types, public)
                    } else if let Some(name) = decode_internal_const(&func.name) {
                        (name, Group::Values, public)
                    } else {
                        (func.name.as_str(), Group::Values, func.visibility)
                    }
                }
                ast::Item::Effect(def) => (def.name.as_str(), Group::Effects, def.visibility),
                ast::Item::Impl(_) => continue,
            };
            let is_function = matches!(item, ast::Item::Function(func) if func.name == name);
            let is_positional = matches!(item, ast::Item::Struct(def) if !def.shape.is_named());
            let alias_of = match item {
                ast::Item::Function(func) if group == Group::Types => match &func.ret_type.kind {
                    ast::TypeKind::Named { name, .. } => name.rsplit('.').next(),
                    _ => None,
                },
                _ => None,
            };
            if group == Group::Types && !is_std(&module) && LANGUAGE_TYPES.contains(&name) {
                names.diagnostics.push(
                    Diagnostic::error(
                        "E1100",
                        format!(
                            "'{name}' is a type of the language, so a program cannot declare it"
                        ),
                        names.file_of(&module),
                        item.span(),
                    )
                    .with_help("give the type another name"),
                );
            }
            let visibility = match visibility {
                ast::Visibility::Private if is_std(&module) => ast::Visibility::Public,
                visibility => visibility,
            };
            let found = names.declarations.entry(name.to_string()).or_default();
            found.push(Declaration {
                item: index,
                module,
                group,
                is_function,
                is_positional,
                alias_of: alias_of.map(str::to_string),
                visibility,
                start: item.span().start,
                renamed: None,
            });
        }
        names
    }

    /// The items of the program outside of `std`, with the new names.
    fn items(&mut self, program: &ast::Program) -> Vec<(usize, ast::Item)> {
        let mut items = Vec::new();
        for (index, item) in program.items.iter().enumerate() {
            self.current = self.module_of(index);
            if is_std(&self.current) {
                self.effects_of_std(item);
                continue;
            }
            let mut item = item.clone();
            self.item(&mut item);
            items.push((index, item));
        }
        items
    }

    pub(crate) fn module_of(&self, index: usize) -> String {
        let module = match self.modules.of_items.get(index) {
            Some(module) => module.as_ref(),
            None => self.entry_module.as_ref(),
        };
        module.map_or_else(|| ROOT_MODULE.to_string(), |path| path.join("."))
    }

    fn file_of(&self, module: &str) -> &'a str {
        let modules = self.modules;
        (modules.files.get(module)).map_or(modules.entry_file, String::as_str)
    }

    /// Decides which declarations get a new name.
    fn choose(&mut self, program: &ast::Program) {
        let built_in: BTreeSet<(String, String)> = (program.items.iter().enumerate())
            .filter_map(|(index, item)| match item {
                ast::Item::Enum(def) if is_built_in_enum(def) => {
                    Some((self.module_of(index), def.name.clone()))
                }
                _ => None,
            })
            .collect();
        let mut chosen = Vec::new();
        for (name, found) in &self.declarations {
            for declaration in found {
                let module = &declaration.module;
                let group = declaration.group;
                let keeps_name = match group {
                    Group::Types => {
                        LANGUAGE_TYPES.contains(&name.as_str())
                            || built_in.contains(&(module.clone(), name.clone()))
                    }
                    Group::Traits => is_known_trait(name),
                    Group::Values => declaration.is_function,
                    Group::Effects => false,
                };
                if is_std(module) || keeps_name {
                    continue;
                }
                let path = (module.clone(), name.clone(), group);
                let is_shared = self.wanted.contains(&path)
                    || (found.iter()).any(|other| other.group == group && other.module != *module);
                let new = if is_shared {
                    separate_name(name, module)
                } else if group == Group::Types && is_known(name) {
                    separate_name(name, "")
                } else {
                    continue;
                };
                chosen.push((name.clone(), module.clone(), group, new));
            }
        }
        // The struct behind `Variant { .. }` is found by the name of its enum,
        // so both change together.
        let payloads = std::mem::take(&mut self.payloads);
        let enums: BTreeMap<(String, String), String> = (payloads.iter())
            .filter_map(|((module, payload), (owner, _))| {
                let of = |wanted: &str| {
                    (chosen.iter())
                        .find(|(name, found, group, _)| {
                            *group == Group::Types && name == wanted && found == module
                        })
                        .map(|(.., new)| new.clone())
                };
                let new =
                    of(owner).or_else(|| of(payload).map(|_| separate_name(owner, module)))?;
                Some(((module.clone(), owner.clone()), new))
            })
            .collect();
        for ((module, owner), new) in &enums {
            chosen.push((owner.clone(), module.clone(), Group::Types, new.clone()));
        }
        for ((module, payload), (owner, variant)) in &payloads {
            if let Some(new) = enums.get(&(module.clone(), owner.clone())) {
                let new = struct_variant_payload_name(new, variant);
                chosen.push((payload.clone(), module.clone(), Group::Types, new));
            }
        }
        for (name, module, group, new) in chosen {
            let declarations = self.declarations.get_mut(&name).into_iter().flatten();
            for declaration in declarations.filter(|it| !it.is_function) {
                if declaration.module == module && declaration.group == group {
                    declaration.renamed = Some(new.clone());
                }
            }
        }
        self.payloads = payloads;
        self.wanted.clear();
    }

    /// What `name` stands for in the current module. A type parameter hides
    /// everything, then the own module wins over the imports.
    fn meaning(&self, name: &str, group: Group) -> Meaning {
        let Some(found) = self.declarations.get(name) else {
            return Meaning::AsWritten;
        };
        let of_kind = || found.iter().filter(|it| it.group == group);
        if self.hidden_by(name, group).is_some()
            || of_kind().all(|declaration| declaration.renamed.is_none())
        {
            return Meaning::AsWritten;
        }
        let as_meaning = |declaration: &Declaration| match &declaration.renamed {
            Some(new) => Meaning::Renamed(new.clone()),
            None => Meaning::AsWritten,
        };
        let imported = match self.seen(name, group, false) {
            Seen::Own(own) => return as_meaning(own[0]),
            Seen::Imported(imported) => imported,
            // The checker finds a type of a module that the current one does not
            // import, when no other type has that name.
            Seen::Elsewhere(only) => {
                let is_prelude = group == Group::Types && PRELUDE_TYPES.contains(&name);
                return match only[..] {
                    [only] if !is_prelude => as_meaning(only),
                    _ => Meaning::AsWritten,
                };
            }
            Seen::Nothing => return Meaning::AsWritten,
        };
        let mut modules: Vec<String> = Vec::new();
        for declaration in &imported {
            // The types of `std` with one name are one type to the compiler.
            let is_listed = is_std(&declaration.module)
                && (imported.iter())
                    .take_while(|it| !std::ptr::eq(**it, *declaration))
                    .any(|it| is_std(&it.module));
            if !is_listed {
                modules.push(declaration.module.clone());
            }
        }
        let is_prelude = group == Group::Types && PRELUDE_TYPES.contains(&name);
        let from_std = imported.iter().any(|it| is_std(&it.module));
        let other = (is_prelude && !from_std).then_some("the language");
        if modules.len() + usize::from(other.is_some()) > 1 && !modules.is_empty() {
            let first = (imported.iter()).find_map(|it| it.renamed.clone());
            return Meaning::Ambiguous {
                first: first.unwrap_or_else(|| name.to_string()),
                modules,
                other,
            };
        }
        as_meaning(imported[0])
    }

    /// The declarations that `name` can stand for in the current module: its own
    /// before the ones that it imports, and these before all others. Only a
    /// function of the own module hides a constant, so `with_functions` says
    /// whether the ones of other modules count.
    fn seen(&self, name: &str, group: Group, with_functions: bool) -> Seen<'_> {
        let found = self.declarations.get(name).into_iter().flatten();
        let found: Vec<&Declaration> = found.filter(|it| it.group == group).collect();
        let is_own = |it: &&&Declaration| it.module == self.current;
        let own: Vec<_> = found.iter().filter(is_own).copied().collect();
        if !own.is_empty() {
            return Seen::Own(own);
        }
        let others = found
            .into_iter()
            .filter(|it| (with_functions || !it.is_function) && self.is_accessible(it));
        let (imported, elsewhere): (Vec<_>, Vec<_>) =
            others.partition(|it| self.imports(&it.module));
        match (imported.is_empty(), elsewhere.is_empty()) {
            (false, _) => Seen::Imported(imported),
            (true, false) => Seen::Elsewhere(elsewhere),
            (true, true) => Seen::Nothing,
        }
    }

    /// Goes on in the module `module`.
    pub(crate) fn enter(&mut self, module: String) {
        self.current = module;
    }

    /// Enters the module of the entry file.
    pub(crate) fn enter_entry(&mut self) {
        let module = self.entry_module.as_ref();
        self.current = module.map_or_else(|| ROOT_MODULE.to_string(), |path| path.join("."));
    }

    pub(crate) fn module(&self) -> &str {
        &self.current
    }

    /// Whether the current module imports `module`.
    pub(crate) fn imports(&self, module: &str) -> bool {
        let imports = self.modules.imports.get(&self.current);
        imports.is_some_and(|imports| imports.contains(module))
    }

    /// Whether `path` is a module for the current one.
    pub(crate) fn has_module(&self, path: &str) -> bool {
        !self.modules_named(path).is_empty()
    }

    /// The items that `name` can stand for in the current module, functions
    /// included. The program has an error when they are several.
    pub(crate) fn find(&self, name: &str, group: Group) -> Vec<usize> {
        // The types of `std` with one name are one type to the compiler.
        let mut has_std = false;
        let mut found = self.find_all(name, group);
        found.retain(|item| {
            !is_std(&self.module_of(*item)) || !std::mem::replace(&mut has_std, true)
        });
        found
    }

    /// Like [`Names::find`], with every module of `std` that declares `name`.
    pub(crate) fn find_all(&self, name: &str, group: Group) -> Vec<usize> {
        match self.seen(name, group, true) {
            Seen::Own(found) | Seen::Imported(found) | Seen::Elsewhere(found) => {
                found.into_iter().map(|it| it.item).collect()
            }
            Seen::Nothing => Vec::new(),
        }
    }

    /// The items that `path.name` can stand for in the current module.
    pub(crate) fn find_in(&self, path: &str, name: &str, group: Group) -> Vec<usize> {
        let modules = self.modules_named(path);
        let found = self.declarations.get(name).into_iter().flatten();
        let found = found.filter(|it| it.group == group && modules.contains(&it.module));
        found.map(|it| it.item).collect()
    }

    /// Whether the current module or one that it imports declares `name`. `None`
    /// when no module of the program does.
    pub(crate) fn sees(&self, name: &str, group: Group) -> Option<bool> {
        match self.seen(name, group, true) {
            Seen::Own(_) | Seen::Imported(_) => Some(true),
            Seen::Elsewhere(_) => Some(false),
            Seen::Nothing => None,
        }
    }

    /// Whether the head `name` of an `impl` in the current module names a type and
    /// not a trait. The nearer declaration decides, and a trait goes before a type
    /// that is equally near.
    pub(crate) fn is_type_head(&self, name: &str) -> bool {
        if let Some((path, name)) = name.rsplit_once('.') {
            return self.find_in(path, name, Group::Traits).is_empty()
                && !self.find_in(path, name, Group::Types).is_empty();
        }
        let distance = |group| match self.seen(name, group, false) {
            Seen::Own(_) => 0,
            Seen::Imported(_) => 1,
            Seen::Elsewhere(_) => 2,
            Seen::Nothing => 3,
        };
        let to_type = match is_prelude_type(name) {
            true => distance(Group::Types).min(1),
            false => distance(Group::Types),
        };
        to_type < distance(Group::Traits)
    }

    /// What hides the declarations with the name `name`.
    fn hidden_by(&self, name: &str, group: Group) -> Option<&'static str> {
        let (names, what) = match group {
            Group::Types => (&self.generics, "a type parameter"),
            Group::Traits | Group::Effects => return None,
            Group::Values => (&self.locals, "a variable"),
        };
        names.iter().any(|it| it == name).then_some(what)
    }

    /// The modules that `path` names in the current one, as for a call: the
    /// import that ends with this word, or the module with this full path.
    pub(crate) fn modules_named(&self, path: &str) -> Vec<String> {
        let imports = self.modules.imports.get(&self.current);
        let imports = || imports.into_iter().flatten();
        let tails = imports().filter(|it| it.rsplit('.').next() == Some(path));
        let tails: Vec<String> = tails.cloned().collect();
        let is_full_path = path == self.current || imports().any(|import| import == path);
        match tails.len() {
            1 => tails,
            _ if is_full_path => vec![path.to_string()],
            _ => tails,
        }
    }

    /// The name of its own for `name` of the module `path`, written at `span`.
    fn of_module(&mut self, path: &str, name: &str, group: Group, span: Span) -> Option<String> {
        let modules = self.modules_named(path);
        let declared = self.declarations.get(name).into_iter().flatten();
        let found: Vec<(String, Option<String>)> = declared
            .filter(|it| it.group == group && !it.is_function && modules.contains(&it.module))
            .map(|it| (it.module.clone(), it.renamed.clone()))
            .collect();
        let file = self.file_of(&self.current);
        let (module, own) = found.first()?.clone();
        if modules.len() > 1 {
            let declaring: Vec<_> = found.iter().map(|(module, _)| module).collect();
            let diagnostic = ambiguous_path(path, name, &modules, &declaring, file, span);
            self.diagnostics.push(diagnostic);
        }
        self.has_paths = true;
        if own.is_none() {
            match self.hidden_by(name, group) {
                // A type of `std` has no other name.
                Some(what) if is_std(&module) => self.diagnostics.push(ambiguous_name(
                    group.noun(),
                    name,
                    &[module],
                    Some(what),
                    file,
                    span,
                )),
                _ if is_std(&module) => {}
                _ => {
                    self.wanted.insert((module, name.to_string(), group));
                }
            }
        }
        Some(own.unwrap_or_else(|| name.to_string()))
    }

    /// The constant, unit struct or tuple struct that `base.name` names when
    /// `base` is the path of a module.
    fn value_of_module(&mut self, base: &ast::Expr, name: &str, span: Span) -> Option<String> {
        let path = dotted_path(base)?;
        let first = path.split('.').next().unwrap_or_default();
        if self.locals.iter().any(|local| local == first) {
            return None;
        }
        let modules = self.modules_named(&path);
        let found = self.declarations.get(name)?.iter();
        let found: Vec<_> = found.filter(|it| modules.contains(&it.module)).collect();
        if found.iter().any(|it| it.is_function) {
            return None;
        }
        let is_value = |it: &&&Declaration| it.group == Group::Values || self.has_constructor(it);
        let value = found.iter().find(is_value)?;
        let group = value.group;
        self.of_module(&path, name, group, span)
    }

    /// Whether `declaration` is a tuple struct or a unit struct, or an alias of one.
    fn has_constructor(&self, declaration: &Declaration) -> bool {
        let mut names = Vec::new();
        let mut open = vec![declaration];
        while let Some(next) = open.pop() {
            if next.is_positional {
                return true;
            }
            // An alias can stand for itself, which is an error of its own.
            if let Some(name) = next.alias_of.as_ref().filter(|it| !names.contains(it)) {
                names.push(name);
                open.extend(self.declarations.get(name).into_iter().flatten());
            }
        }
        false
    }

    fn is_accessible(&self, declaration: &Declaration) -> bool {
        let packages = self.modules.packages;
        match declaration.visibility {
            ast::Visibility::Public => true,
            ast::Visibility::Crate => {
                packages.get(&declaration.module) == packages.get(&self.current)
            }
            ast::Visibility::Private => false,
        }
    }

    /// The name of its own for `name`, written at `span`.
    fn renamed(&mut self, name: &str, group: Group, span: Span) -> Option<String> {
        if let Some((path, name)) = name.rsplit_once('.') {
            return self.of_module(path, name, group, span);
        }
        match self.meaning(name, group) {
            Meaning::AsWritten => None,
            Meaning::Renamed(new) => Some(new),
            Meaning::Ambiguous {
                first,
                modules,
                other,
            } => {
                let file = self.file_of(&self.current);
                let noun = group.noun();
                let diagnostic = ambiguous_name(noun, name, &modules, other, file, span);
                self.diagnostics.push(diagnostic);
                Some(first)
            }
        }
    }

    /// `path` with the name of the type or the trait in its first segment replaced:
    /// `Enum::Variant`, `Type::method` or `Trait::method`.
    fn path(&mut self, path: &mut String, span: Span) {
        let Some((owner, member)) = path.split_once("::") else {
            return;
        };
        if let Some(new) = self.renamed(owner, self.group_of_owner(owner), span) {
            *path = format!("{new}::{member}");
        }
    }

    /// Whether `owner` in `owner::member` is a trait. A type goes first.
    fn group_of_owner(&self, owner: &str) -> Group {
        let is_declared = |group| match owner.rsplit_once('.') {
            Some((path, name)) => {
                let modules = self.modules_named(path);
                let mut found = self.declarations.get(name).into_iter().flatten();
                found.any(|it| it.group == group && modules.contains(&it.module))
            }
            None => !matches!(self.seen(owner, group, false), Seen::Nothing),
        };
        if self.generics.iter().any(|it| it == owner) {
            return Group::Types;
        }
        match !is_declared(Group::Types) && is_declared(Group::Traits) {
            true => Group::Traits,
            false => Group::Types,
        }
    }

    /// `$as:Type`, the function that stands for a cast, with the names of the
    /// types in it replaced.
    fn cast(&mut self, function: &str, span: Span) -> String {
        let is_name = |c: char| c == '_' || c == '.' || c.is_alphanumeric();
        let mut rest = &function[ast::CAST_BUILTIN_PREFIX.len()..];
        let mut replaced = ast::CAST_BUILTIN_PREFIX.to_string();
        while let Some(first) = rest.chars().next() {
            let end = rest.find(|c| is_name(c) != is_name(first));
            let (part, after) = rest.split_at(end.unwrap_or(rest.len()));
            let new = match is_name(first) {
                true => self.renamed(part, Group::Types, span),
                false => None,
            };
            replaced.push_str(new.as_deref().unwrap_or(part));
            rest = after;
        }
        replaced
    }

    fn item(&mut self, item: &mut ast::Item) {
        match item {
            ast::Item::Function(func) => {
                // An alias or a constant has no visibility of its own.
                let is_function = decode_internal_type_alias(&func.name).is_none()
                    && decode_internal_const(&func.name).is_none();
                let callers = is_function.then(|| Callers {
                    visibility: func.visibility,
                    name: func.name.clone(),
                });
                self.function(func, callers);
            }
            ast::Item::Effect(def) => self.effect_declaration(def),
            ast::Item::Struct(def) => {
                self.with_generics(&mut def.generics, |names| {
                    for field in &mut def.fields {
                        let users = Callers {
                            visibility: least_visible(def.visibility, field.visibility),
                            name: format!("{}.{}", def.name, field.name),
                        };
                        names.type_for(&mut field.ty, Some(users));
                        if let Some(value) = &mut field.default_value {
                            names.expr(value);
                        }
                    }
                    // An invariant names the fields like variables.
                    let fields = def.fields.iter().map(|field| field.name.clone());
                    names.locals.extend(fields);
                    if let Some(invariant) = &mut def.invariant {
                        names.expr(invariant);
                    }
                    names.locals.clear();
                });
                self.declared(&mut def.name, Group::Types);
            }
            ast::Item::Enum(def) => {
                self.with_generics(&mut def.generics, |names| {
                    for variant in &mut def.variants {
                        let users = Callers {
                            visibility: def.visibility,
                            name: format!("{}::{}", def.name, variant.name),
                        };
                        if let Some(payload) = &mut variant.payload {
                            names.type_for(payload, Some(users));
                        }
                    }
                });
                self.declared(&mut def.name, Group::Types);
            }
            ast::Item::Trait(def) => {
                self.with_generics(&mut def.generics, |names| {
                    for supertrait in &mut def.supertraits {
                        let span = supertrait.span;
                        if let Some(new) = names.renamed(&supertrait.name, Group::Traits, span) {
                            supertrait.name = new;
                        }
                        supertrait.args.iter_mut().for_each(|arg| names.ty(arg));
                    }
                    names.associated_types(&mut def.types);
                    for method in &mut def.methods {
                        let callers = Callers {
                            visibility: def.visibility,
                            name: format!("{}.{}", def.name, method.name),
                        };
                        names.function(method, Some(callers));
                    }
                });
                self.declared(&mut def.name, Group::Traits);
            }
            ast::Item::Impl(def) => self.with_generics(&mut def.generics, |names| {
                let owner = def.trait_name.clone();
                let group = match def.is_inherent {
                    true => Group::Types,
                    false => Group::Traits,
                };
                if let Some(new) = names.renamed(&def.trait_name, group, def.span) {
                    def.trait_name = new;
                }
                match (&mut def.target, def.is_inherent) {
                    // The name above and the target are one written name.
                    (Some(target), true) => {
                        if let ast::TypeKind::Named { name, args } = &mut target.kind {
                            name.clone_from(&def.trait_name);
                            args.iter_mut().for_each(|arg| names.ty(arg));
                        }
                    }
                    (Some(target), false) => names.ty(target),
                    (None, _) => {}
                }
                def.trait_args.iter_mut().for_each(|arg| names.ty(arg));
                names.associated_types(&mut def.types);
                for method in &mut def.methods {
                    // A method of a trait has the effects of the trait.
                    let callers = def.is_inherent.then(|| Callers {
                        visibility: method.visibility,
                        name: format!("{owner}.{}", method.name),
                    });
                    names.function(method, callers);
                }
            }),
        }
    }

    /// The name of a declaration of the current module.
    fn declared(&self, name: &mut String, group: Group) {
        let found = self.declarations.get(name.as_str()).into_iter().flatten();
        let own = found
            .filter(|it| it.module == self.current && it.group == group)
            .find_map(|it| it.renamed.clone());
        if let Some(new) = own {
            *name = new;
        }
    }

    fn with_generics(&mut self, generics: &mut [ast::GenericParam], run: impl FnOnce(&mut Self)) {
        let before = self.generics.len();
        self.generics
            .extend(generics.iter().map(|generic| generic.name.clone()));
        for generic in generics {
            self.bounds(&mut generic.bounds, generic.span);
            for item in &mut generic.items {
                self.bounds(&mut item.bounds, item.span);
                for equal in &mut item.equal {
                    if let Some(new) = self.renamed(&equal.bound, Group::Traits, equal.span) {
                        equal.bound = new;
                    }
                }
                item.types_mut().for_each(|ty| self.ty(ty));
            }
        }
        run(self);
        self.generics.truncate(before);
    }

    fn bounds(&mut self, bounds: &mut [String], span: Span) {
        for bound in bounds {
            if let Some(new) = self.renamed(bound, Group::Traits, span) {
                *bound = new;
            }
        }
    }

    fn associated_types(&mut self, types: &mut [ast::AssociatedType<ast::TypeExpr>]) {
        for def in types {
            self.bounds(&mut def.bounds, def.span);
            def.ty.iter_mut().for_each(|ty| self.ty(ty));
        }
    }

    /// `callers` says who can call the function.
    fn function(&mut self, func: &mut ast::Function, callers: Option<Callers>) {
        self.enter_effect_variables(func);
        self.with_generics(&mut func.generics, |names| {
            for param in &mut func.params {
                names.type_for(&mut param.ty, callers.clone());
            }
            names.type_for(&mut func.ret_type, callers.clone());
            let params = func.params.iter().map(|param| param.name.clone());
            names.locals.extend(params);
            names.block(&mut func.body);
            // A postcondition names the result like a variable.
            names.locals.push("result".to_string());
            for clause in func.requires.iter_mut().chain(&mut func.ensures) {
                names.expr(clause);
            }
            names.locals.clear();
        });
        self.effect_clauses(func, callers);
        self.effect_variables.clear();
        if let Some(name) = decode_internal_type_alias(&func.name) {
            let mut name = name.to_string();
            self.declared(&mut name, Group::Types);
            func.name = encode_internal_type_alias(&name);
        } else if let Some(name) = decode_internal_const(&func.name) {
            let mut name = name.to_string();
            self.declared(&mut name, Group::Values);
            func.name = encode_internal_const(&name);
        }
    }

    fn ty(&mut self, ty: &mut ast::TypeExpr) {
        if ast::associated_type(ty).is_some() {
            return self.owner_of_associated_type(ty);
        }
        match &mut ty.kind {
            ast::TypeKind::Named { name, args } => {
                // `&T` is a reference also where a program has a type `Ref`. It
                // ends with its argument, and `Ref[T]` with a bracket.
                let is_reference = matches!(name.as_str(), "Ref" | "RefMut")
                    && matches!(&args[..], [target] if target.span.end == ty.span.end);
                args.iter_mut().for_each(|arg| self.ty(arg));
                if is_reference {
                    return;
                }
                if let Some(new) = self.renamed(name, Group::Types, ty.span) {
                    *name = new;
                }
            }
            ast::TypeKind::DynTrait { trait_name } => {
                if let Some(new) = self.renamed(trait_name, Group::Traits, ty.span) {
                    *trait_name = new;
                }
            }
            ast::TypeKind::WithEffects { result, effects } => {
                self.ty(result);
                self.effects_of_type(effects);
                if effects.is_empty() {
                    ty.kind = result.kind.clone();
                }
            }
            ast::TypeKind::Unit | ast::TypeKind::Hole => {}
        }
    }

    /// `Stack[Int]` in `Stack[Int]::Item`, or the trait `Left[T]` in `Left[T]::Item`.
    fn owner_of_associated_type(&mut self, ty: &mut ast::TypeExpr) {
        let ast::TypeKind::Named { args, .. } = &mut ty.kind else {
            return;
        };
        for owner in args {
            let is_type = match &owner.kind {
                ast::TypeKind::Named { name, .. } => self.group_of_owner(name) == Group::Types,
                _ => true,
            };
            match &mut owner.kind {
                ast::TypeKind::Named { name, args } if !is_type => {
                    args.iter_mut().for_each(|arg| self.ty(arg));
                    if let Some(new) = self.renamed(name, Group::Traits, owner.span) {
                        *name = new;
                    }
                }
                _ => self.ty(owner),
            }
        }
    }

    /// Like [`Names::ty`], for a type that `users` can name too.
    fn type_for(&mut self, ty: &mut ast::TypeExpr, users: Option<Callers>) {
        self.type_users = users;
        self.ty(ty);
        self.type_users = None;
    }

    fn block(&mut self, block: &mut ast::Block) {
        let scope = self.locals.len();
        for stmt in &mut block.stmts {
            match stmt {
                ast::Stmt::Let {
                    name,
                    ty,
                    pattern,
                    expr,
                    span,
                    ..
                } => {
                    self.struct_let(name, *span, true);
                    if let Some(pattern) = pattern {
                        // The temporaries report the names of the structs.
                        let (reported, locals) = (self.diagnostics.len(), self.locals.len());
                        self.pattern(pattern);
                        self.diagnostics.truncate(reported);
                        self.locals.truncate(locals);
                    }
                    if let Some(written) = ty {
                        let reported = self.diagnostics.len();
                        self.ty(written);
                        if self.diagnostics.len() > reported {
                            // The value has the type that was meant.
                            *ty = None;
                        }
                    }
                    self.expr(expr);
                    self.locals.push(name.clone());
                }
                ast::Stmt::Assign { path, expr, .. } => {
                    for projection in path {
                        if let ast::PlaceProjection::Index { index, .. } = projection {
                            self.expr(index);
                        }
                    }
                    self.expr(expr);
                }
                ast::Stmt::Return { expr, .. } => {
                    if let Some(expr) = expr {
                        self.expr(expr);
                    }
                }
                ast::Stmt::Expr { expr, .. } | ast::Stmt::Assert { expr, .. } => self.expr(expr),
            }
        }
        if let Some(tail) = &mut block.tail {
            self.expr(tail);
        }
        self.locals.truncate(scope);
    }

    /// `let Id { n } = value;` binds the value to a name that ends with the name
    /// of the struct. An ambiguous name is reported at the binding only.
    fn struct_let(&mut self, binding: &mut String, span: Span, is_binding: bool) {
        let Some(rest) = binding.strip_prefix(crate::parser::STRUCT_LET_TMP_PREFIX) else {
            return;
        };
        let Some((id, name)) = rest.split_once("__") else {
            return;
        };
        let reported = self.diagnostics.len();
        if let Some(new) = self.renamed(name, Group::Types, span) {
            *binding = format!("{}{id}__{new}", crate::parser::STRUCT_LET_TMP_PREFIX);
        }
        if !is_binding {
            self.diagnostics.truncate(reported);
        }
    }

    fn expr(&mut self, expr: &mut ast::Expr) {
        use ast::ExprKind::*;
        let span = expr.span;
        match &mut expr.kind {
            Int(..) | Float(..) | Bool(_) | Char(_) | String(_) | Unit | Continue { .. } => {}
            Var(name) if name.starts_with(ast::CAST_BUILTIN_PREFIX) => {
                *name = self.cast(name, span);
            }
            Var(name) => {
                self.path(name, span);
                self.struct_let(name, span, false);
                if let Some(new) = self.renamed(name, Group::Values, span) {
                    *name = new;
                }
            }
            TemplateLiteral { args, .. } => args.iter_mut().for_each(|arg| self.expr(arg)),
            Call {
                callee,
                args,
                type_args,
                ..
            } => {
                self.expr(callee);
                type_args.iter_mut().for_each(|arg| self.ty(arg));
                args.iter_mut().for_each(|arg| self.expr(arg));
            }
            Closure {
                params,
                ret_type,
                body,
            } => {
                for ty in params.iter_mut().flat_map(|param| &mut param.ty) {
                    self.ty(ty);
                }
                if let Some(ty) = ret_type {
                    self.ty(ty);
                }
                let scope = self.locals.len();
                let names = params.iter().map(|param| param.name.clone());
                self.locals.extend(names);
                self.block(body);
                self.locals.truncate(scope);
            }
            If {
                cond,
                then_block,
                else_block,
            } => {
                self.expr(cond);
                self.block(then_block);
                self.block(else_block);
            }
            While { cond, body, .. } => {
                self.expr(cond);
                self.block(body);
            }
            Loop { body, .. } => self.block(body),
            Break { expr, .. } | Return { expr } => {
                if let Some(expr) = expr {
                    self.expr(expr);
                }
            }
            Match { expr, arms } => {
                self.expr(expr);
                for arm in arms {
                    let scope = self.locals.len();
                    self.pattern(&mut arm.pattern);
                    if let Some(guard) = &mut arm.guard {
                        self.expr(guard);
                    }
                    self.expr(&mut arm.body);
                    self.locals.truncate(scope);
                }
            }
            Binary { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            Unary { expr, .. } | Borrow { expr, .. } | Await { expr } | Try { expr } => {
                self.expr(expr);
            }
            UnsafeBlock { block } | Block { block } => self.block(block),
            StructInit { name, fields } => {
                self.struct_name(name, span);
                for (_, value, _) in fields {
                    self.expr(value);
                }
            }
            FieldAccess { base, field } => match self.value_of_module(base, field, span) {
                Some(name) => expr.kind = Var(name),
                None => self.expr(base),
            },
        }
    }

    /// The name in `Id { .. }` or `Enum::Variant { .. }`.
    fn struct_name(&mut self, name: &mut String, span: Span) {
        if name.contains("::") {
            self.path(name, span);
        } else if let Some(new) = self.renamed(name, Group::Types, span) {
            *name = new;
        }
    }

    /// The constant that `name` means in a pattern. A variable has no meaning there, so
    /// it hides no constant.
    fn constant_in_pattern(&mut self, name: &str, span: Span) -> Option<String> {
        let is_variant = self.variants.contains(name);
        let locals = std::mem::take(&mut self.locals);
        let is_clear = !matches!(self.meaning(name, Group::Values), Meaning::Ambiguous { .. });
        // A name that is also one of a variant can mean the variant, which the checker
        // knows by the type of the matched value.
        let found = match is_clear || !is_variant {
            true => self.renamed(name, Group::Values, span),
            false => None,
        };
        self.locals = locals;
        found
    }

    fn pattern(&mut self, pattern: &mut ast::Pattern) {
        use ast::PatternKind::*;
        let span = pattern.span;
        match &mut pattern.kind {
            Wildcard | Int(..) | Bool(_) | Char(_) | String(_) | Unit | Float(_) => {}
            Range { start, end, .. } => {
                for bound in start.iter_mut().chain(end) {
                    let ast::RangeBound::Const { name, span } = bound else {
                        continue;
                    };
                    if name.contains("::") {
                        self.path(name, *span);
                    } else if let Some(new) = self.constant_in_pattern(name, *span) {
                        *name = new;
                    }
                }
            }
            Var(name) => self.locals.push(name.clone()),
            Or { patterns } => patterns.iter_mut().for_each(|it| self.pattern(it)),
            Variant { name, args } => {
                if name.contains("::") {
                    self.path(name, span);
                } else if let Some(new) = (args.is_empty())
                    .then(|| self.constant_in_pattern(name, span))
                    .flatten()
                {
                    *name = new;
                } else if name.contains('.') {
                    self.struct_name(name, span);
                }
                args.iter_mut().for_each(|arg| self.pattern(arg));
            }
            Struct { name, fields, .. } => {
                // `Move { x }` can also be a variant of the matched enum.
                let is_variant = self.payloads.values().any(|(_, variant)| variant == name);
                let meaning = self.meaning(name, Group::Types);
                if !(is_variant && matches!(meaning, Meaning::Ambiguous { .. })) {
                    self.struct_name(name, span);
                }
                for field in fields {
                    self.pattern(&mut field.pattern);
                }
            }
            Binding { name, pattern } => {
                self.locals.push(name.clone());
                self.pattern(pattern);
            }
        }
    }
}

/// `enum Option[T] { None, Some(T) }` and `enum Result[T, E] { Ok(T), Err(E) }`:
/// the types of the language, declared again.
fn is_built_in_enum(def: &ast::EnumDef) -> bool {
    let expected: &[(&str, Option<usize>)] = match def.name.as_str() {
        "Option" => &[("None", None), ("Some", Some(0))],
        "Result" => &[("Err", Some(1)), ("Ok", Some(0))],
        _ => return false,
    };
    let mut variants: Vec<(&str, Option<usize>)> = Vec::new();
    for variant in &def.variants {
        let parameter = match &variant.payload {
            None => None,
            Some(ty) => {
                let ast::TypeKind::Named { name, args } = &ty.kind else {
                    return false;
                };
                let position = def.generics.iter().position(|it| it.name == *name);
                match position {
                    Some(position) if args.is_empty() => Some(position),
                    _ => return false,
                }
            }
        };
        variants.push((variant.name.as_str(), parameter));
    }
    variants.sort_unstable();
    let parameters = expected.iter().filter(|(_, it)| it.is_some()).count();
    variants == expected && def.generics.len() == parameters
}

/// `a.util` for the expression that a module path is parsed as.
pub(crate) fn dotted_path(expr: &ast::Expr) -> Option<String> {
    match &expr.kind {
        ast::ExprKind::Var(name) if !name.contains("::") => Some(name.clone()),
        ast::ExprKind::FieldAccess { base, field } => {
            Some(format!("{}.{field}", dotted_path(base)?))
        }
        _ => None,
    }
}

/// `E2104` for a type, trait or constant name that several of the modules a
/// module sees declare, or a module and `other`.
pub fn ambiguous_name(
    kind: &str,
    name: &str,
    modules: &[String],
    other: Option<&str>,
    file: &str,
    span: Span,
) -> Diagnostic {
    let mut places: Vec<_> = (modules.iter())
        .map(|it| format!("module '{it}'"))
        .collect();
    places.extend(other.map(str::to_string));
    let message = format!(
        "{kind} name '{name}' is ambiguous: {} declare it",
        joined(&places, "and")
    );
    let help = match other.and_then(|other| other.strip_prefix("a ")) {
        Some(other) => format!("give the {other} another name"),
        None => {
            let paths: Vec<_> = (modules.iter())
                .map(|it| format!("`{it}.{name}`"))
                .collect();
            format!("write {}", joined(&paths, "or"))
        }
    };
    Diagnostic::error("E2104", message, file, span).with_help(help)
}

/// `E2104` for `util.Id` when several imports end with `util`. `declaring` are
/// the ones with an `Id`.
fn ambiguous_path(
    path: &str,
    name: &str,
    modules: &[String],
    declaring: &[&String],
    file: &str,
    span: Span,
) -> Diagnostic {
    let quoted: Vec<_> = modules.iter().map(|it| format!("'{it}'")).collect();
    let quantifier = if modules.len() == 2 { "both" } else { "all" };
    let message = format!(
        "ambiguous module alias '{path}': imports {} {quantifier} end in '{path}'",
        joined(&quoted, "and")
    );
    let paths: Vec<_> = (declaring.iter())
        .map(|it| format!("`{it}.{name}`"))
        .collect();
    let help = format!("write the full module path: {}", joined(&paths, "or"));
    Diagnostic::error("E2104", message, file, span).with_help(help)
}

/// `a`, `b` and `c` as a list in a sentence.
fn joined(parts: &[String], word: &str) -> String {
    match parts.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} {word} {last}", rest.join(", ")),
        _ => parts.concat(),
    }
}
