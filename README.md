# Liyana

<a href="assets/brand/README.md"><img align="right" src="assets/brand/liyana-64.png" alt="Liyana’s black fountain pen writing a green L" width="64" height="64"></a>

Liyana is a compiled programming language for programs that AI agents write and people review. It has static types without `null`, effects that a function has to declare, contracts (`requires`, `ensures`), memory that is freed without a garbage collector, and error messages that a program can read. The compiler `liyana` makes native programs with LLVM. Before version 0.3.0, the language was called AICore, and the command was `aic`.

- **State:** not production-ready yet. Before version 1.0, a new version can break older programs. The [status](#status) says what works and what is missing.
- **Systems:** Linux on x64 and macOS on Apple silicon. Windows is [not supported](docs/release/lts-policy.md#supported-systems) at the moment.
- **Get it:** [build it from the source](docs/local-machine-setup.md). From version 0.1.0 on, the [releases](https://github.com/keaz/aicore/releases) have finished programs ([check and install one](docs/release/verify-download.md)).
- **Next:** the [roadmap](docs/roadmap.md) says what comes in the next release, what comes before version 1.0, and what is not planned.
- **Take part:** read [CONTRIBUTING.md](CONTRIBUTING.md). Bug reports and packages are the most useful help before version 1.0.
- **Ask:** in the [discussions](https://github.com/keaz/aicore/discussions/categories/q-a). For a bug, [fill in the form](https://github.com/keaz/aicore/issues/new/choose).

## Start Here

- Coming from AICore, `aic` and `.aic` files: [upgrade to Liyana](docs/upgrade-to-liyana.md).
- Writing your first program: [Hello World](#hello-world), then [your first project](docs/first-project.md) and the [tutorial](docs/tutorial/01-hello-world.md) and the [quick start for the standard library](#stdlib--io-quick-start).
- Exploring the language: [Language Overview](#language-overview) and [Standard Library](#standard-library).
- Looking for runnable material: [Examples](examples/README.md) and [Tests](tests/README.md).
- Working on agent/tooling flows: [Agent tooling docs](docs/agent-tooling/README.md).
- [Practise sharing a checkout with Codex and Claude Code](docs/agent-tooling/managed-checkout-setup.md) in a disposable Liyana project.
- Looking for something else: the [docs index](docs/index.md).

## Stdlib + IO Quick Start

- [Stdlib API index](docs/std-api/index.md)
- [IO API reference](docs/io-api-reference.md)
- [IO runtime guide](docs/io-runtime/README.md)
- [IO cookbook](docs/io-cookbook.md)
- [Data/Text stack guide](docs/data-text/README.md)
- [Configuration](docs/config-loading.md)
- [Examples index](examples/README.md)
- [Tests index](tests/README.md)

---

## Table of Contents

- [Start Here](#start-here)
- [Stdlib + IO Quick Start](#stdlib--io-quick-start)
- [Why Liyana?](#why-liyana)
- [Language Overview](#language-overview)
  - [Modules and Imports](#modules-and-imports)
  - [Functions](#functions)
  - [Types and Data Structures](#types-and-data-structures)
  - [Control Flow](#control-flow)
  - [Pattern Matching](#pattern-matching)
  - [Generics and Traits](#generics-and-traits)
  - [Effect System](#effect-system)
  - [Design by Contract](#design-by-contract)
  - [Async / Await](#async--await)
  - [Error Handling](#error-handling)
  - [Mutability and Borrow Discipline](#mutability-and-borrow-discipline)
  - [String Interpolation](#string-interpolation)
  - [Visibility and Access Control](#visibility-and-access-control)
- [Standard Library](#standard-library)
- [How Liyana Addresses Large-Project Agent Challenges](#how-liyana-addresses-large-project-agent-challenges)
- [Status](#status)
- [Getting Started](#getting-started)
  - [Local Machine Setup Guide](#local-machine-setup-guide)
  - [Prerequisites](#prerequisites)
  - [Build](#build)
  - [Hello World](#hello-world)
- [Common Commands](#common-commands)
- [AI-Agent Documentation](#ai-agent-documentation)
- [Local CI with Make](#local-ci-with-make)
- [GitHub Actions](#github-actions)
- [Project Layout](#project-layout)
- [Test Suite](#test-suite)
- [Determinism Guarantees](#determinism-guarantees)
- [Diagnostics](#diagnostics)
- [Security, Support and Changes](#security-support-and-changes)
- [License](#license)

---

## Why Liyana?

Most existing languages are optimized for human ergonomics first, then toolability as an add-on. AI agents working in large repositories need the opposite balance:

- **Stable, structured outputs** instead of free-form compiler text
- **Deterministic formatting and build behavior** so patches and retries are reproducible
- **Explicit side-effect boundaries** so planning and refactoring are safe
- **Strict compatibility contracts** so automation does not break on minor tool changes

Liyana implements these constraints directly in the language semantics and compiler pipeline, making agent workflows a first-class target rather than an afterthought.

**Inspired by Rust**, Liyana inherits many of the principles that make Rust a reliable systems language — strong static typing with no implicit coercions (only lossless integer widening at typed boundaries), an ownership and borrow discipline for memory safety, algebraic data types (`enum`/`struct`), exhaustive pattern matching, explicit error handling via `Result[T, E]` and `Option[T]` (no null), and trait-based generics. Liyana extends these foundations with an explicit effect system, design-by-contract (`requires`/`ensures`/`invariant`), an IR-first architecture for deterministic tooling, and structured machine-readable diagnostics — all purpose-built for AI agent workflows at scale.

The canonical source of truth is **IR** (`liyana ir --emit json`), while text syntax is a deterministic view (`liyana fmt`).

---

## Language Overview

### Modules and Imports

Every file can optionally declare a module path. Imports are explicit and deterministic — transitive imports are never implicitly re-exported.

```liyana fragment
module app.main;
import std.io;
import std.string;
import app.math;

fn main() -> Int {
    math.add(40, 2)
}
```

This file needs a second file, `app/math.liy`, that declares `module app.math;` and `pub fn add(a: Int, b: Int) -> Int`. [Tutorial 9](docs/tutorial/09-modules-and-packages.md) has the full layout.

- `module` is optional for single-file inputs.
- Qualified calls use `<module_tail>.<symbol>(...)` (e.g. `math.add(...)`).

### Functions

Functions are **pure by default**. Side effects must be explicitly declared.

```liyana
import std.io;

fn add(a: Int, b: Int) -> Int {
    a + b
}

fn greet(name: String) -> () effects { io } capabilities { io } {
    println_str(f"Hello, {name}!")
}
```

Liyana also supports `async fn`, `unsafe fn`, `total fn` (returns for every input; see [Effects](docs/reference/effects.md#total-functions)), and `extern "C" fn` declarations. `intrinsic fn` declarations bind std functions to the runtime; only the standard library can use them (user code gets `E1315`).

```liyana
async fn fetch_data(url: String) -> String {
    "data"
}

total fn clamp(x: Int, lo: Int, hi: Int) -> Int {
    if x < lo { lo } else if x > hi { hi } else { x }
}

extern "C" fn c_sqrt(x: Float) -> Float effects { };
```

### Types and Data Structures

Liyana has a **strong, static type system** with **no implicit coercions** and **no null**.

#### Primitive Types

| Family | Types | Notes |
|--------|-------|-------|
| Signed integers | `Int`, `Int8`, `Int16`, `Int32`, `Int64`, `Int128` | `Int` is the general integer type and currently uses signed 64-bit range. |
| Unsigned integers | `UInt8`, `UInt16`, `UInt32`, `UInt64`, `UInt128` | Fixed-width unsigned numeric primitives. |
| Size-family integers | `ISize`, `USize`, `UInt` | `ISize`/`USize` use deterministic 64-bit semantics; `UInt` is a compatibility alias for `USize`. |
| Floating point | `Float32`, `Float64`, `Float` | `Float` is a compatibility alias for `Float64`. |
| Other scalar/text primitives | `Bool`, `Char`, `String`, `Bytes`, `()` | `Char` is a Unicode scalar value; `String` is UTF-8 text; `Bytes` is the binary payload type used by filesystem and networking APIs. |

Literal forms follow the same surface:

- Integer suffixes: `i8`, `i16`, `i32`, `i64`, `i128`, `u8`, `u16`, `u32`, `u64`, `u128`
- Float suffixes: `f32`, `f64`
- Unsuffixed integer literals default to `Int`
- Unsuffixed float literals default to `Float` (`Float64`) unless context narrows them to `Float32`
- Integer `+`, `-`, `*` and unary `-` panic on overflow instead of wrapping; `wrapping_add`, `checked_add` (`Option`) and `saturating_add` (and the `sub`/`mul`/`neg` forms) choose another policy ([Integer Arithmetic and Overflow](docs/reference/integer-arithmetic.md))

Additional first-class type forms supported by the checker:

- Tuple types and literals such as `(Int, String)` and `(1, "x")`, with field access via `.0`, `.1`, ...
- Reference wrappers `Ref[T]` and `RefMut[T]`, produced by `&x` and `&mut x`
- Async and callable wrappers such as `Async[T]` and `Fn(Int, String) -> Bool`
- Runtime-dispatch trait objects via `dyn Trait`

#### Structs

Structs support field defaults and an optional `invariant` that every value of the type must satisfy ([Design by Contract](#design-by-contract)).

```liyana
import std.string;

struct Config {
    host: String = "localhost",
    port: Int = 8080,
    debug: Bool = false,
}

struct NonEmptyString {
    value: String,
} invariant len(value) > 0
```

When all fields have defaults, `TypeName::default()` is automatically synthesized.

#### Enums (Algebraic Data Types)

```liyana
enum Option[T] {
    None,
    Some(T),
}

enum Result[T, E] {
    Ok(T),
    Err(E),
}

enum Shape {
    Circle(Float),
    Rectangle(Float),
}
```

Absence of a value is modeled exclusively via `Option[T]` — there is no `null`.

### Control Flow

```liyana
fn summary(a: Int, b: Int, status: Int) -> String {
    // If expressions (they return a value)
    let max = if a > b { a } else { b };

    // Match expressions
    let label = match status {
        0 => "ok",
        1 => "warn",
        _ => "error",
    };
    f"{label}: {max}"
}
```

`if` is an expression: with an `else`, both branches must produce the same type. An `if` without `else` has type `()`. Loops are `while`, `loop`, and `for x in ...` over ranges and collections, with labels for `break` and `continue` ([Expressions](docs/reference/expressions.md)).

### Pattern Matching

Liyana supports exhaustive pattern matching with or-patterns, guards, wildcard patterns, and destructuring.

```liyana
fn describe(opt: Option[Int]) -> String {
    match opt {
        None => "nothing",
        Some(0) => "zero",
        Some(n) if n > 0 => "positive",
        Some(_) => "negative",
    }
}

// Or-patterns
fn classify(value: Option[Int]) -> String {
    match value {
        None | Some(0) => "empty or zero",
        Some(_) => "non-zero",
    }
}
```

**Exhaustiveness is enforced at compile time** for every type, including nested patterns, tuples, integer and char ranges. `String` and float values need a `_` or binding arm. Missing cases are reported as structured diagnostics with the missing patterns, and `liyana diag apply-fixes` can add the arms ([Pattern Matching](docs/reference/pattern-matching.md)).

### Generics and Traits

Generic functions support explicit trait bounds. Trait satisfaction is resolved through explicit `impl` declarations — there is no implicit trait inference.

```liyana
trait Sortable[T];
trait Printable[T];
impl Sortable[Int];
impl Printable[Int];

fn pick[T: Sortable + Printable](a: T, b: T) -> T {
    a
}
```

- Generic arity is checked statically (e.g. `Option[Int, Int]` is invalid).
- Generic parameters are inferred from call-site arguments, or written out: `f::[Int](x)`.
- `#[derive(Ord, Hash, Display, Debug)]` writes the `impl` of a core trait ([Core Traits](docs/reference/core-traits.md)).
- Missing `impl` declarations for bound constraints produce deterministic diagnostics.

### Effect System

Every function has an explicit (or empty) effect set. Calling a function with effects requires the caller to declare those effects.

```liyana
import std.fs;
import std.io;

// Pure function — no effects required
fn add(a: Int, b: Int) -> Int { a + b }

// IO function — must declare `io` effect
fn greet() -> () effects { io } capabilities { io } {
    println_str("hello")
}

// Multiple effects
fn load_and_log(path: String) -> Result[String, FsError] effects { fs, io } capabilities { fs, io } {
    let data = read_text(path)?;
    println_str(data);
    Ok(data)
}
```

**Standard effects:** `io`, `fs`, `net`, `time`, `rand`, `env`, `proc`, `concurrency`, plus the control effects `panic` (the function may panic), `diverge` (it may never return) and `change` (a closure changes what it captured), which are no capabilities ([Effects](docs/reference/effects.md)).

**Key rules:**
- Callee effects must be a subset of caller declared effects
- Transitive effect analysis catches indirect effect violations with call-path diagnostics
- Effect declarations are canonicalized (sorted, deduplicated) for determinism
- Contracts (`requires`, `ensures`) are checked in pure mode
- `await` does not erase effect obligations

**Capabilities** say who can reach everything. A function that opens a file by its path needs `capabilities { fs }`, and so does its caller (`E2009`). A function that works on an open file does not ([Capabilities](docs/reference/effects.md#capabilities)):

```liyana
import std.fs;

fn count_lines(path: String) -> Int effects { fs } capabilities { fs } {
    match fs.open_read(path) {
        Ok(file) => rest_of(file),
        Err(_) => 0,
    }
}

// The signature says that this function cannot open another file.
fn rest_of(file: FileHandle) -> Int effects { fs } {
    let mut count = 0;
    while let Ok(Some(_)) = fs.file_read_line(file) {
        count = count + 1;
    }
    count
}
```

**Handles have an end.** Using a file, socket, channel, lock or task after a call that closed or joined it is a compile-time error (`E1277`), also through helper functions and branches.

### Design by Contract

Liyana supports `requires` (preconditions), `ensures` (postconditions), and `invariant` (struct invariants) as first-class language constructs.

```liyana
fn divide(a: Int, b: Int) -> Int requires b != 0 {
    a / b
}

fn abs(x: Int) -> Int ensures result >= 0 {
    if x >= 0 { x } else { 0 - x }
}

struct PositiveInt {
    value: Int,
} invariant value > 0
```

- `requires` is checked at function entry
- `ensures` is checked at all function exits (explicit `return` and implicit tail expression)
- `invariant` is validated statically for typing. At run time it is checked on construction, and again when an assignment or a `&mut self` method changes a part of the struct
- A restricted static verifier can prove/discharge some integer obligations at compile time, and `liyana check --solver` proves more of them with `z3` ([Contracts](docs/reference/contracts.md))
- A trait method can have a contract too: each `impl` takes it over, and can require less or ensure more

### Async / Await

```liyana
import std.io;

async fn fetch_user(id: Int) -> String {
    f"user-{id}"
}

async fn main() -> Int effects { io } capabilities { io } {
    let user = await fetch_user(42);
    println_str(user);
    0
}
```

- `async fn` returns `Async[T]` — consumed only via `await`
- `await` is valid only inside `async fn`
- Async functions participate in the same effect checking as synchronous functions
- Current codegen lowers ordinary async returns to compiler-managed `Async[T]` future handles with frame/poll/drop hooks and an explicit state slot; `await` inside `async fn` lowers to resumable suspension points, while runtime-backed waiting for I/O handles is provided by the `await Result[Async*Op, NetError|TlsError|FsError]` submit bridge used by `std.net`, `std.tls`, and `std.fs`

### Error Handling

Liyana uses `Result[T, E]` for error handling with a `?` propagation operator — no exceptions, and an error converts only through an `impl` that says how.

```liyana
import std.fs;
import std.string;

struct Config {
    port: Int,
}

fn parse_port(s: String) -> Result[Int, String] {
    let n = string.parse_int(s)?;
    if n > 0 { Ok(n) } else { Err("port must be positive") }
}

fn load_config(path: String) -> Result[Config, FsError] effects { fs } capabilities { fs } {
    let text = read_text(path)?;
    match parse_port(text) {
        Ok(port) => Ok(Config { port: port }),
        Err(_) => Err(InvalidInput),
    }
}
```

- `expr?` on a `Result[T, E]` needs an enclosing return type `Result[U, E]`; on an `Option[T]` it needs `Option[U]`
- `impl IntoError[ParseError, AppError]` lets `?` convert this error; without it, mismatched `E` types are compile-time errors ([Error conversion](docs/reference/core-traits.md#error-conversion))
- Combined with `Option[T]` for total absence of null

### Mutability and Borrow Discipline

Bindings are **immutable by default**. Mutable access requires explicit `let mut`, and the borrow checker enforces aliasing safety.

```liyana
fn example() -> Int {
    let mut counter = 0;
    counter = counter + 1;

    let r = &counter;       // immutable borrow
    // counter = 5;         // ERROR: assignment while borrowed (E1265)
    let seen = *r;          // last use of `r`: the borrow ends here
    counter = counter + seen;
    counter
}
```

**Rules:**
- `let mut` is required for reassignment
- `&mut x` requires `x` to be mutable
- Two mutable borrows of the same binding at the same time are rejected
- Assignments while active borrows exist are rejected
- A borrow ends at the last use of its reference, not at the end of the scope ([Memory](docs/reference/memory.md))
- Heap memory (`String`, `Vec`, closures) is freed with its last copy; a value with a resource handle has one owner, moves (`E1277` after that), and closes its handle once ([Memory](docs/reference/memory.md#ownership-of-resource-handles))

### String Interpolation

Template strings support expression interpolation:

```liyana
import std.io;

fn messages() -> String {
    let name = "world";
    let greeting = f"Hello, {name}!";
    let count = 42;
    let msg = $"Found {count} items";
    greeting + " " + msg
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(messages());
    0
}
```

- Prefix `f"..."` or `$"..."` activates interpolation
- Interpolated values can be `String`, any integer or float type, `Bool`, `Char`, and each type with the trait `Display`; other types are `E1204`
- The code between the braces is any expression, also with strings: `f"[{string.repeat("-", 3)}]"`
- Literal braces are escaped with `\{` and `\}`

### Visibility and Access Control

```liyana
pub fn public_api() -> Int { 42 }
pub(crate) fn internal_only() -> Int { 1 }
priv fn private_helper() -> Int { 0 }

pub struct User {
    pub name: String,
    email: String,       // private by default
}
```

- Top-level items default to **private**
- Visibility modifiers: `pub`, `pub(crate)`, `priv`
- Struct fields default to private

---

## Standard Library

Liyana's standard library is organized into focused modules for IO/filesystem, networking and protocols, collections and text, runtime support, and process/environment access. The public surface is compatibility-checked against `docs/std-api-baseline.json` and summarized in [docs/std-api/index.md](docs/std-api/index.md).

- IO and filesystem: `std.io`, `std.fs`, `std.path`, `std.bytes`, `std.buffer`
- Networking: `std.net`, `std.tls`. HTTP and routing are packages: [aicore-http](https://github.com/keaz/aicore-http) and [aicore-routing](https://github.com/keaz/aicore-routing)
- Collections and text: `std.string`, `std.regex`, `std.json`, `std.vec`, `std.map`, `std.set`, `std.deque`, `std.box` (recursive types)
- Runtime and utility: `std.concurrent`, `std.time`, `std.rand` (pseudo-random and OS-secure random), `std.env`, `std.proc`, `std.signal`, `std.option`, `std.panic` (goes on after a panic), `std.result`, `std.math`, `std.numeric`, `std.iterator`, `std.range`, `std.char`
- Core traits, such as `Ord`, `Hash` and `Display`: `std.traits`
- Testing: `std.testing` (`assert`, `assert_eq`, `assert_ne` with structured failure reports)
- Security and integrity: `std.crypto`

Pools of connections ([`pool`](https://github.com/keaz/aicore-pool)), retries ([`retry`](https://github.com/keaz/aicore-retry)), configurations ([`config`](https://github.com/keaz/aicore-config)), logs ([`log`](https://github.com/keaz/aicore-log)) and options of the command line ([`args`](https://github.com/keaz/aicore-args)) are packages.

---

## How Liyana Addresses Large-Project Agent Challenges

| Challenge for AI agents in large codebases | Liyana feature | Practical impact |
|---|---|---|
| High diff churn from non-canonical formatting | Canonical IR + deterministic formatter (`liyana fmt`) | Stable patches, no reformat-only noise |
| Ambiguous or unstable compiler errors | Structured diagnostics with stable codes/spans/fixes (`--json`, `--sarif`) | Reliable automated triage and fix loops |
| Hidden side effects across deep call graphs | Explicit effect declarations + transitive effect analysis | Safer code generation and refactoring |
| Weak guarantees on generated code behavior | Static typing, exhaustiveness checks, borrow discipline, and contracts | Earlier failure detection |
| Tool/version drift across agents and CI | CLI/protocol contract versioning (`liyana contract --json`) | Predictable agent-tool integration |
| Slow iteration on large workspaces | Incremental daemon + deterministic workspace build planning | Faster repeated check/build loops |
| Dependency and API drift over time | Lockfile/checksum/offline workflow + std compatibility checks | Reproducible builds |

### Code Examples

#### Hidden side effects become explicit and machine-checkable

```liyana error=E2001
module examples.effects_reject;
import std.io;

fn io_fn() -> () effects { io } capabilities { io } {
    print_int(1)
}

fn pure_fn() -> () {
    io_fn()   // ERROR: calling 'io_fn' requires undeclared effects: io
}
```

The checker emits stable diagnostics (`E2001`, `E2005`) with exact spans and call-path context.

#### Contracts constrain generated code behavior

```liyana
module examples.non_empty_string;
import std.string;

struct NonEmptyString {
    value: String,
} invariant len(value) > 0

fn make_non_empty(s: String) -> NonEmptyString requires len(s) > 0 {
    NonEmptyString { value: s }
}
```

Preconditions/invariants give agents executable correctness boundaries during generation and refactoring.

#### No null: explicit absence handling

```liyana
import std.io;

fn maybe_even(x: Int) -> Option[Int] {
    if x % 2 == 0 { Some(x) } else { None }
}

fn main() -> Int effects { io } capabilities { io } {
    let out = match maybe_even(42) {
        None => 0,
        Some(n) => n,
    };
    print_int(out);
    0
}
```

Exhaustiveness checks catch missing `Option` / `Result` branches at compile time.

---

## Status

Liyana is not production-ready yet. The [change log](CHANGELOG.md) names the versions and their known limits. This matrix describes the Rust compiler (`liyana`) on `main` as of 2026-12-27. **Works** means implemented and covered by tests. **Partial** names the gaps. **Not yet** means the work is an open roadmap item. The order of the remaining work is in the [language production-readiness roadmap](docs/prod-readiness/language-production-roadmap.md) (epic [#420](https://github.com/keaz/aicore/issues/420)) and its [execution plan](docs/prod-readiness/execution-plan.md).

| Area | Status | Notes | Open roadmap items |
|---|---|---|---|
| Parser and formatter (`liyana fmt`) | Works | Deterministic. [`docs/grammar.ebnf`](docs/grammar.ebnf) is tested against the parser. Common syntax from other languages gets targeted parse errors. | – |
| Statements and expressions | Works | Field, index and compound assignment, block expressions, `if let`, `while let`, `let ... else`, labeled loops, ranges, `as` casts, indexing, list literals, closures. | – |
| Types | Works | Fixed-width integers and floats, tuples, tuple and unit structs, multi-field and struct-like variants, type aliases, `const`, `Fn` types, `dyn Trait`. A type can contain itself through a `Box`, a `Vec` or a function type; without one of them it has no finite size (`E1294`). | – |
| Generics and traits | Works | Bounds, `where`, explicit type arguments (`f::[Int](x)`), coherence checks, default methods, supertraits, generic impls (`impl[T] Stack[T]`), associated constants (`T::SIZE`) and types (`T::Item`), `dyn Trait`, core traits behind the operators and `f"{x}"`, `#[derive(Ord, Hash, Debug)]`, `#[derive(Serialize, Deserialize)]` for JSON ([forms](docs/reference/json.md)), and `#[derive(Arbitrary)]` for the values of property tests ([rules](docs/std-api/testing.md#property-tests)). Structs and enums have `==`; `Ord`, `Hash`, `Display`, `Debug` and `Clone` need a derive or an `impl` ([Core Traits](docs/reference/core-traits.md)). A trait with a constant or an associated type cannot be `dyn`, and a generic function is no value without a closure around it ([limits](docs/reference/generics.md#limits)). | – |
| Pattern matching | Works | Exhaustiveness and reachability over nested patterns, ranges, `@` bindings, or-patterns, guards. A constant can be a pattern. | – |
| `check` and `build` agreement | Partial | `if`/`match` branches such as `None` or `Err(e)` take their type from the other branches, also at the end of a block (`Some(v) => { let y = v + 1; Ok(y) }`). A test builds every example and test program that passes `liyana check`. One gap is known: generic functions that call each other with a type that grows at each step pass the check and fail the build (`E5037`, see [Types](docs/reference/types.md)). | – |
| Integer arithmetic | Works | Overflow and division by zero panic; `wrapping_*`, `checked_*` and `saturating_*` choose another policy. | – |
| Effects and capabilities | Partial | `io`, `fs`, `net`, `time`, `rand`, `env`, `proc`, `concurrency`, `panic`, `diverge`, `change` for closures; transitive checking; `total fn`; effects of the program (`effect db;`, [Effects](docs/reference/effects.md#declared-effects)); declared effects on `extern` functions; effects in function types with effect variables; `capabilities` only for functions that can reach everything. A `Dir` or `ReadDir` as a parameter opens one directory only. | – |
| Contracts | Partial | `requires`, `ensures` and `invariant` on functions, methods and structs, checked at run time; an interval-based static verifier removes some checks and rejects calls that always break a `requires`. `liyana check --solver` proves more clauses and calls with `z3`, or shows arguments that break them. `old(e)`, `forall` and `exists`, and `invariant` and `decreases` for loops and recursion. Each `impl` takes over the contract of a trait method ([rules](docs/reference/contracts.md#contracts-of-trait-methods)). | – |
| Memory | Partial | Hybrid reference counting with copy-on-write: strings, vectors, closures and everything that contains them are freed with their last copy, a last use hands its reference over, and user `Drop` methods run once. A value with a resource handle has one owner: moves are checked through calls, fields, containers, closures, branches and loops, and the owner closes the handle once, wherever it lives. A type with a `drop` method has one owner in the same way. A function borrows a parameter that it only reads. Some limits belong to the model ([list](docs/reference/memory.md#limits-that-stay)). The production gate for memory is not finished. See [Memory](docs/reference/memory.md#what-is-freed-and-when). | MEM-T18 [#591](https://github.com/keaz/aicore/issues/591) |
| Costs of a program | Works | `liyana check --report-ownership` reports what each function can cost, together with all that it calls ([report](docs/agent-tooling/ownership-report.md)). `#[no_alloc]`, `#[no_copy]` and `#[no_rc]` are promises about these costs that the compiler checks, and `#[no_share]` refuses a second owner in a body ([Memory](docs/reference/memory.md#no_alloc)). `#[no_panic]` is the same kind of promise about panics ([Contracts](docs/reference/contracts.md#a-function-that-never-panics)). `liyana run --count-memory` counts the allocations, copies and reference counts of a run ([Counts](docs/reference/memory-counts.md)), and `#[allocation_limit(N)]` limits the memory of a test. `liyana diff --ownership` names the functions that cost more than before. | – |
| References and borrows | Partial | `&x` and `&mut x` lend a place until the last use of the reference. `*r` reads the value and, through a `RefMut`, changes it in the place of the caller. A reference is a parameter or a local name only: it cannot be stored, returned or kept over an `await` (`E1332`). | – |
| Panics | Partial | A panic prints a structured message, runs `drop` methods and closes handles on its way, and ends its task: `join_value` returns `Err(Panic)`. In `main` it ends the program. `panic.catch` lets a program go on after it, so a server can answer the other requests. No cleanup on Windows and WebAssembly, where every panic ends the program. | – |
| Async and concurrency | Works | `async fn`, `await`, `Async[T]`, runtime-backed async I/O for net, TLS and fs; tasks, channels, locks and `Arc`, which close themselves and have no fixed limit. A value goes to another thread without a copy when nothing else uses its storage, and `Arc` shares one value between threads ([rules](docs/reference/memory.md#values-that-cross-threads)). | – |
| Error handling | Works | `Result`, `Option` and `?` on both. `?` converts an error with an `impl IntoError` for the two types ([rules](docs/reference/core-traits.md#error-conversion)). | – |
| Standard library | Partial | IO, filesystem, networking, TLS, JSON, regex, collections, time, random numbers (including OS-secure `secure_*`), `std.testing`. `Map` and `Set` take every key with `Hash` and `Eq`. | – |
| Diagnostics | Works | Stable codes, JSON and SARIF output, answers for names and forms of other languages, `liyana diag apply-fixes` (missing imports, missing match arms, effects), per-code `liyana explain` text from [`docs/errors/catalog.md`](docs/errors/catalog.md). | – |
| Agent tooling | Partial | `query`, `context`, `symbols`, `patch`, `checkpoint`, `validate-call`, `suggest-effects`, incremental daemon. `liyana testgen` writes tests that call a function at the edges of its contracts and assert its `ensures` clauses ([rules](docs/cli-contract.md#liyana-testgen-output-modes)). | – |
| Testing | Works | `liyana test`, `#[test]`, `#[property]` with values of all types and shrinking, `std.testing` assertions with structured failure reports. | – |
| Packages | Works | Packages from folders and from git repositories (`{ git = "...", tag = "v0.1.0" }`), lockfile with commits and checksums, offline cache, workspaces ([package workflow](docs/package-workflow.md)). | – |
| Editor support | Works | LSP server: diagnostics, completion, hover, definition, references, rename, help for arguments, code actions, symbols, inlay hints, call hierarchy, format ([editors](docs/ide-integration.md)). | – |
| Backend and platforms | Partial | LLVM through clang on Linux and macOS, with debug info and panic source mapping. Windows is not supported at the moment ([systems](docs/release/lts-policy.md#supported-systems)). | REL-T1 [#429](https://github.com/keaz/aicore/issues/429) |
| Release | Partial | The [releases](https://github.com/keaz/aicore/releases) have programs for Linux on x64 and macOS on Apple silicon, with checksums, attestations that everybody can check ([page for users](docs/release/verify-download.md)), an SBOM and a reproducibility manifest. The first version is 0.1.0. There are no programs for other systems: build the compiler there. | – |
| Compiler in Liyana (`compiler/liyanac`) | Not yet | Not for programs: the Rust compiler builds everything. It is ported to Liyana part by part. The lexer and the parser are done, and the rest comes after version 1.0 ([plan](docs/selfhost/port-plan.md)). | – |

### Async Support Matrix

| Capability | Status | Notes |
|---|---|---|
| `std.net` async submit/wait/cancel/poll/wait-many/shutdown/pressure | Supported | Event-loop runtime is covered by execution tests and runnable examples (`examples/io/async_*`). |
| `std.fs` async submit/wait/cancel/poll/wait-many/shutdown/pressure | Supported | Task-backed async filesystem handles are covered by execution tests and runnable examples (`examples/io/fs_async_*`). |
| `await` submit bridge (`await Result[Async*Op, NetError|TlsError|FsError]`) | Supported | Lowered to reactor poll helpers for net/tls and task-join helpers for fs; covered by tests/examples. |
| `std.tls` async submit/wait lifecycle | Supported | OpenSSL-backed builds report slot-backed active/occupied pressure snapshots, and execution tests cover timeout/cancel/poll/wait-many/shutdown paths; a program that opens TLS connections needs OpenSSL when `liyana` compiles it, and without it `liyana build` stops with `E5040`. |
| Windows `std.net` substrate | Partial | Windows is [not supported](docs/release/lts-policy.md#supported-systems), and its CI jobs run only when somebody starts them by hand. They cover TCP loopback plus async accept/recv wait/cancel/shutdown client-transport paths. UDP, DNS and socket tuning use the same backend but have no Windows test, and unsupported socket options return typed `NetError::Io`. |

---

## Getting Started

### Local Machine Setup Guide

For full local installation and verification steps, see:

- `docs/local-machine-setup.md`

### Prerequisites

- **Rust** (stable) — compiler is written in Rust
- **clang** in `PATH` — used to compile emitted LLVM IR + runtime C shim
- **make** — for local CI orchestration
- **python3** — used by docs/schema checks
- **OpenSSL** 3 or 4 and **pkg-config** — only to compile programs that open TLS connections (`std.tls`)
- **z3** 5.5.0 — optional, only for `liyana check --solver`

Install commands for macOS and Linux are in the [setup guide](docs/local-machine-setup.md#1-prerequisites).

### Build

```bash
cargo build
```

### Toolchain Setup

An installed `liyana` uses one standard library for all projects, in the global Liyana toolchain location (default: `~/.liyana/toolchains/<version>/std`). The first program that needs it puts it there. After an update of `liyana`, install the new one:

```bash
cargo install --path . --force
liyana setup
```

`cargo run -- <command>` uses the `std/` folder of this repository instead.

Overrides:
- `LIYANA_STD_ROOT`: use an explicit std install directory.
- `LIYANA_HOME`: change the default base directory used for global toolchains.

### Hello World

Create a file `hello.liy`:

```liyana
module hello;
import std.io;

fn main() -> Int effects { io } capabilities { io } {
    println_str("Hello, Liyana!");
    0
}
```

Run it:

```bash
cargo run -- run hello.liy
```

Or compile to a native binary:

```bash
cargo run -- build hello.liy -o hello
./hello
```

---

## Common Commands

For the full surface, use `liyana --help` and `liyana <command> --help`. The commands below are the common entry points, not an exhaustive command index.

```bash
liyana init <project>          # Initialize a new project (no local std copy)
liyana setup [--std-root <p>]  # Install std into global toolchain location
liyana check <file> [--json]   # Type/effect check with structured diagnostics
liyana check <file> --solver   # Ask z3 about contracts and operations
liyana check <file> --report-ownership # Report what each function can cost
liyana check <file> --show-checks # List the places that can stop the program
liyana check <file> --trust    # List what the program believes without a proof
liyana check <file> --report-shares # List where a value gets a second owner
liyana fmt <file>              # Deterministic formatting from IR; keeps comments
liyana build <file> -o <out>   # Compile to native binary via LLVM
liyana run <file>              # Build and execute
liyana run --count-memory <file> # Count allocations and copies of a run
liyana test <dir> [--json]     # Run built-in test harness (--timeout <SECONDS> per test)
liyana ir <file> --emit json   # Emit canonical IR
liyana ir-migrate <ir.json>    # Migrate legacy IR to current schema
liyana migrate <path>          # Move an older project to the present names and rules
liyana doc <file> -o <dir>     # Generate API documentation
liyana lsp                     # Start LSP server
liyana daemon                  # Start incremental check/build daemon
liyana explain <code>          # Explain diagnostic code (e.g. E2001)
liyana lock [path] [--offline] # Lock the commits and checksums of the packages in liyana.lock
liyana pkg <publish|search|install> ...  # Package management
liyana std-compat --check      # Std library compatibility/deprecation lint
liyana verify-intrinsics       # Verify intrinsic bindings
liyana diff --semantic <old> <new> # Semantic API/change diff in JSON
liyana diff --behavior <old> <new> # Which functions return something else, with the arguments
liyana review --base <commit>  # What a change does to contracts, tests and callers, with a verdict
liyana review --base <commit> --bug-fix  # Also: does a new test fail on the base?
liyana contract --json         # Emit CLI contract for tool negotiation
liyana run <file> --sandbox <none|ci|strict>  # Sandboxed execution
liyana check <file> --sarif    # SARIF diagnostics export
```

---

## AI-Agent Documentation

For agent-first usage guidance (feature selection, command strategy, and workflow playbooks):

- [Docs index](docs/index.md)
- [Agent tooling docs index](docs/agent-tooling/README.md)
- [Liyana coding and multi-agent MCP skills for Codex and Claude Code](skills/README.md)
- [Managed checkout setup and recovery](docs/agent-tooling/managed-checkout-setup.md), [MCP and review workflow](docs/agent-tooling/managed-checkout.md) and [contention tests](docs/agent-tooling/managed-checkout-load.md)
- [Codex and Claude Code qualification results and limits](docs/agent-tooling/managed-checkout-qualification.md)
- [Examples docs index](docs/examples/README.md)
- [Language feature playbook](docs/agent-tooling/language-feature-playbook.md)
- [CLI command playbook](docs/agent-tooling/liyana-command-playbook.md)
- [liyana init deep dive](docs/agent-tooling/commands/liyana-init.md)
- [liyana lsp deep dive](docs/agent-tooling/commands/liyana-lsp.md)
- [liyana diff --semantic deep dive](docs/agent-tooling/commands/liyana-diff.md)
- [liyana fmt deep dive](docs/agent-tooling/commands/liyana-fmt.md)

---

## Local CI with Make

Run the same checks as GitHub Actions locally:

```bash
make ci        # Full CI pipeline
make ci-fast   # Quick pre-commit loop
make check     # Full validation except fmt/lint
```

Additional targets:

| Target | Description |
|--------|-------------|
| `make examples-check` | Type-check every example; expected failures are listed in `scripts/ci/example-check-failures.txt` |
| `make examples-run` | Execute all runnable examples |
| `make examples-leak-check` | Run every example with leak, double-release and use-after-free detection |
| `make cli-smoke` | CLI smoke tests |
| `make docs-check` | Documentation/schema validation |
| `make test-e8` | E8 verification gate tests |
| `make test-e8-nightly-fuzz` | Nightly fuzz stress suite |
| `make intrinsic-placeholder-guard` | Intrinsic stub policy gate |

`make ci` and `make examples-run` must leave `git status` clean. Build and
test artefacts (`.liyana/`, `.liyana-cache/`, `tests/generated/`, `*.o`) are ignored in `.gitignore`,
`tests/repo_hygiene_tests.rs` pins those rules, and the CI workflow fails when
a run leaves changed or untracked files. When a new tool or example writes a
file inside the checkout, write it to a temporary directory instead, or add an
ignore rule and a case to `tests/repo_hygiene_tests.rs`.

Install git hooks:

```bash
make init
```

This installs:
- `.git/hooks/pre-commit` → runs `make ci-fast`
- `.git/hooks/pre-push` → runs `make ci`

---

## GitHub Actions

| Workflow | Trigger | Description |
|----------|---------|-------------|
| **CI** | Push/PR | Quality checks, unit/golden/execution/E7/E8 tests on Linux and macOS. A run by hand can add Windows |
| **Nightly Fuzz** | Schedule | Lexer/parser/typechecker fuzz stress suite, and the long memory gates |
| **Packages** | Schedule | Builds the newest version of each listed package with the new compiler |
| **Release** | Tags `v*` | Builds release binaries, checks the release and support policies, publishes GitHub Release |
| **Security** | Push/PR/Schedule | Security audit, threat-model, workflow hardening checks |
| **VS Code Extension Publish** | Tags `v*`/Release | Publishes the extension of `tools/vscode-aic/` |

---

## Project Layout

```
├── src/          # Compiler implementation (lexer, parser, type checker, codegen)
├── std/          # Standard library modules
├── compiler/liyanac/ # The port of the compiler to Liyana, which `liyana` does not use
├── examples/     # Runnable and checker-focused examples
├── docs/         # Language spec, syntax reference, agent recipes, tutorials
│   ├── agent-recipes/        # Executable agent workflow recipes
│   ├── agent-tooling/        # Agent-grade tooling docs
│   ├── tutorial/             # Step-by-step tutorials
│   └── reference/            # Language reference docs
├── tests/        # Golden, unit, execution, CLI, and verification tests
├── benchmarks/   # Performance benchmarks
├── scripts/      # Build and CI helper scripts
└── tools/
    └── vscode-aic/   # VS Code extension (LSP integration)
```

---

## Test Suite

Use the test families below to pick the smallest stable check that covers your change:

- Core language and stdlib behavior: `tests/unit_tests.rs`
- Parser, formatter, and snapshot stability: `tests/golden_tests.rs`
- Runtime and backend execution: `tests/execution_tests.rs`
- CLI contract and workflow checks: `tests/e7_cli_tests.rs`, `tests/suggest_contracts_cli_tests.rs`
- LSP/editor smoke coverage: `tests/lsp_smoke_tests.rs`
- Verification, fuzz, and perf gates: `tests/e8_*`, `tests/fuzz/`

Common commands:

- `make ci` for the full local gate
- `make test-e7` for CLI and docs-as-tests coverage
- `make test-e8` for verification gates
- `cargo test --locked --test execution_tests` for runtime changes
- `cargo test --locked --test unit_tests` for language or stdlib changes

---

## Determinism Guarantees

Liyana provides deterministic behavior across every stage of the pipeline:

- **Stable tokenization/parsing** — same input always produces the same token stream and AST
- **Stable IR IDs** — `SymbolId`, `TypeId`, `NodeId` follow a deterministic traversal policy
- **Canonical formatting** — `liyana fmt` output is idempotent and IR-driven, and keeps comments
- **Deterministic diagnostics** — ordered by span/code/message for reproducible output
- **Reproducible builds** — lockfile, checksums, and release manifests ensure byte-identical outputs

Agent-oriented REST and workflow guide: `docs/agent-recipes/rest-services.md`.

---

## Diagnostics

Liyana diagnostics are machine-readable by default, designed for agent consumption.

### JSON Format

```bash
liyana check src/main.liy --json
```

This is one diagnostic, shortened: the real output also has the field `reasoning`.

```json
[
  {
    "code": "E2001",
    "severity": "error",
    "message": "calling 'io_fn' requires undeclared effects: io",
    "spans": [
      {
        "file": "/work/app/src/main.liy",
        "start": 95,
        "end": 102,
        "label": null,
        "start_line": 6,
        "start_column": 5,
        "end_line": 6,
        "end_column": 12
      }
    ],
    "help": ["add `effects { io }` on the enclosing function"],
    "suggested_fixes": []
  }
]
```

`start`/`end` are byte offsets (`end` exclusive). `start_line`, `start_column`, `end_line` and `end_column` are 1-based; columns count Unicode characters and `end_column` is exclusive. They are present whenever the source file is readable. Text output prints the start position as `file:line:column`:

```text
error[E2001]: calling 'io_fn' requires undeclared effects: io
  --> /work/app/src/main.liy:6:5
      help: add `effects { io }` on the enclosing function
```

### SARIF Export

```bash
liyana check src/main.liy --sarif
```

### Diagnostic Explanation

```bash
liyana explain E2001
```

Each diagnostic includes a stable code, severity, message, exact source spans, help text, and suggested fixes — enabling fully automated triage and fix loops.

---

## Security, Support and Changes

- [SECURITY.md](SECURITY.md): how to report a security problem in private
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md): how we treat each other, and how to report a problem
- [Check and install a download](docs/release/verify-download.md): how you prove that a file of a release comes from this repository
- [Support policy](docs/release/lts-policy.md): which version gets corrections, and on which systems
- [CHANGELOG.md](CHANGELOG.md): what is in a release, and which changes break older programs

---

## License

Liyana has two licenses, and you can choose one of them: the [MIT License](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE) (`MIT OR Apache-2.0`).

**Your programs are yours.** `liyana build` puts parts of the C runtime and of the standard library into each program. These parts put no conditions on the program: you can give it away or sell it under each license, without a notice about Liyana. [COPYRIGHT.md](COPYRIGHT.md) has the exact text.

A contribution to this repository has the same two licenses.
