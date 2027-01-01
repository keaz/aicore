# Agent-First Language Feature Playbook

*For AI agents that write Liyana programs.*

Purpose: map implemented Liyana language features to practical AI-agent authoring loops.

Primary implementation references:
- [`README.md`](../../README.md)
- [`OriginalPrompt.md`](../archive/OriginalPrompt.md), the first brief of the project
- [`src/parser.rs`](../../src/parser.rs)
- [`src/typecheck.rs`](../../src/typecheck.rs)
- [`docs/reference/`](../reference/)
- [`docs/diagnostic-codes.md`](../diagnostic-codes.md)

Agent rule: treat this playbook as the fast path for deciding which implemented language surface to use, but confirm final semantics against the linked reference docs and `liyana check --json` before applying automated edits.

## Core Features (Issue #322)

For each feature area, use the table as an operational contract.

| Feature area | When to use | How to use | Common failure modes (diagnostics) | Verification commands | Canonical references |
|---|---|---|---|---|---|
| Syntax and parsing | Any source authoring/edit loop | Keep syntax canonical; prefer deterministic formatting after edits | Parser-family errors (`E1001-E1099`), intrinsic form errors (`E1093`) | `liyana fmt <file> --check`, `liyana check <file> --json` | [`syntax.md`](../reference/syntax.md) |
| Modules/imports | Multi-file/package decomposition | Require explicit imports; keep transitive dependencies explicit | Import/module errors (`E2100-E2105`) | `liyana check <entry> --json`, `liyana ir <entry> --emit json` | [`modules.md`](../reference/modules.md) |
| Visibility boundaries | Public API shaping across modules | Default to private; expose only required functions/types/fields with `pub` / `pub(crate)` | Visibility/access failures (`E12xx`), unresolved symbols (`E2102`) | `liyana check <entry> --json` | [`modules.md`](../reference/modules.md) |
| Statements and control expressions | Binding/mutation/branching loops | Keep assignment statement-only; keep branch/loop typing explicit | Loop/control typing errors (`E1273-E1276`), named/positional call ordering (`E1092`) | `liyana check <file> --json`, `liyana fmt <file> --check` | [`statements.md`](../reference/statements.md), [`expressions.md`](../reference/expressions.md) |
| Types + aliases + consts | Reusable type intent and compile-time constants | Use `type` aliases for repeated signatures; keep `const` initializers pure/constant-safe | Alias/const parse errors (`E1075-E1081`), assignment type mismatch (`E1269`) | `liyana check <file> --json`, `liyana ir <file> --emit json` | [`types.md`](../reference/types.md) |
| Functions, async, extern/intrinsic | Core behavior + FFI/runtime boundaries | Start pure; add async/effects/unsafe explicitly; keep intrinsics declaration-only | `await` misuse (`E1256`,`E1257`), intrinsic shape errors (`E1093`), extern ABI errors (`E2120-E2124`) | `liyana check <file> --json`, `liyana verify-intrinsics --json` | [`syntax.md`](../reference/syntax.md), [`expressions.md`](../reference/expressions.md) |
| Option/Result and `?` propagation | Null-free absence and recoverable errors | Model absence with `Option[T]`; failure with `Result[T,E]`; `impl IntoError[ParseError, AppError]` lets `?` convert this error, and other mismatches need `map_err` | `?` misuse (`E1260-E1262`), conversion between foreign types (`E1365`), typed-hole warning for unresolved placeholders (`E6003`) | `liyana check <file> --json`, `liyana explain E1260` | [`types.md`](../reference/types.md), [`expressions.md`](../reference/expressions.md) |

## Advanced Features (Issue #323)

Use these features only when their verification and diagnostics loops are part of the plan.

