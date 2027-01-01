//! One of the two versions that a review compares: a copy of its files, and what the text of
//! each file says. A file with an error of its types still has a text.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast;
use crate::diagnostics::Lines;
use crate::lexer;
use crate::machine_paths::canonical_machine_path;
use crate::package_git::checkout::Files;
use crate::parser;
use crate::project_files::is_of_tool;
use crate::semantic_diff::{render_expr, render_type};
use crate::source_files::is_source;
use crate::spec_files::is_spec_file;
use crate::test_functions::{TestFile, TestKind};

/// The folders with the programs of `liyana test` that are whole files.
const FIXTURES: [&str; 3] = ["run-pass", "compile-fail", "golden"];

pub(super) struct Version {
    /// The copy of the repository.
    folder: PathBuf,
    /// `folder` as the compiler writes it.
    shown_folder: String,
    /// The path of the project in the repository, with `/` at the end, or empty.
    project: String,
    pub(super) files: Files,
    /// The files of the project, by their path in the project.
    pub(super) sources: BTreeMap<String, Source>,
}

pub(crate) struct Source {
    pub(super) text: String,
    /// `None` when the parser found errors.
    pub(crate) program: Option<ast::Program>,
    pub(super) module: Option<String>,
    pub(super) functions: Vec<Function>,
    /// The program is a test as a whole.
    pub(super) is_fixture: bool,
}

/// What the text of a function says.
pub(super) struct Function {
    pub(super) name: String,
    pub(super) start: usize,
    pub(super) end: usize,
    /// The tokens with the attributes, without comments and line breaks.
    pub(super) tokens: String,
    pub(super) test: Option<TestKind>,
    /// The number in `#[allocation_limit(N)]`.
    pub(super) limit: Option<u64>,
    pub(super) is_extern: bool,
    pub(super) is_public: bool,
    /// The parts of the clauses that are joined with `&&`.
    pub(super) requires: BTreeSet<String>,
    pub(super) ensures: BTreeSet<String>,
    pub(super) body: ast::Block,
    pub(super) params: Vec<String>,
}

impl Version {
    /// `project` is the folder of the project in the repository.
    pub(super) fn new(folder: PathBuf, project: &Path, files: Files) -> Result<Self, String> {
        let mut project = project.to_string_lossy().replace('\\', "/");
        if !project.is_empty() {
            project.push('/');
        }
        let mut version = Self {
            shown_folder: canonical_machine_path(&folder),
            folder,
            project,
            files,
            sources: BTreeMap::new(),
        };
        version.remove_answers()?;
        let paths = version.files.checksums.keys();
        let sources = paths.filter_map(|path| {
            let path = path.strip_prefix(&version.project)?;
            let text = fs::read_to_string(version.path(path)).ok()?;
            let is_source = is_source(Path::new(path)) && !is_written_by_tool(path);
            (is_source && !is_spec_file(&text)).then(|| (path.to_string(), Source::new(path, text)))
        });
        version.sources = sources.collect();
        Ok(version)
    }

    /// Takes the folders that `liyana` writes out of the copy. They have answers of `z3` for
    /// example, and a commit can bring such a file with a wrong answer.
    fn remove_answers(&self) -> Result<(), String> {
        for path in self
            .files
            .checksums
            .keys()
            .filter(|path| is_written_by_tool(path))
        {
            let file = self.folder.join(path);
            fs::remove_file(&file).map_err(|error| format!("cannot remove `{path}`: {error}"))?;
        }
        Ok(())
    }

    /// The folder of the project in the copy.
    pub(super) fn root(&self) -> PathBuf {
        self.folder.join(&self.project)
    }

    pub(super) fn path(&self, path: &str) -> PathBuf {
        self.root().join(path)
    }

    /// The place of a path in the repository.
    pub(super) fn in_repository(&self, path: &str) -> PathBuf {
        self.folder.join(path)
    }

    /// A file of the repository, which can be outside of the project.
    pub(super) fn source_at(&self, path: &str) -> Option<Source> {
        self.files.checksums.get(path)?;
        let text = fs::read_to_string(self.in_repository(path)).ok()?;
        Some(Source::new(path, text))
    }

    /// Whether the path in the repository `folder` is the project or around it.
    pub(super) fn is_around_project(&self, folder: &str) -> bool {
        folder.is_empty() || self.project.starts_with(&format!("{folder}/"))
    }

    /// Whether a path in the repository is one of the project.
    pub(super) fn is_in_project(&self, path: &str) -> bool {
        path.starts_with(&self.project)
    }

    /// The path in the project for a path in the repository.
    pub(super) fn in_project<'p>(&self, path: &'p str) -> &'p str {
        path.strip_prefix(&self.project).unwrap_or(path)
    }

    /// The checksum of a file of the project.
    pub(super) fn checksum(&self, path: &str) -> Option<&String> {
        self.files.checksums.get(&format!("{}{path}", self.project))
    }

    /// The path in the project for a path that the compiler writes.
    pub(super) fn short(&self, path: &str) -> String {
        self.without_folder(path)
            .trim_start_matches('/')
            .to_string()
    }

    /// `text` without the folder of the copy, which is another one in each review.
    pub(super) fn without_folder(&self, text: &str) -> String {
        let mut text = text.to_string();
        let folder = self.folder.to_string_lossy().replace('\\', "/");
        for folder in [&self.shown_folder, &folder] {
            for part in [format!("{folder}/{}", self.project), format!("{folder}/")] {
                text = text.replace(&part, "");
            }
            text = text.replace(folder.as_str(), ".");
        }
        text
    }

    /// The function with the byte `at` of the file `path`.
    pub(super) fn function_at(&self, path: &str, at: usize) -> Option<&Function> {
        let functions = self.sources.get(path)?.functions.iter();
        let around = functions.filter(|it| it.start <= at && at < it.end);
        around.max_by_key(|it| it.start)
    }

    pub(super) fn line_at(&self, path: &str, at: usize) -> usize {
        let source = self.sources.get(path);
        source.map_or(0, |it| Lines::new(&it.text).position(at).0)
    }

    pub(super) fn module(&self, path: &str) -> String {
        let source = self.sources.get(path);
        source.map_or_else(String::new, |it| it.name(path))
    }
}

