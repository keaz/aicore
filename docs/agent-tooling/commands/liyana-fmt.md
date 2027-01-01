# `liyana fmt` Guide

*For AI agents that write Liyana programs.*

Related docs:
- [Agent-First Liyana Command Playbook](../liyana-command-playbook.md)
- [Syntax reference](../../reference/syntax.md)
- [`src/formatter.rs`](../../../src/formatter.rs), [`src/formatter/layout.rs`](../../../src/formatter/layout.rs), [`src/format_files.rs`](../../../src/format_files.rs)

## What it does

`liyana fmt <file>` rewrites a source file in canonical layout. `liyana fmt <file> --check`
only compares: it exits `0` when the file is already canonical and `1` (with
`format check failed: <file>` on stderr) when it is not. The file is never written in
`--check` mode.

`liyana fmt <folder>` does the same for each source (`.liy`, or `.aic` from before) below the
folder, in the order of the paths. It leaves out files and folders whose name starts with a dot
(`.liyana`, `.liyana-cache`, `.git`, `._main.liy`), `target` and `node_modules`, and it does not follow
links to folders. It also leaves out a [spec file](../../cli-contract.md#spec-files), which
is for `liyana synthesize` and no program. With `--check` it names each file that would change, one
line for each. A file with a syntax error does not stop the others.

The formatter re-prints the program from the parsed IR, so indentation, line breaks and
spacing are canonical. Only two things in the source have a say in the line breaks: a
comma after the last item of a list, and a comment (see [Line breaks](#line-breaks)).
Everything other than whitespace that the programmer wrote is kept:

- every `//` and `/* */` comment, including `///` doc-style comments
- typed holes (`_` in type positions)
- `pub` / `pub(crate)` visibility, `async`/`unsafe` methods, struct field defaults
- receiver spelling (`self`, `&self`, `&mut self`, `self: Self`)
- literal spelling (`0xFF`, `1.5f32`, `"\u{301}"`, `$"..."` / `f"..."` templates), also in attribute arguments
- sugar the parser lowers: `for` loops, `else if`, `let (a, _) = ...`

## Usage

```bash
liyana fmt src/main.liy
liyana fmt src/main.liy --check
liyana fmt .                       # each file of the project
liyana fmt . --check
```

## Line breaks

The line width is **100 characters**. A comment at the end of a line does not count. A
line is longer only when there is no place to break it: a string and a type stay on one
line.

**Lists** are the arguments of a call, the parameters of a function or a closure, the
fields of a struct literal, the items of a `[..]` literal and of a tuple, the payload of
an enum variant, and all of these in patterns. A list is on one line, or it has a line
for each item and a comma after the last one. It has a line for each item when

1. it does not fit into the line width, or
2. the source has a comma after the last item, or
3. there is a comment between its items.

```liyana fragment
let p = P {
    a: 1,
    b: 2,
};
```

stays as it is because of the comma after `b: 2`. Take the comma away, and it becomes
`let p = P {a: 1, b: 2};`. The outer list breaks before the lists in it:

```liyana fragment
send(
    first_long_argument,
    [1, 2, 3],
);
```

When a list with one item does not fit, and the item is or ends with a list, the inner
list has the lines: `Some(P {`, then the fields, then `})`.

**Chains** of operators and of method calls (three calls or more) that do not fit start
a new line before each operator, or before each `.` after the first call:

```liyana fragment
let total = first_long_operand
    + second_long_operand
    - third_long_operand;
```

**Clauses** of a function (`effects`, `capabilities`, `requires`, `ensures`,
`decreases`) and of a loop (`invariant`, `decreases`) are on the line of the head when
all of them fit. Otherwise each clause has its own line, and so has the `{`:

```liyana fragment
fn middle(low: Int, high: Int) -> Int
    requires low >= 0
    requires low <= high
    ensures result >= low && result <= high
{
```

The `{` is on its own line too when the operands behind `if`, `while` or `match` are on
several lines. Alternatives of a pattern (`A(x) | B(x)`) that do not fit have a line for
each.

## Comment placement

The lexer keeps comments as trivia with source spans, and the formatter re-emits them
at fixed slots:

| Source position | Output |
|---|---|
| On its own line before an item, statement, block tail, struct field, enum variant, trait/impl method, match arm, attribute, `module`, or `import` | Own line before that element, at its indentation |
| After code on the same line (`x + 1 // why`) | Same line, after the element |
| After a `{` on the same line | Same line, after the `{` |
| After the last element of a block, struct, enum, trait, impl, or match | Own line before the closing `}` |
| After the last item of the file | End of the file |
| Between the items of a list | At the same place; the list has a line for each item |
| Inside a part of an element that has no line of its own (inside an operand, an `if` condition or a type) | Own line directly above the list item, or the element, that has the part |

Additional rules:

- A blank line between two elements or comments is kept; runs of blank lines collapse to one.
- `import` lines are sorted by their path, part by part (`import a.b` before
  `import a.b.c` before `import a.c`), with no groups: a blank line between two imports
  goes away. Comments before or after an import move with it.
- A trait or trait impl with no methods prints as `trait Name;` / `impl Name[T];`
  unless it contains a comment, in which case the braces are kept.
- The name of a type stays as it is written: `Float` and `UInt` do not become `Float64` and
  `USize`.

Trailing whitespace inside a comment is removed. The comment text is otherwise unchanged.

## Canonicalizations

These rewrites change spelling but not meaning, and are applied on every run:

- `where` clauses move into the generic parameter list: `fn f[T](x: T) -> T where T: Eq`
  becomes `fn f[T: Eq](x: T) -> T`.
- `effects { ... }` and `capabilities { ... }` lists are sorted and de-duplicated.
- Parentheses that the program does not need are removed, except where they show the order
  of two different operators: around `&&` in `||`, and around an operand of `&`, `|`, `^`,
  `<<` or `>>`, or around one of these in another operator. So `(a && b) || c` and
  `(1 & 2) | 3` keep them. The formatter adds none that the program does not need:
  `a && b || c` stays as it is.
- A `module` declaration is followed by one blank line.

## Safety check

Before `liyana fmt` writes anything, it re-parses its own output and compares it with
the input:

1. the output must parse without errors;
2. the output must contain exactly the same comment texts;
3. every number, string, and char literal must keep its exact spelling, in order;
4. the parsed program must be identical apart from source positions and the
   canonicalizations above.

If any check fails, `liyana fmt` exits with the internal-error code, does not touch the file,
and prints ``internal error: `liyana fmt` has a defect: formatter self-check failed: ... <file> is
unchanged``. Report it with the input file.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Formatted (or already canonical with `--check`) |
| `1` | Input has parse errors (diagnostics on stdout), or `--check` found a difference |
| `2` | A path does not exist, cannot be read or written, or is not UTF-8; or a folder has no source. `cannot format <path>: <reason>` on stderr |
| `3` | Formatter self-check failed; that file is not written |

For a folder, the exit code is the highest one of its files.

## Programmatic use

- `liyana::formatter::format_source(source, file)` is the `liyana fmt` pipeline: parse,
  format with comments, and verify. It returns `FormatError::Diagnostics` for parse
  errors and `FormatError::Verification` when the safety check fails.
- `liyana::formatter::format_program(&ir)` prints an IR program that has no source
  text (generated code). It cannot print comments, and a tuple `let` loses trailing
  `_` positions because the IR does not record them.
- `liyana::format_files::format_path(path, is_check)` formats a file or a folder and
  returns what happened to each file.
- `liyana::lexer::lex_with_comments(source, file)` returns tokens plus `Comment { text, span }`
  trivia; `lex` returns tokens only.

The LSP `textDocument/formatting` request uses `format_source`, so editor formatting
keeps comments too, and returns no edits when the document does not parse or the
safety check fails.

## Validation

```bash
cargo test --locked --lib -- formatter::
cargo test --locked --lib -- lexer::
cargo test --locked --test formatter_tests
cargo test --locked --test golden_tests
```

`tests/formatter_tests.rs` formats every checked-in `.liy` file that parses and fails
if a comment changes, the safety check trips, or a second run changes the output.
