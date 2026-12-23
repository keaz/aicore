# Open Issue Contracts Reference

See also: [Spec](../spec.md), [Type System](../type-system.md), [Architecture](../architecture.md), [Contributing](../contributing.md), [Syntax](./syntax.md), [Types](./types.md), [Generics](./generics.md), [Memory](./memory.md), [Effects](./effects.md)

This page is an AI-agent-facing contract for residual follow-up work in language areas that historically tracked through GitHub issues.

- Historical issue lineage:
  - `#128` `[LANG-T4] Tuple types` (closed)
  - `#130` `[LANG-T6] Struct methods and method call syntax` (closed)
  - `#136` `[TYPE-T1] Trait method declarations and dynamic dispatch` (closed)
  - `#137` `[TYPE-T2] Borrow checker completeness` (closed)
  - `#138` `[TYPE-T3] Generic type constraints and where clauses` (closed)
  - `#139` `[TYPE-T4] Improved type inference` (closed)

The sections below intentionally separate `Current behavior` from `Target behavior`. `Target behavior` captures remaining follow-up work and future-proofing notes, not evidence that the historical epics above are still open. Work that is scheduled is tracked by the roadmap issues named in each section (see `docs/prod-readiness/execution-plan.md`). `Current behavior` was last checked against the Rust compiler (`src/parser.rs`, `src/typecheck.rs`, `src/codegen/`) on 2026-12-04.

## Issue #128: Tuple types

### Syntax form

- Current behavior:
  - Tuple type syntax, tuple literals, tuple destructuring in `let`/`match`, and numeric projection (`.0`, `.1`, ...) are implemented.
  - Grouping `(<expr>)` and unit `()` behavior remains unchanged.
  - The parser rejects tuple-wide mutable destructuring (`let mut (a, b) = ...`, `E1031`). A pattern cannot mark one binding mutable either (`let (mut a, b) = ...` is `E1048`), so copy the binding into a `let mut` to change it.
  - One-element tuples are written `(T,)` and `(x,)`.
- Target behavior:
  - Clarify long-term surface policy for tuple-wide and per-binding mutable destructuring.

### Type/effect/borrow behavior

- Current behavior:
  - Tuple constructor/projection typing and tuple-pattern arity checks are implemented in the type checker.
  - Tuple values and projected elements participate in existing borrow/mutability checks.
  - Code generation lowers every tuple pattern the checker accepts, nested to any depth (see [Pattern Matching](./pattern-matching.md)).
  - Known gap: a tuple with a `()` element (`((), 2)`) passes `aic check` and fails `aic build` (see [Types](./types.md)).
- Target behavior:
  - Lower `()` tuple elements without regressing deterministic typing/borrow behavior.

### Expected diagnostics

- Current behavior:
  - Tuple index out-of-range (`t.2` on a pair, `E1228`), non-tuple projection (`x.0` on an `Int`, `E1229`), and tuple-pattern arity mismatch (`E1242`) produce deterministic diagnostics.
  - Invalid tuple syntax continues to use deterministic parser diagnostics.
- Target behavior:
  - Preserve current diagnostics.

### Minimal test matrix template

| Case | Source sketch | Expected |
| --- | --- | --- |
| Parse tuple type | `fn f() -> (Int, String) { ... }` | Parses and lowers deterministically |
| Parse tuple literal | `let t = (1, "x");` | Literal accepted with correct arity |
| Projection typing | `t.0` / `t.1` | Correct element type |
| Destructure in `let` | `let (a, b) = t;` | Pattern binds correctly |
| Destructure in `match` | `match t { (x, y) => ... }` | Pattern typing + coverage checks |
| Negative index/type | `t.2`, `x.0` | Deterministic error diagnostics |

### Agent implementation checklist

- [x] Add execution coverage for tuple-pattern branches (`exec_tuple_types_destructure_match_and_field_access`, `exec_match_lowers_tuple_and_literal_payloads_three_levels_deep`).
- [ ] Confirm and document tuple-wide mutable-destructuring policy (`let mut (...)` vs per-binding `mut`).
- [ ] Lower `()` tuple elements, struct fields, parameters and locals in code generation.
- [ ] Keep tuple diagnostics and reference pages aligned with runtime behavior.

## Issue #130: Struct methods and method-call syntax

### Syntax form

- Current behavior:
  - Inherent impl blocks (`impl Type { ... }`) and impl methods are parsed and lowered.
  - Method call syntax (`value.method(...)`) and associated call syntax (`Type::name(...)`) resolve in type checking/codegen. An instance method can also be called as `Type::name(value)`.
  - Receiver spellings `self`, `self: Type`, `&self`, and `&mut self` are accepted in method signatures.
- Target behavior:
  - Preserve deterministic method/associated-call resolution while tightening remaining receiver-form semantics.
  - Keep impl merge/lookup behavior deterministic across multiple impl blocks.

