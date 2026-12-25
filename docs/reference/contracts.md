# Contracts Reference

See also: [Effects](./effects.md), [Statements](./statements.md), [Types](./types.md)

This page documents function/struct contracts as parsed (`src/parser.rs`), type-checked (`src/typecheck.rs`), statically verified (`verify_static` in `src/contracts.rs`), and lowered to runtime checks (`lower_runtime_asserts` in `src/contracts.rs`).

## Grammar

```ebnf
requires_clause   = "requires" expr ;
ensures_clause    = "ensures" expr ;
invariant_clause  = "invariant" expr ;

fn_decl           = ... "->" type where_clause? effects_clause? capabilities_clause?
                    (requires_clause | ensures_clause)* block ;
trait_method      = ... "->" type where_clause? effects_clause? capabilities_clause?
                    (requires_clause | ensures_clause)* (";" | block) ;
struct_decl       = "struct" ident ... "{" ... "}" invariant_clause? ;
```

Contract clauses come after the `effects` and `capabilities` clauses, in any order, and each kind may repeat. A struct has at most one `invariant`.

## Example

```aic
struct Acct { bal: Int } invariant bal >= 0

impl Acct {
    fn withdraw(self, amt: Int) -> Acct requires amt > 0 && amt <= self.bal ensures result.bal == self.bal - amt {
        Acct { bal: self.bal - amt }
    }
}

fn main() -> Int {
    let a = Acct { bal: 10 };
    let b = a.withdraw(3);
    b.bal - 7
}
```

`a.withdraw(30)` is a compile-time error here (`E4006`), because `amt <= self.bal` is never true for it. When the compiler does not know the values, such a call panics with `contract_violation{kind:requires,owner:Acct::withdraw}: requires failed in Acct::withdraw`.

## Semantics and Rules

