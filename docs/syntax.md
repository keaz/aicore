# Syntax Contract

This file names the grammar contract of the `aic` command-line compiler and its formatting rules.

Version: `mvp-grammar-v8`

## Grammar

- The grammar contract is [`docs/grammar.ebnf`](grammar.ebnf) (`mvp-grammar-v8`). `aic grammar --ebnf` prints it; `aic grammar --json` also reports the version, the grammar path and this file as `source_contract_path`.
- The source of truth is the Rust parser and lexer, `src/parser.rs` and `src/lexer.rs`. The self-host compiler in `compiler/aic/` is frozen and is not the CLI's parser.
- `tests/grammar_conformance_tests.rs` checks the grammar against the parser in both directions: programs generated from the grammar must parse, and every example, golden and std file that the parser accepts must match the grammar. It also checks that every lexer keyword and token appears in the grammar. `make ci` runs it.
- If parser behaviour changes, update `docs/grammar.ebnf` in the same change; the conformance test fails until you do.
- The rules in prose, with the diagnostics for each mistake, are in the language reference: [syntax](reference/syntax.md), [types](reference/types.md), [expressions](reference/expressions.md), [statements](reference/statements.md), [pattern matching](reference/pattern-matching.md), [generics](reference/generics.md), [modules](reference/modules.md), [effects](reference/effects.md) and [contracts](reference/contracts.md).

Example (match on a string, a struct pattern and a char):

```aic
struct User {
    name: String,
    age: Int,
}

fn route(method: String, user: User, c: Char) -> Int {
    let status = match method {
        "GET" => 200,
        "POST" => 201,
        _ => 405,
    };
    let age = match user {
        User { age, .. } => age,
    };
    match c {
        'a' => status + age,
        _ => status,
    }
}
```

## Canonical formatting contract

- Layout is IR-driven: indentation, line breaks, and spacing are re-printed from the IR. A line has at most 100 characters when it can be broken. A list that does not fit, or that has a comma after its last item in the source, has a line for each item.
- `aic fmt` never loses source text other than whitespace. `//` comments (including `///`) are lexed as trivia and re-emitted before the next item, statement, field, variant, method, match arm, or item of a list, or at the end of the line they trailed. Typed holes print as `_`; visibility, receivers, field defaults, and literal spellings are kept.
- The only non-whitespace rewrites are documented canonicalizations: `where` bounds moved inline, sorted imports/effects/capabilities, a comma after the last item of a list on several lines, and normalized parentheses. Parentheses around `&&` in `||`, and around mixed bit operations, stay as written.
- `aic fmt` re-parses its output and refuses to write if a comment, a literal spelling, or the program changed.
- `aic fmt` output is deterministic for equivalent source.
- Formatting is idempotent: applying formatter to formatter output must produce byte-identical text.
- Full rules: [`aic fmt` guide](agent-tooling/commands/aic-fmt.md).
