//! Checks `docs/grammar.ebnf` against the lexer (`src/lexer.rs`) and the
//! parser (`src/parser.rs`). The Rust parser is the source of truth; the
//! grammar file must describe it.
//!
//! 1. The EBNF file is well formed: every rule is defined once, every name
//!    it uses is defined, and every rule is reachable from `program` or one
//!    of [`EXTRA_ROOTS`].
//! 2. Token coverage: every keyword and punctuation token of the lexer is a
//!    terminal of the grammar, and every word in quotes is a keyword or one
//!    of [`CONTEXTUAL_KEYWORDS`]. The keywords are `KEYWORDS` of the lexer, and
//!    the token kinds are read from `src/lexer.rs`, so a new token fails this
//!    test until the grammar has it.
//! 3. Grammar ⊆ parser: [`GENERATED_PROGRAMS`] programs generated from the
//!    grammar (seeded PRNG, bounded depth) parse without error diagnostics.
//! 4. Parser ⊆ grammar, on a corpus: every program in `examples` (which
//!    holds `examples/core`), `tests/golden` and `std` that the parser
//!    accepts is recognized by an Earley recognizer built from the grammar,
//!    template holes included.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use liyana::diagnostics::Severity;
use liyana::lexer::{lex_template_expression, template_expressions, Token, TokenKind, KEYWORDS};
use liyana::parser::parse_with_stats;

mod support;

use support::library::lexer::lex;
use support::library::parser::parse;

const GRAMMAR_PATH: &str = "docs/grammar.ebnf";
const GRAMMAR_VERSION: &str = "mvp-grammar-v8";
const START: &str = "program";

/// Rules that `program` does not reach but that belong in the file: the
/// trivia between tokens and the keyword lists.
const EXTRA_ROOTS: &[&str] = &["trivia", "keyword", "reserved_word", "contextual_keyword"];

/// Rules that define single tokens. The syntactic grammar treats them as
/// terminals; their own rules are the lexical grammar.
const TOKEN_RULES: &[&str] = &[
    "ident",
    "binding_ident",
    "int",
    "float",
    "string",
    "char",
    "template",
    "label",
    "tuple_index",
    "nested_tuple_index",
];

/// Lexer token kinds that carry a value, and the token rule that describes
/// each. A new kind with a value fails the coverage test until it is here.
const VALUE_TOKENS: &[(&str, &str)] = &[
    ("Ident", "ident"),
    ("Int", "int"),
    ("Float", "float"),
    ("String", "string"),
    ("Template", "template"),
    ("Char", "char"),
    ("Label", "label"),
];

/// Identifiers that the parser compares by spelling. They stay usable as
/// names everywhere else:
/// - `total` marks a total function before `fn` or `unsafe fn`
///   (`Parser::at_total_modifier`);
/// - `as` starts a cast after an operand (`Parser::parse_cast`);
/// - `Fn` before `(` starts a function type (`Parser::parse_type`);
/// - `self` without `: Type` is a method receiver (`Parser::parse_params`);
/// - `effect` before a name declares an effect (`Parser::at_effect_declaration`);
/// - `decreases` starts a clause of a function or a `while` loop (`Parser::at_decreases`);
/// - `forall` and `exists` before `x in` start a quantifier (`Parser::at_quantifier`);
/// - `newtype` before a name declares a type (`Parser::at_newtype_declaration`).
const CONTEXTUAL_KEYWORDS: &[&str] = &[
    "total",
    "as",
    "Fn",
    "self",
    "effect",
    "decreases",
    "forall",
    "exists",
    "newtype",
];

/// Number of generated programs that must parse.
const GENERATED_PROGRAMS: usize = 4000;
/// Upper bound on generation attempts, rejected candidates included.
const MAX_ATTEMPTS: usize = 12000;
/// Maximum number of nested rule expansions in a generated program.
const MAX_DEPTH: usize = 34;
const SEED: u64 = 0x5EED_A1C0_2026_0475;

/// Corpus files that the parser accepts but the grammar does not, with the
/// reason. Keep this empty unless a form cannot be written in EBNF.
const RECOGNIZER_EXCEPTIONS: &[(&str, &str)] = &[];

// ---------------------------------------------------------------------------
// EBNF reader
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Term(String),
    Ref(String),
    Special(String),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Opt(Box<Node>),
    Star(Box<Node>),
    Plus(Box<Node>),
}

#[derive(Debug, Clone)]
struct Rule {
    name: String,
    body: Node,
    line: usize,
}

struct EbnfReader<'a> {
    src: &'a str,
    pos: usize,
    line: usize,
}

impl<'a> EbnfReader<'a> {
    fn read(src: &'a str) -> Result<Vec<Rule>, String> {
        let mut reader = EbnfReader {
            src,
            pos: 0,
            line: 1,
        };
        let mut rules = Vec::new();
        loop {
            reader.skip_trivia()?;
            if reader.peek().is_none() {
                return Ok(rules);
            }
            let line = reader.line;
            let name = reader
                .name()
                .ok_or_else(|| reader.error("expected a rule name"))?;
            reader.skip_trivia()?;
            reader.expect(b'=', &format!("expected `=` after rule name `{name}`"))?;
            let body = reader.alternatives()?;
            reader.skip_trivia()?;
            reader.expect(b';', &format!("expected `;` at the end of rule `{name}`"))?;
            rules.push(Rule { name, body, line });
        }
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.src.as_bytes().get(self.pos + offset).copied()
    }

    fn bump(&mut self) {
        if self.peek() == Some(b'\n') {
            self.line += 1;
        }
        self.pos += 1;
    }

    fn error(&self, message: impl AsRef<str>) -> String {
        format!("line {}: {}", self.line, message.as_ref())
    }

    fn expect(&mut self, byte: u8, message: &str) -> Result<(), String> {
        if self.peek() == Some(byte) {
            self.bump();
            Ok(())
        } else {
            Err(self.error(message))
        }
    }