| Feature area | When to use | How to use | Pitfalls + diagnostics | Verification commands | Canonical references |
|---|---|---|---|---|---|
| Pattern matching | Enum/Option/Result exhaustive branching | Prefer `match` over nested conditionals for variant logic | Guard/or-pattern typing failures (`E1270-E1272`) and other `E12xx` match typing/exhaustiveness diagnostics | `liyana check <file> --json`, `liyana explain E1270` | [`pattern-matching.md`](../reference/pattern-matching.md) |
| Generics + trait bounds + `where` | Reusable constrained APIs | Declare explicit bounds inline and/or in `where`; avoid implicit assumptions; give a trait method a default body when most types need the same one; no `type`/`const` members in a trait block | Bound failures (`E1258`), invalid bound declarations (`E1259`), unspecialized generic function values (`E1282`), a missing method without a default body (`E1107`), unsupported trait members (`E1084`, `E1085`) | `liyana check <file> --json`, `liyana ir <file> --emit json` | [`generics.md`](../reference/generics.md) |
| Effects + capabilities + protocol discipline | Side-effect and authority-safe APIs | Declare both `effects { ... }` and `capabilities { ... }`; keep resource lifecycle legal | Effect/capability/protocol errors (`E2001-E2009`) | `liyana check <file> --json`, `liyana suggest-effects <file>` | [`effects.md`](../reference/effects.md) |
| Contracts (`requires/ensures/invariant`) | Semantic correctness guards at API boundaries | Keep contract expressions pure; encode executable intent in pre/post/invariant clauses | Contract failures (`E4001-E4005`), calls that always break a `requires` clause (`E4006`), an `impl` that requires more than its trait (`E4015`), effectful contract expressions (`E2002`) | `liyana check <file> --json`, `liyana run <file>` | [`contracts.md`](../reference/contracts.md) |
| Memory/ownership/drop | Values with one owner (handles, `drop`), cheap changes of large data | Pass values by name, without `&` or `.clone()`; use `liyana context --for function <name>` to see which parameters a function takes; rely on scope-end cleanup of data and handles; mark a function `#[no_share]` where a copy would be too slow, and `#[no_alloc]`, `#[no_copy]` or `#[no_rc]` where it and everything that it calls must never ask for heap memory, copy contents or change a count of owners; change a value of the caller through a `RefMut` parameter and `&mut value` | Use after move (`E1277`), move out of a container (`E1327`), second owner in `#[no_share]` (`E1372`), a broken promise about costs (`E1382-E1384`, not proven: `E1385`) or about panics (`E1390`), borrow/mutation failures (`E1263-E1269`), a reference that gets away from its place (`E1332-E1334`) | `liyana check <file> --json`, `liyana check <file> --report-shares`, optional `liyana run <file> --check-leaks` | [`memory-ownership.md`](../agent-recipes/memory-ownership.md), [`memory.md`](../reference/memory.md) |
| Iterators and `for-in` | Lazy pipeline composition and collection traversal | Use `iter().map().filter().take().collect()` for deterministic transform chains | Usually surfaced as type/bound failures (`E1258`,`E1269`) when iterator shapes mismatch | `liyana check <file> --json`, `liyana run <file>` | [`iterators.md`](../reference/iterators.md) |
| Dyn trait objects | Runtime polymorphism where static dispatch is impractical | Use object-safe traits and explicit impl blocks; store/pass as `dyn Trait` | Object-safety/type mismatch diagnostics (`E12xx` type-check family) | `liyana check <file> --json`, `liyana run <file>` | [`dyn-trait-objects.md`](../reference/dyn-trait-objects.md) |

## Guaranteed vs Open-Contract Behavior

Guaranteed (ship-level) behavior comes from:
- [`docs/reference/*.md`](../reference/)
- [`src/parser.rs`](../../src/parser.rs) + [`src/typecheck.rs`](../../src/typecheck.rs)
- [`docs/diagnostic-codes.md`](../diagnostic-codes.md)

Behavior that only an open [issue](https://github.com/keaz/aicore/issues) describes does not exist yet. Do not write code that needs it.

Rule for agents: when you are not sure whether something exists, run `liyana check --json` on a small program that uses it.

## Automation Guardrails

1. Edit in smallest compilable increments.
2. Run `liyana fmt <file> --check` before and after semantic edits.
3. Run `liyana check <entry> --json` after each feature-level step.
4. Use `liyana explain <CODE>` to generate deterministic remediation plans.
5. For API-sensitive changes, run `liyana diff --semantic <old> <new> --fail-on-breaking`.
