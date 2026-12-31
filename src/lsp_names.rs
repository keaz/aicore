//! What a name in a source file stands for, for hover, "go to definition", "find all
//! references", the help for arguments and rename in the language server.
//!
//! Two modules can each declare a type, a function or a method with the same
//! name, and a variable can have the name of a field. So the text of a name does
//! not say which declaration it means. This module asks the compiled program:
//! the rule of [`crate::type_names`] finds types, traits, constants and
//! functions, and the type checker knows which method a call reaches and which
//! struct a field belongs to.
//!
//! A name that the program leaves open, for example because of an error next to
//! it, has the meaning [`Meaning::Unclear`]. [`Names::rename`] gives no edits as
//! soon as such a name could mean the renamed declaration.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{
    self, decode_internal_const, decode_internal_type_alias, struct_variant_payload_name,
};
use crate::diagnostics::Diagnostic;
use crate::driver::{run_frontend_with_sources, FrontendOptions, FrontendOutput};
use crate::effects::KNOWN_EFFECTS;
use crate::ir;
use crate::lexer::{lex, tokens_in_template, TokenKind};
use crate::machine_paths::canonical_machine_path_buf;
use crate::ownership;
use crate::package_loader::{resolve_entry_path, Sources, ON_DISK};
use crate::parameter_modes::MAX_PROGRAMS;
use crate::parser::{self, STRUCT_LET_TMP_PREFIX};
use crate::project_root::{find_project_root, project_dir};
use crate::span::Span;
use crate::type_names::{self, Group};
use std::rc::Rc;

/// The first letter of a name in a file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub file: PathBuf,
    pub start: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A struct, an enum, an alias, a trait, a function, a constant or an effect.
    Item,
    Variant,
    Field,
    Method,
    /// `type Item` of a trait or of an `impl`.
    AssociatedType,
    Parameter,
    /// A variable or a type parameter. Nothing outside of the item sees it.
    Local,
}

/// The names that can stand for each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unclear {
    /// `x.name`, `Type::name`.
    Member,
    /// A name without anything in front.
    Plain,
    /// `name:` of a field or of an argument.
    Label,
    Any,
}

impl Unclear {
    fn can_be(self, kind: Kind) -> bool {
        match self {
            Unclear::Member => matches!(
                kind,
                Kind::Field | Kind::Method | Kind::Variant | Kind::AssociatedType
            ),
            Unclear::Plain => matches!(kind, Kind::Item | Kind::Variant | Kind::Local),
            Unclear::Label => matches!(kind, Kind::Field | Kind::Parameter),
            Unclear::Any => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Meaning {
    Declared {
        /// The method of the trait for a method that implements one, so that all
        /// methods that have to keep one name have one place.
        place: Place,
        /// The declaration itself.
        shown: Place,
        kind: Kind,
    },
    /// `P { x }` in a pattern: the field and the new variable in one word.
    FieldAndLocal {
        field: Place,
        local: Place,
    },
    /// A part of the name of a module, with the file of the module when the program
    /// has it.
    Module(Option<PathBuf>),
    /// A name that no declaration of the program gives.
    Fixed(&'static str),
    Unclear(Unclear),
}

impl Meaning {
    fn new(place: Place, kind: Kind) -> Self {
        Meaning::Declared {
            shown: place.clone(),
            place,
            kind,
        }
    }
}

const NOT_KNOWN: Meaning = Meaning::Unclear(Unclear::Any);

/// Whether `word` ends before and after `start..start + word.len()`.
fn has_word_at(text: &str, start: usize, word: &str) -> bool {
    let is_part = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    let end = start + word.len();
    text.get(start..end) == Some(word)
        && !(start > 0 && is_part(&text.as_bytes()[start - 1]))
        && !text.as_bytes().get(end).is_some_and(is_part)
}

/// The source of a file with the places of one word in its code.
struct Source {
    text: String,
    word: String,
    /// Where the word is a name, in order.
    words: Vec<usize>,
    /// The module of each `module` and `import` line.
    modules: Vec<(Span, String)>,
    attributes: Vec<Span>,
}

impl Source {
    fn new(text: &str, word: &str) -> Self {
        let (tokens, _) = lex(text, "");
        let mut words = Vec::new();
        let mut modules = Vec::new();
        let mut attributes = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            let until = |end: TokenKind| {
                let end = tokens[index..].iter().find(|token| token.kind == end);
                Span::new(token.span.start, end.map_or(text.len(), |it| it.span.end))
            };
            match &token.kind {
                TokenKind::Ident(name) if name == word => words.push(token.span.start),
                TokenKind::Template(_) => {
                    let names = tokens_in_template(text, token).into_iter();
                    let names = names.filter(
                        |token| matches!(&token.kind, TokenKind::Ident(name) if name == word),
                    );
                    words.extend(names.map(|token| token.span.start));
                }
                TokenKind::KwModule | TokenKind::KwImport => {
                    let line = until(TokenKind::Semi);
                    let tokens = tokens[index..].iter();
                    let tokens = tokens.take_while(|token| token.span.start < line.end);
                    let names = tokens.filter_map(|token| match &token.kind {
                        TokenKind::Ident(name) => Some(name.as_str()),
                        _ => None,
                    });
                    modules.push((line, names.collect::<Vec<_>>().join(".")));
                }
                TokenKind::Hash => attributes.push(until(TokenKind::RBracket)),
                _ => {}
            }
        }
        Self {
            text: text.to_string(),
            word: word.to_string(),
            words,
            modules,
            attributes,
        }
    }

    /// The first place of the word in `from..to`.
    fn find(&self, from: usize, to: usize) -> Option<usize> {
        let first = self.words.partition_point(|start| *start < from);
        self.words.get(first).copied().filter(|start| *start < to)
    }

    fn is_word(&self, start: usize) -> bool {
        self.words.binary_search(&start).is_ok()
    }

    /// The text before `start` without the space at its end.
    fn before(&self, start: usize) -> &str {
        self.text[..start].trim_end()
    }

    /// Where `name:` starts when it stands directly before `start`.
    fn label_before(&self, start: usize) -> Option<usize> {
        let before = self.before(start).strip_suffix(':')?;
        if before.ends_with(':') {
            return None;
        }
        let before = before.trim_end();
        let label = before.len().checked_sub(self.word.len())?;
        self.is_word(label).then_some(label)
    }

    /// The segments of the path at `start` with their places, as far as the file
    /// has the names of `path` there.
    fn path<'p>(&self, start: usize, path: &'p str) -> Vec<(&'p str, usize)> {
        let mut segments = Vec::new();
        let mut at = start;
        for name in path.split(['.', ':']).filter(|name| !name.is_empty()) {
            let rest = &self.text[at.min(self.text.len())..];
            let skipped =
                rest.trim_start_matches(|c: char| c.is_whitespace() || c == '.' || c == ':');
            at += rest.len() - skipped.len();
            if !has_word_at(&self.text, at, name) {
                return Vec::new();
            }
            segments.push((name, at));
            at += name.len();
        }
        segments
    }
}

/// A function of the program: an item, or a method of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FunctionAt {
    pub(crate) item: usize,
    pub(crate) method: Option<usize>,
}

type Node = (usize, usize, usize);

/// What the type checker found out about the expressions of a program.
#[derive(Default)]
struct Checked {
    functions: BTreeMap<ir::SymbolId, FunctionAt>,
    /// The functions that a call at this place can reach.
    calls: BTreeMap<Node, BTreeSet<FunctionAt>>,
    /// The types of the expression at this place. The code that the compiler adds
    /// can have the place of written code.
    types: BTreeMap<Node, BTreeSet<String>>,
    /// The types of the variables of an item, by name.
    variables: BTreeMap<(usize, String), BTreeSet<String>>,
    structs: BTreeMap<String, usize>,
    enums: BTreeMap<String, usize>,
}

/// Where the functions that a call can name are written. `modules` has the module
/// or the file of each item. A method that an `impl` leaves out is written in the
/// trait.
pub(crate) fn written_functions<M: Ord>(
    front: &FrontendOutput,
    modules: &[M],
) -> BTreeMap<ir::SymbolId, FunctionAt> {
    let mut written = BTreeMap::new();
    for (item, found) in front.ast.items.iter().enumerate() {
        let is_item = matches!(found, ast::Item::Function(_));
        for (method, func) in found.functions().iter().enumerate() {
            let method = (!is_item).then_some(method);
            let key = (&modules[item], func.span.start, func.name.as_str());
            written.entry(key).or_insert(FunctionAt { item, method });
        }
    }
    let default_body = |trait_name: &str, name: &str| {
        let mut items = front.ir.items.iter();
        let item = items
            .position(|it| matches!(it, ir::Item::Trait(def) if def.name == trait_name))
            .filter(|item| *item < front.ast.items.len())?;
        let methods = front.ast.items[item].functions();
        let method = Some(methods.iter().position(|it| it.name == name)?);
        Some(FunctionAt { item, method })
    };
    let mut functions = BTreeMap::new();
    for (index, item) in front.ir.items.iter().enumerate() {
        for func in item.functions() {
            let name = func.name.rsplit("::").next().unwrap_or(&func.name);
            let at = match (func.default_method, item) {
                (ir::DefaultMethod::Inherited, ir::Item::Impl(def)) => {
                    default_body(&def.trait_name, name)
                }
                (ir::DefaultMethod::Body | ir::DefaultMethod::Contract, _) => {
                    trait_of_body(func).and_then(|trait_name| default_body(trait_name, name))
                }
                _ => modules
                    .get(index)
                    .and_then(|module| written.get(&(module, func.span.start, name)).copied()),
            };
            functions.extend(at.map(|at| (func.symbol, at)));
        }
    }
    functions
}

/// The trait of a function with a default body or a contract. It is the last bound of
/// the first type parameter.
fn trait_of_body(func: &ir::Function) -> Option<&str> {
    func.generics.first()?.bounds.last().map(String::as_str)
}

/// The item of the source with the code of `func`, which is in the item `index` of
/// the IR. The code that the compiler adds has none.
pub(crate) fn item_with_code_of(
    front: &FrontendOutput,
    functions: &BTreeMap<ir::SymbolId, FunctionAt>,
    index: usize,
    func: &ir::Function,
) -> Option<usize> {
    match func.default_method {
        ir::DefaultMethod::Body | ir::DefaultMethod::Contract => {
            functions.get(&func.symbol).map(|at| at.item)
        }
        ir::DefaultMethod::Inherited => None,
        _ => Some(index).filter(|index| *index < front.ast.items.len()),
    }
}

impl Checked {
    fn collect(front: &FrontendOutput, modules: &[PathBuf]) -> Self {
        let mut checked = Checked {
            functions: written_functions(front, modules),
            ..Checked::default()
        };
        let types = |id: ir::TypeId| {
            let found = front.ir.types.iter().find(|it| it.id == id);
            found.map(|it| it.repr.clone())
        };
        for (item, found) in front.ir.items.iter().enumerate() {
            match found {
                ir::Item::Struct(def) => {
                    checked.structs.insert(def.name.clone(), item);
                }
                ir::Item::Enum(def) => {
                    checked.enums.insert(def.name.clone(), item);
                }
                _ => {}
            }
        }
        for (item, found) in front.ir.items.iter().enumerate() {
            for func in found.functions() {
                let Some(item) = item_with_code_of(front, &checked.functions, item, func) else {
                    continue;
                };
                for param in &func.params {
                    checked.add_variable(item, &type_names::written(&param.name), types(param.ty));
                }
                let contracts = front.ir.own_clauses(func);
                contracts.for_each(|expr| checked.add(front, item, expr));
                ownership::visit_block(&func.body, &mut |expr| {
                    checked.add_node(front, item, expr);
                });
            }
            if let ir::Item::Struct(def) = found {
                let defaults = def.fields.iter().flat_map(|field| &field.default_value);
                let exprs = defaults.chain(&def.invariant);
                exprs.for_each(|expr| checked.add(front, item, expr));
            }
        }
        checked
    }

    fn add_variable(&mut self, item: usize, name: &str, ty: Option<String>) {
        let types = self.variables.entry((item, name.to_string()));
        types.or_default().extend(ty);
    }

    fn add(&mut self, front: &FrontendOutput, item: usize, expr: &ir::Expr) {
        ownership::visit_expr(expr, &mut |expr| self.add_node(front, item, expr));
    }

    fn add_node(&mut self, front: &FrontendOutput, item: usize, expr: &ir::Expr) {
        // The checker makes code for `x?` and `v[i]`. It has the place of the
        // expression, and only its outermost node has the type of the expression.
        if expr.node.is_synthetic() {
            return;
        }
        let node = (item, expr.span.start, expr.span.end);
        let ty = front.typecheck.expr_types.get(&expr.node);
        if let ir::ExprKind::Var(name) = &expr.kind {
            self.add_variable(item, name, ty.cloned());
        }
        if let Some(ty) = ty {
            self.types.entry(node).or_default().insert(ty.clone());
        }
        if let ir::ExprKind::Call { symbol, .. } = &expr.kind {
            let symbol = symbol.or_else(|| front.typecheck.call_symbols.get(&expr.node).copied());
            let function = symbol.and_then(|symbol| self.functions.get(&symbol));
            if let Some(function) = function.copied() {
                self.calls.entry(node).or_default().insert(function);
            }
        }
    }
}

/// Whether the compiler knows a type by `name` without a declaration.
fn is_builtin_type(name: &str) -> bool {
    name == "Self"
        || type_names::is_language_type(name)
        || type_names::known_types().any(|it| it == name)
}

/// The struct in `Ref[Box[Name[T]]]`, from the outside to the inside.
fn heads(ty: &str) -> impl Iterator<Item = &str> {
    let mut rest = Some(ty);
    std::iter::from_fn(move || {
        let ty = rest.take()?;
        let (head, args) = ty.split_once('[').unwrap_or((ty, ""));
        if matches!(head, "Ref" | "RefMut" | "Box") {
            rest = args.strip_suffix(']');
        }
        Some(head)
    })
}

/// A compiled program with the file of each of its items.
struct Program {
    front: Rc<FrontendOutput>,
    /// The file of each item.
    files_of_items: Vec<PathBuf>,
    files: BTreeMap<String, PathBuf>,
    entry_file: PathBuf,
}

fn files_of_modules(front: &FrontendOutput) -> BTreeMap<String, PathBuf> {
    let files = front.module_files.iter();
    files
        .map(|(module, file)| (module.clone(), canonical_machine_path_buf(Path::new(file))))
        .collect()
}

/// The real path of the file that has each item of the program.
pub(crate) fn files_of_items(front: &FrontendOutput) -> Vec<PathBuf> {
    let files = files_of_modules(front);
    let entry_file = canonical_machine_path_buf(Path::new(&front.file));
    (0..front.ast.items.len())
        .map(|index| {
            let module = front.item_modules.get(index).and_then(Option::as_ref);
            let module = module.or(front.ast.module.as_ref().map(|it| &it.path));
            let file = module.and_then(|module| files.get(&module.join(".")));
            file.unwrap_or(&entry_file).clone()
        })
        .collect()
}

impl Program {
    fn load(entry: &Path, sources: &Sources) -> Option<Self> {
        let front = run_frontend_with_sources(entry, FrontendOptions::default(), sources).ok()?;
        Some(Self::of(front))
    }

    fn of(front: FrontendOutput) -> Self {
        Self::shared(Rc::new(front))
    }

    fn shared(front: Rc<FrontendOutput>) -> Self {
        let entry_file = canonical_machine_path_buf(Path::new(&front.file));
        let files = files_of_modules(&front);
        let files_of_items = files_of_items(&front);
        Self {
            front,
            files_of_items,
            files,
            entry_file,
        }
    }

    fn has_file(&self, file: &Path) -> bool {
        self.entry_file == file || self.files.values().any(|it| it == file)
    }

    fn modules(&self) -> type_names::Modules<'_> {
        type_names::Modules {
            of_items: &self.front.item_modules,
            imports: &self.front.resolution.module_imports,
            packages: &self.front.resolution.module_packages,
            files: &self.front.module_files,
            entry_file: &self.front.file,
        }
    }
}

struct Variable {
    name: String,
    /// `None` for a name that is not the searched word.
    meaning: Option<Meaning>,
}

struct TypeParameter {
    variable: Variable,
    bounds: Vec<String>,
}

/// Finds the meaning of one word in the items of a file.
struct Walk<'a> {
    program: &'a Program,
    names: type_names::Names<'a>,
    checked: &'a Checked,
    texts: &'a mut Texts,
    source: &'a Source,
    file: &'a Path,
    /// The new name for the word, for a rename.
    new: Option<&'a str>,
    item: usize,
    generics: Vec<TypeParameter>,
    /// The ones of the function: `E` of `[effect E]`.
    effect_variables: Vec<Variable>,
    /// The type that `Self` is in an `impl`.
    self_type: Option<&'a str>,
    locals: Vec<Variable>,
    /// The types of the values that the `let` statements of an item give to a name.
    lets: BTreeMap<(usize, String), BTreeSet<String>>,
    /// The last binding of the word in a pattern.
    bound: Option<Meaning>,
    found: BTreeMap<usize, Meaning>,
    /// Where the new name is a variable or a type parameter.
    taken: BTreeSet<usize>,
}