    fn skip_trivia(&mut self) -> Result<(), String> {
        loop {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() => self.bump(),
                Some(b'(') if self.peek_at(1) == Some(b'*') => {
                    let line = self.line;
                    self.bump();
                    self.bump();
                    loop {
                        match self.peek() {
                            None => return Err(format!("line {line}: unterminated comment")),
                            Some(b'*') if self.peek_at(1) == Some(b')') => {
                                self.bump();
                                self.bump();
                                break;
                            }
                            Some(_) => self.bump(),
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn name(&mut self) -> Option<String> {
        let start = self.pos;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == b'_') {
            self.bump();
        }
        let name = &self.src[start..self.pos];
        let valid = name
            .bytes()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_');
        valid.then(|| name.to_string())
    }

    fn alternatives(&mut self) -> Result<Node, String> {
        let mut alts = vec![self.sequence()?];
        loop {
            self.skip_trivia()?;
            if self.peek() != Some(b'|') {
                break;
            }
            self.bump();
            alts.push(self.sequence()?);
        }
        Ok(if alts.len() == 1 {
            alts.remove(0)
        } else {
            Node::Alt(alts)
        })
    }

    fn sequence(&mut self) -> Result<Node, String> {
        let mut items = Vec::new();
        loop {
            self.skip_trivia()?;
            match self.peek() {
                None | Some(b'|' | b')' | b';') => break,
                Some(_) => items.push(self.postfix()?),
            }
        }
        if items.is_empty() {
            return Err(self.error("empty alternative"));
        }
        Ok(if items.len() == 1 {
            items.remove(0)
        } else {
            Node::Seq(items)
        })
    }

    /// A postfix operator follows its operand directly; a `?` after a space
    /// starts a special sequence instead.
    fn postfix(&mut self) -> Result<Node, String> {
        let mut node = self.primary()?;
        loop {
            node = match self.peek() {
                Some(b'?') => Node::Opt(Box::new(node)),
                Some(b'*') => Node::Star(Box::new(node)),
                Some(b'+') => Node::Plus(Box::new(node)),
                _ => return Ok(node),
            };
            self.bump();
        }
    }

    fn primary(&mut self) -> Result<Node, String> {
        match self.peek() {
            Some(quote @ (b'"' | b'\'')) => self.terminal(quote),
            Some(b'?') => self.special(),
            Some(b'(') => {
                self.bump();
                let inner = self.alternatives()?;
                self.skip_trivia()?;
                self.expect(b')', "expected `)` to close a group")?;
                Ok(inner)
            }
            Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                Ok(Node::Ref(self.name().expect("name start")))
            }
            Some(c) => Err(self.error(format!("unexpected character `{}`", c as char))),
            None => Err(self.error("unexpected end of file")),
        }
    }

    fn terminal(&mut self, quote: u8) -> Result<Node, String> {
        let line = self.line;
        self.bump();
        let start = self.pos;
        loop {
            match self.peek() {
                None | Some(b'\n') => return Err(format!("line {line}: unterminated terminal")),
                Some(c) if c == quote => break,
                Some(_) => self.bump(),
            }
        }
        let text = self.src[start..self.pos].to_string();
        self.bump();
        if text.is_empty() {
            return Err(format!("line {line}: empty terminal"));
        }
        Ok(Node::Term(text))
    }

    fn special(&mut self) -> Result<Node, String> {
        let line = self.line;
        self.bump();
        let start = self.pos;
        while self.peek() != Some(b'?') {
            if self.peek().is_none() {
                return Err(format!("line {line}: unterminated special sequence"));
            }
            self.bump();
        }
        let text = self.src[start..self.pos].trim().to_string();
        self.bump();
        Ok(Node::Special(text))
    }
}

struct Grammar {
    rules: Vec<Rule>,
    index: HashMap<String, usize>,
}

impl Grammar {
    fn rule(&self, name: &str) -> &Rule {
        &self.rules[self.index[name]]
    }
}

fn collect_refs<'n>(node: &'n Node, out: &mut Vec<&'n str>) {
    match node {
        Node::Ref(name) => out.push(name),
        Node::Seq(items) | Node::Alt(items) => items.iter().for_each(|n| collect_refs(n, out)),
        Node::Opt(inner) | Node::Star(inner) | Node::Plus(inner) => collect_refs(inner, out),
        Node::Term(_) | Node::Special(_) => {}
    }
}

fn collect_terminals<'n>(node: &'n Node, out: &mut BTreeSet<&'n str>) {
    match node {
        Node::Term(text) => {
            out.insert(text);
        }
        Node::Seq(items) | Node::Alt(items) => items.iter().for_each(|n| collect_terminals(n, out)),
        Node::Opt(inner) | Node::Star(inner) | Node::Plus(inner) => collect_terminals(inner, out),
        Node::Ref(_) | Node::Special(_) => {}
    }
}

fn has_special(node: &Node) -> bool {
    match node {
        Node::Special(_) => true,
        Node::Seq(items) | Node::Alt(items) => items.iter().any(has_special),
        Node::Opt(inner) | Node::Star(inner) | Node::Plus(inner) => has_special(inner),
        Node::Term(_) | Node::Ref(_) => false,
    }
}

/// Reads an EBNF text and checks that no rule is defined twice, every name
/// used is defined, and every rule is reachable from `roots`.
fn load_grammar(src: &str, roots: &[&str]) -> Result<Grammar, Vec<String>> {
    let rules = EbnfReader::read(src).map_err(|err| vec![err])?;
    let mut problems = Vec::new();
    let mut index = HashMap::new();
    for (i, rule) in rules.iter().enumerate() {
        if let Some(&first) = index.get(&rule.name) {
            let first: &Rule = &rules[first];
            problems.push(format!(
                "line {}: duplicate rule `{}` (first defined on line {})",
                rule.line, rule.name, first.line
            ));
        } else {
            index.insert(rule.name.clone(), i);
        }
    }
    for rule in &rules {
        let mut refs = Vec::new();
        collect_refs(&rule.body, &mut refs);
        for name in refs {
            if !index.contains_key(name) {
                problems.push(format!(
                    "line {}: rule `{}` uses undefined nonterminal `{name}`",
                    rule.line, rule.name
                ));
            }
        }
    }
    for root in roots {
        if !index.contains_key(*root) {
            problems.push(format!("root rule `{root}` is not defined"));
        }
    }
    if problems.is_empty() {
        let mut reached: HashSet<&str> = HashSet::new();
        let mut pending: Vec<&str> = roots.to_vec();
        while let Some(name) = pending.pop() {
            if reached.insert(name) {
                collect_refs(&rules[index[name]].body, &mut pending);
            }
        }
        for rule in &rules {
            if !reached.contains(rule.name.as_str()) {
                problems.push(format!(
                    "line {}: rule `{}` is unreachable from {}",
                    rule.line,
                    rule.name,
                    roots.join(", ")
                ));
            }
        }
    }
    if problems.is_empty() {
        Ok(Grammar { rules, index })
    } else {
        Err(problems)
    }
}

fn is_token_rule(name: &str) -> bool {
    TOKEN_RULES.contains(&name)
}

/// The syntactic rules: those reachable from `program` when token rules are
/// treated as terminals. Sorted for determinism.
fn syntactic_rules(grammar: &Grammar) -> Vec<String> {
    let mut reached: BTreeSet<String> = BTreeSet::new();
    let mut pending = vec![START.to_string()];
    while let Some(name) = pending.pop() {
        if is_token_rule(&name) || !reached.insert(name.clone()) {
            continue;
        }
        let mut refs = Vec::new();
        collect_refs(&grammar.rule(&name).body, &mut refs);
        pending.extend(refs.into_iter().map(str::to_string));
    }
    reached.into_iter().collect()
}

fn syntactic_terminals(grammar: &Grammar) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for name in syntactic_rules(grammar) {
        collect_terminals(&grammar.rule(&name).body, &mut out);
    }
    out.into_iter().map(str::to_string).collect()
}

fn rule_terminals(grammar: &Grammar, name: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    collect_terminals(&grammar.rule(name).body, &mut out);
    out.into_iter().map(str::to_string).collect()
}

fn workspace_file(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()))
}

fn main_grammar() -> Grammar {
    let mut roots = vec![START];
    roots.extend_from_slice(EXTRA_ROOTS);
    load_grammar(&workspace_file(GRAMMAR_PATH), &roots).unwrap_or_else(|problems| {
        panic!(
            "{GRAMMAR_PATH} is not a valid grammar:\n{}",
            problems.join("\n")
        )
    })
}

// ---------------------------------------------------------------------------
// Tokens
// ---------------------------------------------------------------------------

/// The `TokenKind` variant name: `KwFn`, `Arrow`, `Ident`, ...
fn variant_name(kind: &TokenKind) -> String {
    let debug = format!("{kind:?}");
    debug
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or_default()
        .to_string()
}

