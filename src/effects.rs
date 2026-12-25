use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::BTreeSet;

use crate::fn_effects;
use crate::ir;
use crate::lexer::{lex, TokenKind};
use crate::type_names::shown;

pub const KNOWN_EFFECTS: &[&str] = &[
    "io",
    "fs",
    "net",
    "time",
    "rand",
    "env",
    "proc",
    "concurrency",
    "panic",
    "diverge",
    CHANGE,
];

/// Effects that describe what a call does to the program around it rather than what it
/// touches: `panic` (it may stop the program), `diverge` (it may never return) and
/// [`CHANGE`]. They grant no authority, so they need no capability.
pub const CONTROL_EFFECTS: &[&str] = &["panic", "diverge", CHANGE];

/// The effect of a closure that changes what it captured. It is in function types only
/// (`E1379`): for a named function, the signature shows what it changes (`E1378`). See
/// `src/typecheck/change_effect.rs`.
pub const CHANGE: &str = "change";

/// Whether `effect` is a control effect (see [`CONTROL_EFFECTS`]).
pub fn is_control_effect(effect: &str) -> bool {
    CONTROL_EFFECTS.contains(&effect)
}

pub const KNOWN_CAPABILITIES: &[&str] = &[
    "io",
    "fs",
    "net",
    "time",
    "rand",
    "env",
    "proc",
    "concurrency",
];

/// `effects { .. } capabilities { .. }` with every name of the language and the
/// declared effects of some tests, for the function that a test runner writes around
/// them. A signature is the text of a test up to its body.
pub fn every_effect_clause<'a>(signatures: impl IntoIterator<Item = &'a str>) -> String {
    let signatures = signatures.into_iter().map(declared_effects);
    let names: BTreeSet<&str> = signatures.flatten().collect();
    let is_declared = |name: &&&str| !name.is_empty() && !KNOWN_EFFECTS.contains(*name);
    let with_declared = |of_language: &[&str]| {
        let declared = names.iter().filter(is_declared);
        let of_language = of_language.iter().filter(|name| **name != CHANGE);
        let all: Vec<&str> = of_language.chain(declared).copied().collect();
        all.join(", ")
    };
    format!(
        "effects {{ {} }} capabilities {{ {} }}",
        with_declared(KNOWN_EFFECTS),
        with_declared(KNOWN_CAPABILITIES)
    )
}

/// The names in the `effects { ... }` clause of a function signature.
fn declared_effects(signature: &str) -> Vec<&str> {
    let (tokens, _) = lex(signature, "");
    let mut clause = (tokens.iter()).skip_while(|it| !matches!(it.kind, TokenKind::KwEffects));
    let open = clause.find(|it| matches!(it.kind, TokenKind::LBrace));
    let close = clause.find(|it| matches!(it.kind, TokenKind::RBrace));
    let names = match (open, close) {
        (Some(open), Some(close)) => &signature[open.span.end..close.span.start],
        _ => "",
    };
    names.split(',').map(str::trim).collect()
}

/// Adds `effect` to the `effects { ... }` clause of a function signature
/// written as source text, unless the clause already lists it. Test harnesses
/// use it to give test functions the `panic` effect their assertions need.
pub fn add_effect_to_signature(signature: &str, effect: &str) -> String {
    let Some(open) = signature.find("effects {") else {
        return signature.to_string();
    };
    let body_start = open + "effects {".len();
    let Some(close) = signature[body_start..].find('}') else {
        return signature.to_string();
    };
    let listed = signature[body_start..body_start + close]
        .split(',')
        .any(|name| name.trim() == effect);
    if listed {
        return signature.to_string();
    }
    format!(
        "{} {},{}",
        &signature[..body_start],
        effect,
        &signature[body_start..]
    )
}