### Type/effect/borrow behavior

- Current behavior:
  - Method dispatch is static and receiver-aware (`receiver type + method name`) with deterministic unknown-method handling.
  - Method effects participate in normal effect propagation checks.
  - `self` and `&self` take the receiver by value. `&mut self` takes the caller's storage: assignments to `self` and its fields inside the method update the caller's binding, the receiver must be a mutable, unborrowed place (`E1266`, `E1263`), and the receiver form must match the trait declaration (`E1108`). See [Statements](./statements.md).
- Target behavior:
  - Preserve existing static dispatch behavior and deterministic effect accounting.

### Expected diagnostics

- Current behavior:
  - Unknown method (`E1228`) and arity/type mismatch (`E1213`, `E1214`) paths produce deterministic method diagnostics. Calling an associated function with method syntax (`u.make()` for `fn make() -> User`) reports `E1213` (the receiver counts as an extra argument).
  - Invalid receiver signatures are diagnosed during parse/typecheck stages.
- Target behavior:
  - If receiver-reference semantics diverge, add dedicated mutability-mismatch diagnostics without changing existing deterministic failure behavior.

### Minimal test matrix template

| Case | Source sketch | Expected |
| --- | --- | --- |
| Inherent method parse | `impl User { fn is_adult(&self) -> Bool { ... } }` | Parses and lowers |
| Associated call | `User::new("A", 1)` | Resolves to associated function |
| Instance method call | `u.is_adult()` | Resolves with receiver binding |
| Mutable receiver | `u.bump_age()` with `&mut self` | Borrow checks enforce mutability |
| Effect propagation | `u.greet()` where method is `effects { io }` | Caller must declare required effects |
| Negative resolution | missing method / wrong args | Deterministic method diagnostics |

### Agent implementation checklist

- [x] Add explicit tests that distinguish `self`/`&self`/`&mut self` semantics (`exec_mutable_self_methods_update_the_callers_value`, `mutable_self_receivers_are_checked`).
- [ ] Expand negative-path coverage for associated-vs-instance misuse and receiver-shape mismatches.
- [ ] Keep method-call docs and diagnostics examples synchronized with implementation.

## Issue #136: Trait method declarations and dynamic dispatch

### Syntax form

- Current behavior:
  - Traits can declare methods, and trait impl blocks can provide method bodies.
  - Trait-bound generic method invocation (`x.method()`) is supported for static dispatch. The bound trait takes the implementing type as its one type parameter (`trait Display[T] { fn to_string(self: T) -> String; }`).
  - The bounded type parameter can have any name (`fn show[X: Display](x: X)`): the trait's own type parameter stands for it in the method's signature (see [Generics](./generics.md)).
  - `dyn Trait` syntax is supported for object-safe trait method dispatch. A `dyn` trait has no type parameters, so one trait cannot be both a generic bound and a `dyn` type.
- Target behavior:
  - Expand dyn dispatch coverage where needed without weakening current object-safety guarantees.
  - Keep marker-trait and method-trait behavior coherent under one deterministic resolution model.

### Type/effect/borrow behavior

- Current behavior:
  - Trait impls are checked for required method presence and signature conformance.
  - Generic calls constrained by trait bounds resolve methods deterministically after substitution.
  - Dyn dispatch enforces object-safety restrictions (for example, no trait generics and no invalid `Self` usage in method signatures).
- Target behavior:
  - Extend object-safety and dyn dispatch capabilities only with explicit runtime/typecheck contracts and matching tests.

### Expected diagnostics

- Current behavior:
  - Missing required trait methods and trait signature mismatches emit deterministic diagnostics.
  - Object-safety failures for invalid dyn usage emit deterministic diagnostics (`E1370`).
- Target behavior:
  - Preserve current diagnostics while extending dyn coverage; avoid changing stable bound-failure behavior.

### Minimal test matrix template

| Case | Source sketch | Expected |
| --- | --- | --- |
| Trait with method signatures | `trait Display { fn to_string(self) -> String; }` | Parses and lowers |
| Valid trait impl | `impl Display[User] { fn to_string(self: User) -> String { ... } }` | Signature checks pass |
| Generic bound call | `trait Show[T] { fn show(self: T) -> String; }` and `fn f[T: Show](x: T) -> String { x.show() }` | Resolves and type-checks (a bound on the parameterless `Display` is `E1259`) |
| Signature mismatch | wrong return/effects/receiver | Deterministic trait mismatch diagnostic |
| Missing method | impl omits required method | Deterministic missing-method diagnostic |
| Optional dyn dispatch | `dyn Display` call path | Works or emits explicit object-safety diagnostic |

### Agent implementation checklist