/// Lexes `text` as exactly one token.
fn single_token(text: &str) -> Option<TokenKind> {
    let (tokens, diagnostics) = lex(text, "terminal.aic");
    match tokens.as_slice() {
        [token, eof] if diagnostics.is_empty() && eof.kind == TokenKind::Eof => {
            Some(token.kind.clone())
        }
        _ => None,
    }
}

/// Variant names of `enum TokenKind`, split into unit variants (keywords,
/// punctuation) and variants that carry a value.
fn lexer_token_kinds(lexer_src: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let body = lexer_src
        .split("pub enum TokenKind {")
        .nth(1)
        .and_then(|rest| rest.split("\n}").next())
        .expect("`pub enum TokenKind` in src/lexer.rs");
    let mut units = BTreeSet::new();
    let mut with_value = BTreeSet::new();
    for line in body.lines().map(str::trim) {
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let name: String = line
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if name.is_empty() {
            continue;
        }
        if line[name.len()..].starts_with('(') {
            with_value.insert(name);
        } else if name != "Eof" {
            units.insert(name);
        }
    }
    (units, with_value)
}

fn is_word(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

// ---------------------------------------------------------------------------
// Earley recognizer
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sym {
    T(usize),
    N(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Terminal {
    /// A keyword or punctuation token, by `TokenKind` variant name.
    Kind(String),
    /// A contextual keyword: an identifier with this spelling.
    Word(String),
    /// A token rule such as `ident` or `int`.
    Token(String),
}

impl Terminal {
    fn describe(&self) -> String {
        match self {
            Terminal::Kind(kind) => kind.clone(),
            Terminal::Word(word) => format!("\"{word}\""),
            Terminal::Token(rule) => rule.clone(),
        }
    }

    fn matches(&self, kind: &TokenKind, kind_name: &str) -> bool {
        match self {
            Terminal::Kind(expected) => expected == kind_name,
            Terminal::Word(word) => matches!(kind, TokenKind::Ident(name) if name == word),
            Terminal::Token(rule) => match (rule.as_str(), kind) {
                ("ident", TokenKind::Ident(_)) => true,
                ("binding_ident", TokenKind::Ident(name)) => {
                    !name.starts_with(|c: char| c.is_ascii_uppercase())
                }
                ("int", TokenKind::Int(_))
                | ("float", TokenKind::Float(_))
                | ("string", TokenKind::String(_))
                | ("char", TokenKind::Char(_))
                | ("template", TokenKind::Template(_))
                | ("label", TokenKind::Label(_)) => true,
                ("tuple_index", TokenKind::Int(literal)) => {
                    literal.suffix.is_none() && literal.raw_text.bytes().all(|b| b.is_ascii_digit())
                }
                ("nested_tuple_index", TokenKind::Float(literal)) => {
                    literal.suffix.is_none()
                        && literal.raw_text.split_once('.').is_some_and(|(a, b)| {
                            !a.is_empty()
                                && !b.is_empty()
                                && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit())
                        })
                }
                _ => false,
            },
        }
    }
}

struct Production {
    lhs: usize,
    rhs: Vec<Sym>,
}

type Item = (usize, usize, usize);

#[derive(Default)]
struct EarleySet {
    items: Vec<Item>,
    seen: HashSet<Item>,
    /// Items whose next symbol is a nonterminal, by that nonterminal.
    waiting: HashMap<usize, Vec<usize>>,
    predicted: HashSet<usize>,
}

struct Recognizer {
    terminals: Vec<Terminal>,
    nonterminals: Vec<String>,
    nonterminal_index: HashMap<String, usize>,
    productions: Vec<Production>,
    by_lhs: Vec<Vec<usize>>,
    nullable: Vec<bool>,
}

struct RecognizeError {
    /// Index of the first token the grammar cannot accept (`tokens.len()`
    /// for the end of input).
    position: usize,
    expected: Vec<String>,
}

impl Recognizer {
    /// Converts the syntactic rules to BNF: groups, `?`, `*` and `+` become
    /// fresh nonterminals.
    fn new(grammar: &Grammar) -> Recognizer {
        let mut recognizer = Recognizer {
            terminals: Vec::new(),
            nonterminals: Vec::new(),
            nonterminal_index: HashMap::new(),
            productions: Vec::new(),
            by_lhs: Vec::new(),
            nullable: Vec::new(),
        };
        let names = syntactic_rules(grammar);
        for name in &names {
            recognizer.nonterminal(name);
        }
        for name in &names {
            let lhs = recognizer.nonterminal_index[name];
            recognizer.add_alternatives(lhs, &grammar.rule(name).body);
        }
        recognizer.by_lhs = vec![Vec::new(); recognizer.nonterminals.len()];
        for (id, production) in recognizer.productions.iter().enumerate() {
            recognizer.by_lhs[production.lhs].push(id);
        }
        recognizer.nullable = vec![false; recognizer.nonterminals.len()];
        let mut changed = true;
        while changed {
            changed = false;
            for production in &recognizer.productions {
                if !recognizer.nullable[production.lhs]
                    && production
                        .rhs
                        .iter()
                        .all(|sym| matches!(sym, Sym::N(n) if recognizer.nullable[*n]))
                {
                    recognizer.nullable[production.lhs] = true;
                    changed = true;
                }
            }
        }
        recognizer
    }

    fn nonterminal(&mut self, name: &str) -> usize {
        if let Some(&id) = self.nonterminal_index.get(name) {
            return id;
        }
        let id = self.nonterminals.len();
        self.nonterminals.push(name.to_string());
        self.nonterminal_index.insert(name.to_string(), id);
        id
    }

    fn fresh(&mut self) -> usize {
        let name = format!("#{}", self.nonterminals.len());
        self.nonterminal(&name)
    }

    fn terminal(&mut self, terminal: Terminal) -> usize {
        if let Some(id) = self.terminals.iter().position(|t| *t == terminal) {
            return id;
        }
        self.terminals.push(terminal);
        self.terminals.len() - 1
    }

    fn add_alternatives(&mut self, lhs: usize, node: &Node) {
        let alternatives: Vec<&Node> = match node {
            Node::Alt(alts) => alts.iter().collect(),
            other => vec![other],
        };
        for alternative in alternatives {
            let items: Vec<&Node> = match alternative {
                Node::Seq(items) => items.iter().collect(),
                other => vec![other],
            };
            let rhs = items.into_iter().map(|item| self.symbol(item)).collect();
            self.productions.push(Production { lhs, rhs });
        }
    }

    fn symbol(&mut self, node: &Node) -> Sym {
        match node {
            Node::Term(text) => {
                let kind = single_token(text)
                    .unwrap_or_else(|| panic!("terminal `{text}` is not one lexer token"));
                let terminal = match kind {
                    TokenKind::Ident(name) => Terminal::Word(name),
                    other => Terminal::Kind(variant_name(&other)),
                };
                Sym::T(self.terminal(terminal))
            }
            Node::Ref(name) if is_token_rule(name) => {
                Sym::T(self.terminal(Terminal::Token(name.clone())))
            }
            Node::Ref(name) => Sym::N(self.nonterminal(name)),
            Node::Seq(_) | Node::Alt(_) => {
                let id = self.fresh();
                self.add_alternatives(id, node);
                Sym::N(id)
            }
            Node::Opt(inner) | Node::Star(inner) | Node::Plus(inner) => {
                let id = self.fresh();
                let item = self.symbol(inner);
                let (base, repeat) = match node {
                    Node::Opt(_) => (vec![], None),
                    Node::Star(_) => (vec![], Some(vec![Sym::N(id), item])),
                    _ => (vec![item], Some(vec![Sym::N(id), item])),
                };
                self.productions.push(Production { lhs: id, rhs: base });
                let second = repeat.unwrap_or_else(|| vec![item]);
                self.productions.push(Production {
                    lhs: id,
                    rhs: second,
                });
                Sym::N(id)
            }
            Node::Special(text) => panic!("special sequence `? {text} ?` in the syntactic grammar"),
        }
    }

    fn add(&self, set: &mut EarleySet, item: Item) {
        if set.seen.insert(item) {
            if let Some(Sym::N(next)) = self.productions[item.0].rhs.get(item.1) {
                set.waiting.entry(*next).or_default().push(set.items.len());
            }
            set.items.push(item);
        }
    }

    /// Earley recognition with the Aycock-Horspool fix for nullable
    /// nonterminals. The rules that `tokens` use are added to `used`.
    fn recognize(
        &self,
        start: &str,
        tokens: &[TokenKind],
        used: &mut BTreeSet<String>,
    ) -> Result<(), RecognizeError> {
        let start = self.nonterminal_index[start];
        let kind_names: Vec<String> = tokens.iter().map(variant_name).collect();
        let matching: Vec<Vec<usize>> = tokens
            .iter()
            .zip(&kind_names)
            .map(|(kind, name)| {
                (0..self.terminals.len())
                    .filter(|&t| self.terminals[t].matches(kind, name))
                    .collect()
            })
            .collect();
        let n = tokens.len();
        let mut sets: Vec<EarleySet> = (0..=n).map(|_| EarleySet::default()).collect();
        for &production in &self.by_lhs[start] {
            self.add(&mut sets[0], (production, 0, 0));
        }
        for i in 0..=n {
            let mut j = 0;
            while j < sets[i].items.len() {
                let (production, dot, origin) = sets[i].items[j];
                j += 1;
                let rule = &self.productions[production];
                match rule.rhs.get(dot) {
                    None => {
                        let parents: Vec<Item> = sets[origin]
                            .waiting
                            .get(&rule.lhs)
                            .map(|ids| ids.iter().map(|&k| sets[origin].items[k]).collect())
                            .unwrap_or_default();
                        for (p, d, o) in parents {
                            self.add(&mut sets[i], (p, d + 1, o));
                        }
                    }
                    Some(Sym::N(next)) => {
                        if sets[i].predicted.insert(*next) {
                            for &p in &self.by_lhs[*next] {
                                self.add(&mut sets[i], (p, 0, i));
                            }
                        }
                        if self.nullable[*next] {
                            self.add(&mut sets[i], (production, dot + 1, origin));
                        }
                    }
                    Some(Sym::T(terminal)) => {
                        if i < n && matching[i].contains(terminal) {
                            self.add(&mut sets[i + 1], (production, dot + 1, origin));
                        }
                    }
                }
            }
        }
        let is_whole = |&(p, d, o): &Item| {
            o == 0 && self.productions[p].lhs == start && d == self.productions[p].rhs.len()
        };
        let accepted: Vec<Item> = sets[n].items.iter().copied().filter(is_whole).collect();
        if !accepted.is_empty() {
            self.add_used(&sets, accepted, used);
            return Ok(());
        }
        let position = (0..=n)
            .rev()
            .find(|&i| !sets[i].items.is_empty())
            .unwrap_or(0);
        let expected: BTreeSet<String> = sets[position]
            .items
            .iter()
            .filter_map(|&(p, d, _)| match self.productions[p].rhs.get(d) {
                Some(Sym::T(t)) => Some(self.terminals[*t].describe()),
                _ => None,
            })
            .collect();
        Err(RecognizeError {
            position,
            expected: expected.into_iter().collect(),
        })
    }

    /// Adds the rules of each way to read the tokens: it goes back from the `whole` items of
    /// the last set. An item that leads to no whole program is not on such a way.
    fn add_used(&self, sets: &[EarleySet], whole: Vec<Item>, used: &mut BTreeSet<String>) {
        let mut seen: HashSet<(usize, Item)> = HashSet::new();
        let mut open: Vec<(usize, Item)> =
            whole.into_iter().map(|it| (sets.len() - 1, it)).collect();
        // The items that end in a set, by the nonterminal that they are.
        let mut ended: HashMap<usize, HashMap<usize, Vec<Item>>> = HashMap::new();
        while let Some((at, item)) = open.pop() {
            if !seen.insert((at, item)) {
                continue;
            }
            let (production, dot, origin) = item;
            let rule = &self.productions[production];
            if dot == rule.rhs.len() {
                used.insert(self.nonterminals[rule.lhs].clone());
            }
            let Some(before) = dot.checked_sub(1) else {
                continue;
            };
            let previous = (production, before, origin);
            let Sym::N(part) = rule.rhs[before] else {
                open.push((at - 1, previous));
                continue;
            };
            let ended = ended.entry(at).or_insert_with(|| {
                let mut by_lhs: HashMap<usize, Vec<Item>> = HashMap::new();
                for &(p, d, o) in &sets[at].items {
                    if d == self.productions[p].rhs.len() {
                        let lhs = self.productions[p].lhs;
                        by_lhs.entry(lhs).or_default().push((p, d, o));
                    }
                }
                by_lhs
            });
            for &inner in ended.get(&part).into_iter().flatten() {
                if sets[inner.2].seen.contains(&previous) {
                    open.push((inner.2, previous));
                    open.push((at, inner));
                }
            }
        }
    }
}

fn line_column(source: &str, offset: usize) -> (usize, usize) {
    let before = &source[..offset.min(source.len())];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, column)
}

/// Recognizes one source file and the holes of its templates. Returns a
/// message for the first part the grammar rejects. The rules that it uses are added to `used`.
fn recognize_source(
    recognizer: &Recognizer,
    source: &str,
    used: &mut BTreeSet<String>,
) -> Result<(), String> {
    let (tokens, diagnostics) = lex(source, "corpus.aic");
    if !diagnostics.is_empty() {
        return Err(format!("lexer diagnostics: {diagnostics:?}"));
    }
    let tokens: Vec<Token> = tokens
        .into_iter()
        .filter(|t| t.kind != TokenKind::Eof)
        .collect();
    let kinds: Vec<TokenKind> = tokens.iter().map(|t| t.kind.clone()).collect();
    if let Err(err) = recognizer.recognize(START, &kinds, used) {
        let (offset, found) = match tokens.get(err.position) {
            Some(token) => (
                token.span.start,
                format!("`{}`", &source[token.span.start..token.span.end]),
            ),
            None => (source.len(), "end of input".to_string()),
        };
        let (line, column) = line_column(source, offset);
        return Err(format!(
            "{line}:{column}: grammar does not accept {found}; expected one of: {}",
            err.expected.join(" ")
        ));
    }
    for token in &tokens {
        let TokenKind::Template(raw) = &token.kind else {
            continue;
        };
        for hole in template_expressions(raw) {
            let hole = &raw[hole];
            let (hole_tokens, _) = lex_template_expression(hole, "hole.aic");
            let kinds: Vec<TokenKind> = hole_tokens
                .into_iter()
                .map(|t| t.kind)
                .filter(|k| *k != TokenKind::Eof)
                .collect();
            if recognizer.recognize("expr", &kinds, used).is_err() {
                let (line, column) = line_column(source, token.span.start);
                return Err(format!(
                    "{line}:{column}: template hole `{hole}` is not an expr"
                ));
            }
        }
    }
    Ok(())
}

fn aic_files(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("read {}: {err}", dir.display()))
        .map(|entry| entry.expect("directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            // Tests that run at the same time change caches such as `.liyana-cache`.
            let is_cache = path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'));
            if recursive && !is_cache {
                aic_files(&path, true, out);
            }
        } else if path.extension().is_some_and(|ext| ext == "aic") {
            out.push(path);
        }
    }
}