/// The order of effects in a clause: by name, and effects with one name by
/// module. A path such as `app.storage.db` stands where `db` stands. The effect
/// variables come last.
pub fn order(a: &str, b: &str) -> Ordering {
    let split = |name: &str| {
        let is_variable = fn_effects::is_variable(name);
        let shown = shown(name);
        let (module, name) = shown.rsplit_once('.').unwrap_or(("", &shown));
        (is_variable, name.to_string(), module.to_string())
    };
    split(a).cmp(&split(b))
}

/// Puts the clauses of all functions and methods in order and leaves out the names
/// that stand for no effect. `type_names::separate` reported them.
pub fn normalize(program: &mut ir::Program) {
    let declared: BTreeSet<String> = (program.items.iter())
        .filter_map(|item| match item {
            ir::Item::Effect(def) => Some(def.name.clone()),
            _ => None,
        })
        .collect();
    let is_known = |name: &String| {
        KNOWN_EFFECTS.contains(&name.as_str())
            || declared.contains(name)
            || fn_effects::is_variable(name)
    };
    for ty in &mut program.types {
        let sorted = fn_effects::map_effects(&ty.repr, |mut effects| {
            effects.retain(is_known);
            effects
        });
        if let Cow::Owned(sorted) = sorted {
            ty.repr = sorted;
        }
    }
    for func in program.items.iter_mut().flat_map(ir::Item::functions_mut) {
        for (names, of_language) in [
            (&mut func.effects, KNOWN_EFFECTS),
            (&mut func.capabilities, KNOWN_CAPABILITIES),
        ] {
            names.retain(|it| {
                of_language.contains(&it.as_str())
                    || declared.contains(it)
                    || fn_effects::is_variable(it)
            });
            names.sort_by(|a, b| order(a, b));
            names.dedup();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::diagnostics::Diagnostic;
    use crate::package_loader::ON_DISK;
    use crate::type_names::{separate, Modules};
    use crate::{ir, ir_builder::build, parser::parse};

    use super::{every_effect_clause, normalize, order, CHANGE, KNOWN_CAPABILITIES, KNOWN_EFFECTS};

    /// The program of one file after the passes that check its clauses.
    fn checked(source: &str) -> (ir::Program, Vec<Diagnostic>) {
        let (program, errors) = parse(source, "test.aic");
        assert!(errors.is_empty(), "{errors:?}");
        let program = program.expect("program");
        let separated = separate(
            &program,
            &Modules {
                of_items: &[],
                imports: &BTreeMap::new(),
                packages: &BTreeMap::new(),
                files: &BTreeMap::new(),
                entry_file: "test.aic",
            },
            &ON_DISK,
        );
        let mut ir = build(separated.program.as_ref().unwrap_or(&program));
        normalize(&mut ir);
        (ir, separated.diagnostics)
    }

    fn codes(source: &str) -> Vec<String> {
        checked(source).1.into_iter().map(|it| it.code).collect()
    }

    #[test]
    fn wrong_names_are_reported_in_every_kind_of_function() {
        let clauses = "effects { nope, io, io } capabilities { wrong, io, io }";
        let expected = ["E2003", "E2004", "E2007", "E2008"];
        for source in [
            format!("fn f() -> () {clauses} {{ () }}"),
            format!("trait T {{ fn f(self) -> () {clauses}; }}"),
            format!("trait T {{ fn f(self) -> () {clauses} {{ () }} }}"),
            format!("struct S {{ x: Int }} impl S {{ fn f(self) -> () {clauses} {{ () }} }}"),
            format!(
                "struct S {{ x: Int }} trait T {{ fn f(self) -> (); }} impl T[S] {{ fn f(self) -> () {clauses} {{ () }} }}"
            ),
        ] {
            assert_eq!(codes(&source), expected, "{source}");
        }
        let source = "extern \"C\" fn f() -> () effects { nope };";
        assert_eq!(codes(source), ["E2003"]);
    }

    #[test]
    fn clauses_are_sorted_and_have_no_wrong_names() {
        let source = "effect db; fn f() -> () effects { time, nope, io, db, io } capabilities { time, db, io } { () }";
        let (program, _) = checked(source);
        let ir::Item::Function(func) = &program.items[1] else {
            panic!("expected function");
        };
        assert_eq!(func.effects, ["db", "io", "time"]);
        assert_eq!(func.capabilities, ["db", "io", "time"]);
    }

    #[test]
    fn the_function_around_a_test_has_the_declared_effects_of_the_test() {
        let signature = |rest: &str| format!("fn prop(n: Int) -> (){rest}");
        let of = |rest: &str| every_effect_clause([signature(rest).as_str()]);
        let clauses = |declared: &str| {
            let of_language = |names: &[&str]| names.join(", ") + declared;
            let of_functions = KNOWN_EFFECTS.iter().filter(|name| **name != CHANGE);
            let effects = of_language(&of_functions.copied().collect::<Vec<_>>());
            let capabilities = of_language(KNOWN_CAPABILITIES);
            format!("effects {{ {effects} }} capabilities {{ {capabilities} }}")
        };
        assert_eq!(of(""), clauses(""));
        let rest = " effects { a.db, io } capabilities { a.db, io } requires positive(n)";
        assert_eq!(of(rest), clauses(", a.db"));
        // One function around more than one test.
        let tests = [
            signature(rest),
            signature(""),
            signature(" effects { b, a.db }"),
        ];
        let of_all = every_effect_clause(tests.iter().map(String::as_str));
        assert_eq!(of_all, clauses(", a.db, b"));
    }

    #[test]
    fn paths_stand_where_their_last_word_stands() {
        let mut names = ["io", "b.db", "audit", "db_x", "a.db", "db", "z.audit"];
        names.sort_by(|a, b| order(a, b));
        assert_eq!(
            names,
            ["audit", "z.audit", "db", "a.db", "b.db", "db_x", "io"]
        );
    }

    #[test]
    fn an_unknown_effect_suggests_a_known_one() {
        let help = |source: &str| checked(source).1.remove(0).help;
        let of_language = help("fn f() -> () effects { oi } { () }");
        assert!(of_language[0].starts_with("known effects: io, "));
        assert_eq!(of_language[1], "did you mean 'io'?");

        let of_program = help("effect ledger; fn f() -> () effects { legder } { () }");
        assert_eq!(of_program[1], "declared effects: ledger");
        assert_eq!(of_program[2], "did you mean 'ledger'?");
    }

    #[test]
    fn control_effects_are_known_effects_but_not_capabilities() {
        let source = "fn f() -> () effects { diverge, panic } { () }";
        assert!(codes(source).is_empty());

        let source = "fn f() -> () effects { panic } capabilities { panic } { () }";
        let (_, errors) = checked(source);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, "E2007");
        let help = &errors[0].help;
        assert!(help
            .iter()
            .any(|it| it.contains("`panic` effect needs no capability")));
    }

    #[test]
    fn a_function_cannot_declare_change() {
        let source = "fn f() -> () effects { change, io } { () }";
        let (program, errors) = checked(source);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, "E1379");
        let ir::Item::Function(func) = &program.items[0] else {
            panic!("expected function");
        };
        assert_eq!(func.effects, ["io"]);

        let source = "fn f(g: Fn() -> Int effects { change }) -> () { () }";
        assert!(codes(source).is_empty());
        let source = "fn f() -> () capabilities { change } { () }";
        assert_eq!(codes(source), ["E2007"]);
    }

    #[test]
    fn add_effect_to_signature_inserts_once() {
        use super::add_effect_to_signature;
        assert_eq!(
            add_effect_to_signature("fn t() -> () effects { io }", "panic"),
            "fn t() -> () effects { panic, io }"
        );
        assert_eq!(
            add_effect_to_signature("fn t() -> () effects { }", "panic"),
            "fn t() -> () effects { panic, }"
        );
        assert_eq!(
            add_effect_to_signature("fn t() -> () effects { io, panic }", "panic"),
            "fn t() -> () effects { io, panic }"
        );
        assert_eq!(
            add_effect_to_signature("fn t() -> ()", "panic"),
            "fn t() -> ()"
        );
    }
}