impl<'a> Walk<'a> {
    fn items(&self) -> &'a [ast::Item] {
        &self.program.front.ast.items
    }

    fn is(&self, name: &str) -> bool {
        name == self.source.word
    }

    fn here(&self, start: usize) -> Place {
        Place {
            file: self.file.to_path_buf(),
            start,
        }
    }

    fn claim(&mut self, start: Option<usize>, meaning: Meaning) {
        let Some(start) = start.filter(|start| self.source.is_word(*start)) else {
            return;
        };
        let is_new = |it: &Variable| Some(it.name.as_str()) == self.new;
        let generics = self.generics.iter().map(|it| &it.variable);
        let generics = generics.chain(&self.effect_variables);
        if self.locals.iter().chain(generics).any(is_new) {
            self.taken.insert(start);
        }
        match self.found.get(&start) {
            Some(Meaning::Unclear(_)) | None => {
                self.found.insert(start, meaning);
            }
            Some(known) if *known == meaning || matches!(meaning, Meaning::Unclear(_)) => {}
            Some(_) => {
                self.found.insert(start, NOT_KNOWN);
            }
        }
    }

    // Declarations.

    /// The place of `name` in the declaration at `span` of the item `item`.
    fn place_in(
        &mut self,
        item: usize,
        attrs: &[ast::Attribute],
        span: Span,
        name: &str,
    ) -> Option<Place> {
        let file = self.program.files_of_items.get(item)?;
        let from = attrs.iter().map(|attr| attr.span.end).max();
        let from = from.map_or(span.start, |end| end.max(span.start));
        let source = self.texts.source(file, &self.source.word)?;
        let text = source.text.get(from..)?;
        let mut starts = text.match_indices(name).map(|(at, _)| from + at);
        let start = starts.find(|start| has_word_at(&source.text, *start, name))?;
        Some(Place {
            file: file.clone(),
            start,
        })
    }

    fn item_place(&mut self, item: usize) -> Option<Place> {
        let program = self.program;
        let (attrs, span) = match &program.front.ast.items[item] {
            ast::Item::Function(def) => (&def.attrs, def.span),
            ast::Item::Struct(def) if def.shape.is_one_value() => {
                // The name can be `newtype` too.
                let from = def.span.start + def.shape.keyword().len();
                let after_keyword = Span::new(from, def.span.end);
                return self.place_in(item, &def.attrs, after_keyword, &self.source.word);
            }
            ast::Item::Struct(def) => (&def.attrs, def.span),
            ast::Item::Enum(def) => (&def.attrs, def.span),
            ast::Item::Trait(def) => (&def.attrs, def.span),
            ast::Item::Effect(def) => {
                // The name can be `effect` too.
                let after_keyword = Span::new(def.span.start + "effect".len(), def.span.end);
                return self.place_in(item, &[], after_keyword, &self.source.word);
            }
            ast::Item::Impl(_) => return None,
        };
        self.place_in(item, attrs, span, &self.source.word)
    }

    fn item_meaning(&mut self, item: usize) -> Meaning {
        match self.item_place(item) {
            Some(place) => Meaning::new(place, Kind::Item),
            None => NOT_KNOWN,
        }
    }

    fn function(&self, at: FunctionAt) -> &'a ast::Function {
        &self.program.front.ast.items[at.item].functions()[at.method.unwrap_or(0)]
    }

    /// The method of the trait that the method `at` implements.
    fn trait_method(&mut self, at: FunctionAt) -> Option<FunctionAt> {
        let program = self.program;
        let ast::Item::Impl(def) = &program.front.ast.items[at.item] else {
            return None;
        };
        if def.is_inherent {
            return None;
        }
        let traits = self.find_from(at.item, &def.trait_name, Group::Traits);
        let [item] = traits[..] else {
            return None;
        };
        let name = &def.methods[at.method?].name;
        let methods = program.front.ast.items[item].functions();
        let method = methods.iter().position(|it| it.name == *name)?;
        Some(FunctionAt {
            item,
            method: Some(method),
        })
    }

    fn function_meaning(&mut self, at: FunctionAt) -> Meaning {
        let func = self.function(at);
        let Some(shown) = self.place_in(at.item, &func.attrs, func.span, &func.name) else {
            return NOT_KNOWN;
        };
        if at.method.is_none() {
            return Meaning::new(shown, Kind::Item);
        }
        let place = match self.trait_method(at) {
            Some(method) => {
                let func = self.function(method);
                self.place_in(method.item, &func.attrs, func.span, &func.name)
            }
            None => Some(shown.clone()),
        };
        match place {
            Some(place) => Meaning::Declared {
                place,
                shown,
                kind: Kind::Method,
            },
            None => NOT_KNOWN,
        }
    }

    /// The associated type with the name of the word in the trait or `impl` `item`.
    fn associated_type_meaning(&mut self, item: usize) -> Option<Meaning> {
        let program = self.program;
        let (def, trait_name) = match &program.front.ast.items[item] {
            ast::Item::Trait(def) => (&def.types, None),
            ast::Item::Impl(def) => (&def.types, Some(&def.trait_name)),
            _ => return None,
        };
        let def = def.iter().find(|it| self.is(&it.name))?;
        let shown = self.place_in(item, &[], def.span, &def.name)?;
        let place = match trait_name {
            Some(name) => match self.find_from(item, name, Group::Traits)[..] {
                [of] => match self.associated_type_meaning(of)? {
                    Meaning::Declared { place, .. } => place,
                    _ => return None,
                },
                _ => return None,
            },
            None => shown.clone(),
        };
        Some(Meaning::Declared {
            place,
            shown,
            kind: Kind::AssociatedType,
        })
    }

    fn field_meaning(&mut self, item: usize) -> Option<Meaning> {
        let program = self.program;
        let ast::Item::Struct(def) = &program.front.ast.items[item] else {
            return None;
        };
        let field = def.fields.iter().find(|field| self.is(&field.name))?;
        let place = self.place_in(item, &field.attrs, field.span, &field.name)?;
        Some(Meaning::new(place, Kind::Field))
    }

    fn variant_meaning(&mut self, item: usize) -> Option<Meaning> {
        let program = self.program;
        let ast::Item::Enum(def) = &program.front.ast.items[item] else {
            return None;
        };
        let variant = def.variants.iter().find(|it| self.is(&it.name))?;
        let place = self.place_in(item, &variant.attrs, variant.span, &variant.name)?;
        Some(Meaning::new(place, Kind::Variant))
    }

    // Lookups in the current module.

    /// The items that `path`, a name with or without a module, can mean.
    fn items_named(&self, path: &str, group: Group) -> Vec<usize> {
        // The word `Self` itself is no name of the type.
        let path = match self.self_type {
            Some(ty) if path == "Self" && !self.is(path) => ty,
            _ => path,
        };
        match path.rsplit_once('.') {
            Some((module, name)) => self.names.find_in(module, name, group),
            None => self.names.find(path, group),
        }
    }

    /// The items that `path` can mean in the module of the item `item`.
    fn find_from(&mut self, item: usize, path: &str, group: Group) -> Vec<usize> {
        let current = self.names.module().to_string();
        self.names.enter(self.names.module_of(item));
        let found = self.items_named(path, group);
        self.names.enter(current);
        found
    }

    fn one_item(&self, path: &str, group: Group) -> Option<usize> {
        match self.items_named(path, group)[..] {
            [item] => Some(item),
            _ => None,
        }
    }

    /// The struct or the enum that the alias `item` stands for. Each other item stands for
    /// itself.
    fn behind_alias(&mut self, mut item: usize) -> Option<usize> {
        let program = self.program;
        let mut seen = BTreeSet::new();
        while let ast::Item::Function(func) = &program.front.ast.items[item] {
            let target = match &func.ret_type.kind {
                ast::TypeKind::Named { name, .. }
                    if decode_internal_type_alias(&func.name).is_some() && seen.insert(item) =>
                {
                    name
                }
                _ => return None,
            };
            item = match self.find_from(item, target, Group::Types)[..] {
                [target] => target,
                _ => return None,
            };
        }
        Some(item)
    }

    /// The enums with a variant `name` that the current module sees.
    fn enums_with(&self, name: &str) -> Vec<usize> {
        let mut all = Vec::new();
        let mut near = Vec::new();
        for (index, item) in self.items().iter().enumerate() {
            if let ast::Item::Enum(def) = item {
                if def.variants.iter().any(|variant| variant.name == name) {
                    all.push((index, &def.name));
                }
            }
        }
        for (index, owner) in &all {
            let module = self.names.module_of(*index);
            let is_near = module == self.names.module() || self.names.imports(&module);
            if is_near || self.names.find(owner, Group::Types) == [*index] {
                near.push(*index);
            }
        }
        match near.is_empty() {
            true => all.into_iter().map(|(index, _)| index).collect(),
            false => near,
        }
    }

    /// The types behind `as`. The syntax tree has only the conversion.
    fn casts(&mut self) {
        let source = self.source;
        for start in &source.words {
            let before = source.before(*start);
            let is_cast = before
                .strip_suffix("as")
                .is_some_and(|it| !it.ends_with(|c: char| c == '_' || c.is_alphanumeric()));
            if is_cast && !self.found.contains_key(start) {
                self.named(&source.word, *start, Group::Types);
            }
        }
    }

    /// The struct behind `Name { .. }`: a struct, or the fields of a variant.
    fn struct_named(&mut self, name: &str, expected: Option<usize>) -> Option<usize> {
        let (owner, variant) = match name.split_once("::") {
            Some((owner, variant)) => {
                let owner = self.one_item(owner, Group::Types)?;
                (self.behind_alias(owner)?, variant)
            }
            None => {
                let item = self.one_item(name, Group::Types);
                if let Some(item) = item.and_then(|item| self.behind_alias(item)) {
                    if matches!(self.items()[item], ast::Item::Struct(_)) {
                        return Some(item);
                    }
                }
                match (expected, &self.enums_with(name)[..]) {
                    (Some(item), found) if found.contains(&item) => (item, name),
                    (_, [item]) => (*item, name),
                    _ => return None,
                }
            }
        };
        let ast::Item::Enum(def) = &self.items()[owner] else {
            return None;
        };
        let payload = struct_variant_payload_name(&def.name, variant);
        let file = &self.program.files_of_items[owner];
        self.items().iter().enumerate().position(|(index, item)| {
            matches!(item, ast::Item::Struct(def) if def.name == payload)
                && self.program.files_of_items[index] == *file
        })
    }

    fn structs_of<'t>(&self, types: impl IntoIterator<Item = &'t String>) -> BTreeSet<usize> {
        let heads = types.into_iter().flat_map(|ty| heads(ty));
        heads
            .filter_map(|head| self.checked.structs.get(head).copied())
            .collect()
    }

    /// The field that the word is for a value with one of `types`.
    fn field_of(&mut self, structs: &BTreeSet<usize>) -> Meaning {
        let found: Vec<Meaning> = (structs.iter())
            .filter_map(|item| self.field_meaning(*item))
            .collect();
        if let [meaning] = &found[..] {
            return meaning.clone();
        }
        let is_checked = !crate::driver::has_errors(&self.program.front.diagnostics);
        let declaring: Vec<usize> = (self.items().iter().enumerate())
            .filter(|(_, item)| {
                matches!(item, ast::Item::Struct(def)
                    if def.fields.iter().any(|field| self.is(&field.name)))
            })
            .map(|(index, _)| index)
            .collect();
        match declaring[..] {
            [only] if found.is_empty() && is_checked => {
                self.field_meaning(only).unwrap_or(NOT_KNOWN)
            }
            _ => Meaning::Unclear(Unclear::Member),
        }
    }

    // Written names.

    fn module_segments(&mut self, segments: &[(&str, usize)]) {
        if !segments.iter().any(|(name, _)| self.is(name)) {
            return;
        }
        let names: Vec<&str> = segments.iter().map(|(name, _)| *name).collect();
        let file = match &self.names.modules_named(&names.join("."))[..] {
            [module] => self.program.files.get(module).cloned(),
            _ => None,
        };
        for (name, start) in segments {
            if self.is(name) {
                self.claim(Some(*start), Meaning::Module(file.clone()));
            }
        }
    }

    /// The name of a type, a trait or an effect at `start`, with or without a
    /// module.
    fn named(&mut self, path: &str, start: usize, group: Group) {
        let segments = self.source.path(start, path);
        let Some(((name, at), modules)) = segments.split_last() else {
            return;
        };
        self.module_segments(modules);
        if !self.is(name) {
            return;
        }
        let mut generics = self.generics.iter().rev().map(|it| &it.variable);
        let parameter = match group {
            _ if !modules.is_empty() => None,
            Group::Types => generics.find(|it| self.is(&it.name)),
            Group::Effects => self.effect_variables.iter().find(|it| self.is(&it.name)),
            _ => None,
        };
        let meaning = match parameter {
            Some(parameter) => parameter.meaning.clone(),
            None => self.one_item(path, group).map(|it| self.item_meaning(it)),
        };
        let unknown = if group == Group::Effects && KNOWN_EFFECTS.contains(name) {
            Meaning::Fixed("an effect of the language")
        } else if is_builtin_type(name) {
            Meaning::Fixed("a type of the language")
        } else {
            Meaning::Unclear(Unclear::Plain)
        };
        self.claim(Some(*at), meaning.unwrap_or(unknown));
    }

    /// `Owner::member` at `start`.
    fn member(&mut self, path: &str, start: usize, call: Option<FunctionAt>) {
        let Some((owner, member)) = path.split_once("::") else {
            return;
        };
        let segments = self.source.path(start, path);
        let Some((_, at)) = segments.last().copied() else {
            return;
        };
        // `T::Item::make`: the names between the type and the member are associated types.
        let (types, member) = member.rsplit_once("::").unwrap_or(("", member));
        let of_types = types.split("::").filter(|it| !it.is_empty()).count();
        let end = segments.len() - 1;
        for (name, at) in &segments[end - of_types..end] {
            self.associated_type(name, *at, start, None);
        }
        let is_type = !self.items_named(owner, Group::Types).is_empty()
            || self.generics.iter().any(|it| it.variable.name == owner);
        let group = if is_type { Group::Types } else { Group::Traits };
        self.named(owner, start, group);
        if !self.is(member) {
            return;
        }
        if let Some(function) = call {
            let meaning = self.function_meaning(function);
            return self.claim(Some(at), meaning);
        }
        let item = self.one_item(owner, group).filter(|_| of_types == 0);
        let item = item.and_then(|item| self.behind_alias(item));
        let meaning = match item {
            Some(item) => {
                let variant = self.variant_meaning(item);
                variant.or_else(|| self.method_of(item))
            }
            None => None,
        };
        self.claim(
            Some(at),
            meaning.unwrap_or(Meaning::Unclear(Unclear::Member)),
        );
    }

    /// The associated type `name` at `at`. The path with it starts at `start`, and its
    /// end is known in a type.
    fn associated_type(&mut self, name: &str, at: usize, start: usize, end: Option<usize>) {
        if !self.is(name) {
            return;
        }
        let program = self.program;
        let known = program.front.traits_of_paths.iter();
        let known = known.filter(|((item, from, to, of), _)| {
            (*item, *from) == (self.item, start) && of == name && end.is_none_or(|end| end == *to)
        });
        let traits: BTreeSet<&String> = known.map(|(_, name)| name).collect();
        let mut traits = traits.into_iter().filter_map(|name| {
            let mut items = program.front.ir.items.iter();
            items.position(|it| matches!(it, ir::Item::Trait(def) if def.name == *name))
        });
        let meaning = match (traits.next(), traits.next()) {
            (Some(item), None) => self.associated_type_meaning(item),
            _ => None,
        };
        let unclear = Meaning::Unclear(Unclear::Member);
        self.claim(Some(at), meaning.unwrap_or(unclear));
    }

    /// The only method of the type or trait `owner` with the name of the word.
    fn method_of(&mut self, owner: usize) -> Option<Meaning> {
        let program = self.program;
        let mut found = Vec::new();
        for (item, def) in program.front.ast.items.iter().enumerate() {
            let is_of_owner = match def {
                ast::Item::Trait(_) => item == owner,
                ast::Item::Impl(def) => {
                    let mut types = def.target.iter().chain(def.trait_args.first());
                    let is_param = |name: &str| def.generics.iter().any(|it| it.name == name);
                    types.any(|ty| match &ty.kind {
                        ast::TypeKind::Named { name, .. } if !is_param(name) => {
                            self.find_from(item, name, Group::Types) == [owner]
                        }
                        _ => false,
                    })
                }
                _ => false,
            };
            if is_of_owner {
                let methods = def.functions().iter().enumerate();
                let methods = methods.filter(|(_, func)| self.is(&func.name));
                found.extend(methods.map(|(method, _)| FunctionAt {
                    item,
                    method: Some(method),
                }));
            }
        }
        match found[..] {
            [only] => Some(self.function_meaning(only)),
            _ => None,
        }
    }

    /// The enum of `owners` that the expression at `span` has as its type.
    fn enum_at(&self, span: Span, owners: &[usize]) -> Option<usize> {
        let types = self.checked.types.get(&(self.item, span.start, span.end))?;
        let heads = types.iter().flat_map(|ty| heads(ty));
        let mut enums = heads.filter_map(|head| self.checked.enums.get(head));
        enums.find(|item| owners.contains(item)).copied()
    }

    /// A name without anything in front, used as a value. `span` is the whole
    /// call when the name is called.
    fn value(&mut self, name: &str, start: usize, span: Span, call: Option<FunctionAt>) {
        if name.contains("::") {
            return self.member(name, start, call);
        }
        if !self.is(name) {
            return;
        }
        let local = self.locals.iter().rev().find(|it| it.name == name);
        let meaning = if let Some(local) = local {
            local.meaning.clone()
        } else if let Some(function) = call {
            Some(self.function_meaning(function))
        } else {
            let found = self.items_named(name, Group::Values);
            let found = match found.is_empty() {
                true => self.items_named(name, Group::Types),
                false => found,
            };
            let owners = self.enums_with(name);
            match (&found[..], &owners[..]) {
                ([item], _) => Some(self.item_meaning(*item)),
                ([], [owner]) => self.variant_meaning(*owner),
                ([], _) => {
                    let owner = self.enum_at(span, &owners);
                    owner.and_then(|owner| self.variant_meaning(owner))
                }
                _ => None,
            }
        };
        self.claim(
            Some(start),
            meaning.unwrap_or(Meaning::Unclear(Unclear::Plain)),
        );
    }

    fn bind(&mut self, name: &str, start: Option<usize>, kind: Kind) {
        let meaning =
            (start.filter(|_| self.is(name))).map(|start| Meaning::new(self.here(start), kind));
        self.locals.push(Variable {
            name: name.to_string(),
            meaning: meaning.clone(),
        });
        if let Some(meaning) = meaning {
            self.claim(start, meaning);
        }
    }

    // The tree.

    fn walk_item(&mut self, index: usize) {
        self.item = index;
        let program = self.program;
        let item = &program.front.ast.items[index];
        match item {
            ast::Item::Function(func) => {
                if self.is(item_name(func)) {
                    let meaning = self.item_meaning(index);
                    self.claim_declaration(meaning);
                }
                self.walk_function(func);
            }
            ast::Item::Struct(def) => {
                if self.is(&def.name) {
                    let meaning = self.item_meaning(index);
                    self.claim_declaration(meaning);
                }
                self.push_generics(&def.generics);
                for field in &def.fields {
                    if self.is(&field.name) {
                        let meaning = self.field_meaning(index).unwrap_or(NOT_KNOWN);
                        self.claim_declaration(meaning);
                    }
                    self.ty(&field.ty);
                    field.default_value.iter().for_each(|it| self.expr(it));
                }
                // An invariant names the fields like variables.
                for field in &def.fields {
                    let meaning = self.is(&field.name).then(|| self.field_meaning(index));
                    self.locals.push(Variable {
                        name: field.name.clone(),
                        meaning: meaning.flatten(),
                    });
                }
                def.invariant.iter().for_each(|it| self.expr(it));
                self.locals.clear();
                let end = def.fields.first().map_or(def.span.end, |it| it.span.start);
                self.header(def.span.start, end);
            }
            ast::Item::Enum(def) => {
                if self.is(&def.name) {
                    let meaning = self.item_meaning(index);
                    self.claim_declaration(meaning);
                }
                self.push_generics(&def.generics);
                for variant in &def.variants {
                    if self.is(&variant.name) {
                        let meaning = self.variant_meaning(index).unwrap_or(NOT_KNOWN);
                        self.claim_declaration(meaning);
                    }
                    variant.payload.iter().for_each(|it| self.ty(it));
                }
                let end = def
                    .variants
                    .first()
                    .map_or(def.span.end, |it| it.span.start);
                self.header(def.span.start, end);
            }
            ast::Item::Trait(def) => {
                if self.is(&def.name) {
                    let meaning = self.item_meaning(index);
                    self.claim_declaration(meaning);
                }
                self.push_generics(&def.generics);
                for supertrait in &def.supertraits {
                    self.named(&supertrait.name, supertrait.span.start, Group::Traits);
                    supertrait.args.iter().for_each(|it| self.ty(it));
                }
                // A default body knows the type of `self` by the trait.
                if self.generics.is_empty() {
                    self.generics.push(TypeParameter {
                        variable: Variable {
                            name: "Self".to_string(),
                            meaning: None,
                        },
                        bounds: Vec::new(),
                    });
                }
                self.generics[0].bounds.push(def.name.clone());
                self.walk_associated_types(index, &def.types);
                self.walk_methods(index, &def.methods);
                let end = def.methods.first().map_or(def.span.end, |it| it.span.start);
                self.header(def.span.start, end);
            }
            ast::Item::Impl(def) => {
                let group = match def.is_inherent {
                    true => Group::Types,
                    false => Group::Traits,
                };
                self.push_generics(&def.generics);
                self.named(&def.trait_name, def.head.start, group);
                def.target.iter().for_each(|it| self.ty(it));
                def.trait_args.iter().for_each(|it| self.ty(it));
                let target = def.target.iter().chain(def.trait_args.first()).next();
                self.self_type = target.and_then(|ty| match &ty.kind {
                    ast::TypeKind::Named { name, .. } => Some(name.as_str()),
                    _ => None,
                });
                self.walk_associated_types(index, &def.types);
                self.walk_methods(index, &def.methods);
                self.self_type = None;
                let end = def.methods.first().map_or(def.span.end, |it| it.span.start);
                self.header(def.span.start, end);
            }
            ast::Item::Effect(def) => {
                if self.is(&def.name) {
                    let meaning = self.item_meaning(index);
                    self.claim_declaration(meaning);
                }
            }
        }
        self.generics.clear();
    }

    fn claim_declaration(&mut self, meaning: Meaning) {
        if let Meaning::Declared { shown, .. } = &meaning {
            if shown.file == self.file {
                self.claim(Some(shown.start), meaning);
            }
        }
    }

    fn walk_associated_types(&mut self, item: usize, types: &[ast::AssociatedType<ast::TypeExpr>]) {
        for def in types {
            if self.is(&def.name) {
                let meaning = self.associated_type_meaning(item).unwrap_or(NOT_KNOWN);
                match &meaning {
                    Meaning::Declared { .. } => self.claim_declaration(meaning),
                    _ => self.claim(self.source.find(def.span.start, def.span.end), meaning),
                }
            }
            def.ty.iter().for_each(|ty| self.ty(ty));
            self.header(def.span.start, def.span.end);
        }
    }

    fn walk_methods(&mut self, item: usize, methods: &[ast::Function]) {
        for (method, func) in methods.iter().enumerate() {
            if self.is(&func.name) {
                let method = Some(method);
                let meaning = self.function_meaning(FunctionAt { item, method });
                self.claim_declaration(meaning);
            }
            let before = self.generics.len();
            self.walk_function(func);
            self.generics.truncate(before);
        }
    }

    fn push_generics(&mut self, generics: &[ast::GenericParam]) {
        for generic in generics {
            let start = generic.span.start;
            let is_here = self.is(&generic.name) && self.source.is_word(start);
            let meaning = is_here.then(|| Meaning::new(self.here(start), Kind::Local));
            self.generics.push(TypeParameter {
                variable: Variable {
                    name: generic.name.clone(),
                    meaning: meaning.clone(),
                },
                bounds: generic.bounds.clone(),
            });
            if let Some(meaning) = meaning {
                self.claim(Some(start), meaning);
            }
        }
        for item in generics.iter().flat_map(|it| &it.items) {
            if !item.bounds.is_empty() {
                self.ty(&item.owner);
            }
            for equal in &item.equal {
                let span = equal.span;
                self.associated_type(&equal.name, span.start, span.start, Some(span.end));
                self.ty(&equal.ty);
            }
        }
    }

    /// The names between the start of a declaration and its body that the tree
    /// has no place for: the bounds of type parameters, effects and capabilities.
    fn header(&mut self, from: usize, to: usize) {
        let mut at = from;
        while let Some(start) = self.source.find(at, to) {
            at = start + 1;
            if self.found.contains_key(&start) {
                continue;
            }
            let before = self.source.before(start);
            // `where T: a.util.Show`
            let path = before.trim_end_matches(|c: char| {
                c.is_ascii_alphanumeric() || c == '_' || c == '.' || c.is_whitespace()
            });
            let is_bound = path.ends_with([':', '+']) && !path.ends_with("::");
            let clause = before
                .rsplit_once('{')
                .map_or("", |(clause, _)| clause.trim_end());
            let is_effect = clause.ends_with("effects") || clause.ends_with("capabilities");
            if is_effect || is_bound {
                let group = match is_effect {
                    true => Group::Effects,
                    false => Group::Traits,
                };
                let rest = &self.source.text[path.len()..];
                let first = path.len() + rest.len() - rest.trim_start().len();
                let end = self.source.text[start..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
                    .map_or(self.source.text.len(), |length| start + length);
                let written: String = self.source.text[first..end].split_whitespace().collect();
                self.named(&written, first, group);
            } else {
                let mut generics = self.generics.iter().rev().map(|it| &it.variable);
                let generic = generics.find(|it| self.is(&it.name));
                let meaning = generic.and_then(|it| it.meaning.clone());
                self.claim(Some(start), meaning.unwrap_or(NOT_KNOWN));
            }
        }
    }

    fn walk_function(&mut self, func: &ast::Function) {
        self.push_generics(&func.generics);
        for variable in &func.effect_variables {
            let start = variable.span.start;
            let is_here = self.is(&variable.name) && self.source.is_word(start);
            let meaning = is_here.then(|| Meaning::new(self.here(start), Kind::Local));
            self.effect_variables.push(Variable {
                name: variable.name.clone(),
                meaning: meaning.clone(),
            });
            if let Some(meaning) = meaning {
                self.claim(Some(start), meaning);
            }
        }
        for param in &func.params {
            self.ty(&param.ty);
            if param.name == "self" {
                let meaning = Some(Meaning::Fixed("the value of a method"));
                self.locals.push(Variable {
                    name: param.name.clone(),
                    meaning: meaning.clone().filter(|_| self.is("self")),
                });
                let start = self.source.find(param.span.start, param.span.end);
                if self.is("self") {
                    self.claim(start, Meaning::Fixed("the value of a method"));
                }
                continue;
            }
            let start = self.source.find(param.span.start, param.span.end);
            self.bind(&param.name, start, Kind::Parameter);
        }
        self.ty(&func.ret_type);
        self.block(&func.body);
        // A postcondition names the result like a variable.
        self.locals.push(Variable {
            name: "result".to_string(),
            meaning: Some(Meaning::Fixed("the result in a postcondition")),
        });
        let contracts = func.requires.iter().chain(&func.ensures);
        contracts.for_each(|expr| self.expr(expr));
        self.locals.clear();
        self.header(func.span.start, func.body.span.start);
        self.effect_variables.clear();
    }

    fn ty(&mut self, ty: &ast::TypeExpr) {
        match &ty.kind {
            ast::TypeKind::Named { name, args } => {
                if let Some((owner, name)) = ast::associated_type(ty) {
                    self.owner_of_associated_type(owner);
                    let at = ty.span.end.saturating_sub(name.len());
                    return self.associated_type(name, at, ty.span.start, Some(ty.span.end));
                }
                self.named(name, ty.span.start, Group::Types);
                args.iter().for_each(|arg| self.ty(arg));
            }
            ast::TypeKind::WithEffects { result, effects } => {
                self.ty(result);
                for effect in effects {
                    self.named(&effect.name, effect.span.start, Group::Effects);
                }
            }
            ast::TypeKind::DynTrait { trait_name } => {
                let text = &self.source.text[ty.span.start.min(self.source.text.len())..];
                if let Some(rest) = text.strip_prefix("dyn") {
                    let start = ty.span.start + text.len() - rest.trim_start().len();
                    self.named(trait_name, start, Group::Traits);
                }
            }
            ast::TypeKind::Unit | ast::TypeKind::Hole => {}
        }
    }

    /// `T` of `T::Item`, or the trait of `Source[T]::Item`.
    fn owner_of_associated_type(&mut self, owner: &ast::TypeExpr) {
        let ast::TypeKind::Named { name, args } = &owner.kind else {
            return self.ty(owner);
        };
        let is_type = !self.items_named(name, Group::Types).is_empty()
            || self.generics.iter().any(|it| it.variable.name == *name);
        if is_type || self.items_named(name, Group::Traits).is_empty() {
            return self.ty(owner);
        }
        self.named(name, owner.span.start, Group::Traits);
        args.iter().for_each(|arg| self.ty(arg));
    }

    fn block(&mut self, block: &ast::Block) {
        let scope = self.locals.len();
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        block.tail.iter().for_each(|tail| self.expr(tail));
        self.locals.truncate(scope);
    }

    fn stmt(&mut self, stmt: &ast::Stmt) {
        match stmt {
            ast::Stmt::Let {
                name,
                ty,
                expr,
                span,
                ..
            } => self.let_stmt(name, ty.as_ref(), expr, *span),
            ast::Stmt::Assign {
                target,
                path,
                expr,
                span,
                ..
            } => self.assignment(target, path, expr, *span),
            ast::Stmt::Return { expr, .. } => expr.iter().for_each(|expr| self.expr(expr)),
            ast::Stmt::Expr { expr, .. } | ast::Stmt::Assert { expr, .. } => self.expr(expr),
        }
    }

    fn let_stmt(&mut self, name: &str, ty: Option<&ast::TypeExpr>, expr: &ast::Expr, span: Span) {
        ty.into_iter().for_each(|ty| self.ty(ty));
        let types = self.types_of(expr);
        let known = self.lets.entry((self.item, name.to_string()));
        known.or_default().extend(types);
        if let Some((_, strukt)) = struct_let(name) {
            // `let P { x, y: z } = value;`
            let text = &self.source.text[span.start.min(self.source.text.len())..];
            if let Some(rest) = text.strip_prefix("let") {
                let start = span.start + text.len() - rest.trim_start().len();
                self.struct_name(strukt, start);
            }
        }
        let destructured = match &expr.kind {
            ast::ExprKind::FieldAccess { base, field } => match &base.kind {
                ast::ExprKind::Var(base) => struct_let(base).map(|(_, strukt)| (strukt, field)),
                _ => None,
            },
            _ => None,
        };
        if let Some((strukt, field)) = destructured {
            let label = self.source.label_before(span.start);
            let is_short = self.source.is_word(span.start) && label.is_none() && name == field;
            if self.is(field) && (label.is_some() || is_short) {
                let strukt = self.struct_named(strukt, None);
                let field = strukt.and_then(|item| self.field_meaning(item));
                let field = field.unwrap_or(Meaning::Unclear(Unclear::Label));
                match is_short {
                    true => return self.bind_field(name, span.start, field),
                    false => self.claim(label, field),
                }
            }
            return self.bind(name, Some(span.start), Kind::Local);
        }
        self.expr(expr);
        if ast::let_match_pattern(expr).is_some() || ast::is_part_of_let_match(expr) {
            // The pattern has bound the name already.
            let meaning = self.bound.clone().filter(|_| self.is(name));
            self.locals.push(Variable {
                name: name.to_string(),
                meaning,
            });
            return;
        }
        let end = match ty {
            Some(ty) => ty.span.start,
            // `for i in 1..3` has the place of the loop everywhere.
            None if expr.span == span => span.end,
            None => expr.span.start,
        };
        let start = self.source.find(span.start, end);
        self.bind(name, start, Kind::Local);
    }

    /// A field and a variable in one word of a pattern.
    fn bind_field(&mut self, name: &str, start: usize, field: Meaning) {
        let local = Meaning::new(self.here(start), Kind::Local);
        self.bound = Some(local.clone());
        self.locals.push(Variable {
            name: name.to_string(),
            meaning: Some(local),
        });
        let both = match field {
            Meaning::Declared { place, .. } => Meaning::FieldAndLocal {
                field: place,
                local: self.here(start),
            },
            other => other,
        };
        self.claim(Some(start), both);
    }

    fn assignment(
        &mut self,
        target: &str,
        path: &[ast::PlaceProjection],
        expr: &ast::Expr,
        span: Span,
    ) {
        let first = path.iter().map(|step| match step {
            ast::PlaceProjection::Field { span, .. } | ast::PlaceProjection::Index { span, .. } => {
                span.start
            }
        });
        let end = first.chain([expr.span.start]).max().unwrap_or(span.end);
        if self.is(target) {
            if let Some(start) = self.source.find(span.start, end) {
                self.value(target, start, span, None);
            }
        }
        // A variable that no expression reads is in its `let` only.
        let variable = (self.item, target.to_string());
        let known = self.checked.variables.get(&variable).into_iter();
        let known = known.chain(self.lets.get(&variable)).flatten();
        let mut types: Option<BTreeSet<String>> = Some(known.cloned().collect());
        for step in path {
            match step {
                ast::PlaceProjection::Field { name, span } => {
                    if ast::is_dereference(name) {
                        continue;
                    }
                    let structs = self.structs_of(types.iter().flatten());
                    if self.is(name) {
                        let meaning = self.field_of(&structs);
                        let start = self.source.find(span.start, span.end);
                        self.claim(start, meaning);
                    }
                    types = Some(self.types_of_field(&structs, name));
                }
                ast::PlaceProjection::Index { index, .. } => {
                    self.expr(index);
                    let elements = types.iter().flatten().filter_map(|ty| {
                        let ty = heads(ty)
                            .last()
                            .and_then(|head| ty.find(head))
                            .map(|at| &ty[at..]);
                        let element = ty?.strip_prefix("Vec[")?.trim_end_matches(']');
                        Some(element.to_string())
                    });
                    types = Some(elements.collect());
                }
            }
        }
        self.expr(expr);
    }

    fn types_of_field(&self, structs: &BTreeSet<usize>, name: &str) -> BTreeSet<String> {
        let ir = &self.program.front.ir;
        let fields = structs.iter().filter_map(|item| match &ir.items[*item] {
            ir::Item::Struct(def) => def.fields.iter().find(|field| field.name == name),
            _ => None,
        });
        let types = fields.filter_map(|field| ir.types.iter().find(|ty| ty.id == field.ty));
        types.map(|ty| ty.repr.clone()).collect()
    }

    /// The function that `name(..)` at `span` calls. A function of `std` can have
    /// a second name: `v.len()` calls `vec_len`.
    fn call_at(&self, span: Span, name: &str) -> Option<FunctionAt> {
        let node = (self.item, span.start, span.end);
        let found: Vec<_> = self.checked.calls.get(&node)?.iter().copied().collect();
        let named = found.iter().filter(|at| self.function(**at).name == name);
        let named: Vec<_> = named.copied().collect();
        match (&named[..], &found[..]) {
            ([only], _) | ([], [only]) => Some(*only),
            _ => None,
        }
    }

    /// `callee(args)` at `span`.
    fn call(
        &mut self,
        callee: &ast::Expr,
        arg_names: &[Option<String>],
        args: &[ast::Expr],
        span: Span,
    ) {
        let name = match &callee.kind {
            ast::ExprKind::Var(name) => name.rsplit("::").next().unwrap_or(name),
            ast::ExprKind::FieldAccess { field, .. } => field.rsplit("::").next().unwrap_or(field),
            _ => "",
        };
        let function = self.call_at(span, name);
        match &callee.kind {
            ast::ExprKind::Var(name) => self.value(name, callee.span.start, span, function),
            ast::ExprKind::FieldAccess { base, field } => {
                self.access(base, field, callee.span, true, function);
            }
            _ => self.expr(callee),
        }
        for (name, arg) in arg_names.iter().zip(args) {
            if name.as_ref().is_some_and(|name| self.is(name)) {
                let label = self.source.label_before(arg.span.start);
                let meaning = function.and_then(|at| self.parameter_meaning(at));
                let unclear = Meaning::Unclear(Unclear::Label);
                self.claim(label, meaning.unwrap_or(unclear));
            }
        }
        args.iter().for_each(|arg| self.expr(arg));
    }

    fn parameter_meaning(&mut self, at: FunctionAt) -> Option<Meaning> {
        let params = &self.function(at).params;
        let param = params.iter().find(|param| self.is(&param.name))?;
        let place = self.place_in(at.item, &param.attrs, param.span, &param.name)?;
        Some(Meaning::new(place, Kind::Parameter))
    }

    fn types_of(&self, expr: &ast::Expr) -> BTreeSet<String> {
        let node = (self.item, expr.span.start, expr.span.end);
        let types = match (self.checked.types.get(&node), &expr.kind) {
            (None, ast::ExprKind::Var(name)) => {
                self.checked.variables.get(&(self.item, name.clone()))
            }
            (types, _) => types,
        };
        types.cloned().unwrap_or_default()
    }

    /// The method that the word calls on a value whose type is known by its
    /// traits only: a type parameter with bounds, or `dyn Trait`.
    fn method_of_bound(&mut self, types: &BTreeSet<String>) -> Option<Meaning> {
        let mut bounds = BTreeSet::new();
        for head in types.iter().flat_map(|ty| heads(ty)) {
            bounds.extend(head.strip_prefix("dyn ").map(str::to_string));
            let mut generics = self.generics.iter().rev();
            let generic = generics.find(|it| it.variable.name == head);
            bounds.extend(generic.into_iter().flat_map(|it| it.bounds.clone()));
        }
        let named = |bound: &String| self.items_named(bound, Group::Traits);
        let mut traits: BTreeSet<usize> = bounds.iter().flat_map(named).collect();
        for item in traits.clone() {
            traits.extend(self.supertraits_of(item));
        }
        let mut found = BTreeMap::new();
        for item in traits {
            let methods = self.items()[item].functions();
            if let Some(method) = methods.iter().position(|it| self.is(&it.name)) {
                found.insert(item, method);
            }
        }
        // A method hides the one with its name in a supertrait.
        for item in found.keys().copied().collect::<Vec<_>>() {
            for hidden in self.supertraits_of(item) {
                found.remove(&hidden);
            }
        }
        let (item, method) = found.pop_first().filter(|_| found.is_empty())?;
        let method = Some(method);
        Some(self.function_meaning(FunctionAt { item, method }))
    }

    /// The supertraits of the trait `item` and theirs.
    fn supertraits_of(&mut self, item: usize) -> BTreeSet<usize> {
        let mut found = BTreeSet::new();
        let mut open = vec![item];
        while let Some(item) = open.pop() {
            for name in written_supertraits(&self.items()[item]) {
                let traits = self.find_from(item, name, Group::Traits).into_iter();
                open.extend(traits.filter(|it| found.insert(*it)));
            }
        }
        found
    }

    /// `base.field`: a member of a value, or a name with its module. `call` is
    /// the function behind `base.field(..)`, as far as the checker knows it.
    fn access(
        &mut self,
        base: &ast::Expr,
        field: &str,
        span: Span,
        is_call: bool,
        call: Option<FunctionAt>,
    ) {
        let path = type_names::dotted_path(base);
        let first = path.as_deref().and_then(|path| path.split('.').next());
        let is_value = first.is_none_or(|first| self.locals.iter().any(|it| it.name == first));
        let is_module = path
            .as_deref()
            .filter(|_| !is_value)
            .is_some_and(|path| self.names.has_module(path));
        let last = field.rsplit("::").next().unwrap_or(field);
        let start = span.end.checked_sub(last.len()).unwrap_or(span.end);
        if let Some(path) = path.filter(|_| is_module) {
            let segments = self.source.path(base.span.start, &path);
            self.module_segments(&segments);
            let written = format!("{path}.{field}");
            if field.contains("::") {
                return self.member(&written, base.span.start, call);
            }
            if self.is(field) {
                let mut found = self.items_named(&written, Group::Values);
                if found.is_empty() {
                    found = self.items_named(&written, Group::Types);
                }
                let meaning = match (call, &found[..]) {
                    (Some(function), _) => self.function_meaning(function),
                    (None, [item]) => self.item_meaning(*item),
                    _ => NOT_KNOWN,
                };
                self.claim(Some(start), meaning);
            }
            return;
        }
        self.expr(base);
        if !self.is(field) {
            return;
        }
        let meaning = match call {
            Some(function) => self.function_meaning(function),
            None => {
                let types = self.types_of(base);
                let structs = self.structs_of(&types);
                // A field can have a function to call as its value.
                let field = structs.iter().find_map(|item| self.field_meaning(*item));
                match (is_call, field) {
                    (true, None) => {
                        let method = self.method_of_bound(&types);
                        method.unwrap_or(Meaning::Unclear(Unclear::Member))
                    }
                    _ => self.field_of(&structs),
                }
            }
        };
        self.claim(Some(start), meaning);
    }

    fn expr(&mut self, expr: &ast::Expr) {
        use ast::ExprKind::*;
        let span = expr.span;
        match &expr.kind {
            Int(..) | Float(..) | Bool(_) | Char(_) | String(_) | Unit | Continue { .. } => {}
            Var(name) => {
                // `Header::SIZE` is a call for the checker.
                let constant = name.rsplit_once("::");
                let constant = constant.and_then(|(_, member)| self.call_at(span, member));
                if self.source.is_word(span.start) || name.contains("::") {
                    self.value(name, span.start, span, constant);
                }
            }
            TemplateLiteral { args, .. } => args.iter().for_each(|arg| self.expr(arg)),
            Call {
                callee,
                args,
                arg_names,
                type_args,
                ..
            } => {
                self.call(callee, arg_names, args, span);
                type_args.iter().for_each(|arg| self.ty(arg));
            }
            Closure {
                params,
                ret_type,
                body,
            } => {
                let types = params.iter().flat_map(|param| &param.ty);
                types.chain(ret_type).for_each(|ty| self.ty(ty));
                let scope = self.locals.len();
                for param in params {
                    let start = self.source.find(param.span.start, param.span.end);
                    self.bind(&param.name, start, Kind::Local);
                }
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
                expr.iter().for_each(|expr| self.expr(expr));
            }
            Match { expr, arms } => {
                self.expr(expr);
                let types = self.types_of(expr);
                let owners = types.iter().flat_map(|ty| heads(ty));
                let owners: BTreeSet<usize> = owners
                    .filter_map(|name| self.enum_with_ir_name(name))
                    .collect();
                let expected = owners.first().copied().filter(|_| owners.len() == 1);
                for arm in arms {
                    let scope = self.locals.len();
                    self.pattern(&arm.pattern, expected);
                    arm.guard.iter().for_each(|guard| self.expr(guard));
                    self.expr(&arm.body);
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
                self.struct_name(name, span.start);
                let has_label = fields.iter().any(|(field, ..)| self.is(field));
                let strukt = has_label.then(|| self.struct_named(name, None)).flatten();
                for (field, value, at) in fields {
                    if self.is(field) {
                        let meaning = strukt.and_then(|item| self.field_meaning(item));
                        let unclear = Meaning::Unclear(Unclear::Label);
                        self.claim(Some(at.start), meaning.unwrap_or(unclear));
                    }
                    self.expr(value);
                }
            }
            FieldAccess { base, field } => self.access(base, field, span, false, None),
        }
    }

    fn enum_with_ir_name(&self, name: &str) -> Option<usize> {
        let items = self.program.front.ir.items.iter();
        items
            .take(self.items().len())
            .position(|item| matches!(item, ir::Item::Enum(def) if def.name == name))
    }

    /// The name in `Id { .. }` or `Enum::Variant { .. }`.
    fn struct_name(&mut self, name: &str, start: usize) {
        if name.contains("::") {
            return self.member(name, start, None);
        }
        let is_type = name.contains('.') || !self.items_named(name, Group::Types).is_empty();
        match is_type {
            true => self.named(name, start, Group::Types),
            false => self.variant(name, start, None),
        }
    }

    /// A variant without its enum, as in `Red => ..`.
    fn variant(&mut self, name: &str, start: usize, expected: Option<usize>) {
        if !self.is(name) {
            return;
        }
        let owners = self.enums_with(name);
        let meaning = match (expected, &owners[..]) {
            (Some(owner), owners) if owners.contains(&owner) => self.variant_meaning(owner),
            (None, [owner]) => self.variant_meaning(*owner),
            _ => None,
        };
        self.claim(
            Some(start),
            meaning.unwrap_or(Meaning::Unclear(Unclear::Plain)),
        );
    }

    /// Whether `path` in a pattern names a constant of a module.
    fn is_constant(&self, path: &str) -> bool {
        let item = self.one_item(path, Group::Values);
        item.is_some_and(|item| {
            matches!(&self.items()[item], ast::Item::Function(func)
                if ast::decode_internal_const(&func.name).is_some())
        })
    }

    fn pattern(&mut self, pattern: &ast::Pattern, expected: Option<usize>) {
        use ast::PatternKind::*;
        let span = pattern.span;
        match &pattern.kind {
            Wildcard | Int(..) | Bool(_) | Char(_) | String(_) | Unit | Float(_) => {}
            Range { start, end, .. } => {
                for bound in start.iter().chain(end) {
                    if let ast::RangeBound::Const { name, span } = bound {
                        match name.contains("::") {
                            true => self.member(name, span.start, None),
                            false => self.named(name, span.start, Group::Values),
                        }
                    }
                }
            }
            Var(name) => {
                // The pattern of `for x in ..` has the place of the loop.
                let start = self.source.find(span.start, span.end);
                self.bind_in_pattern(name, start);
            }
            Or { patterns } => {
                let scope = self.locals.len();
                for (index, pattern) in patterns.iter().enumerate() {
                    let before = self.locals.len();
                    self.pattern(pattern, expected);
                    if index > 0 {
                        self.same_variables(scope, before);
                    }
                }
            }
            Variant { name, args } => {
                if name.contains("::") {
                    self.member(name, span.start, None);
                } else if args.is_empty() && self.is_constant(name) {
                    // The type of the matched value decides between a variant and a
                    // constant with one name.
                    match (self.enums_with(name).is_empty(), expected) {
                        (true, _) => self.named(name, span.start, Group::Values),
                        (false, None) => {
                            self.claim(Some(span.start), Meaning::Unclear(Unclear::Plain))
                        }
                        (false, _) => self.variant(name, span.start, expected),
                    }
                } else if name.contains('.')
                    || expected.is_none() && !self.items_named(name, Group::Types).is_empty()
                {
                    self.named(name, span.start, Group::Types);
                } else if self.source.is_word(span.start) {
                    self.variant(name, span.start, expected);
                }
                args.iter().for_each(|arg| self.pattern(arg, None));
            }
            Struct { name, fields, .. } => {
                if name.contains("::") || self.one_item(name, Group::Types).is_some() {
                    self.struct_name(name, span.start);
                } else {
                    self.variant(name, span.start, expected);
                }
                for field in fields {
                    self.field_pattern(name, field, expected);
                }
            }
            Binding { name, pattern } => {
                let start = self.source.find(span.start, span.start + 1);
                self.bind_in_pattern(name, start);
                self.pattern(pattern, expected);
            }
        }
    }

    fn field_pattern(
        &mut self,
        strukt: &str,
        field: &ast::StructPatternField,
        expected: Option<usize>,
    ) {
        let start = field.pattern.span.start;
        if !self.is(&field.name) {
            return self.pattern(&field.pattern, None);
        }
        let label = self.source.label_before(start);
        let strukt = self.struct_named(strukt, expected);
        let meaning = strukt.and_then(|item| self.field_meaning(item));
        let meaning = meaning.unwrap_or(Meaning::Unclear(Unclear::Label));
        match (&field.pattern.kind, label) {
            (ast::PatternKind::Var(name), None) if *name == field.name => {
                self.bind_field(name, start, meaning);
            }
            _ => {
                self.claim(label, meaning);
                self.pattern(&field.pattern, None);
            }
        }
    }

    fn bind_in_pattern(&mut self, name: &str, start: Option<usize>) {
        self.bind(name, start, Kind::Local);
        if self.is(name) {
            self.bound = self.locals.last().and_then(|it| it.meaning.clone());
        }
    }

    /// `A(x) | B(x)` binds one variable at two places.
    fn same_variables(&mut self, scope: usize, before: usize) {
        let is_word = |it: &&Variable| it.name == self.source.word;
        let first = self.locals[scope..before].iter().find(is_word);
        let Some(Meaning::Declared { place, .. }) = first.and_then(|it| it.meaning.clone()) else {
            return;
        };
        let meaning = Meaning::new(place.clone(), Kind::Local);
        for variable in &mut self.locals[before..] {
            let Some(Meaning::Declared { place: own, .. }) = &variable.meaning else {
                continue;
            };
            if let Some(Meaning::FieldAndLocal { local, .. }) = self.found.get_mut(&own.start) {
                *local = place.clone();
            } else {
                self.found.insert(own.start, meaning.clone());
            }
            variable.meaning = Some(meaning.clone());
        }
        self.bound = Some(meaning);
    }
}

fn item_name(func: &ast::Function) -> &str {
    decode_internal_type_alias(&func.name)
        .or_else(|| decode_internal_const(&func.name))
        .unwrap_or(&func.name)
}

/// The number and the struct of the temporary of `let P { .. } = value;`.
pub(crate) fn struct_let(name: &str) -> Option<(&str, &str)> {
    name.strip_prefix(STRUCT_LET_TMP_PREFIX)?.split_once("__")
}

/// The files that were read, with the text of the editor for the open ones.
#[derive(Default)]
struct Texts {
    open: Rc<Sources>,
    read: BTreeMap<PathBuf, Option<std::rc::Rc<Source>>>,
}

impl Texts {
    fn text(&self, file: &Path) -> Option<String> {
        match self.open.get(file) {
            Some(text) => Some(text.clone()),
            None => fs::read_to_string(file).ok(),
        }
    }

    fn source(&mut self, file: &Path, word: &str) -> Option<std::rc::Rc<Source>> {
        if let Some(source) = self.read.get(file) {
            return source.clone();
        }
        let source = self.text(file).map(|text| Source::new(&text, word).into());
        self.read.insert(file.to_path_buf(), source.clone());
        source
    }
}

/// The text to put in a file: `start..end` becomes `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// A place that names a declaration, or the declaration itself.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Use {
    pub place: Place,
    pub end: usize,
    pub is_declaration: bool,
}