struct CorpusReport {
    accepted: usize,
    rejected_by_parser: Vec<String>,
    /// Relative path to the grammar's complaint, for parser-accepted files.
    failures: BTreeMap<String, String>,
    /// The rules of the grammar that the accepted files use.
    used: BTreeSet<String>,
}

fn check_corpus(dirs: &[(&str, bool)]) -> CorpusReport {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for (dir, recursive) in dirs {
        aic_files(&root.join(dir), *recursive, &mut files);
    }
    let recognizer = Recognizer::new(&main_grammar());
    let mut report = CorpusReport {
        accepted: 0,
        rejected_by_parser: Vec::new(),
        failures: BTreeMap::new(),
        used: BTreeSet::new(),
    };
    for path in files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let source = fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {rel}: {err}"));
        let (_, diagnostics) = parse(&source, &rel);
        if diagnostics
            .iter()
            .any(|d| matches!(d.severity, Severity::Error))
        {
            report.rejected_by_parser.push(rel);
            continue;
        }
        report.accepted += 1;
        if let Err(message) = recognize_source(&recognizer, &source, &mut report.used) {
            report.failures.insert(rel, message);
        }
    }
    report
}

// ---------------------------------------------------------------------------
// Program generator
// ---------------------------------------------------------------------------

/// SplitMix64.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    fn pick<'s>(&mut self, samples: &[&'s str]) -> &'s str {
        samples[self.below(samples.len())]
    }
}

