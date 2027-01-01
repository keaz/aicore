# The Specification of Liyana

*For users of Liyana.*

This page says what Liyana guarantees as a whole, and which page has the rules of each part. Each rule is on one page only.

## Goals

- A program has one canonical form: the compiler makes its intermediate representation (IR) from the source, and `liyana fmt` prints the source from it.
- The same input gives the same output: diagnostics, formatting, IR and built programs.
- There is no `null`. A value that can be absent is an `Option[T]`.
- The compiler checks types, effects, capabilities, ownership and contracts. What it cannot prove about a contract, the program checks when it runs.
- `liyana build` makes native programs with LLVM.

## The page for each part

| Part | Rules |
|---|---|
| Syntax | [Syntax](reference/syntax.md) and the complete [grammar](grammar.ebnf), version `mvp-grammar-v8` |
| Modules, imports and names | [Modules](reference/modules.md) |
| Types and number literals | [Types](reference/types.md) |
| Operators and conversions | [Expressions](reference/expressions.md), [integer arithmetic and overflow](reference/integer-arithmetic.md) |
| Statements and loops | [Statements](reference/statements.md), [iterators](reference/iterators.md) |
| Patterns | [Pattern matching](reference/pattern-matching.md) |
| Generics, traits and methods | [Generics](reference/generics.md), [core traits](reference/core-traits.md), [`dyn` objects](reference/dyn-trait-objects.md) |
| Effects and capabilities | [Effects](reference/effects.md) |
| Contracts and proofs | [Contracts](reference/contracts.md) |
| Ownership, borrows and `drop` | [Memory](reference/memory.md) |
| Maps, sets and JSON | [Maps and sets](reference/maps-and-sets.md), [JSON forms](reference/json.md) |
| The standard library | [Std API](std-api/index.md), [what can change](std-compatibility.md) |
| Packages and C code | [Package workflow](package-workflow.md) |
| The canonical format | [`liyana fmt`](agent-tooling/commands/liyana-fmt.md) |
| The command line | [CLI contract](cli-contract.md) |
| Native code | [LLVM backend](llvm-backend.md) |

## IR

`liyana ir <file> --emit json` prints the IR as JSON. It has a schema version, and stable numbers for symbols, types and nodes:

- [IR schema](ir-schema.md)
- [How the numbers are given](id-allocation.md)

`liyana ir-migrate <ir.json>` brings the JSON of an older version to the present one, and `liyana migrate <path> --dry-run --json` plans this for sources too.

## Diagnostics

Each diagnostic has:

- `code`: a stable name, such as `E2001`
- `severity`: `error`, `warning` or `note`
- `message`
- `spans`: a list of `{file, start, end, label}`
- `help`: a list of texts
- `suggested_fixes`: a list of `{message, replacement, start, end}`

`liyana check --json` and `liyana diag --json` print them as a JSON array, always in the same order. After a syntax error, the parser goes on at the next statement or item, so one run can report several. The [JSON schema](diagnostics.schema.json) has the form, the [registry](diagnostic-codes.md) the codes, and the [catalog](errors/catalog.md) a cause and a correction for each of them.

## Same input, same output

- `liyana fmt` prints the same text for programs that differ only in white space, and changes nothing in its own output.
- The numbers in the IR follow the policy `id-policy-v1` ([rules](id-allocation.md)).
- Two builds of the same sources with the same tools give the same program ([build cache](cli-contract.md#the-build-cache)).