/// The meanings of one word in the files of a project.
pub struct Names {
    word: String,
    new: Option<String>,
    texts: Texts,
    programs: Vec<(Program, Checked)>,
    /// The words of each file that was looked at, with the program for it.
    files: BTreeMap<PathBuf, (Option<usize>, BTreeMap<usize, Meaning>)>,
    taken: BTreeSet<Place>,
}

impl Names {
    /// `open` has the text of the files that an editor has open, by their
    /// canonical paths.
    pub fn new(word: &str, open: Sources) -> Self {
        Self::from_revision(word, Rc::new(open), None)
    }

    /// The same entry is chosen for a warm lookup and a new search.
    pub(crate) fn project_entry(file: &Path) -> Option<PathBuf> {
        let root = find_project_root(file);
        resolve_entry_path(project_dir(&root), &ON_DISK)
            .ok()
            .filter(|entry| entry.exists() && *entry != file)
    }

    pub(crate) fn from_revision(
        word: &str,
        open: Rc<Sources>,
        front: Option<Rc<FrontendOutput>>,
    ) -> Self {
        let mut names = Self {
            word: word.to_string(),
            new: None,
            texts: Texts {
                open,
                read: BTreeMap::new(),
            },
            programs: Vec::new(),
            files: BTreeMap::new(),
            taken: BTreeSet::new(),
        };
        if let Some(front) = front {
            names.add_program(Program::shared(front));
        }
        names
    }