/// Spellings for token rules. Identifier spellings are chosen once per
/// program, so a `where` clause always names a declared generic parameter
/// (rule L3). None of them is a keyword, a contextual keyword, the name of an
/// attribute (rule L4) or a spelling the parser recovers from (`var`,
/// `elif`).
const IDENT_SAMPLES: &[&str] = &["x", "item_2", "Value", "T", "_tmp"];
const BINDING_IDENT_SAMPLES: &[&str] = &["x", "item_2", "_tmp"];
const INT_SAMPLES: &[&str] = &["0", "42", "0xFF", "0b1010", "0o17", "1_000", "7u8", "9i64"];
const FLOAT_SAMPLES: &[&str] = &["1.5", "2.5e-3", "0.5f64", "1e9"];
const STRING_SAMPLES: &[&str] = &[
    "\"text\"",
    "\"tab\\t quote\\\" \\u{41}\"",
    "r\"C:\\dir\"",
    "r#\"say \"hi\"\"#",
    "\"\"\"\n    two\n    lines\n    \"\"\"",
];
const CHAR_SAMPLES: &[&str] = &["'c'", "'\\n'", "'\\u{1F600}'"];
const TEMPLATE_SAMPLES: &[&str] = &[
    "f\"value {x}\"",
    "$\"{{braces}} {x + 1}\"",
    "f\"\\{escaped\\} {x.y}\"",
    "f\"{f(\"-\", '}')} {f(\\\"-\\\")} {f\"{x}\"}\"",
];
const LABEL_SAMPLES: &[&str] = &["'outer"];
const TUPLE_INDEX_SAMPLES: &[&str] = &["0", "1"];
const NESTED_TUPLE_INDEX_SAMPLES: &[&str] = &["0.1", "1.0"];

struct GenToken {
    text: String,
    /// The token rule that produced the token (`ident`, `int`, ...), if any.
    token_rule: Option<&'static str>,
    /// Indexes of the rules being expanded when the token was produced,
    /// outermost first.
    stack: Vec<usize>,
}

impl GenToken {
    fn rule_at<'g>(&self, grammar: &'g Grammar, depth_from_top: usize) -> &'g str {
        self.stack
            .len()
            .checked_sub(depth_from_top + 1)
            .map_or("", |i| grammar.rules[self.stack[i]].name.as_str())
    }

    fn innermost<'g>(&self, grammar: &'g Grammar) -> &'g str {
        self.rule_at(grammar, 0)
    }
}

struct Generator<'g> {
    grammar: &'g Grammar,
    /// Minimal number of nested expansions to derive each rule.
    min_depth: Vec<usize>,
    rng: Rng,
    ident: &'static str,
    binding_ident: &'static str,
    out: Vec<GenToken>,
    stack: Vec<usize>,
    /// `(rule, top-level alternative)` pairs used by the current program.
    hits: HashSet<(usize, usize)>,
}

fn node_min_depth(grammar: &Grammar, table: &[usize], node: &Node) -> usize {
    match node {
        Node::Term(_) | Node::Special(_) | Node::Opt(_) | Node::Star(_) => 0,
        Node::Ref(name) if is_token_rule(name) => 0,
        Node::Ref(name) => table[grammar.index[name]].saturating_add(1),
        Node::Seq(items) => items
            .iter()
            .map(|n| node_min_depth(grammar, table, n))
            .max()
            .unwrap_or(0),
        Node::Alt(alts) => alts
            .iter()
            .map(|n| node_min_depth(grammar, table, n))
            .min()
            .unwrap_or(0),
        Node::Plus(inner) => node_min_depth(grammar, table, inner),
    }
}

impl<'g> Generator<'g> {
    fn new(grammar: &'g Grammar, seed: u64) -> Self {
        let mut table = vec![usize::MAX; grammar.rules.len()];
        let mut changed = true;
        while changed {
            changed = false;
            for (i, rule) in grammar.rules.iter().enumerate() {
                let depth = node_min_depth(grammar, &table, &rule.body);
                if depth < table[i] {
                    table[i] = depth;
                    changed = true;
                }
            }
        }
        Generator {
            grammar,
            min_depth: table,
            rng: Rng(seed),
            ident: "x",
            binding_ident: "x",
            out: Vec::new(),
            stack: Vec::new(),
            hits: HashSet::new(),
        }
    }

    fn min(&self, node: &Node) -> usize {
        node_min_depth(self.grammar, &self.min_depth, node)
    }

    fn fits(&self, node: &Node, depth: usize) -> bool {
        depth.saturating_add(self.min(node)) <= MAX_DEPTH
    }

    fn program(&mut self) -> Vec<GenToken> {
        self.out.clear();
        self.hits.clear();
        self.ident = self.rng.pick(IDENT_SAMPLES);
        self.binding_ident = self.rng.pick(BINDING_IDENT_SAMPLES);
        self.expand(self.grammar.index[START], 0);
        std::mem::take(&mut self.out)
    }