/// Whether a file is in a folder that `liyana` writes itself.
fn is_written_by_tool(path: &str) -> bool {
    path.split('/').any(is_of_tool)
}

/// The modules that more than one file of a version declares.
pub(super) fn repeated_modules(version: &Version) -> BTreeSet<&str> {
    let mut seen = BTreeSet::new();
    let modules = version.sources.values();
    let modules = modules.filter_map(|it| it.module.as_deref());
    modules.filter(|it| !seen.insert(*it)).collect()
}

/// The tokens of `text`, so that a comment or a line break is no change.
pub(super) fn tokens(text: &str) -> String {
    let (tokens, _) = lexer::lex(text, "");
    let mut out = String::new();
    for token in tokens {
        // The token for the end of the file has no text.
        match text.get(token.span.start..token.span.end) {
            None | Some("") => {}
            Some(text) => {
                out.push_str(text);
                out.push(' ');
            }
        }
    }
    out
}

impl Source {
    pub(crate) fn function_tokens(&self) -> BTreeMap<String, String> {
        self.functions
            .iter()
            .map(|f| (f.name.clone(), f.tokens.clone()))
            .collect()
    }

    pub(crate) fn new(path: &str, text: String) -> Self {
        let (program, errors) = parser::parse(&text, path);
        let has_errors = errors.iter().any(|it| it.is_error());
        let program = program.filter(|_| !has_errors);
        let module = program.as_ref().and_then(|it| it.module.as_ref());
        let module = module.map(|it| it.path.join("."));
        let tests = TestFile::new(&text);
        let mut functions = Vec::new();
        for item in program.iter().flat_map(|it| &it.items) {
            match item {
                // Constants and names for types are no functions of the reader.
                ast::Item::Function(func)
                    if ast::decode_internal_const(&func.name).is_some()
                        || ast::decode_internal_type_alias(&func.name).is_some() => {}
                ast::Item::Function(func) => functions.push(Function::new(None, func, &text)),
                ast::Item::Impl(def) => {
                    let args = def.trait_args.iter().map(render_type);
                    let owner = match &def.target {
                        Some(target) if def.is_inherent => render_type(target),
                        _ if def.is_inherent => def.trait_name.clone(),
                        _ => {
                            let args = args.collect::<Vec<_>>().join(", ");
                            format!("{}[{args}]", def.trait_name)
                        }
                    };
                    let methods = def.methods.iter();
                    functions.extend(methods.map(|func| Function::new(Some(&owner), func, &text)));
                }
                ast::Item::Trait(def) => {
                    let methods = def.methods.iter();
                    functions
                        .extend(methods.map(|func| Function::new(Some(&def.name), func, &text)));
                }
                _ => {}
            }
        }
        for test in tests.functions() {
            let mut functions = functions.iter_mut();
            if let Some(func) = functions.find(|it| test.range.contains(&it.start)) {
                func.test = Some(test.kind);
                func.limit = test.limit.map(|it| it.bytes);
                func.start = func.start.min(test.range.start);
                func.tokens = tokens(&text[test.range.clone()]);
            }
        }
        Self {
            is_fixture: path.split('/').any(|it| FIXTURES.contains(&it)),
            text,
            program,
            module,
            functions,
        }
    }

    /// The module, or the path of a file without a `module` line.
    pub(crate) fn name(&self, path: &str) -> String {
        self.module.clone().unwrap_or_else(|| path.to_string())
    }

    pub(super) fn has_tests(&self) -> bool {
        self.functions.iter().any(|it| it.test.is_some())
    }
}

impl Function {
    fn new(owner: Option<&str>, func: &ast::Function, text: &str) -> Self {
        let name = match owner {
            Some(owner) => format!("{owner}::{}", func.name),
            None => func.name.clone(),
        };
        let params = func.params.iter();
        let params = params.map(|it| format!("{}: {}", it.name, render_type(&it.ty)));
        Self {
            name,
            start: func.span.start,
            end: func.span.end,
            tokens: tokens(text.get(func.span.start..func.span.end).unwrap_or_default()),
            test: None,
            limit: None,
            is_extern: func.is_extern,
            is_public: func.visibility != ast::Visibility::Private,
            requires: conjuncts(func.requires.as_ref()),
            ensures: conjuncts(func.ensures.as_ref()),
            body: func.body.clone(),
            params: params.collect(),
        }
    }
}

/// The parts of a condition that are joined with `&&`, as text.
pub(super) fn conjuncts(clause: Option<&ast::Expr>) -> BTreeSet<String> {
    fn add(clause: &ast::Expr, parts: &mut BTreeSet<String>) {
        if let ast::ExprKind::Binary {
            op: ast::BinOp::And,
            lhs,
            rhs,
        } = &clause.kind
        {
            add(lhs, parts);
            add(rhs, parts);
        } else {
            parts.insert(render_expr(clause));
        }
    }
    let mut parts = BTreeSet::new();
    if let Some(clause) = clause {
        add(clause, &mut parts);
    }
    parts
}