    /// Looks for another word from now on, in the same programs.
    pub fn look_for(&mut self, word: &str) {
        self.word = word.to_string();
        self.texts.read.clear();
        self.files.clear();
        self.taken.clear();
    }

    /// What the word at `start` in `file` stands for.
    pub fn meaning(&mut self, file: &Path, start: usize) -> Option<Meaning> {
        let file = canonical_machine_path_buf(file);
        self.look_at(&file);
        let (_, meanings) = self.files.get(&file)?;
        meanings.get(&start).cloned()
    }

    /// Finds the meanings of the word in `file`. Its program is the one of the
    /// project, or the file itself when the project does not load it.
    fn look_at(&mut self, file: &Path) {
        if self.files.contains_key(file) {
            return;
        }
        let word = self.word.clone();
        let Some(source) = self.texts.source(file, &word) else {
            return;
        };
        let mut index = self.program_with(file);
        if index.is_none() && self.programs.is_empty() {
            if let Some(entry) = Self::project_entry(file) {
                self.load(&entry);
                index = self.program_with(file);
            }
        }
        if index.is_none() && self.programs.len() < MAX_PROGRAMS {
            self.load(file);
            index = self.program_with(file);
        }
        let mut meanings = BTreeMap::new();
        if let Some(index) = index {
            let (program, checked) = &self.programs[index];
            let modules = program.modules();
            let mut names = type_names::Names::collect(&program.front.ast, &modules);
            let items = program.files_of_items.iter().enumerate();
            let items: Vec<usize> = items
                .filter(|(_, it)| *it == file)
                .map(|(index, _)| index)
                .collect();
            if let Some(first) = items.first() {
                let module = names.module_of(*first);
                names.enter(module);
            }
            let mut walk = Walk {
                program,
                names,
                checked,
                texts: &mut self.texts,
                source: &source,
                file,
                new: self.new.as_deref(),
                item: 0,
                generics: Vec::new(),
                effect_variables: Vec::new(),
                self_type: None,
                locals: Vec::new(),
                lets: BTreeMap::new(),
                bound: None,
                found: BTreeMap::new(),
                taken: BTreeSet::new(),
            };
            items.into_iter().for_each(|item| walk.walk_item(item));
            walk.casts();
            let taken = walk.taken.iter().map(|start| walk.here(*start));
            self.taken.extend(taken.collect::<Vec<_>>());
            meanings = walk.found;
        }
        for start in &source.words {
            let after = &source.text[start + source.word.len()..];
            // No name of the program has a name directly after it.
            let is_declaration = ["effect", "newtype"].contains(&source.word.as_str())
                && !meanings.contains_key(start)
                && after.trim_start().starts_with(is_first_letter);
            if is_declaration || source.word == "total" && has_word_at(after.trim_start(), 0, "fn")
            {
                meanings.insert(*start, Meaning::Fixed("a word of the language"));
                continue;
            }
            let has_start = |span: &Span| (span.start..span.end).contains(start);
            let mut modules = source.modules.iter();
            if let Some((_, module)) = modules.find(|(line, _)| has_start(line)) {
                let program = index.map(|index| &self.programs[index].0);
                let file = program.and_then(|program| program.files.get(module));
                meanings.insert(*start, Meaning::Module(file.cloned()));
            } else if source.attributes.iter().any(has_start) {
                meanings.insert(*start, Meaning::Fixed("part of an attribute"));
            } else {
                meanings.entry(*start).or_insert(NOT_KNOWN);
            }
        }
        self.files.insert(file.to_path_buf(), (index, meanings));
    }

    fn program_with(&self, file: &Path) -> Option<usize> {
        let programs = self.programs.iter();
        programs.into_iter().position(|(it, _)| it.has_file(file))
    }

    fn load(&mut self, entry: &Path) {
        if let Some(program) = Program::load(entry, &self.texts.open) {
            self.add_program(program);
        }
    }

    fn add_program(&mut self, program: Program) {
        let checked = Checked::collect(&program.front, &program.files_of_items);
        self.programs.push((program, checked));
    }

    /// The names of one program that is compiled already. `open` is as in [`Names::new`].
    pub(crate) fn of_program(front: FrontendOutput, open: Sources) -> Self {
        let mut names = Self::new("", open);
        names.add_program(Program::of(front));
        names
    }

    /// Gives the program of [`Names::of_program`] back.
    pub(crate) fn into_program(self) -> Option<FrontendOutput> {
        self.programs
            .into_iter()
            .next()
            .and_then(|(it, _)| Rc::into_inner(it.front))
    }

    /// Where the item `index`, or its member `name`, has its name.
    pub(crate) fn declaration(&mut self, index: usize, name: &str, within: Span) -> Option<Place> {
        let file = self.programs.first()?.0.files_of_items.get(index)?.clone();
        let source = self.texts.source(&file, name)?;
        let start = source.find(within.start, within.end)?;
        Some(Place { file, start })
    }