    /// Picks uniformly among the alternatives that fit in the depth limit;
    /// when none fits, picks one with the smallest minimal depth.
    fn choose(&mut self, alts: &[Node], depth: usize) -> usize {
        let fitting: Vec<usize> = (0..alts.len())
            .filter(|&i| self.fits(&alts[i], depth))
            .collect();
        if fitting.is_empty() {
            (0..alts.len())
                .min_by_key(|&i| self.min(&alts[i]))
                .expect("alternatives")
        } else {
            fitting[self.rng.below(fitting.len())]
        }
    }

    /// Repetitions for `*` (and extra ones for `+`): 0, 1 or 2.
    fn repetitions(&mut self, node: &Node, depth: usize) -> usize {
        if !self.fits(node, depth) {
            return 0;
        }
        match self.rng.below(10) {
            0..=3 => 0,
            4..=7 => 1,
            _ => 2,
        }
    }

    fn expand(&mut self, rule: usize, depth: usize) {
        let grammar = self.grammar;
        self.stack.push(rule);
        let depth = depth + 1;
        match &grammar.rules[rule].body {
            Node::Alt(alts) => {
                let k = self.choose(alts, depth);
                self.hits.insert((rule, k));
                self.generate(&alts[k], depth);
            }
            body => {
                self.hits.insert((rule, 0));
                self.generate(body, depth);
            }
        }
        self.stack.pop();
    }

    fn generate(&mut self, node: &'g Node, depth: usize) {
        match node {
            Node::Term(text) => self.emit(text.clone(), None),
            Node::Ref(name) if is_token_rule(name) => {
                let rule = TOKEN_RULES
                    .iter()
                    .copied()
                    .find(|r| *r == name.as_str())
                    .expect("token rule");
                let text = self.sample(rule);
                self.emit(text, Some(rule));
            }
            Node::Ref(name) => self.expand(self.grammar.index[name], depth),
            Node::Seq(items) => items.iter().for_each(|item| self.generate(item, depth)),
            Node::Alt(alts) => {
                let k = self.choose(alts, depth);
                self.generate(&alts[k], depth);
            }
            Node::Opt(inner) => {
                if self.fits(inner, depth) && self.rng.below(2) == 0 {
                    self.generate(inner, depth);
                }
            }
            Node::Star(inner) => {
                for _ in 0..self.repetitions(inner, depth) {
                    self.generate(inner, depth);
                }
            }
            Node::Plus(inner) => {
                for _ in 0..=self.repetitions(inner, depth) {
                    self.generate(inner, depth);
                }
            }
            Node::Special(text) => panic!("cannot generate special sequence `? {text} ?`"),
        }
    }

    fn sample(&mut self, rule: &str) -> String {
        let samples = match rule {
            "ident" => return self.ident.to_string(),
            "binding_ident" => return self.binding_ident.to_string(),
            "int" => INT_SAMPLES,
            "float" => FLOAT_SAMPLES,
            "string" => STRING_SAMPLES,
            "char" => CHAR_SAMPLES,
            "template" => TEMPLATE_SAMPLES,
            "label" => LABEL_SAMPLES,
            "tuple_index" => TUPLE_INDEX_SAMPLES,
            "nested_tuple_index" => NESTED_TUPLE_INDEX_SAMPLES,
            other => panic!("no samples for token rule `{other}`"),
        };
        self.rng.pick(samples).to_string()
    }

    fn emit(&mut self, text: String, token_rule: Option<&'static str>) {
        self.out.push(GenToken {
            text,
            token_rule,
            stack: self.stack.clone(),
        });
    }
}

/// The rule from the grammar header (L1 and L2) that a generated program
/// breaks, if any. These are parser rules that depend on nearby tokens, so
/// EBNF cannot state them; such programs are not valid Liyana and are
/// skipped.
fn broken_lookahead_rule(grammar: &Grammar, tokens: &[GenToken]) -> Option<&'static str> {
    let ends_type_name = |token: &GenToken| {
        token.innermost(grammar) == "module_path"
            && ["type_np", "return_type"].contains(&token.rule_at(grammar, 1))
    };
    for (i, token) in tokens.iter().enumerate() {
        // L1: a cast type that ends in a name, followed by `<`.
        if token.text == "<"
            && token.innermost(grammar) == "binary_op"
            && i > 0
            && tokens[i - 1].token_rule == Some("ident")
            && ends_type_name(&tokens[i - 1])
        {
            return Some("L1 `<` after a cast type");
        }
        // L2: `let P = value else { .. };` where `value` ends with an `if`
        // without `else`.
        if token.text == "else"
            && token.innermost(grammar) == "let_stmt"
            && i > 0
            && tokens[i - 1].text == "}"
            && tokens[i - 1].innermost(grammar) == "block"
            && tokens[i - 1].rule_at(grammar, 1) == "if_expr"
        {
            return Some("L2 `if` without `else` before `else` of let-else");
        }
    }
    None
}