- [ ] Add integration coverage for additional dyn-dispatch shapes only after object-safety rules are specified.
- [ ] Keep trait-method/dyn diagnostics examples in sync with parser/typechecker behavior.
- [ ] Resolve trait-bound method calls independently of the type parameter's name.
- [ ] Expand docs to capture any newly supported object-safe forms.

## Issue #137: Borrow checker completeness

### Syntax form

- Current behavior:
  - Surface borrow syntax supports `&x` and `&mut x`.
- Target behavior:
  - No new syntax required for MVP completion; improvements are semantic.

### Type/effect/borrow behavior

- Current behavior:
  - Borrow checks are local and lexical with deterministic diagnostics (`E1263`-`E1269`).
  - Checks cover mutable-vs-shared aliasing and assignment-while-borrowed for local bindings.
  - Move tracking covers values that hold a resource handle or a future, on every path: `let`, assignment, calls that take a value over, fields, payloads, containers, captures, `return`, branches and loops ([#471](https://github.com/keaz/aicore/issues/471); rules in [Memory](./memory.md#ownership-of-resource-handles)). Other values are shared and never moved: `let y = x;` leaves `x` usable.
  - Each handle is closed once by its owner, and `drop` runs once, in an order that the program text fixes.
  - Cross-function borrow lifetime reasoning is not implemented.
- Target behavior (roadmap Wave 3, item 3.4: references and flow-sensitive borrows, [#472](https://github.com/keaz/aicore/issues/472)):
  - Extend borrow reasoning through function calls, return paths, and struct-field projections.
  - Reject aliased mutable borrows and illegal shared/mutable overlap across control-flow joins.
  - Preserve current diagnostics for existing cases and add new diagnostics for newly enforced violations.

### Expected diagnostics

- Current behavior:
  - `E1263`-`E1269` cover current alias/mutability failures.
  - `E1277` reports the use of a value with a resource handle or a `drop` method after it, or a part of it, moved.
  - `E1278` reports moves attempted while an overlapping borrow is active.
  - `E1327` reports a move out of something that keeps the value, and `E1328` a generic function that would copy such a value.
- Target behavior:
  - Keep existing code meanings stable.
  - Add dedicated diagnostics (codes `E1332`-`E1336` are reserved for #472) for:
    - moving out of borrowed content
    - escaping borrowed references beyond valid lifetime/scope
    - invalid borrow across function boundary or return
  - New codes must be registered before release.

### Minimal test matrix template

| Case | Source sketch | Expected |
| --- | --- | --- |
| Existing alias checks | overlapping `&` and `&mut` | Existing diagnostics preserved |
| Use-after-move | move then reuse value | Compile-time error |
| Borrow through call | borrowed arg + conflicting mutation | Compile-time error |
| Struct field borrow | borrow field then mutate owner | Compile-time error where required |
| Branch/loop join | borrow state merges across CFG edges | Deterministic acceptance/rejection |
| Drop ordering | ownership transfer and scope exit | Deterministic behavior + tests |

### Agent implementation checklist

- [x] Introduce move-state tracking in semantic analysis (`E1277`, `E1278`).
- [x] Extend move tracking across call boundaries and CFG merges (#471).
- [ ] Extend the borrow state model across call boundaries and CFG merges (#472).
- [x] Add field-level/aggregate ownership interaction checks (partial moves, #471).
- [ ] Preserve existing error-code behavior and add registered codes for new violations.
- [ ] Expand compile-fail fixtures to cover every violation class.
- [ ] Add run-pass cases proving accepted ownership patterns remain valid.

## Issue #138: Generic constraints and `where` clauses

### Syntax form

- Current behavior:
  - Inline trait bounds on generics are available, including multi-bounds (`T: A + B`).
  - Function and trait-method `where` clauses are implemented (including multi-bound forms).
  - Inline and `where` bounds can be mixed on the same declaration.
  - `where` is not accepted on `struct`, `enum` or `impl` declarations (`E1011` on a struct, `E1016` on an enum, `E1058` on an impl). Inline bounds on struct and enum parameters (`struct S[T: A]`) are checked (#515): an unknown trait is `E1259` at the declaration, and every written type, struct literal, tuple-struct constructor or enum constructor whose type argument does not satisfy the bound is `E1258`.
- Target behavior:
  - Extend `where`-clause support to additional declaration forms only if/when that scope is explicitly adopted.
  - Keep inline and `where` syntaxes semantically equivalent.

### Type/effect/borrow behavior

- Current behavior:
  - Bound checks rely on explicit trait impl lookup; missing bound yields deterministic errors (for example `E1258`; an unknown bound trait is `E1259`).
  - A type parameter in scope satisfies a bound when its own inline or `where` bounds include the trait, so a bounded parameter can be passed to another bounded function or applied to a bounded struct or enum (#515).
  - Multiple bounds are conjunctive (`T: A + B` requires both).
  - Constraint syntax location (inline vs `where`) does not change effect or borrow semantics.
- Target behavior:
  - Preserve deterministic bound satisfaction if `where` support is expanded to new surfaces.

### Expected diagnostics

- Current behavior:
  - Invalid/missing trait bounds use existing deterministic trait-bound diagnostics.
  - Malformed `where` syntax fails deterministically in parser/type phases (`where T:` without a trait is `E1059`).
- Target behavior:
  - If new `where` forms are added, keep diagnostics deterministic and consistent with existing bound-failure messages.

### Minimal test matrix template

| Case | Source sketch | Expected |
| --- | --- | --- |
| Inline multi-bound | `T: A + B` | Both bounds enforced |
| `where` equivalent | same constraint expressed in `where` | Same type-check result as inline |
| Mixed constraints | inline + `where` together | Combined normalized constraints |
| Missing impl | call with non-conforming type | Bound-failure diagnostic |
| Malformed `where` | bad clause shape | Deterministic parser/type diagnostics |
| Generic + effects path | constrained generic calls effectful callee | Effect checks unchanged |

### Agent implementation checklist

- [ ] Decide and document whether `where` clauses should expand beyond function declarations.
- [ ] Check bounds on struct and enum type parameters, or reject them.
- [ ] Maintain parser/typecheck tests for mixed inline+`where` bounds and malformed-clause paths.
- [ ] Keep generics reference docs aligned with the implemented `where` surface.

## Issue #139: Improved type inference

### Syntax form

- Current behavior:
  - Function signatures require explicit types. Closure parameter types are inferred from an expected `Fn(...)` type: `apply(|x| x + 1, 1)` for `fn apply(f: Fn(Int) -> Int, x: Int)`, or `let h: Fn(Int) -> Int = |z| z * 3;`. Without such a type a parameter needs an annotation (`E1280`).
- Target behavior:
  - Keep function signatures explicit by design.
  - Expand local inference in expression/block scopes without changing signature explicitness.

### Type/effect/borrow behavior

- Current behavior:
  - Local `let` inference and generic-argument inference from direct call arguments and from the expected type (`let o: Option[Int] = mk();`) are supported. A generic constructor passed directly as an argument is inferred from its sibling arguments (`vec.push(vec.new_vec(), 42)`).
  - Inference failures produce deterministic errors (`E1204`, `E1212`); closure params without an explicit type or an expected `Fn` type fail (`E1280`).
  - An unannotated `let` whose initializer type is incomplete takes its type from a later use (`let v = vec.new_vec(); let w = vec.push(v, 42);` makes `v` a `Vec[Int]`), in the same block or in an `if`, loop or `{ }` body inside it. The checker checks the initializer again with that type and code generation lowers it as that type, so `aic check` and `aic build` agree (#513). A binding no use fixes is `E1204`; uses in a closure body or `match` arm do not count.
- Target behavior:
  - Improve `Option`/`Result` contextual inference in match/branch contexts.
  - Never guess on ambiguity: unresolved or conflicting constraints must emit clear diagnostics.
  - Borrow/effect checks run on finalized inferred types and retain existing safety guarantees.

### Expected diagnostics

- Current behavior:
  - `E1204`, `E1212`, `E1280` are common inference-failure outcomes.
- Target behavior:
  - Preserve deterministic failure on ambiguity.
  - Add/adjust diagnostics to distinguish:
    - insufficient type context
    - conflicting inferred constraints
    - inference cycle/recursion limits (if applicable)
  - Keep messages actionable with concrete annotation suggestions.

### Minimal test matrix template

| Case | Source sketch | Expected |
| --- | --- | --- |
| Closure context inference | closure passed to typed `Fn(...) -> ...` callee | Parameter types inferred (implemented) |
| Generic usage inference | `let v = new_vec(); push(v, 42);` | Concrete `Vec[Int]` inferred by `aic check` and `aic build` (implemented, #513) |
| Option/Result context | pattern/match-driven inference | Correct variant typing |
| Ambiguous case | insufficient constraints | Explicit deterministic diagnostic |
| Conflicting constraints | incompatible later uses | Conflict diagnostic |
| Signature boundary | omitted function signature types | Still rejected by explicit-signature policy |

### Agent implementation checklist

- [ ] Define inference boundary rules (what is local, what is out-of-scope).
- [x] Infer closure parameter types from an expected `Fn` type.
- [x] Make usage-driven inference reach code generation (check/build parity, #513).
- [ ] Preserve deterministic ordering in solver decisions and diagnostics.
- [ ] Validate inferred types before effect/borrow analysis; reject unresolved outputs.
- [ ] Add focused unit tests for each inference class and ambiguity path.
- [ ] Update docs/examples to show explicit-signature policy remains intact.