    /// The edits that give the declaration behind the word at `start` in `file`
    /// the name `new`, for the files of the project in `files`. The error says why
    /// a rename could change the meaning of the program.
    pub fn rename(
        &mut self,
        file: &Path,
        start: usize,
        new: &str,
        files: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Vec<Edit>>, String> {
        let word = self.word.clone();
        let refused = |reason: String| Err(format!("`{word}` cannot be renamed: {reason}"));
        let (tokens, diagnostics) = lex(new, "");
        let is_name = matches!(&tokens[..], [name, end]
            if name.kind == TokenKind::Ident(new.to_string()) && end.kind == TokenKind::Eof);
        if !is_name || new == "self" || !diagnostics.is_empty() {
            return refused(format!("`{new}` is not a name"));
        }
        self.new = Some(new.to_string());
        let file = canonical_machine_path_buf(file);
        let (target, kind) = match self.meaning(&file, start) {
            Some(Meaning::Declared { place, kind, .. }) => (place, kind),
            // In `P { x }` the new name is for the variable.
            Some(Meaning::FieldAndLocal { local, .. }) => (local, Kind::Local),
            Some(Meaning::Module(_)) => {
                return refused("it is a module, which has the name of its file".to_string())
            }
            Some(Meaning::Fixed(what)) => return refused(format!("it is {what}")),
            Some(Meaning::Unclear(_)) => {
                return refused(format!(
                    "the compiler cannot tell what it means {}",
                    self.shown(&file, start)
                ))
            }
            None => return refused("it is not a name in the code".to_string()),
        };
        let files: BTreeSet<PathBuf> = files
            .iter()
            .map(|it| canonical_machine_path_buf(it))
            .collect();
        if !files.contains(&target.file) {
            let declared = target.file.display();
            return refused(format!("{declared} declares it, outside of the project"));
        }
        let searched: Vec<&PathBuf> = match kind {
            Kind::Local => vec![&target.file],
            _ => files.iter().collect(),
        };
        let mut edits: BTreeMap<PathBuf, Vec<Edit>> = BTreeMap::new();
        for path in searched {
            let Some(meanings) = self.meanings_in(path, &target.file) else {
                continue;
            };
            if has_syntax_error(&self.texts.text(path).unwrap_or_default()) {
                return refused(format!("{} has a syntax error", path.display()));
            }
            for (start, meaning) in &meanings {
                let edit = |text: String| Edit {
                    start: *start,
                    end: start + word.len(),
                    text,
                };
                let edit = match meaning {
                    Meaning::Declared { place, .. } if *place == target => edit(new.to_string()),
                    Meaning::FieldAndLocal { field, .. } if *field == target => {
                        edit(format!("{new}: {word}"))
                    }
                    Meaning::FieldAndLocal { local, .. } if *local == target => {
                        edit(format!("{word}: {new}"))
                    }
                    Meaning::Unclear(unclear) if unclear.can_be(kind) && kind != Kind::Local => {
                        return refused(format!(
                            "the compiler cannot tell what the name means {}",
                            self.shown(path, *start)
                        ));
                    }
                    _ => continue,
                };
                edits.entry(path.clone()).or_default().push(edit);
            }
        }
        match self.conflict(&target, kind, new, &edits) {
            Some(reason) => refused(reason),
            None => Ok(edits),
        }
    }

    /// The meanings of the word in `path`, or `None` when it cannot name anything that
    /// the file `declaring` declares.
    fn meanings_in(&mut self, path: &Path, declaring: &Path) -> Option<BTreeMap<usize, Meaning>> {
        let word = self.word.clone();
        if self.texts.source(path, &word)?.words.is_empty() {
            return None;
        }
        self.look_at(path);
        let (program, meanings) = self.files.get(path)?;
        let is_loaded = program.map(|index| self.programs[index].0.has_file(declaring));
        (is_loaded != Some(false)).then(|| meanings.clone())
    }

    /// All places in `files` that name the declaration behind the word at `start` in
    /// `file`, and the declaration itself, which can be outside of `files`. A name that
    /// the compiler cannot tell is not there.
    pub fn uses(&mut self, file: &Path, start: usize, files: &[PathBuf]) -> Vec<Use> {
        let file = canonical_machine_path_buf(file);
        let target = match self.meaning(&file, start) {
            Some(Meaning::Declared { place, kind, .. }) => Meaning::new(place, kind),
            // The same choice as hover and "go to definition".
            Some(Meaning::FieldAndLocal { field, .. }) => Meaning::new(field, Kind::Field),
            Some(module @ Meaning::Module(Some(_))) => module,
            _ => return Vec::new(),
        };
        let (declaring, is_local) = match &target {
            Meaning::Declared { place, kind, .. } => (place.file.clone(), *kind == Kind::Local),
            Meaning::Module(Some(file)) => (file.clone(), false),
            _ => return Vec::new(),
        };
        let mut searched = BTreeSet::from([declaring.clone()]);
        if !is_local {
            searched.extend(files.iter().map(|it| canonical_machine_path_buf(it)));
        }
        let mut found = BTreeSet::new();
        self.add_uses(&target, &declaring, &searched, &mut found);
        if let Some(other) = self.other_name(&target) {
            self.look_for(&other);
            self.add_uses(&target, &declaring, &searched, &mut found);
        }
        found.into_iter().collect()
    }

    fn add_uses(
        &mut self,
        target: &Meaning,
        declaring: &Path,
        files: &BTreeSet<PathBuf>,
        found: &mut BTreeSet<Use>,
    ) {
        for path in files {
            // Tests and examples are programs of their own. Not all of them have to fit
            // into the memory at once.
            if self.programs.len() >= MAX_PROGRAMS {
                self.programs.clear();
                self.files.clear();
            }
            for (start, meaning) in self.meanings_in(path, declaring).unwrap_or_default() {
                let here = Place {
                    file: path.clone(),
                    start,
                };
                let is_declaration =
                    match (&meaning, target) {
                        (
                            Meaning::Declared { place, shown, .. },
                            Meaning::Declared { place: of, .. },
                        ) if place == of => *shown == here,
                        (
                            Meaning::FieldAndLocal { field, .. },
                            Meaning::Declared { place: of, .. },
                        ) if field == of => false,
                        (
                            Meaning::FieldAndLocal { local, .. },
                            Meaning::Declared { place: of, .. },
                        ) if local == of => true,
                        (Meaning::Module(Some(_)), Meaning::Module(_)) if meaning == *target => {
                            path == declaring && self.is_in_module_line(path, start)
                        }
                        _ => continue,
                    };
                found.insert(Use {
                    place: here,
                    end: start + self.word.len(),
                    is_declaration,
                });
            }
        }
    }

    /// Whether `start` is in the line `module a.b;` and not in an import.
    fn is_in_module_line(&mut self, file: &Path, start: usize) -> bool {
        let word = self.word.clone();
        let source = self.texts.source(file, &word);
        source.is_some_and(|source| {
            let mut lines = source.modules.iter().map(|(line, _)| line);
            let line = lines.find(|line| (line.start..line.end).contains(&start));
            line.is_some_and(|line| has_word_at(&source.text, line.start, "module"))
        })
    }

    /// The second name of a function of `std`: `v.len()` calls `vec_len` of `std.vec`.
    fn other_name(&self, target: &Meaning) -> Option<String> {
        let Meaning::Declared { place, .. } = target else {
            return None;
        };
        let text = self.texts.text(&place.file)?;
        let declared = text.get(place.start..)?;
        let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let declared = &declared[..declared.find(|c| !is_part(c)).unwrap_or(declared.len())];
        if declared != self.word {
            return Some(declared.to_string());
        }
        let module = place.file.file_stem()?.to_str()?;
        let path = format!("std.{module}");
        let mut programs = self.programs.iter();
        let is_std = programs.any(|(it, _)| it.files.get(&path) == Some(&place.file));
        let short = declared.strip_prefix(module)?.strip_prefix('_')?;
        is_std.then(|| short.to_string())
    }

    fn shown(&self, file: &Path, start: usize) -> String {
        let text = self.texts.text(file).unwrap_or_default();
        let before = &text[..start.min(text.len())];
        let line = before.matches('\n').count() + 1;
        let column = before.chars().rev().take_while(|c| *c != '\n').count() + 1;
        format!("at {}:{line}:{column}", file.display())
    }

    /// Why the new name would mean something else at one of the edited places, or
    /// would change what another name means.
    fn conflict(
        &self,
        target: &Place,
        kind: Kind,
        new: &str,
        edits: &BTreeMap<PathBuf, Vec<Edit>>,
    ) -> Option<String> {
        let is_used = |file: &Path, span: Span| {
            let source = Source::new(&self.texts.text(file)?, new);
            let start = source.find(span.start, span.end)?;
            Some(format!("`{new}` is used {}", self.shown(file, start)))
        };
        let (index, _) = self.files.get(&target.file)?;
        let program = &self.programs[(*index)?].0;
        let items = program.front.ast.items.iter().enumerate();
        let is_target = |span: Span| (span.start..span.end).contains(&target.start);
        let (_, declared) = items
            .filter(|(index, _)| program.files_of_items[*index] == target.file)
            .find(|(_, item)| is_target(item.span()))?;
        let taken = || Some(format!("`{new}` is declared already"));
        // `Low => ..` is a variant and `low => ..` a new variable.
        let is_capital = |name: &str| name.starts_with(char::is_uppercase);
        match (kind, is_capital(&self.word), is_capital(new)) {
            (Kind::Variant, true, false) => {
                return Some("a variant needs a capital letter, `x => ..` is a variable".into());
            }
            (Kind::Local, false, true) => {
                return Some("a variable needs a small letter, `X => ..` is a variant".into());
            }
            _ => {}
        }
        match (kind, declared) {
            (Kind::Local | Kind::Parameter, _) => {
                let functions = declared.functions().iter();
                let mut spans = functions.map(|it| it.span).filter(|span| is_target(*span));
                return is_used(&target.file, spans.next().unwrap_or(declared.span()));
            }
            (Kind::Field, ast::Item::Struct(def)) => {
                let mut fields = def.fields.iter();
                return fields.any(|it| it.name == new).then(taken).flatten();
            }
            (Kind::Variant, ast::Item::Enum(def))
                if def.variants.iter().any(|it| it.name == new) =>
            {
                return taken();
            }
            (Kind::Method | Kind::AssociatedType, _) => {
                return self.member_conflict(edits, kind, new)
            }
            (Kind::Item, ast::Item::Function(func)) => {
                if func.is_extern {
                    return Some("it is the name of a function in C".to_string());
                }
                if func.is_intrinsic {
                    return Some("the runtime has a function of this name".to_string());
                }
                if func.name == "main" && program.entry_file == target.file {
                    return Some("the program starts with it".to_string());
                }
            }
            _ => {}
        }
        for place in &self.taken {
            let edits = edits.get(&place.file).into_iter().flatten();
            if edits.into_iter().any(|edit| edit.start == place.start) {
                let shown = self.shown(&place.file, place.start);
                return Some(format!("`{new}` means something else {shown}"));
            }
        }
        let is_effect = matches!(declared, ast::Item::Effect(_));
        if is_effect && KNOWN_EFFECTS.contains(&new) {
            return Some(format!("`{new}` is an effect of the language"));
        }
        if !is_effect && is_builtin_type(new) {
            return Some(format!("`{new}` is a type of the language"));
        }
        for (program, _) in self
            .programs
            .iter()
            .filter(|(it, _)| it.has_file(&target.file))
        {
            let modules = program.modules();
            let mut names = type_names::Names::collect(&program.front.ast, &modules);
            let mut files = program.files_of_items.iter();
            let Some(item) = files.position(|it| *it == target.file) else {
                continue;
            };
            let own = names.module_of(item);
            for (index, file) in program.files_of_items.iter().enumerate() {
                let module = names.module_of(index);
                if type_names::is_std(&module) {
                    continue;
                }
                names.enter(module.clone());
                let is_near = module == own || names.imports(&own) || edits.contains_key(file);
                let is_seen = |group| match names.sees(new, group) {
                    Some(true) => is_near,
                    // The only declaration with this name in the program.
                    Some(false) => is_used(file, Span::new(0, usize::MAX)).is_some(),
                    None => false,
                };
                let is_taken = match is_effect {
                    // An effect that a module does not import has no meaning there.
                    true => is_near && names.sees(new, Group::Effects) == Some(true),
                    false => [Group::Types, Group::Traits, Group::Values]
                        .into_iter()
                        .any(is_seen),
                };
                if is_taken {
                    return Some(format!(
                        "`{new}` is declared already, and `{module}` sees it"
                    ));
                }
            }
        }
        None
    }

    /// A method, or an associated type, with the new name for one of the types that have
    /// the old one.
    fn member_conflict(
        &self,
        edits: &BTreeMap<PathBuf, Vec<Edit>>,
        kind: Kind,
        new: &str,
    ) -> Option<String> {
        let members = |item: &ast::Item| -> Vec<(String, Span)> {
            let types = match item {
                ast::Item::Trait(def) => &def.types[..],
                ast::Item::Impl(def) => &def.types,
                _ => &[],
            };
            match kind {
                Kind::AssociatedType => types.iter().map(|it| (it.name.clone(), it.span)).collect(),
                _ => (item.functions().iter())
                    .map(|it| (it.name.clone(), it.span))
                    .collect(),
            }
        };
        let has_new = |item: &ast::Item| members(item).iter().any(|(name, _)| name == new);
        for (program, _) in &self.programs {
            let owners = |item: &ast::Item| match item {
                ast::Item::Trait(def) => vec![def.name.clone()],
                ast::Item::Impl(def) => {
                    let is_param = |name: &str| def.generics.iter().any(|it| it.name == name);
                    let mut found = vec![def.trait_name.clone()];
                    for (place, arg) in def.trait_args.iter().enumerate() {
                        match &arg.kind {
                            // `impl[T] Show[T]` has its methods for every type.
                            ast::TypeKind::Named { name, .. } if is_param(name) => {
                                found.extend((place == 0).then(|| ALL_TYPES.to_string()));
                            }
                            ast::TypeKind::Named { name, .. } => found.push(name.clone()),
                            _ => {}
                        }
                    }
                    found
                }
                _ => Vec::new(),
            };
            let items = || program.front.ast.items.iter().enumerate();
            let is_changed = |index: usize, item: &ast::Item| {
                let edits = edits.get(&program.files_of_items[index]);
                edits.into_iter().flatten().any(|edit| {
                    members(item).iter().any(|(name, span)| {
                        *name == self.word && (span.start..span.end).contains(&edit.start)
                    })
                })
            };
            // An `impl` has the methods with a default body too.
            let traits_with = |is_wanted: &dyn Fn(usize, &ast::Item) -> bool| {
                let traits = items().filter_map(|(index, item)| match item {
                    ast::Item::Trait(def) if is_wanted(index, item) => Some(def.name.as_str()),
                    _ => None,
                });
                traits.collect::<BTreeSet<_>>()
            };
            let is_one_of = |traits: &BTreeSet<&str>, item: &ast::Item| {
                let ast::Item::Impl(def) = item else {
                    return false;
                };
                let name = def.trait_name.rsplit('.').next();
                !def.is_inherent && name.is_some_and(|name| traits.contains(name))
            };
            // A method hides the one with its name in a supertrait.
            let supertraits_of = |item| supertrait_names(&program.front.ast.items, item);
            let changed_traits = traits_with(&is_changed);
            let above_changed: BTreeSet<&str> = items()
                .filter(|(index, item)| is_changed(*index, item))
                .flat_map(|(_, item)| supertraits_of(item))
                .collect();
            let changed: BTreeSet<String> = items()
                .filter(|(index, item)| {
                    is_changed(*index, item) || is_one_of(&changed_traits, item)
                })
                .flat_map(|(_, item)| owners(item))
                .collect();
            let new_traits = traits_with(&|_, item| has_new(item));
            let mut related = BTreeSet::new();
            for (index, item) in items() {
                let is_above = matches!(item, ast::Item::Trait(def)
                    if above_changed.contains(def.name.as_str()));
                if is_above || !supertraits_of(item).is_disjoint(&changed_traits) {
                    related.insert(index);
                }
            }
            let meets_changed = |item: &ast::Item| {
                let mut owners = owners(item).into_iter();
                changed.contains(ALL_TYPES)
                    || owners.any(|it| it == ALL_TYPES || changed.contains(&it))
            };
            let taken = items().find(|(index, item)| {
                (has_new(item) || is_one_of(&new_traits, item))
                    && (related.contains(index) || meets_changed(item))
            });
            if let Some((index, _)) = taken {
                let file = program.files_of_items[index].display();
                return Some(format!("{file} declares `{new}` for the same type"));
            }
        }
        None
    }
}

/// Stands for the owner of the methods of an `impl` for all types.
const ALL_TYPES: &str = "*";

/// The names of the supertraits that a trait declares. A bound of its first type
/// parameter is one too.
fn written_supertraits(item: &ast::Item) -> Vec<&str> {
    let ast::Item::Trait(def) = item else {
        return Vec::new();
    };
    let bounds = def.generics.first().into_iter().flat_map(|it| &it.bounds);
    let names = def.supertraits.iter().map(|it| &it.name).chain(bounds);
    names.map(String::as_str).collect()
}

/// The names of the supertraits of the trait `item` and of theirs.
fn supertrait_names<'a>(items: &'a [ast::Item], item: &'a ast::Item) -> BTreeSet<&'a str> {
    let mut found = BTreeSet::new();
    let mut open = written_supertraits(item);
    while let Some(name) = open.pop() {
        let name = name.rsplit('.').next().unwrap_or(name);
        if found.insert(name) {
            let named = items
                .iter()
                .filter(|it| matches!(it, ast::Item::Trait(def) if def.name == name));
            open.extend(named.flat_map(written_supertraits));
        }
    }
    found
}

fn is_first_letter(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic()
}

fn has_syntax_error(text: &str) -> bool {
    let (_, diagnostics) = parser::parse(text, "");
    diagnostics.iter().any(Diagnostic::is_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: (&str, &str) = (
        "liyana.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n",
    );

    /// Two modules with a type, a function, a method and a field of one name.
    const EQUAL_NAMES: &[(&str, &str)] = &[
        (
            "src/a/util.liy",
            "module a.util;\n\
             pub struct Id { pub n: Int } invariant n > 0\n\
             impl Id { pub fn half(self) -> Int { self.n / 2 } }\n\
             pub fn make(n: Int) -> Id { Id { n: n } }\n",
        ),
        (
            "src/b/util.liy",
            "module b.util;\n\
             pub struct Id { pub n: Int } invariant n > 0\n\
             impl Id { pub fn half(self) -> Int { self.n / 2 } }\n\
             pub fn make(n: Int) -> Id { Id { n: n } }\n",
        ),
        (
            "src/main.liy",
            "module app.main;\n\
             import a.util;\n\
             import b.util;\n\
             fn main() -> Int {\n\
             \x20   let x: a.util.Id = a.util.make(4);\n\
             \x20   let y: b.util.Id = b.util.make(6);\n\
             \x20   x.half() + y.half() + x.n + y.n\n\
             }\n",
        ),
    ];

    struct Project {
        dir: tempfile::TempDir,
        files: Vec<PathBuf>,
    }

    impl Project {
        fn new(files: &[(&str, &str)]) -> Self {
            let dir = tempfile::tempdir().expect("folder");
            let mut paths = Vec::new();
            for (name, text) in files.iter().chain([&MANIFEST]) {
                let path = dir.path().join(name);
                fs::create_dir_all(path.parent().expect("parent")).expect("folder");
                fs::write(&path, text).expect("file");
                if crate::source_files::is_source(&path) {
                    paths.push(path);
                }
            }
            Self { dir, files: paths }
        }

        /// The file `name` and the place of `^` in `mark`, the text around it.
        fn find(&self, name: &str, mark: &str) -> (PathBuf, usize, String) {
            let path = self.dir.path().join(name);
            let text = fs::read_to_string(&path).expect("file");
            let (before, after) = mark.split_once('^').expect("mark");
            let start = text.find(&format!("{before}{after}"));
            let start = start.unwrap_or_else(|| panic!("no `{mark}` in {name}")) + before.len();
            let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
            let word = text[start..].chars().take_while(|c| is_part(*c)).collect();
            (path, start, word)
        }

        fn rename(&self, name: &str, mark: &str, new: &str) -> Result<Sources, String> {
            let (path, start, word) = self.find(name, mark);
            let mut names = Names::new(&word, Sources::new());
            let edits = names.rename(&path, start, new, &self.files)?;
            let texts = edits.into_iter().map(|(file, edits)| {
                let mut text = fs::read_to_string(&file).expect("file");
                for edit in edits.iter().rev() {
                    text.replace_range(edit.start..edit.end, &edit.text);
                }
                (file, text)
            });
            Ok(texts.collect())
        }

        /// Renames, checks that the program still compiles, and gives the lines
        /// that changed.
        #[track_caller]
        fn changed_lines(&self, name: &str, mark: &str, new: &str) -> Vec<String> {
            let texts = match self.rename(name, mark, new) {
                Ok(texts) => texts,
                Err(reason) => panic!("{mark}: {reason}"),
            };
            for texts in [&Sources::new(), &texts] {
                let entry = self.dir.path().join("src/main.liy");
                let front = run_frontend_with_sources(&entry, FrontendOptions::default(), texts);
                let diagnostics = front.expect("program").diagnostics;
                let errors = diagnostics.iter().filter(|it| it.is_error());
                let errors: Vec<_> = errors.map(|it| (it.code.as_str(), &it.message)).collect();
                assert!(errors.is_empty(), "{errors:?} in {texts:#?}");
            }
            let root = canonical_machine_path_buf(self.dir.path()).join("src");
            let mut lines = Vec::new();
            for (file, text) in &texts {
                let old = fs::read_to_string(file).expect("file");
                let file = file.strip_prefix(&root).expect("file of the project");
                let lines_of_file = old
                    .lines()
                    .zip(text.lines())
                    .filter(|(old, new)| old != new);
                lines.extend(lines_of_file.map(|(_, new)| {
                    let file = file.display().to_string().replace('\\', "/");
                    format!("{file}: {}", new.trim())
                }));
            }
            lines
        }

        #[track_caller]
        fn refusal(&self, name: &str, mark: &str, new: &str) -> String {
            match self.rename(name, mark, new) {
                Ok(texts) => panic!("{mark}: {texts:#?}"),
                Err(reason) => reason,
            }
        }
    }

    fn one_file(text: &str) -> Project {
        Project::new(&[("src/main.liy", text)])
    }

    #[test]
    fn a_rename_leaves_the_equal_name_of_another_module() {
        let project = Project::new(EQUAL_NAMES);
        let cases: &[(&str, &str, &[&str])] = &[
            (
                "src/b/util.liy",
                "struct ^Id",
                &[
                    "b/util.liy: pub struct Fresh { pub n: Int } invariant n > 0",
                    "b/util.liy: impl Fresh { pub fn half(self) -> Int { self.n / 2 } }",
                    "b/util.liy: pub fn make(n: Int) -> Fresh { Fresh { n: n } }",
                    "main.liy: let y: b.util.Fresh = b.util.make(6);",
                ],
            ),
            (
                "src/main.liy",
                "= b.util.^make",
                &[
                    "b/util.liy: pub fn Fresh(n: Int) -> Id { Id { n: n } }",
                    "main.liy: let y: b.util.Id = b.util.Fresh(6);",
                ],
            ),
            (
                "src/main.liy",
                "y.^half",
                &[
                    "b/util.liy: impl Id { pub fn Fresh(self) -> Int { self.n / 2 } }",
                    "main.liy: x.half() + y.Fresh() + x.n + y.n",
                ],
            ),
            (
                "src/b/util.liy",
                "self.^n",
                &[
                    "b/util.liy: pub struct Id { pub Fresh: Int } invariant Fresh > 0",
                    "b/util.liy: impl Id { pub fn half(self) -> Int { self.Fresh / 2 } }",
                    "b/util.liy: pub fn make(n: Int) -> Id { Id { Fresh: n } }",
                    "main.liy: x.half() + y.half() + x.n + y.Fresh",
                ],
            ),
            (
                "src/b/util.liy",
                "make(^n",
                &["b/util.liy: pub fn make(Fresh: Int) -> Id { Id { n: Fresh } }"],
            ),
        ];
        for (file, mark, expected) in cases {
            assert_eq!(
                project.changed_lines(file, mark, "Fresh"),
                *expected,
                "{mark}"
            );
        }
    }

    #[test]
    fn a_rename_of_a_variable_stays_in_its_scope() {
        let project = one_file(
            "module app.main;\n\
             struct P { x: Int, y: Int }\n\
             fn other(x: Int) -> Int { x }\n\
             fn add(a: Int, x: Int) -> Int { a + x }\n\
             fn main() -> Int {\n\
             \x20   let p = P { x: 1, y: 2 }; // x\n\
             \x20   let x = p.x + other(3);\n\
             \x20   let text = f\"x {x} {p.x + x} {\"x}\"} {\\\"x\\\"} {f\"x {x}\"}\";\n\
             \x20   let twice = |y: Int| y + x;\n\
             \x20   if text == \"x\" { return 1; };\n\
             \x20   let x = x + add(1, x: x);\n\
             \x20   match p { P { x, y } => x + y + twice(x) } + x\n\
             }\n",
        );
        assert_eq!(
            project.changed_lines("src/main.liy", "let ^x = p.x", "v"),
            [
                "main.liy: let v = p.x + other(3);",
                "main.liy: let text = f\"x {v} {p.x + v} {\"x}\"} {\\\"x\\\"} {f\"x {v}\"}\";",
                "main.liy: let twice = |y: Int| y + v;",
                "main.liy: let x = v + add(1, x: v);",
            ]
        );
        assert_eq!(
            project.changed_lines("src/main.liy", "let ^x = x", "v"),
            [
                "main.liy: let v = x + add(1, x: x);",
                "main.liy: match p { P { x, y } => x + y + twice(x) } + v",
            ]
        );
        assert_eq!(
            project.changed_lines("src/main.liy", "=> ^x", "v"),
            ["main.liy: match p { P { x: v, y } => v + y + twice(v) } + x"]
        );
        assert_eq!(
            project.changed_lines("src/main.liy", "{ ^x: Int, y", "v"),
            [
                "main.liy: struct P { v: Int, y: Int }",
                "main.liy: let p = P { v: 1, y: 2 }; // x",
                "main.liy: let x = p.v + other(3);",
                "main.liy: let text = f\"x {x} {p.v + x} {\"x}\"} {\\\"x\\\"} {f\"x {x}\"}\";",
                "main.liy: match p { P { v: x, y } => x + y + twice(x) } + x",
            ]
        );
        assert_eq!(
            project.changed_lines("src/main.liy", "a: Int, ^x", "v"),
            [
                "main.liy: fn add(a: Int, v: Int) -> Int { a + v }",
                "main.liy: let x = x + add(1, v: x);",
            ]
        );
    }

    #[test]
    fn a_rename_finds_variables_of_every_pattern() {
        let project = one_file(
            "module app.main;\n\
             import std.vec;\n\
             struct P { x: Int, y: Int }\n\
             enum E { A(Int), B(Int), C { k: Int } }\n\
             fn pick(e: E) -> Int {\n\
             \x20   match e { E::A(k) | E::B(k) => k, C { k } => k + 1 }\n\
             }\n\
             fn first(v: Vec[Int]) -> Int {\n\
             \x20   let Some(k) = vec.get(v, 0) else { return 0; };\n\
             \x20   k\n\
             }\n\
             fn main() -> Int {\n\
             \x20   let P { x: k, y } = P { x: 1, y: 2 };\n\
             \x20   let (n, m) = (k, y);\n\
             \x20   let mut sum = n + m;\n\
             \x20   for k in [1, 2] { sum = sum + k; };\n\
             \x20   if let Some(k) = vec.get([1], 0) { sum += k; };\n\
             \x20   sum + pick(E::A(k)) + first([k])\n\
             }\n",
        );
        let cases: &[(&str, &[&str])] = &[
            (
                "A(^k)",
                &["main.liy: match e { E::A(q) | E::B(q) => q, C { k } => k + 1 }"],
            ),
            (
                "=> ^k + 1",
                &["main.liy: match e { E::A(k) | E::B(k) => k, C { k: q } => q + 1 }"],
            ),
            (
                "C { ^k: Int",
                &[
                    "main.liy: enum E { A(Int), B(Int), C { q: Int } }",
                    "main.liy: match e { E::A(k) | E::B(k) => k, C { q: k } => k + 1 }",
                ],
            ),
            (
                "Some(^k) = vec.get(v",
                &[
                    "main.liy: let Some(q) = vec.get(v, 0) else { return 0; };",
                    "main.liy: q",
                ],
            ),
            (
                "x: ^k, y",
                &[
                    "main.liy: let P { x: q, y } = P { x: 1, y: 2 };",
                    "main.liy: let (n, m) = (q, y);",
                    "main.liy: sum + pick(E::A(q)) + first([q])",
                ],
            ),
            (
                "for ^k in",
                &["main.liy: for q in [1, 2] { sum = sum + q; };"],
            ),
            (
                "Some(^k) = vec.get([1]",
                &["main.liy: if let Some(q) = vec.get([1], 0) { sum += q; };"],
            ),
            (
                "k, ^y } =",
                &[
                    "main.liy: let P { x: k, y: q } = P { x: 1, y: 2 };",
                    "main.liy: let (n, m) = (k, q);",
                ],
            ),
            (
                "let mut ^sum",
                &[
                    "main.liy: let mut q = n + m;",
                    "main.liy: for k in [1, 2] { q = q + k; };",
                    "main.liy: if let Some(k) = vec.get([1], 0) { q += k; };",
                    "main.liy: q + pick(E::A(k)) + first([k])",
                ],
            ),
        ];
        for (mark, expected) in cases {
            assert_eq!(
                project.changed_lines("src/main.liy", mark, "q"),
                *expected,
                "{mark}"
            );
        }
    }

    #[test]
    fn a_rename_covers_newtypes_and_their_patterns() {
        let project = one_file(
            "module app.main;\n\
             newtype UserId = Int;\n\
             struct Two(Int, UserId);\n\
             const ROOT: UserId = UserId(0);\n\
             const FIRST: Int = ROOT.0 + 1;\n\
             fn add(two: Two) -> Int {\n\
             \x20   let Two(a, UserId(b)) = two;\n\
             \x20   let UserId(c): UserId = ROOT;\n\
             \x20   let UserId(_) = ROOT;\n\
             \x20   a + b + c\n\
             }\n\
             fn main() -> Int { add(Two(FIRST, UserId(2))) }\n",
        );
        let cases: &[(&str, &str, &[&str])] = &[
            (
                "newtype ^UserId",
                "Q",
                &[
                    "main.liy: newtype Q = Int;",
                    "main.liy: struct Two(Int, Q);",
                    "main.liy: const ROOT: Q = Q(0);",
                    "main.liy: let Two(a, Q(b)) = two;",
                    "main.liy: let Q(c): Q = ROOT;",
                    "main.liy: let Q(_) = ROOT;",
                    "main.liy: fn main() -> Int { add(Two(FIRST, Q(2))) }",
                ],
            ),
            (
                "struct ^Two",
                "Q",
                &[
                    "main.liy: struct Q(Int, UserId);",
                    "main.liy: fn add(two: Q) -> Int {",
                    "main.liy: let Q(a, UserId(b)) = two;",
                    "main.liy: fn main() -> Int { add(Q(FIRST, UserId(2))) }",
                ],
            ),
            (
                "UserId(^b)",
                "q",
                &[
                    "main.liy: let Two(a, UserId(q)) = two;",
                    "main.liy: a + q + c",
                ],
            ),
            (
                "UserId(^c)",
                "q",
                &[
                    "main.liy: let UserId(q): UserId = ROOT;",
                    "main.liy: a + b + q",
                ],
            ),
            (
                "(two: Two) -> Int {\n    let Two(^a",
                "q",
                &[
                    "main.liy: let Two(q, UserId(b)) = two;",
                    "main.liy: q + b + c",
                ],
            ),
            (
                "const ^ROOT",
                "Q",
                &[
                    "main.liy: const Q: UserId = UserId(0);",
                    "main.liy: const FIRST: Int = Q.0 + 1;",
                    "main.liy: let UserId(c): UserId = Q;",
                    "main.liy: let UserId(_) = Q;",
                ],
            ),
        ];
        for (mark, new, expected) in cases {
            assert_eq!(
                project.changed_lines("src/main.liy", mark, new),
                *expected,
                "{mark}"
            );
        }
    }

    #[test]
    fn a_rename_covers_types_with_a_condition() {
        let project = one_file(
            "module app.main;\n\
             const LOW: Int = 1;\n\
             type Port = Int where LOW <= self && is_low(self);\n\
             newtype Rank = Int where self > LOW;\n\
             fn is_low(n: Int) -> Bool { n < 9 }\n\
             fn next(port: Port) -> Option[Port] { Port::try_new(port + 1) }\n\
             fn read(port: Port) -> Int { match port { Port(n) => n } }\n\
             fn main() -> Int { let r = Rank::try_new(3); read(Port(LOW)) }\n",
        );
        let cases: &[(&str, &str, &[&str])] = &[
            (
                "type ^Port",
                "Q",
                &[
                    "main.liy: type Q = Int where LOW <= self && is_low(self);",
                    "main.liy: fn next(port: Q) -> Option[Q] { Q::try_new(port + 1) }",
                    "main.liy: fn read(port: Q) -> Int { match port { Q(n) => n } }",
                    "main.liy: fn main() -> Int { let r = Rank::try_new(3); read(Q(LOW)) }",
                ],
            ),
            (
                "newtype ^Rank",
                "Q",
                &[
                    "main.liy: newtype Q = Int where self > LOW;",
                    "main.liy: fn main() -> Int { let r = Q::try_new(3); read(Port(LOW)) }",
                ],
            ),
            (
                "const ^LOW",
                "Q",
                &[
                    "main.liy: const Q: Int = 1;",
                    "main.liy: type Port = Int where Q <= self && is_low(self);",
                    "main.liy: newtype Rank = Int where self > Q;",
                    "main.liy: fn main() -> Int { let r = Rank::try_new(3); read(Port(Q)) }",
                ],
            ),
            (
                "fn ^is_low",
                "q",
                &[
                    "main.liy: type Port = Int where LOW <= self && q(self);",
                    "main.liy: fn q(n: Int) -> Bool { n < 9 }",
                ],
            ),
        ];
        for (mark, new, expected) in cases {
            assert_eq!(
                project.changed_lines("src/main.liy", mark, new),
                *expected,
                "{mark}"
            );
        }
    }

    #[test]
    fn a_rename_keeps_the_methods_of_a_trait_together() {
        let project = Project::new(&[
            (
                "src/shapes.liy",
                "module shapes;\n\
                 pub trait Area[T] { fn area(self: T) -> Int; }\n\
                 pub struct Square { pub side: Int }\n\
                 pub struct Room { pub area: Int }\n\
                 impl Area[Square] { fn area(self: Square) -> Int { self.side * self.side } }\n\
                 impl Area[Room] { fn area(self: Room) -> Int { self.area } }\n\
                 pub fn twice[T: Area](of: T) -> Int { of.area() * 2 }\n",
            ),
            (
                "src/main.liy",
                "module app.main;\n\
                 import shapes;\n\
                 fn main() -> Int {\n\
                 \x20   let room = Room { area: 3 };\n\
                 \x20   let area = Square { side: 2 }.area();\n\
                 \x20   shapes.twice(of: room) + area\n\
                 }\n",
            ),
        ]);
        let expected = [
            "main.liy: let area = Square { side: 2 }.size();",
            "shapes.liy: pub trait Area[T] { fn size(self: T) -> Int; }",
            "shapes.liy: impl Area[Square] { fn size(self: Square) -> Int { self.side * self.side } }",
            "shapes.liy: impl Area[Room] { fn size(self: Room) -> Int { self.area } }",
            "shapes.liy: pub fn twice[T: Area](of: T) -> Int { of.size() * 2 }",
        ];
        for (file, mark) in [
            ("src/shapes.liy", "{ fn ^area(self: T)"),
            ("src/shapes.liy", "{ fn ^area(self: Room)"),
            ("src/main.liy", "}.^area()"),
        ] {
            assert_eq!(
                project.changed_lines(file, mark, "size"),
                expected,
                "{mark}"
            );
        }
        assert_eq!(
            project.changed_lines("src/shapes.liy", "trait ^Area", "Surface"),
            [
                "shapes.liy: pub trait Surface[T] { fn area(self: T) -> Int; }",
                "shapes.liy: impl Surface[Square] { fn area(self: Square) -> Int { self.side * self.side } }",
                "shapes.liy: impl Surface[Room] { fn area(self: Room) -> Int { self.area } }",
                "shapes.liy: pub fn twice[T: Surface](of: T) -> Int { of.area() * 2 }",
            ]
        );
        assert_eq!(
            project.changed_lines("src/main.liy", "twice(^of", "what"),
            [
                "main.liy: shapes.twice(what: room) + area",
                "shapes.liy: pub fn twice[T: Area](what: T) -> Int { what.area() * 2 }",
            ]
        );
        assert_eq!(
            project.changed_lines("src/shapes.liy", "twice[^T", "S"),
            ["shapes.liy: pub fn twice[S: Area](of: S) -> Int { of.area() * 2 }"]
        );
    }

    #[test]
    fn a_rename_covers_the_default_bodies_of_a_trait() {
        let project = Project::new(&[
            (
                "src/shapes.liy",
                "module shapes;\n\
                 pub struct Room { pub area: Int }\n\
                 pub trait Shape[T] {\n\
                 \x20   fn area(self: T) -> Int;\n\
                 \x20   fn twice(self: T, area: Int) -> Int { let n = self.area(); n + area }\n\
                 }\n\
                 pub trait Size { fn len(self) -> Int { self.half() * 2 } fn half(self) -> Int; }\n",
            ),
            (
                "src/main.liy",
                "module app.main;\n\
                 import shapes;\n\
                 impl Shape[Room] { fn area(self: Room) -> Int { self.area } }\n\
                 struct Square { side: Int }\n\
                 impl Shape[Square] {\n\
                 \x20   fn area(self: Square) -> Int { self.side }\n\
                 \x20   fn twice(self: Square, by: Int) -> Int { by }\n\
                 }\n\
                 impl Square { fn edge(self) -> Int { self.side } }\n\
                 impl Room { fn edge(self) -> Int { self.area } }\n\
                 fn main() -> Int { Room { area: 3 }.twice(1) + Square { side: 1 }.twice(1) }\n",
            ),
        ]);
        let expected = [
            "main.liy: fn double(self: Square, by: Int) -> Int { by }",
            "main.liy: fn main() -> Int { Room { area: 3 }.double(1) + Square { side: 1 }.double(1) }",
            "shapes.liy: fn double(self: T, area: Int) -> Int { let n = self.area(); n + area }",
        ];
        for (file, mark) in [
            ("src/shapes.liy", "fn ^twice"),
            ("src/main.liy", "fn ^twice"),
            ("src/main.liy", "3 }.^twice"),
        ] {
            assert_eq!(
                project.changed_lines(file, mark, "double"),
                expected,
                "{mark}"
            );
        }
        assert_eq!(
            project.changed_lines("src/shapes.liy", "fn ^area", "size"),
            [
                "main.liy: impl Shape[Room] { fn size(self: Room) -> Int { self.area } }",
                "main.liy: fn size(self: Square) -> Int { self.side }",
                "shapes.liy: fn size(self: T) -> Int;",
                "shapes.liy: fn twice(self: T, area: Int) -> Int { let n = self.size(); n + area }",
            ]
        );
        assert_eq!(
            project.changed_lines("src/shapes.liy", "fn ^half", "part"),
            ["shapes.liy: pub trait Size { fn len(self) -> Int { self.part() * 2 } fn part(self) -> Int; }"]
        );
        // `Room` has the default `twice` and its own `edge`.
        for (file, mark, new) in [
            ("src/main.liy", "impl Room { fn ^edge", "twice"),
            ("src/shapes.liy", "fn ^twice", "edge"),
        ] {
            let reason = project.refusal(file, mark, new);
            assert!(reason.contains("for the same type"), "{mark}: {reason}");
        }
    }

    #[test]
    fn a_rename_covers_the_constants_of_types() {
        let project = Project::new(&[
            (
                "src/shapes.liy",
                "module shapes;\n\
                 pub trait Packet[T] {\n\
                 \x20   const SIZE: Int;\n\
                 \x20   const LIMIT: Int = Self::SIZE * 8;\n\
                 \x20   fn zero() -> T;\n\
                 }\n\
                 pub struct Header { pub n: Int }\n\
                 impl Packet[Header] { const SIZE: Int = 12; fn zero() -> Header { Header { n: Self::SIZE } } }\n",
            ),
            (
                "src/main.liy",
                "module app.main;\n\
                 import shapes;\n\
                 struct Pair[T] { a: T }\n\
                 impl[T: Packet] Packet[Pair[T]] { const SIZE: Int = T::SIZE * 2; fn zero() -> Pair[T] { Pair { a: T::zero() } } }\n\
                 impl Pair[Int] { const DEEP: Int = 1; }\n\
                 fn size[T: Packet](x: T) -> Int { T::SIZE + Packet::SIZE::[T] }\n\
                 const ALL: Int = Header::SIZE + Pair::DEEP;\n\
                 fn main() -> Int { size(Header { n: 1 }) + Header::LIMIT + shapes.Header::SIZE }\n",
            ),
        ]);
        let expected = [
            "main.liy: const ALL: Int = Header::WIDTH + Pair::DEEP;",
            "main.liy: fn main() -> Int { size(Header { n: 1 }) + Header::LIMIT + shapes.Header::WIDTH }",
            "main.liy: fn size[T: Packet](x: T) -> Int { T::WIDTH + Packet::WIDTH::[T] }",
            "main.liy: impl[T: Packet] Packet[Pair[T]] { const WIDTH: Int = T::WIDTH * 2; fn zero() -> Pair[T] { Pair { a: T::zero() } } }",
            "shapes.liy: const LIMIT: Int = Self::WIDTH * 8;",
            "shapes.liy: const WIDTH: Int;",
            "shapes.liy: impl Packet[Header] { const WIDTH: Int = 12; fn zero() -> Header { Header { n: Self::WIDTH } } }",
        ];
        for (file, mark) in [
            ("src/shapes.liy", "const ^SIZE"),
            ("src/main.liy", "{ T::^SIZE"),
            ("src/main.liy", "Packet::^SIZE"),
            ("src/main.liy", "= Header::^SIZE"),
        ] {
            let mut changed = project.changed_lines(file, mark, "WIDTH");
            changed.sort();
            assert_eq!(changed, expected, "{mark}");
        }
        assert_eq!(
            project.changed_lines("src/main.liy", "Pair::^DEEP", "LOW"),
            [
                "main.liy: impl Pair[Int] { const LOW: Int = 1; }",
                "main.liy: const ALL: Int = Header::SIZE + Pair::LOW;",
            ]
        );
        assert_eq!(
            project
                .changed_lines("src/main.liy", "a: T::^zero", "empty")
                .len(),
            3
        );
        let reason = project.refusal("src/shapes.liy", "const ^LIMIT", "SIZE");
        assert!(
            reason.contains("declares `SIZE` for the same type"),
            "{reason}"
        );
    }

    #[test]
    fn a_rename_covers_associated_types() {
        let project = Project::new(&[
            (
                "src/shapes.liy",
                "module shapes;\n\
                 pub trait Show[T] { fn show(self: T) -> String; }\n\
                 pub trait Source[S] {\n\
                 \x20   type Item: Show;\n\
                 \x20   fn pull(self: S) -> Self::Item;\n\
                 }\n\
                 pub struct Item { pub n: Int }\n\
                 impl Show[Item] { fn show(self: Item) -> String { \"\" } }\n",
            ),
            (
                "src/main.liy",
                "module app.main;\n\
                 import shapes;\n\
                 trait Deep[D] { type Inner: Source; type Other; fn inner(self: D) -> Self::Inner; }\n\
                 trait Near[N]: Source[N] { type Side; }\n\
                 struct Tap { n: Int }\n\
                 impl Source[Tap] { type Item = Item; fn pull(self: Tap) -> Self::Item { Item { n: self.n } } }\n\
                 fn one[S: Source](s: S) -> S::Item { s.pull() }\n\
                 fn two[S: Source[Item = Item]](s: S) -> Item where S::Item: Show { s.pull() }\n\
                 fn three[D: Deep](d: D) -> D::Inner::Item { d.inner().pull() }\n\
                 fn four(a: Tap::Item, b: Source[Tap]::Item) -> Int { a.n + b.n }\n\
                 fn main() -> Int { four(one(Tap { n: 1 }), two(Tap { n: 2 })) }\n",
            ),
        ]);
        let expected = [
            "main.liy: fn four(a: Tap::Out, b: Source[Tap]::Out) -> Int { a.n + b.n }",
            "main.liy: fn one[S: Source](s: S) -> S::Out { s.pull() }",
            "main.liy: fn three[D: Deep](d: D) -> D::Inner::Out { d.inner().pull() }",
            "main.liy: fn two[S: Source[Out = Item]](s: S) -> Item where S::Out: Show { s.pull() }",
            "main.liy: impl Source[Tap] { type Out = Item; fn pull(self: Tap) -> Self::Out { Item { n: self.n } } }",
            "shapes.liy: fn pull(self: S) -> Self::Out;",
            "shapes.liy: type Out: Show;",
        ];
        for (file, mark) in [
            ("src/shapes.liy", "type ^Item"),
            ("src/main.liy", "{ type ^Item"),
            ("src/main.liy", "Self::^Item"),
            ("src/main.liy", "Source[^Item"),
            ("src/main.liy", "where S::^Item"),
            ("src/main.liy", "Inner::^Item"),
            ("src/main.liy", "Source[Tap]::^Item"),
        ] {
            let mut changed = project.changed_lines(file, mark, "Out");
            changed.sort();
            assert_eq!(changed, expected, "{mark}");
        }
        assert_eq!(
            project.changed_lines("src/main.liy", "D::^Inner", "Below"),
            [
                "main.liy: trait Deep[D] { type Below: Source; type Other; fn inner(self: D) -> Self::Below; }",
                "main.liy: fn three[D: Deep](d: D) -> D::Below::Item { d.inner().pull() }",
            ]
        );
        // The struct has the same name.
        assert_eq!(
            project
                .changed_lines("src/shapes.liy", "struct ^Item", "Thing")
                .len(),
            4
        );
        for (mark, new) in [("D::^Inner", "Other"), ("type ^Side", "Item")] {
            let reason = project.refusal("src/main.liy", mark, new);
            let part = format!("declares `{new}` for the same type");
            assert!(reason.contains(&part), "{reason}");
        }
    }

    #[test]
    fn a_rename_covers_supertraits() {
        let project = Project::new(&[
            (
                "src/shapes.liy",
                "module shapes;\n\
                 pub trait Base { fn area(self) -> Int; fn name(self) -> Int { self.area() } }\n\
                 pub trait Convert[T, U] { fn convert(self: T) -> U; }\n\
                 pub struct Mile { pub n: Int }\n",
            ),
            (
                "src/main.liy",
                "module app.main;\n\
                 import shapes;\n\
                 trait Left: Base { fn area(self) -> Int { 1 } }\n\
                 trait Right: shapes.Base { fn turn(self) -> Int { self.area() } }\n\
                 trait Note[T] { fn note(self: T) -> Int; }\n\
                 trait Solid[T: Note]: Left + Right + Convert[T, Mile] {\n\
                 \x20   fn volume(self: T) -> Int { self.area() + self.name() + self.convert().n }\n\
                 }\n\
                 fn wide(x: dyn Right) -> Int { x.name() + x.area() }\n\
                 fn both[T: Solid](x: T) -> Int { x.turn() + x.name() + x.note() }\n\
                 fn main() -> Int { 0 }\n",
            ),
        ]);
        let changed = |mark: &str, new: &str| {
            let mut lines = project.changed_lines("src/main.liy", mark, new);
            lines.sort();
            lines
        };
        assert_eq!(
            changed("Left: ^Base", "Root"),
            [
                "main.liy: trait Left: Root { fn area(self) -> Int { 1 } }",
                "main.liy: trait Right: shapes.Root { fn turn(self) -> Int { self.area() } }",
                "shapes.liy: pub trait Root { fn area(self) -> Int; fn name(self) -> Int { self.area() } }",
            ]
        );
        assert_eq!(
            changed("trait ^Right", "Side"),
            [
                "main.liy: fn wide(x: dyn Side) -> Int { x.name() + x.area() }",
                "main.liy: trait Side: shapes.Base { fn turn(self) -> Int { self.area() } }",
                "main.liy: trait Solid[T: Note]: Left + Side + Convert[T, Mile] {",
            ]
        );
        assert_eq!(
            changed("Convert[T, ^Mile]", "Metre"),
            [
                "main.liy: trait Solid[T: Note]: Left + Right + Convert[T, Metre] {",
                "shapes.liy: pub struct Metre { pub n: Int }",
            ]
        );
        assert_eq!(
            changed("trait ^Note", "Memo"),
            [
                "main.liy: trait Memo[T] { fn note(self: T) -> Int; }",
                "main.liy: trait Solid[T: Memo]: Left + Right + Convert[T, Mile] {",
            ]
        );
        assert_eq!(
            changed("x.^note()", "memo"),
            [
                "main.liy: fn both[T: Solid](x: T) -> Int { x.turn() + x.name() + x.memo() }",
                "main.liy: trait Note[T] { fn memo(self: T) -> Int; }",
            ]
        );
        // `area` of `Left` hides the one of `Base` in `Solid`, but not in `Right`.
        assert_eq!(
            changed("{ self.^area() + self.name()", "size"),
            [
                "main.liy: fn volume(self: T) -> Int { self.size() + self.name() + self.convert().n }",
                "main.liy: trait Left: Base { fn size(self) -> Int { 1 } }",
            ]
        );
        assert_eq!(
            changed("x.name() + x.^area()", "size"),
            [
                "main.liy: fn wide(x: dyn Right) -> Int { x.name() + x.size() }",
                "main.liy: trait Right: shapes.Base { fn turn(self) -> Int { self.size() } }",
                "shapes.liy: pub trait Base { fn size(self) -> Int; fn name(self) -> Int { self.size() } }",
            ]
        );
        assert_eq!(
            changed("x.turn() + x.^name()", "text"),
            [
                "main.liy: fn both[T: Solid](x: T) -> Int { x.turn() + x.text() + x.note() }",
                "main.liy: fn volume(self: T) -> Int { self.area() + self.text() + self.convert().n }",
                "main.liy: fn wide(x: dyn Right) -> Int { x.text() + x.area() }",
                "shapes.liy: pub trait Base { fn area(self) -> Int; fn text(self) -> Int { self.area() } }",
            ]
        );
        // The new name would hide a method of a supertrait, or the other way round.
        for (file, mark, new) in [
            ("src/main.liy", "fn ^volume", "name"),
            ("src/shapes.liy", "fn ^name", "volume"),
        ] {
            let reason = project.refusal(file, mark, new);
            assert!(reason.contains("for the same type"), "{mark}: {reason}");
        }
        // `Left` and `Right` have nothing to do with each other.
        assert_eq!(changed("fn ^turn", "other").len(), 2);
    }

    #[test]
    fn a_rename_keeps_equal_method_names_of_several_traits_apart() {
        let project = one_file(
            "module app.main;\n\
             trait Plain[T] { fn label(self: T) -> Int; fn pick[U](self: T, a: U, b: U) -> U; }\n\
             trait Fancy[T] { fn label(self: T) -> Int; }\n\
             trait To[T, U] { fn to(self: T) -> U; }\n\
             trait ToInt[T]: To[T, Int];\n\
             struct Card { n: Int }\n\
             impl Card { fn label(self) -> Int { self.n } fn of(n: Int) -> Self { Self { n: n } } }\n\
             impl Plain[Card] {\n\
             \x20   fn label(self: Self) -> Int { let Self { n } = self; Self::of(n).n + 1 }\n\
             \x20   fn pick[V](self: Self, a: V, b: V) -> V { if self.n > 1 { a } else { b } }\n\
             }\n\
             impl Fancy[Card] { fn label(self: Self) -> Int { self.n + 2 } }\n\
             impl To[Card, Int] { fn to(self: Self) -> Int { self.n } }\n\
             impl To[Card, Bool] { fn to(self: Self) -> Bool { self.n > 0 } }\n\
             impl ToInt[Card];\n\
             fn plain[P: Plain](x: P) -> Int { x.label() + x.pick(1, 2) }\n\
             fn fancy[P: Fancy](x: P) -> Int { x.label() }\n\
             fn int[P: ToInt](x: P) -> Int { x.to() }\n\
             fn main() -> Int { let c = Card::of(3); c.label() + plain(c) + fancy(c) + int(c) }\n",
        );
        let changed = |mark: &str, new: &str| {
            let lines = project.changed_lines("src/main.liy", mark, new);
            let lines = lines.into_iter().map(|line| line.replace("main.liy: ", ""));
            lines.collect::<Vec<_>>()
        };
        let plain = [
            "trait Plain[T] { fn text(self: T) -> Int; fn pick[U](self: T, a: U, b: U) -> U; }",
            "fn text(self: Self) -> Int { let Self { n } = self; Self::of(n).n + 1 }",
            "fn plain[P: Plain](x: P) -> Int { x.text() + x.pick(1, 2) }",
        ];
        for mark in ["Plain[T] { fn ^label", "x.^label() + x.pick"] {
            assert_eq!(changed(mark, "text"), plain, "{mark}");
        }
        assert_eq!(
            changed("Fancy[Card] { fn ^label", "text"),
            [
                "trait Fancy[T] { fn text(self: T) -> Int; }",
                "impl Fancy[Card] { fn text(self: Self) -> Int { self.n + 2 } }",
                "fn fancy[P: Fancy](x: P) -> Int { x.text() }",
            ]
        );
        assert_eq!(
            changed("c.^label()", "text"),
            [
                "impl Card { fn text(self) -> Int { self.n } fn of(n: Int) -> Self { Self { n: n } } }",
                "fn main() -> Int { let c = Card::of(3); c.text() + plain(c) + fancy(c) + int(c) }",
            ]
        );
        assert_eq!(
            changed("x.^to()", "into"),
            [
                "trait To[T, U] { fn into(self: T) -> U; }",
                "impl To[Card, Int] { fn into(self: Self) -> Int { self.n } }",
                "impl To[Card, Bool] { fn into(self: Self) -> Bool { self.n > 0 } }",
                "fn int[P: ToInt](x: P) -> Int { x.into() }",
            ]
        );
        assert_eq!(
            changed("x.^pick(1, 2)", "take"),
            [
                "trait Plain[T] { fn label(self: T) -> Int; fn take[U](self: T, a: U, b: U) -> U; }",
                "fn take[V](self: Self, a: V, b: V) -> V { if self.n > 1 { a } else { b } }",
                "fn plain[P: Plain](x: P) -> Int { x.label() + x.take(1, 2) }",
            ]
        );
        assert_eq!(
            changed("Self::^of(n)", "with"),
            [
                "impl Card { fn label(self) -> Int { self.n } fn with(n: Int) -> Self { Self { n: n } } }",
                "fn label(self: Self) -> Int { let Self { n } = self; Self::with(n).n + 1 }",
                "fn main() -> Int { let c = Card::with(3); c.label() + plain(c) + fancy(c) + int(c) }",
            ]
        );
        let changed = changed("struct ^Card", "Sheet");
        assert_eq!(changed.len(), 8, "{changed:#?}");
        let changed = project.changed_lines("src/main.liy", "Card { ^n: Int", "count");
        assert_eq!(changed.len(), 7, "{changed:#?}");
    }

    #[test]
    fn a_rename_knows_the_parts_of_self() {
        let project = one_file(
            "module app.main;\n\
             trait Turn[T] { fn turn(self: T) -> T; }\n\
             enum Light { Red, Green(Int) }\n\
             struct Point { x: Int, y: Int }\n\
             impl Turn[Light] {\n\
             \x20   fn turn(self: Self) -> Self { match self { Self::Red => Self::Green(1), Green(n) => Self::Red } }\n\
             }\n\
             impl Turn[Point] {\n\
             \x20   fn turn(self: Self) -> Self {\n\
             \x20       let made: Self = Self { x: self.y, y: self.x };\n\
             \x20       match made { Self { x, .. } => Self { x: x, y: made.y } }\n\
             \x20   }\n\
             }\n\
             fn main() -> Int { Point { x: 1, y: 2 }.turn().x }\n",
        );
        let lines = |mark: &str, new: &str| {
            let lines = project.changed_lines("src/main.liy", mark, new);
            let lines = lines.into_iter().map(|line| line.replace("main.liy: ", ""));
            lines.collect::<Vec<_>>()
        };
        assert_eq!(
            lines("Self::^Red =>", "Stop"),
            [
                "enum Light { Stop, Green(Int) }",
                "fn turn(self: Self) -> Self { match self { Self::Stop => Self::Green(1), Green(n) => Self::Stop } }",
            ]
        );
        assert_eq!(
            lines("Point { ^x: Int", "left"),
            [
                "struct Point { left: Int, y: Int }",
                "let made: Self = Self { left: self.y, y: self.left };",
                "match made { Self { left: x, .. } => Self { left: x, y: made.y } }",
                "fn main() -> Int { Point { left: 1, y: 2 }.turn().left }",
            ]
        );
        let reason = project.refusal("src/main.liy", "let made: ^Self", "Other");
        assert!(reason.contains("a type of the language"), "{reason}");
    }

    #[test]
    fn a_rename_covers_variants_constants_and_aliases() {
        let project = Project::new(&[
            (
                "src/kinds.liy",
                "module kinds;\n\
                 pub enum Kind { Low, High(Int) }\n\
                 enum Level { Low }\n\
                 const LIMIT: Int = 4;\n\
                 type Count = Int;\n\
                 pub struct Meters(pub Int);\n\
                 pub fn low() -> Kind { Kind::Low }\n\
                 fn level() -> Level { Level::Low }\n\
                 fn wide(n: Int8) -> Count { n as Count }\n",
            ),
            (
                "src/main.liy",
                "module app.main;\n\
                 import kinds;\n\
                 fn size(kind: Kind) -> Count { match kind { Low => LIMIT, High(n) => n } }\n\
                 fn main() -> kinds.Count {\n\
                 \x20   let far = kinds.Meters(kinds.LIMIT);\n\
                 \x20   size(Kind::Low) + size(kinds.low()) + far.0 + size(High(1))\n\
                 }\n",
            ),
        ]);
        let cases: &[(&str, &str, &[&str])] = &[
            (
                "src/main.liy",
                "{ ^Low =>",
                &[
                    "kinds.liy: pub enum Kind { Fresh, High(Int) }",
                    "kinds.liy: pub fn low() -> Kind { Kind::Fresh }",
                    "main.liy: fn size(kind: Kind) -> Count { match kind { Fresh => LIMIT, High(n) => n } }",
                    "main.liy: size(Kind::Fresh) + size(kinds.low()) + far.0 + size(High(1))",
                ],
            ),
            (
                "src/kinds.liy",
                "const ^LIMIT",
                &[
                    "kinds.liy: const Fresh: Int = 4;",
                    "main.liy: fn size(kind: Kind) -> Count { match kind { Low => Fresh, High(n) => n } }",
                    "main.liy: let far = kinds.Meters(kinds.Fresh);",
                ],
            ),
            (
                "src/kinds.liy",
                "type ^Count",
                &[
                    "kinds.liy: type Fresh = Int;",
                    "kinds.liy: fn wide(n: Int8) -> Fresh { n as Fresh }",
                    "main.liy: fn size(kind: Kind) -> Fresh { match kind { Low => LIMIT, High(n) => n } }",
                    "main.liy: fn main() -> kinds.Fresh {",
                ],
            ),
            (
                "src/main.liy",
                "kinds.^Meters",
                &[
                    "kinds.liy: pub struct Fresh(pub Int);",
                    "main.liy: let far = kinds.Fresh(kinds.LIMIT);",
                ],
            ),
        ];
        for (file, mark, expected) in cases {
            assert_eq!(
                project.changed_lines(file, mark, "Fresh"),
                *expected,
                "{mark}"
            );
        }
    }

    /// A value or a pattern through an alias has the name of the alias, and the variants,
    /// fields and methods of the type.
    #[test]
    fn a_rename_covers_values_through_an_alias() {
        let project = Project::new(&[
            (
                "src/forms.liy",
                "module forms;\n\
                 pub struct Port(pub Int);\n\
                 pub struct Unit;\n\
                 pub struct Point { pub x: Int }\n\
                 impl Point { pub fn new(x: Int) -> Point { Point { x: x } } }\n\
                 pub enum Kind { One(Int), Rec { a: Int } }\n\
                 type P2 = Port;\n\
                 type Nil = Unit;\n\
                 type Spot = Point;\n\
                 type Sort = Kind;\n",
            ),
            (
                "src/main.liy",
                "module app.main;\n\
                 import forms;\n\
                 type Near = Spot;\n\
                 fn port(port: Port) -> Int { match port { P2(1) => 0, P2(n) => n } }\n\
                 fn spot(spot: Point) -> Int { let Spot { x } = spot; match spot { Near { x: 1 } => 0, _ => x } }\n\
                 fn sort(sort: Kind) -> Int { match sort { Sort::One(n) => n, Sort::Rec { a: n } => n } }\n\
                 fn nil(nil: Unit) -> Int { match nil { Nil => 1 } }\n\
                 fn main() -> Int {\n\
                 \x20   let ports = port(P2(1)) + port(forms.P2(2)) + nil(Nil);\n\
                 \x20   let spots = spot(Spot { x: 1 }) + spot(Near::new(2));\n\
                 \x20   ports + spots + sort(Sort::One(3)) + sort(Sort::Rec { a: 4 })\n\
                 }\n",
            ),
        ]);
        let cases: &[(&str, &str, &[&str])] = &[
            (
                "src/main.liy",
                "port(^P2(1))",
                &[
                    "forms.liy: type Fresh = Port;",
                    "main.liy: fn port(port: Port) -> Int { match port { Fresh(1) => 0, Fresh(n) => n } }",
                    "main.liy: let ports = port(Fresh(1)) + port(forms.Fresh(2)) + nil(Nil);",
                ],
            ),
            (
                "src/forms.liy",
                "pub struct ^Port",
                &[
                    "forms.liy: pub struct Fresh(pub Int);",
                    "forms.liy: type P2 = Fresh;",
                    "main.liy: fn port(port: Fresh) -> Int { match port { P2(1) => 0, P2(n) => n } }",
                ],
            ),
            (
                "src/main.liy",
                "{ ^Nil => 1",
                &[
                    "forms.liy: type Fresh = Unit;",
                    "main.liy: fn nil(nil: Unit) -> Int { match nil { Fresh => 1 } }",
                    "main.liy: let ports = port(P2(1)) + port(forms.P2(2)) + nil(Fresh);",
                ],
            ),
            (
                "src/main.liy",
                "let ^Spot",
                &[
                    "forms.liy: type Fresh = Point;",
                    "main.liy: type Near = Fresh;",
                    "main.liy: fn spot(spot: Point) -> Int { let Fresh { x } = spot; match spot { Near { x: 1 } => 0, _ => x } }",
                    "main.liy: let spots = spot(Fresh { x: 1 }) + spot(Near::new(2));",
                ],
            ),
            (
                "src/main.liy",
                "Sort::^One(3)",
                &[
                    "forms.liy: pub enum Kind { Fresh(Int), Rec { a: Int } }",
                    "main.liy: fn sort(sort: Kind) -> Int { match sort { Sort::Fresh(n) => n, Sort::Rec { a: n } => n } }",
                    "main.liy: ports + spots + sort(Sort::Fresh(3)) + sort(Sort::Rec { a: 4 })",
                ],
            ),
            (
                "src/main.liy",
                "Sort::Rec { ^a: 4",
                &[
                    "forms.liy: pub enum Kind { One(Int), Rec { Fresh: Int } }",
                    "main.liy: fn sort(sort: Kind) -> Int { match sort { Sort::One(n) => n, Sort::Rec { Fresh: n } => n } }",
                    "main.liy: ports + spots + sort(Sort::One(3)) + sort(Sort::Rec { Fresh: 4 })",
                ],
            ),
            (
                "src/main.liy",
                "Near::^new",
                &[
                    "forms.liy: impl Point { pub fn Fresh(x: Int) -> Point { Point { x: x } } }",
                    "main.liy: let spots = spot(Spot { x: 1 }) + spot(Near::Fresh(2));",
                ],
            ),
        ];
        for (file, mark, expected) in cases {
            assert_eq!(
                project.changed_lines(file, mark, "Fresh"),
                *expected,
                "{mark}"
            );
        }
        assert_eq!(
            project.changed_lines("src/main.liy", "spot(Spot { ^x: 1", "y"),
            [
                "forms.liy: pub struct Point { pub y: Int }",
                "forms.liy: impl Point { pub fn new(x: Int) -> Point { Point { y: x } } }",
                "main.liy: fn spot(spot: Point) -> Int { let Spot { y: x } = spot; match spot { Near { y: 1 } => 0, _ => x } }",
                "main.liy: let spots = spot(Spot { y: 1 }) + spot(Near::new(2));",
            ]
        );
    }

    #[test]
    fn a_rename_covers_constants_in_patterns() {
        let project = Project::new(&[
            (
                "src/codes.liy",
                "module codes;\n\
                 const LIMIT: Int = 4;\n\
                 pub struct Header { n: Int }\n\
                 impl Header { pub const SIZE: Int = 12; }\n",
            ),
            (
                "src/main.liy",
                "module app.main;\n\
                 import codes;\n\
                 fn one(n: Int) -> Int { match n { LIMIT => 1, _ => 0 } }\n\
                 fn two(n: Int) -> Int { match n { 0..codes.LIMIT => 1, LIMIT..=9 => 2, _ => 0 } }\n\
                 fn three(n: Option[Int]) -> Int { match n { Some(codes.LIMIT | Header::SIZE) => 1, _ => 0 } }\n\
                 fn four(n: Int) -> Int { match n { 5..Header::SIZE => 1, _ => 0 } }\n\
                 fn main() -> Int { one(4) + two(4) + three(None) + four(1) }\n",
            ),
        ]);
        assert_eq!(
            project.changed_lines("src/codes.liy", "const ^LIMIT", "FRESH"),
            [
                "codes.liy: const FRESH: Int = 4;",
                "main.liy: fn one(n: Int) -> Int { match n { FRESH => 1, _ => 0 } }",
                "main.liy: fn two(n: Int) -> Int { match n { 0..codes.FRESH => 1, FRESH..=9 => 2, _ => 0 } }",
                "main.liy: fn three(n: Option[Int]) -> Int { match n { Some(codes.FRESH | Header::SIZE) => 1, _ => 0 } }",
            ]
        );
        assert_eq!(
            project.changed_lines("src/codes.liy", "const ^SIZE", "FRESH"),
            [
                "codes.liy: impl Header { pub const FRESH: Int = 12; }",
                "main.liy: fn three(n: Option[Int]) -> Int { match n { Some(codes.LIMIT | Header::FRESH) => 1, _ => 0 } }",
                "main.liy: fn four(n: Int) -> Int { match n { 5..Header::FRESH => 1, _ => 0 } }",
            ]
        );
    }

    /// An effect is in effect sets and capability sets, also in those of `extern`
    /// functions, and the equal name of another module stays.
    #[test]
    fn a_rename_of_an_effect_covers_every_clause() {
        let project = Project::new(&[
            (
                "src/a/store.liy",
                "module a.store;\n\
                 pub effect db;\n\
                 extern \"C\" fn c_save(n: Int32) -> Int32 effects { db, io };\n\
                 pub struct Rows { n: Int }\n\
                 impl Rows { pub fn sum(self) -> Int effects { db } { self.n } }\n\
                 pub fn rows() -> Rows effects { db } capabilities { db } { Rows { n: 1 } }\n",
            ),
            (
                "src/b/store.liy",
                "module b.store;\n\
                 pub effect db;\n\
                 pub fn count() -> Int effects { db } capabilities { db } { 1 }\n",
            ),
            (
                "src/main.liy",
                "module app.main;\n\
                 import a.store;\n\
                 import b.store;\n\
                 trait Sum[T] { fn total(self: T) -> Int effects { a.store.db }; }\n\
                 fn db() -> Int effects { a.store.db, b.store.db } capabilities { a.store.db, b.store.db } { rows().sum() + count() }\n\
                 fn effect(db: Int) -> Int { db }\n\
                 fn main() -> Int { effect(1) }\n",
            ),
        ]);
        for (file, mark) in [
            ("src/a/store.liy", "effect ^db;"),
            ("src/a/store.liy", "effects { ^db, io }"),
            ("src/main.liy", "capabilities { a.store.^db"),
        ] {
            assert_eq!(
                project.changed_lines(file, mark, "rows_db"),
                [
                    "a/store.liy: pub effect rows_db;",
                    "a/store.liy: extern \"C\" fn c_save(n: Int32) -> Int32 effects { rows_db, io };",
                    "a/store.liy: impl Rows { pub fn sum(self) -> Int effects { rows_db } { self.n } }",
                    "a/store.liy: pub fn rows() -> Rows effects { rows_db } capabilities { rows_db } { Rows { n: 1 } }",
                    "main.liy: trait Sum[T] { fn total(self: T) -> Int effects { a.store.rows_db }; }",
                    "main.liy: fn db() -> Int effects { a.store.rows_db, b.store.db } capabilities { a.store.rows_db, b.store.db } { rows().sum() + count() }",
                ],
                "{mark}"
            );
        }
        for (mark, new, expected) in [
            ("effects { db, ^io }", "disk", "an effect of the language"),
            ("^effect db;", "power", "a word of the language"),
            ("effect ^db;", "net", "`net` is an effect of the language"),
        ] {
            let reason = project.refusal("src/a/store.liy", mark, new);
            assert!(reason.contains(expected), "{mark}: {reason}");
        }
    }

    #[test]
    fn a_rename_that_could_change_the_program_gives_the_reason() {
        let project = Project::new(EQUAL_NAMES);
        for (file, mark, new, expected) in [
            ("src/main.liy", "import a.^util", "tools", "it is a module"),
            (
                "src/main.liy",
                "fn ^main",
                "start",
                "the program starts with it",
            ),
            (
                "src/a/util.liy",
                "^self.n",
                "this",
                "it is the value of a method",
            ),
            ("src/a/util.liy", "struct ^Id", "fn", "`fn` is not a name"),
            ("src/a/util.liy", "struct ^Id", "a b", "`a b` is not a name"),
            (
                "src/a/util.liy",
                "struct ^Id",
                "Int",
                "`Int` is a type of the language",
            ),
            (
                "src/a/util.liy",
                "struct ^Id",
                "make",
                "`make` is declared already",
            ),
            ("src/main.liy", "let ^x", "y", "`y` is used at "),
            (
                "src/main.liy",
                "let ^x",
                "X",
                "a variable needs a small letter",
            ),
        ] {
            let reason = project.refusal(file, mark, new);
            assert!(reason.contains(expected), "{mark}: {reason}");
        }
        let project = one_file(
            "module app.main;\n\
             import std.vec;\n\
             fn main() -> Int { for x in vec.vec_of(3) { return x; }; [1].len() }\n",
        );
        for mark in ["vec.^vec_of", "[1].^len"] {
            let reason = project.refusal("src/main.liy", mark, "only");
            assert!(
                reason.contains("std/vec.liy declares it"),
                "{mark}: {reason}"
            );
        }
        let project = one_file(
            "module app.main;\n\
             struct P { size: Int, other: Int }\n\
             fn size() -> Int { 1 }\n\
             fn read(p: P, vec_size: Int) -> Int { size() + p.size + missing.size + vec_size }\n\
             fn main() -> Int { 0 }\n",
        );
        let reason = project.refusal("src/main.liy", "{ ^size: Int", "width");
        assert!(
            reason.contains("cannot tell what the name means at"),
            "{reason}"
        );
        assert!(reason.ends_with("src/main.liy:4:65"), "{reason}");
        let reason = project.refusal("src/main.liy", "{ ^size: Int", "other");
        assert!(!reason.is_empty());
        // The function has no part in the error.
        assert!(project.rename("src/main.liy", "fn ^size", "width").is_ok());
        let reason = project.refusal("src/main.liy", "fn ^size", "vec_size");
        assert!(
            reason.contains("`vec_size` means something else at"),
            "{reason}"
        );
    }

    #[test]
    fn a_field_has_its_struct_where_the_program_only_writes_it() {
        let counter = |module: &str| {
            format!(
                "module {module};\n\
                 struct Counter {{ total: Int }}\n\
                 fn counter() -> Counter {{ Counter {{ total: 1 }} }}\n\
                 total fn next(of: Int) -> Int {{ let total = of; total }}\n\
                 fn reset() -> () {{ let mut it = counter(); it.total = 0; }}\n"
            )
        };
        let main = counter("app.main") + "import other;\nfn main() -> Int { 0 }\n";
        let main = main.replacen(";\n", ";\nimport other;\n", 1);
        let main = main.replace("}\nimport other;\n", "}\n");
        let project = Project::new(&[
            ("src/other.liy", &counter("other")),
            ("src/main.liy", &main),
        ]);
        for (file, name) in [("src/other.liy", "other"), ("src/main.liy", "main")] {
            let expected = [
                "struct Counter { count: Int }",
                "fn counter() -> Counter { Counter { count: 1 } }",
                "fn reset() -> () { let mut it = counter(); it.count = 0; }",
            ];
            assert_eq!(
                project.changed_lines(file, "{ ^total: Int", "count"),
                expected.map(|line| format!("{name}.liy: {line}"))
            );
            assert_eq!(
                project.changed_lines(file, "let ^total", "count"),
                [format!(
                    "{name}.liy: total fn next(of: Int) -> Int {{ let count = of; count }}"
                )]
            );
        }
    }

    #[test]
    fn a_program_can_have_another_text_than_its_file() {
        // The checker looks at the text to see who wrote a name with `aic_`, and
        // the parser adds one for each loop.
        let project = one_file("module app.main;\nfn main() -> Int { 0 }\n");
        let (path, ..) = project.find("src/main.liy", "fn ^main");
        let text =
            "module app.main;\nimport std.vec;\nfn main() -> Int {\n    let numbers = [1, 2];\n\
                    \x20   for x in numbers { return x; };\n    0\n}\n";
        let texts = Sources::from([(canonical_machine_path_buf(&path), text.to_string())]);
        let front = run_frontend_with_sources(&path, FrontendOptions::default(), &texts);
        let diagnostics = front.expect("program").diagnostics;
        let errors = diagnostics.iter().filter(|it| it.is_error());
        let errors: Vec<_> = errors.map(|it| (it.code.as_str(), &it.message)).collect();
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn a_name_has_its_meaning_in_the_text_of_the_editor() {
        let project = Project::new(EQUAL_NAMES);
        let (path, ..) = project.find("src/main.liy", "fn ^main");
        let text = "module app.main;\nimport b.util;\nfn main() -> Int { util.make(1).half() }\n";
        let open = Sources::from([(canonical_machine_path_buf(&path), text.to_string())]);
        let mut names = Names::new("half", open);
        let meaning = names.meaning(&path, text.find("half").expect("half"));
        let (declared, start, _) = project.find("src/b/util.liy", "fn ^half");
        let place = Place {
            file: canonical_machine_path_buf(&declared),
            start,
        };
        assert_eq!(meaning, Some(Meaning::new(place, Kind::Method)));
    }
}