fn render(tokens: &[GenToken]) -> String {
    let mut out = String::new();
    for token in tokens {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push(' ');
        }
        out.push_str(&token.text);
        if matches!(token.text.as_str(), ";" | "{" | "}") {
            out.push('\n');
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn grammar_file_is_well_formed() {
    let grammar = main_grammar();
    let text = workspace_file(GRAMMAR_PATH);
    assert!(
        text.lines()
            .take(5)
            .any(|line| line.contains(&format!("Version: {GRAMMAR_VERSION}"))),
        "{GRAMMAR_PATH} must name version {GRAMMAR_VERSION} in its header"
    );
    let main_rs = workspace_file("src/main.rs");
    assert!(
        main_rs.contains(&format!(
            "const GRAMMAR_VERSION: &str = \"{GRAMMAR_VERSION}\";"
        )),
        "src/main.rs GRAMMAR_VERSION must be {GRAMMAR_VERSION}"
    );
    for rule in TOKEN_RULES {
        assert!(
            grammar.index.contains_key(*rule),
            "token rule `{rule}` is not defined"
        );
    }
    for name in syntactic_rules(&grammar) {
        let rule = grammar.rule(&name);
        assert!(
            !has_special(&rule.body),
            "line {}: syntactic rule `{name}` uses a special sequence; only token rules may",
            rule.line
        );
    }
}

#[test]
fn grammar_covers_every_lexer_token() {
    let grammar = main_grammar();
    let lexer_src = workspace_file("src/lexer.rs");
    let keywords: BTreeSet<String> = KEYWORDS.iter().map(|(word, _)| word.to_string()).collect();
    let (unit_kinds, value_kinds) = lexer_token_kinds(&lexer_src);
    assert!(
        unit_kinds.contains("Arrow") && unit_kinds.contains("KwFn"),
        "could not read TokenKind from src/lexer.rs: {unit_kinds:?}"
    );

    let mut problems = Vec::new();
    let mapped: BTreeSet<String> = VALUE_TOKENS.iter().map(|(k, _)| k.to_string()).collect();
    if mapped != value_kinds {
        problems.push(format!(
            "TokenKind variants with a value are {value_kinds:?}, but VALUE_TOKENS maps {mapped:?}"
        ));
    }
    for (_, rule) in VALUE_TOKENS {
        if !is_token_rule(rule) || !grammar.index.contains_key(*rule) {
            problems.push(format!("token rule `{rule}` is not a defined token rule"));
        }
    }

    let listed = rule_terminals(&grammar, "keyword");
    if listed != keywords {
        problems.push(format!(
            "rule `keyword` lists {listed:?}, but src/lexer.rs has {keywords:?}"
        ));
    }
    let reserved = rule_terminals(&grammar, "reserved_word");
    let contextual = rule_terminals(&grammar, "contextual_keyword");
    let expected_contextual: BTreeSet<String> =
        CONTEXTUAL_KEYWORDS.iter().map(|s| s.to_string()).collect();
    if contextual != expected_contextual {
        problems.push(format!(
            "rule `contextual_keyword` lists {contextual:?}, but the parser compares {expected_contextual:?}"
        ));
    }

    let syntactic = syntactic_terminals(&grammar);
    let mut covered_kinds = BTreeSet::new();
    for terminal in syntactic.iter().chain(&reserved) {
        let Some(kind) = single_token(terminal) else {
            problems.push(format!(
                "terminal `{terminal}` is not exactly one lexer token"
            ));
            continue;
        };
        match &kind {
            TokenKind::Ident(name) => {
                if !CONTEXTUAL_KEYWORDS.contains(&name.as_str()) {
                    problems.push(format!(
                        "word terminal `{terminal}` is neither a lexer keyword nor a contextual keyword"
                    ));
                }
            }
            other => {
                let name = variant_name(other);
                if is_word(terminal) && !name.starts_with("Kw") {
                    problems.push(format!("word terminal `{terminal}` lexes as {name}"));
                }
                covered_kinds.insert(name);
            }
        }
    }
    for keyword in &keywords {
        if !syntactic.contains(keyword) && !reserved.contains(keyword) {
            problems.push(format!(
                "keyword `{keyword}` of src/lexer.rs is not used by the syntactic grammar or listed in `reserved_word`"
            ));
        }
    }
    for word in &reserved {
        if !keywords.contains(word) {
            problems.push(format!("reserved word `{word}` is not a lexer keyword"));
        }
        if syntactic.contains(word) {
            problems.push(format!(
                "reserved word `{word}` is used by the syntactic grammar"
            ));
        }
    }
    for word in CONTEXTUAL_KEYWORDS {
        if !syntactic.contains(*word) {
            problems.push(format!(
                "contextual keyword `{word}` is not used by the grammar"
            ));
        }
    }
    for kind in &unit_kinds {
        if !covered_kinds.contains(kind) {
            problems.push(format!(
                "token kind `{kind}` of src/lexer.rs has no terminal in the grammar"
            ));
        }
    }
    assert!(
        problems.is_empty(),
        "grammar and lexer disagree:\n{}",
        problems.join("\n")
    );
}

#[test]
fn generated_programs_parse_without_errors() {
    let grammar = main_grammar();
    let mut generator = Generator::new(&grammar, SEED);
    let mut attempts = 0;
    let mut accepted = 0;
    let mut tokens_total = 0;
    let mut skipped: BTreeMap<&str, usize> = BTreeMap::new();
    let mut hits: HashSet<(usize, usize)> = HashSet::new();
    let mut failures = Vec::new();
    while accepted < GENERATED_PROGRAMS {
        attempts += 1;
        assert!(
            attempts <= MAX_ATTEMPTS,
            "only {accepted} of {attempts} generated programs followed rules L1 and L2: {skipped:?}"
        );
        let tokens = generator.program();
        if let Some(rule) = broken_lookahead_rule(&grammar, &tokens) {
            *skipped.entry(rule).or_default() += 1;
            continue;
        }
        accepted += 1;
        tokens_total += tokens.len();
        hits.extend(generator.hits.iter().copied());
        let source = render(&tokens);
        // The corpus of the port has no random programs, so this is not `parse`.
        let (_, diagnostics, _) = parse_with_stats(&source, "generated.aic");
        let errors: Vec<String> = diagnostics
            .iter()
            // The generated names are no names of attributes (rule L4), and
            // there are few of them, so they repeat (rule L5).
            .filter(|d| matches!(d.severity, Severity::Error))
            .filter(|d| !["E1376", "E1111", "E1252", "E1245"].contains(&d.code.as_str()))
            .map(|d| {
                let at = d.spans.first().map_or(0, |span| span.start);
                let (line, column) = line_column(&source, at);
                format!("{}:{}: {} {}", line, column, d.code, d.message)
            })
            .collect();
        if !errors.is_empty() {
            failures.push(format!(
                "program {attempts}:\n{source}\ndiagnostics:\n{}",
                errors.join("\n")
            ));
        }
    }
    println!(
        "generated {accepted} programs ({tokens_total} tokens) in {attempts} attempts; \
         skipped for lookahead rules: {skipped:?}"
    );
    assert!(
        failures.is_empty(),
        "{} of {GENERATED_PROGRAMS} generated programs do not parse; first ones:\n\n{}",
        failures.len(),
        failures
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n----------\n")
    );

    // Every alternative of every syntactic rule was generated at least once.
    let mut missing = Vec::new();
    for name in syntactic_rules(&grammar) {
        let id = grammar.index[&name];
        let alternatives = match &grammar.rules[id].body {
            Node::Alt(alts) => alts.len(),
            _ => 1,
        };
        for k in 0..alternatives {
            if !hits.contains(&(id, k)) {
                missing.push(format!("{name} (alternative {})", k + 1));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "the generator never produced: {}",
        missing.join(", ")
    );
}

#[test]
fn parser_accepted_corpus_matches_grammar() {
    let report = check_corpus(&[("examples", true), ("tests/golden", false), ("std", true)]);
    println!(
        "recognized {} parser-accepted files; skipped {} files the parser rejects: {:?}",
        report.accepted,
        report.rejected_by_parser.len(),
        report.rejected_by_parser
    );
    assert!(
        report.accepted >= 300,
        "expected at least 300 parser-accepted corpus files, found {}",
        report.accepted
    );
    let exceptions: BTreeMap<&str, &str> = RECOGNIZER_EXCEPTIONS.iter().copied().collect();
    let unexpected: Vec<String> = report
        .failures
        .iter()
        .filter(|(path, _)| !exceptions.contains_key(path.as_str()))
        .map(|(path, message)| format!("{path}:{message}"))
        .collect();
    assert!(
        unexpected.is_empty(),
        "the grammar rejects files that the parser accepts:\n{}",
        unexpected.join("\n")
    );
    for path in exceptions.keys() {
        assert!(
            report.failures.contains_key(*path),
            "{path} is listed in RECOGNIZER_EXCEPTIONS but the grammar accepts it now"
        );
    }
    // These files are in the corpus of the port, so the parser of `compiler/aicc` reads each rule.
    let without_a_file: Vec<String> = syntactic_rules(&main_grammar())
        .into_iter()
        .filter(|rule| !report.used.contains(rule))
        .collect();
    assert!(
        without_a_file.is_empty(),
        "no file uses these rules, so add an example with them: {}",
        without_a_file.join(", ")
    );
}

#[test]
fn the_rules_of_a_program_are_the_ones_of_its_parse() {
    let recognizer = Recognizer::new(&main_grammar());
    let used_by = |source: &str| {
        let mut used = BTreeSet::new();
        assert_eq!(recognize_source(&recognizer, source, &mut used), Ok(()));
        used
    };
    let used = used_by("fn f(a: Int) -> Int { if a > 1 { a } else { 0 } }");
    for rule in ["program", "param_list", "if_expr", "else_clause", "literal"] {
        assert!(used.contains(rule), "{rule}");
    }
    // The recognizer starts these rules for the program too, but none of them ends in it.
    for rule in [
        "match_expr",
        "struct_decl",
        "generics",
        "let_stmt",
        "call_args",
    ] {
        assert!(!used.contains(rule), "{rule}");
    }
    // The rules in the hole of a template count too.
    let used = used_by("fn f(a: Int) -> String { f\"{g(a)}\" }");
    assert!(used.contains("call_args"));
}

#[test]
fn recognizer_accepts_and_rejects_small_programs() {
    let recognizer = Recognizer::new(&main_grammar());
    for source in [
        "fn main() -> Int { 0 }",
        "fn f(x: Int) -> Int { if x > 0 { x } else { 0 - x } }",
        "fn g() -> Int { let s = f\"{1 + 2}\"; 0 }",
        "fn main() -> Int { let _ = 1; let _: Int = 2; 0 }",
        "fn main() -> Int { for _ in 0..3 {}; 0 }",
        "struct S(pub (Int, Int), pub(crate) (Int, Int), pub (), pub (Int), pub Int);",
        "impl P { fn f(self) -> Int { 0 } fn g(&mut self, x: Int) -> Int { x } }",
        "fn f(v: Vec[Int]) -> () { v[{0}] = 2; v[{ let i = 0; i }].x[{0}] += 1; }",
        "fn f(x: Bool) -> Int { if x {} else if x {} while x {} match x {} 0 }",
        "fn f(x: Bool) -> () requires x {}",
        "fn f(x: Bool) -> Int requires match x { _ => x } && x ensures if x { true } else { x } {}",
        "struct S { x: Bool } invariant match x { true => true, _ => false }",
        "fn f(x: Bool) -> Int { if match x { _ => x } { 1 } else { 2 } for i in unsafe { x } {} match if x { 1 } else { 2 } { _ => 0 } }",
        "fn f(x: P) -> Int { if (P {}) == x {} for i in x {} if let P { .. } = x {} 0 }",
        "fn main() -> Int { match 1 { 1 => if true { 1 } else { 2 } (2) => 3, _ => 0 } }",
        "fn f(x: Int) -> Int { match x { 1 => { 1 } -5..=-2 => { 2 } ..=0 if x < 0 => { x } (2) => { x }(1), _ => { 0 } - 1 } }",
    ] {
        let (_, diagnostics) = parse(source, "accepted.aic");
        assert!(diagnostics.is_empty(), "{source}\n{diagnostics:#?}");
        assert_eq!(recognize_source(&recognizer, source, &mut BTreeSet::new()), Ok(()), "{source}");
    }
    // Each of these is also rejected by the parser.
    for source in [
        "fn main() -> Int { 0 ",
        "fn main() -> Int { let = 1; 0 }",
        "fn g() -> Int { let s = f\"{let}\"; 0 }",
        "fn main() -> Int { let mut _ = 1; 0 }",
        "fn main() -> Int { let x = _; 0 }",
        "fn main() -> Int { for mut _ in 0..3 {}; 0 }",
        "struct S(pub(crat) Int);",
        "impl P { fn f(self x: Int) -> Int { x } }",
        "trait T[A] { fn f(&self x: Int) -> Int; }",
        "fn main() -> Int { if P {}.on { 1 } else { 0 } }",
        "fn f(x: Bool) -> Int requires { x } { 0 }",
        "fn f(v: Vec[Int]) -> () { v[{0] = 2; }",
        "fn main() -> Int { let c = true; if c {} [1, 2]; 0 }",
        "fn main() -> Int { match 1 { 1 => 2 (2) => 3, _ => 0 } }",
        "fn main() -> Int { loop { break 'a: loop {} } }",
        "fn main() -> Int { let f = || { 1 }.x; 0 }",
        "fn main() -> Vec[Int] { let v = [1]; v[break] }",
        "extern \"C\" fn puts(s: String) -> Int;",
        "trait T { total fn f(self) -> Int; }",
    ] {
        let (_, diagnostics) = parse(source, "rejected.aic");
        assert!(
            diagnostics
                .iter()
                .any(|d| matches!(d.severity, Severity::Error)),
            "the parser now accepts `{source}`: update the grammar and this list"
        );
        assert!(
            recognize_source(&recognizer, source, &mut BTreeSet::new()).is_err(),
            "grammar accepts `{source}`"
        );
    }
}

#[test]
fn ebnf_reader_reports_undefined_nonterminal() {
    let problems = load_grammar("program = item* ;\n", &["program"])
        .err()
        .expect("undefined nonterminal");
    assert!(
        problems
            .iter()
            .any(|p| p.contains("line 1") && p.contains("undefined nonterminal `item`")),
        "{problems:?}"
    );
}

#[test]
fn ebnf_reader_reports_unterminated_terminal() {
    let problems = load_grammar("program = \"fn ;\nitem = \"x\" ;\n", &["program"])
        .err()
        .expect("unterminated terminal");
    assert_eq!(problems, vec!["line 1: unterminated terminal".to_string()]);
}

#[test]
fn ebnf_reader_reports_duplicate_and_unreachable_rules() {
    let src = "program = a ;\na = \"x\" ;\na = \"y\" ;\nunused = \"z\" ;\n";
    let problems = load_grammar(src, &["program"])
        .err()
        .expect("duplicate rule");
    assert!(
        problems
            .iter()
            .any(|p| p.contains("line 3: duplicate rule `a`")),
        "{problems:?}"
    );
    let problems = load_grammar("program = \"x\" ;\nunused = \"z\" ;\n", &["program"])
        .err()
        .expect("unreachable rule");
    assert_eq!(
        problems,
        vec!["line 2: rule `unused` is unreachable from program".to_string()]
    );
}

#[test]
fn ebnf_reader_reports_syntax_errors() {
    let cases = [
        (
            "program = \"x\"\n",
            "expected `;` at the end of rule `program`",
        ),
        ("program = (* open\n", "unterminated comment"),
        ("program = ? letters ;\n", "unterminated special sequence"),
        ("program = ( \"x\" ;\n", "expected `)` to close a group"),
        ("program = \"\" ;\n", "empty terminal"),
        ("program = | \"x\" ;\n", "empty alternative"),
    ];
    for (src, expected) in cases {
        let problems = load_grammar(src, &["program"])
            .err()
            .unwrap_or_else(|| panic!("`{src}` should not load"));
        assert!(
            problems.iter().any(|p| p.contains(expected)),
            "`{src}`: expected `{expected}`, got {problems:?}"
        );
    }
}

#[test]
fn ebnf_reader_reads_postfix_operators_and_special_sequences() {
    let grammar = load_grammar(
        "program = a? \"x\"* ( a | b )+ ? any text ? ;\na = 'q' ;\nb = \"'\" ;\n",
        &["program"],
    )
    .unwrap_or_else(|problems| panic!("{problems:?}"));
    let expected = Node::Seq(vec![
        Node::Opt(Box::new(Node::Ref("a".into()))),
        Node::Star(Box::new(Node::Term("x".into()))),
        Node::Plus(Box::new(Node::Alt(vec![
            Node::Ref("a".into()),
            Node::Ref("b".into()),
        ]))),
        Node::Special("any text".into()),
    ]);
    assert_eq!(grammar.rule("program").body, expected);
    assert_eq!(grammar.rule("b").body, Node::Term("'".into()));
}