- `requires` and `ensures` apply to non-extern functions, including methods in inherent `impl Type { ... }` blocks and trait impl blocks `impl Trait[Type] { ... }`.
- Method contracts are verified and lowered exactly like free-function contracts. Inside a method, `self` and the other parameters are in scope, and `ensures` sees `result`.
- A method in a `trait` block can have a contract too, with a default body or without one. Each `impl` takes it over: see [Contracts of trait methods](#contracts-of-trait-methods).
- Repeated clauses mean "and". `requires x > 0 requires x < 10` checks both conditions, like `requires x > 0 && x < 10`, and the same holds for `ensures`, on free functions and on methods. Every clause is type-checked on its own (`E1200`/`E1201` point at the clause that is not `Bool`) and verified on its own (`E4001`/`E4002`/`E4003`/`E4005` point at that clause). At run time each clause that the verifier cannot discharge is checked in source order, so a call panics at the first clause that is false, and the panic location is that clause.
- `aic fmt` keeps repeated clauses as written: all `requires` clauses in order, then all `ensures` clauses. Tools that report a contract as one value (`aic symbols`, `aic query`, `aic context`, `aic doc`, `aic diff`, `aic ast`) report the conjunction of all clauses, for example `(x > 0) && (x < 10)`. In `aic ast` the contract's `span` covers every clause, from the first one to the last.
- Struct `invariant` applies to struct declarations. It is checked at runtime on every struct literal, and again after a place assignment or a `&mut self` method call changes a part of the struct (see [Statements](./statements.md)). `whole.part.set(0)` checks the invariant of `whole` when the method has returned, because the method does not know the structs around its receiver.
  - A struct that `json.decode_with` reads from a text is checked too. There a false invariant is `Err(InvalidInput)` and no panic.
  - A field that the invariant reads must still be there then: if it had one owner and moved out of the struct, the assignment or the call is `E1277`.
- Type rules:
  - `requires` must have type `Bool` (`E1200`)
  - `ensures` must have type `Bool` (`E1201`)
  - `invariant` must have type `Bool` (`E1203`)
- `ensures` expressions may reference synthetic `result` bound to the function return value type.
- Contracts run in pure mode; effectful calls in contract expressions are rejected (`E2002`), and so is `return` (`E1279`).
- A contract only reads. It runs at each call, but not when the verifier proves it, so a change in it would come and go. `E2002` rejects each change of a parameter, `self`, `result` or a field from inside a contract:
  - an assignment to it or to a part of it, `&mut` of it, and a `&mut self` method on it, also when it is a copy that belongs to the function
  - any use of a `RefMut` except reading the value: `c.n`, `*c`, `c.get()` and `look(&*c)` are fine, `grow(c)` is not
  - names that the contract itself binds can change, such as a `let mut` in a closure that it passes on
  - a contract can call a function value (`requires is_valid(x)` with `is_valid: Fn(Int) -> Bool`). Its type does not say what it captured, so the compiler does not see a change through a captured `RefMut`: give such a function closures that only read.
- Static contract verifier (`verify_static`) classifies obligations into:
  - statically false: compile-time error (`E4001`, `E4002`, `E4004`), for example `requires 1 > 2`, or `requires x < 0` for a `UInt8`
    - The parts of a clause count together: no `x` fulfills `requires x > 5 && x < 3`. The same holds for all `requires` clauses of a function. `requires x > 5 requires x < 3` is `E4001` at the second one.
    - `E4002` is also the error for an `ensures` clause that is false for a value which some call returns. It shows the place of that value.
  - statically true: compile-time discharge note (`E4005`), for example `requires true`, or `requires x < 5 || x >= 5` for an `Int`
  - unknown: residual runtime obligation note (`E4003`)
- A clause counts as true only when it is true for each value of its names and cannot panic itself. `requires x + 1 > x` stays a run-time check, because `x + 1` overflows for the largest `Int`.
- The verifier knows the ranges of integers: the limits of the type, and what the conditions on a path say (`if x > 0 && x < 9 { ... }`). A body only runs when its `requires` clauses are true, so they count as such conditions for `ensures`. The verifier splits an `if` at the end of the body into its paths and follows `+`, `-`, `*`, `/`, `%` and comparisons. Everything else is an unknown value: calls, fields, `match`, statements, and all values of other types.
- A path with a value that breaks an `ensures` clause is an error only when it is certain that some call takes the path. The verifier is certain about comparisons of parameters with integers, and about one condition that is a `Bool` parameter or compares two parameters. After `if is_odd(x)` or `if x * x < 0` it is not, and the clause stays a run-time check.
- A value of type `Float`, or one that can contain a `Float`, can be different from itself (NaN), and so can a type with its own `Eq`. So `requires x == x` stays a run-time check for them.
- A call that always breaks a `requires` clause is an error (`E4006`), in each `aic check` and `aic build`. See [Calls](#calls).
- Runtime lowering (`lower_runtime_asserts`) performs:
  - `requires`: inserted as entry assertions, one per clause that is not discharged
  - `ensures`: inserted at each exit, one per clause that is not discharged: at the end of the body, at each `return`, and at each `?` that returns `None` or an error. A `return` or `?` in a closure leaves the closure, so the clauses of the function do not apply there.
  - A clause names the parameters, constants and functions that the head of the function sees. A local with the same name in the body does not change the clause.
  - struct invariant checks: struct literal rewrites through synthesized helper functions (`__aic_invariant_ctor_<Struct>`), and a second function that only says whether the invariant holds (`__aic_invariant_holds_<Struct>`), for JSON decoding
- Lowered runtime contract failures use a deterministic panic message keyed by contract kind and owner: `contract_violation{kind:<requires|ensures|invariant>,owner:<owner>}: <kind> failed in <owner>`. The owner of a free function is its name; the owner of a method is `Type::method` (for example `contract_violation{kind:requires,owner:Acct::withdraw}`); the owner of an invariant is the struct name (`contract_violation{kind:invariant,owner:Acct}`).
- Struct literals inside methods go through the same invariant helpers as struct literals in free functions.
- Extern declarations cannot carry contracts (`E1066`).

## Calls

`aic check` looks at each call of a function with `requires` clauses. It is an error when no value that the arguments can have there fulfills a clause:

```aic error=E4006
fn average(total: Int, count: Int) -> Int requires count > 0 { total / count }

fn average_or_zero(total: Int, count: Int) -> Int {
    if count > 0 { return 0; }
    average(total, count)
}

fn main() -> Int { average_or_zero(30, 4) }
```

```text
error[E4006]: 'average' requires `count > 0`, but `count` is at most `0`, for example `0` here
```

- The error names the part of the clause that is false, and what is known about each name in it. Its second place is the clause.
- Known are the values of literals and constants, also of a constant of a type (`Header::SIZE`), of a `let` without `mut`, and of the fields of a struct literal; and what the conditions on the way to the call say: `if`, `&&`, `||`, `while`, `match` with numbers, an early `return`, `assert` and the `requires` clauses of the function itself. A name that the program can change has an unknown value.
- A call that can be right is no error. Then the clause is checked when the program runs.
- Places that the program certainly cannot reach are not checked: `if false { average(1, 0) } else { 0 }` is no error.
- The compiler sees the clauses of functions, methods and `&self`/`&mut self` methods that the call names. When only a trait is known, as for a bound or a `dyn` value, the clauses of the trait method count. It does not see clauses through a function value.
- An `async fn` runs only when something waits for it, so its call counts with `await`.
- A test with `#[should_panic]` can break a clause on purpose.

Examples: `examples/verify/checked_calls.aic` and `examples/verify/checked_calls_invalid.aic`.

## Contracts of trait methods

A contract on a trait method is a promise about every `impl`:

```aic
import std.io;

trait Tank[T] {
    fn fill(self: T, liters: Int) -> Int requires liters > 0 ensures result >= liters;
}

struct Small { used: Int }
struct Large {}

impl Tank[Small] {
    // Takes over both clauses. The parameter can have another name.
    fn fill(self: Small, more: Int) -> Int { self.used + more }
}

impl Tank[Large] {
    // Requires less than the trait, and ensures more.
    fn fill(self: Large, liters: Int) -> Int requires liters >= 0 ensures result == liters {
        liters
    }
}

fn fill_twice[T: Tank](tank: T, liters: Int) -> Int requires liters > 0 {
    tank.fill(liters) + tank.fill(liters)
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(fill_twice(Small { used: 1 }, 5));
    print_int(Large {}.fill(0));
    0
}
```

- **An `impl` takes over the contract.** A method without a `requires` clause of its own has those of the trait. A method always has the `ensures` clauses of the trait; its own come after them. A method with the default body has the contract of the trait.
- **An `impl` can require less, never more.** Its own `requires` clauses replace those of the trait, so everything that the trait allows must fulfill them. Otherwise code that only knows the trait could make a right call that panics. The compiler looks for values that the trait allows and the `impl` does not. When it finds some, this is `E4015`:

```aic error=E4015
trait Tank[T] {
    fn fill(self: T, liters: Int) -> Int requires liters > 0;
    fn drain(self: T, liters: Int) -> Int;
}

struct Small {}

impl Tank[Small] {
    fn fill(self: Small, liters: Int) -> Int requires liters > 9 { liters }
    fn drain(self: Small, liters: Int) -> Int requires liters > 0 { liters }
}

fn main() -> Int { 0 }
```

```text
error[E4015]: 'Small::fill' requires `liters > 9`, but the trait method 'Tank::fill' allows `liters = 1`
error[E4015]: 'Small::drain' requires `liters > 0`, but the trait method 'Tank::drain' requires nothing
```

- When the compiler can neither prove that the clause of the `impl` is weaker nor find such values, it says so in a note (`E4016`), and the clause stays a check at run time. `aic check --solver` also asks `z3`: a proof removes the note, and values that break the clause are `E4015`.
- **An `impl` keeps the promise.** An `ensures` clause of the trait that the body breaks is `E4002`, also with own `ensures` clauses. The clause counts for every call that the method allows, also for arguments that only the `impl` allows. The message names the trait method.
- **A call can rely only on the contract that it knows.** A call through a bound or on a `dyn` value must fulfill the `requires` clauses of the trait (`E4006`, with `--solver` also `E4007`), because another type can be behind it. A call on a value of a known type must fulfill those of its `impl`: `Large {}.fill(0)` above is right.
- **At run time a method checks its own contract**, once, for each kind of call. So a value that only the `impl` allows is no panic there, also when the call came through the trait. The panic has the owner `Type::method`: `contract_violation{kind:requires,owner:Small::fill}`. Its place is the clause, or the head of the method when the trait is in another file. A default body belongs to the trait, so there the owner is `Trait::method`.
- The names in a clause mean what they mean in the module of the trait. A clause can use private functions and constants of that module, and an `impl` in another module takes the clause over. In a clause of a trait, `self` is any type with the trait: it can call the methods of the trait, but it cannot read a field (`E1229`).
- The type checker checks a clause once, with the trait, also when no `impl` exists (`E1200`, `E1201`, `E2002`).
- A `total fn` in an `impl` must prove the `ensures` clauses of the trait too (`E2015`), and it can count on the `requires` clauses that it takes over.
- `drop` of the trait `Drop` cannot have a `requires` clause (`E4017`), in the trait or in an `impl`: the owner of a value runs it when the value ends, so no caller can fulfill the clause. An `ensures` clause is allowed.

**Older programs.** Before, only the `impl` could have a contract. A `requires` clause there is `E4015` now when the trait method has none. Move the clause to the trait method, and every caller sees it; or test the value in the body, when only this type has the limit. An `ensures` clause in an `impl` needs no change. A `requires` clause on `drop` is `E4017`: test the condition in the body, or make it the `invariant` of the struct.

Examples: `examples/verify/trait_contracts.aic` and `examples/verify/trait_contracts_invalid.aic`.

## The solver

`aic check --solver` goes further than the interval verifier: it asks the program `z3` about each `ensures` clause that has the note `E4003`, about each call of a function with `requires` clauses, and about each place that makes or changes a struct with an `invariant`.

```aic
fn largest(a: Int, b: Int) -> Int ensures result >= a && result >= b {
    if a > b { a } else { b }
}

fn take(count: Int) -> Int requires count >= 0 { count }

fn after(n: Int) -> Int { take(n - 3) }

fn main() -> Int { largest(1, 2) + after(5) }
```

```text
note[E4005]: ensures contract for 'largest' is proved by the solver; the check at run time stays
error[E4007]: 'take' requires `count >= 0`, but `count` is `-4` here for `n = -1`
```

- **Proved** (`E4005`): no argument breaks the clause. The check at run time stays, because `aic build` does not use the solver: the same source gives the same program with and without `z3`.
- **Broken** (`E4007` for a call, `E4008` for an `ensures` clause or an invariant): the message shows arguments that break the clause. Before the compiler reports an example, it runs the function with these arguments, so an example is always right.
- **Open** (`E4003`): the clause stays a check at run time, and the note says what the solver does not know, for example "the value of `k`".

The solver knows integers, `Bool`, structs, tuples, enums, `Option` and `Result`, with their parts, `match`, `?` and the changes of `mut` names:

```aic
struct Account { balance: Int, limit: Int } invariant balance >= 0 - limit

impl Account {
    fn pay(&mut self, amount: Int) -> () requires amount > 0 {
        self.balance = self.balance - amount;
    }
}

fn first_payment(amount: Option[Int]) -> Int {
    let mut account = Account { balance: 0, limit: 100 };
    match amount { Some(value) if value > 0 => account.pay(value), _ => () };
    account.balance
}

fn main() -> Int { first_payment(Some(20)) }
```

```text
error[E4008]: 'Account' has the invariant `balance >= (0 - limit)`, but `balance` is `-1` and `limit` is `0` here for `self = Account { balance: 0, limit: 0 }` and `amount = 1`
```

- After a call, the solver knows the `requires` and `ensures` clauses of the function. It also looks into the body when this is short and has no loop, no closure and no recursion. An `ensures` clause says what callers can count on when the body is longer.
- An invariant is no fact about an argument, because a panic can leave a struct whose invariant is false: the check comes after the change, and a place that waits for its new value is empty. A `drop` method that the panic runs can see the struct then, and so can the code that opens a lock again with `clear_panic` (see [Memory](./memory.md)). A clause that is true only with it stays open, and the note says "the solver does not rely on the invariant of an argument". Write a `requires` clause when the function needs the fact.
- A part of an argument that has no role in an example is `..` or `_`: `Account { balance: -1, .. }`.

A `requires` clause itself keeps its note `E4003`: whether it is true depends on the caller, and the program checks it when the function starts.

In a project (a folder with `aic.toml`), `z3` answers each question once. The answers are in `.aic-cache/solver/`, so a second check of the same program starts no question. A question contains only what matters for its clause, so a change in one function leaves the answers for the others. You can delete the folder at any time; leave `.aic-cache/` out of version control.

The answers do not depend on the computer or on time: the questions have fixed seeds and a fixed number of steps, and only one version of `z3` is right (`E4009`).

Examples: `examples/verify/solver_proofs.aic` and `examples/verify/solver_counterexamples.aic`. Both pass `aic check`; with `--solver`, the first one has only proofs, and the second one has two errors.

## What is proved, and what stays a check

| Clause | `aic check` and `aic build` | `aic check --solver` also | At run time |
|---|---|---|---|
| `requires` of a function | true for each argument: `E4005`; never true: `E4001`; else `E4003` | nothing | a check when the function starts, unless the interval verifier proved the clause |
| `requires` at a call | always broken: `E4006`; else nothing | proved: `E4005`; can be broken: `E4007`; else `E4003` | no check of its own: the called function checks its clauses |
| `requires` of an `impl` against its trait | broken by values that the trait allows: `E4015`; proved: nothing; else `E4016` | the same for the clauses with `E4016` | no check of its own: the method checks its clauses |
| `ensures` | proved: `E4005`; broken by some call: `E4002`; else `E4003` | the same for the clauses with `E4003`: `E4005`, `E4008` or `E4003` | a check at each exit, unless the interval verifier proved the clause |
| `invariant` | true for each value: `E4005`; never true: `E4004`; else `E4003` | proved at one place: `E4005`; can be broken there: `E4008`; else `E4003` | a check at each literal and each change, unless the interval verifier proved the clause |

Only the interval verifier removes a check, and it runs in each `aic build`. A proof by the solver never does, for these reasons:

- `aic build` works without `z3`, and the same source must give the same program everywhere.
- A proof about one call says nothing about the other callers. The check in the function is for all of them, also for calls through a function value.
- The solver follows much more of the language than the interval verifier. If it is wrong about a rule, the program still stops at the broken clause.

So a clause of a `total` function needs a proof by the interval verifier: a check that stays can panic (`E2015`).

## Diagnostic mapping

- `E2002`: a contract with an effect, or one that changes a value
- `E4001`: statically false `requires`, or several `requires` clauses that are never true together
- `E4002`: statically false `ensures`, or a call that returns a value which breaks it
- `E4003`: residual runtime obligation (note)
- `E4004`: statically false struct invariant
- `E4005`: statically discharged obligation (note)
- `E4006`: a call that always breaks a `requires` clause
- `E4007`: a call that can break a `requires` clause, with an example (`--solver`)
- `E4008`: an `ensures` clause or an invariant that can be false, with an example (`--solver`)
- `E4009`: `--solver` without `z3` 5.5.0
- `E4015`: an `impl` that requires more than its trait
- `E4016`: an `impl` that perhaps requires more than its trait (note)
- `E4017`: a `requires` clause on `drop` of the trait `Drop`
