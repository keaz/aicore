# Contracts Reference

See also: [Effects](./effects.md), [Statements](./statements.md), [Types](./types.md)

This page documents the contracts of functions, structs and loops as parsed (`src/parser.rs`), type-checked (`src/typecheck.rs`), statically verified (`verify_static` in `src/contracts.rs`), and lowered to runtime checks (`lower_runtime_asserts` in `src/contracts.rs`).

## Grammar

```ebnf
requires_clause   = "requires" expr ;
ensures_clause    = "ensures" expr ;
invariant_clause  = "invariant" expr ;
decreases_clause  = "decreases" expr ;

fn_decl           = ... "->" type where_clause? effects_clause? capabilities_clause?
                    (requires_clause | ensures_clause | decreases_clause)* block ;
extern_decl       = "extern" string "fn" ident "(" params ")" "->" type effects_clause
                    (requires_clause | ensures_clause)* ";" ;
intrinsic_decl    = "intrinsic" "fn" ident ... "->" type effects_clause? ensures_clause* ";" ;
trait_method      = ... "->" type where_clause? effects_clause? capabilities_clause?
                    (requires_clause | ensures_clause)* (";" | block) ;
struct_decl       = "struct" ident ... "{" ... "}" invariant_clause? ;
while_expr        = "while" expr (invariant_clause | decreases_clause)* block ;
quantifier        = ("forall" | "exists") (ident | "_") "in" expr block ;
```

Contract clauses come after the `effects` and `capabilities` clauses, in any order. `requires` and `ensures` may repeat, and so may the `invariant` of a loop. A struct has at most one `invariant`, and a function or a loop at most one `decreases`.

## Example

```liyana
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

- `requires` and `ensures` apply to functions, to [declarations of C functions](#contracts-of-c-functions), and to methods in inherent `impl Type { ... }` blocks and trait impl blocks `impl Trait[Type] { ... }`.
- Method contracts are verified and lowered exactly like free-function contracts. Inside a method, `self` and the other parameters are in scope, and `ensures` sees `result`.
- A method in a `trait` block can have a contract too, with a default body or without one. Each `impl` takes it over: see [Contracts of trait methods](#contracts-of-trait-methods).
- Repeated clauses mean "and". `requires x > 0 requires x < 10` checks both conditions, like `requires x > 0 && x < 10`, and the same holds for `ensures`, on free functions and on methods. Every clause is type-checked on its own (`E1200`/`E1201` point at the clause that is not `Bool`) and verified on its own (`E4001`/`E4002`/`E4003`/`E4005` point at that clause). At run time each clause that the verifier cannot discharge is checked in source order, so a call panics at the first clause that is false, and the panic location is that clause.
- `liyana fmt` keeps repeated clauses as written: all `requires` clauses in order, then all `ensures` clauses. Tools that report a contract as one value (`liyana symbols`, `liyana query`, `liyana context`, `liyana doc`, `liyana diff`, `liyana ast`) report the conjunction of all clauses, for example `(x > 0) && (x < 10)`. In `liyana ast` the contract's `span` covers every clause, from the first one to the last.
- Struct `invariant` applies to struct declarations. It is checked at runtime on every struct literal, and again after a place assignment or a `&mut self` method call changes a part of the struct (see [Statements](./statements.md)). `whole.part.set(0)` checks the invariant of `whole` when the method has returned, because the method does not know the structs around its receiver.
  - A struct that `json.decode_with` reads from a text is checked too. There a false invariant is `Err(InvalidInput(path))` and no panic.
  - A field that the invariant reads must still be there then: if it had one owner and moved out of the struct, the assignment or the call is `E1277`.
- The condition of a [refinement type](./types.md#refinement-types) (`type Port = Int where 1 <= self;`) is an invariant too: it is checked when `Port(n)` makes a value, and nothing changes the value later. A violation has the kind `invariant`, too. The verifiers [count on it](./types.md#refinement-types) for each value of the type.
- Type rules:
  - `requires` must have type `Bool` (`E1200`)
  - `ensures` must have type `Bool` (`E1201`)
  - `invariant` must have type `Bool` (`E1203`)
- `ensures` expressions may reference synthetic `result` bound to the function return value type.
- Contracts run in pure mode; effectful calls in contract expressions are rejected (`E2002`), and so is `return` (`E1279`).
- The end of a value counts too: when a clause makes a value and its [`drop` method has effects](./effects.md#effects-of-drop-methods), it is `E2002`. In a generic function the call says which type it is, so the error is there.
- A contract only reads. It runs at each call, but not when the verifier proves it, so a change in it would come and go. `E2002` rejects each change of a parameter, `self`, `result`, a field or a captured name from inside a contract:
  - an assignment to it or to a part of it, `&mut` of it, and a `&mut self` method on it, also when it is a copy that belongs to the function
  - any use of a `RefMut` except reading the value: `c.n`, `*c`, `c.get()` and `look(&*c)` are fine, `grow(c)` is not
  - names that the contract itself binds can change, such as a `let mut` in a closure that it passes on
  - a call that changes a `Map` or `Set` from outside of the contract, such as `map.insert(m, k, v)`, also when the called function returns the map. A function that changes only [a map of its own](./memory.md#changes-of-a-map-or-set-of-the-caller) is fine.
  - a contract can call a function value when its type has no effect: `requires is_valid(x)` with `is_valid: Fn(Int) -> Bool`. A closure that changes something it captured has the effect [`change`](./effects.md#the-effect-change), so it does not fit there.
- Static contract verifier (`verify_static`) classifies obligations into:
  - statically false: compile-time error (`E4001`, `E4002`, `E4004`), for example `requires 1 > 2`, or `requires x < 0` for a `UInt8`
    - The parts of a clause count together: no `x` fulfills `requires x > 5 && x < 3`. The same holds for all `requires` clauses of a function. `requires x > 5 requires x < 3` is `E4001` at the second one.
    - `E4002` is also the error for an `ensures` clause that is false for a value which some call returns. It shows the place of that value.
  - statically true: compile-time discharge note (`E4005`), for example `ensures result > 0` for the body `{ 1 }`
  - true for each value: a warning (`E4018`), because the clause says nothing, for example `requires true`, or `requires x < 5 || x >= 5` for an `Int`. See [Clauses that say nothing](#clauses-that-say-nothing).
  - unknown: residual runtime obligation note (`E4003`)
- A clause counts as true only when it is true for each value of its names and cannot panic itself. `requires x + 1 > x` stays a run-time check, because `x + 1` overflows for the largest `Int`.
- The verifier knows the ranges of integers: the limits of the type, and what the conditions on a path say (`if x > 0 && x < 9 { ... }`). A body only runs when its `requires` clauses are true, so they count as such conditions for `ensures`. The verifier splits an `if` at the end of the body into its paths and follows `+`, `-`, `*`, `/`, `%` and comparisons. Everything else is an unknown value: calls, fields, `match`, statements, and all values of other types.
- A path with a value that breaks an `ensures` clause is an error only when it is certain that some call takes the path. The verifier is certain about comparisons of parameters with integers, and about one condition that is a `Bool` parameter or compares two parameters. After `if is_odd(x)` or `if x * x < 0` it is not, and the clause stays a run-time check.
- A value of type `Float`, or one that can contain a `Float`, can be different from itself (NaN), and so can a type with its own `Eq`. So `requires x == x` stays a run-time check for them.
- A call that always breaks a `requires` clause is an error (`E4006`), in each `liyana check` and `liyana build`. See [Calls](#calls).
- Runtime lowering (`lower_runtime_asserts`) performs:
  - `requires`: inserted as entry assertions, one per clause that is not discharged
  - `ensures`: inserted at each exit, one per clause that is not discharged: at the end of the body, at each `return`, and at each `?` that returns `None` or an error. A `return` or `?` in a closure leaves the closure, so the clauses of the function do not apply there.
  - A clause names the parameters, constants and functions that the head of the function sees. A local with the same name in the body does not change the clause.
  - struct invariant checks: struct literal rewrites through synthesized helper functions (`__aic_invariant_ctor_<Struct>`), and a second function that only says whether the invariant holds (`__aic_invariant_holds_<Struct>`), for JSON decoding
- Lowered runtime contract failures use a deterministic panic message keyed by contract kind and owner: `contract_violation{kind:<requires|ensures|invariant|loop_invariant|decreases>,owner:<owner>}: <kind> failed in <owner>`. The owner of a free function is its name; the owner of a method is `Type::method` (for example `contract_violation{kind:requires,owner:Acct::withdraw}`); the owner of an invariant is the struct name (`contract_violation{kind:invariant,owner:Acct}`). When a [quantifier](#quantifiers) breaks the clause, the message ends with the value: ``requires failed in area for `side` = -4``.
- Struct literals inside methods go through the same invariant helpers as struct literals in free functions.
- An `intrinsic fn` declaration cannot have a `requires` clause (`E1093`) or a `decreases` clause (`E4011`). In `std` it can have `ensures` clauses; in other code this is `E2121`. No program checks these clauses. They tell [the list of places](#what-the-list-knows-about-lengths) what the C code does, and the tests of the compiler check them with many arguments.

## Values from before the call

`old(e)` in an `ensures` clause is the value of `e` when the function starts. A clause can say with it what a `&mut self` method or a function with a `RefMut` changes:

```liyana
import std.vec;

struct Queue { items: Vec[Int] }

impl Queue {
    fn put(&mut self, item: Int) -> ()
        ensures self.items.len() == old(self.items.len()) + 1
        ensures self.items[self.items.len() - 1] == item
    {
        self.items = self.items.push(item);
    }
}

fn bump(count: RefMut[Int]) -> Int ensures *count == old(*count) + 1 && result == old(*count) {
    let before = *count;
    *count = before + 1;
    before
}

fn main() -> Int {
    let mut queue = Queue { items: [] };
    queue.put(4);
    let mut count = 0;
    bump(&mut count) + queue.items.len() - 1
}
```

- The program works `e` out once, after the `requires` clauses and before the body. So `ensures b == 0 || result == old(a / b)` panics for `b == 0`: put such a condition into a `requires` clause, or inside of the brackets.
- Without `old`, a name in a clause has its value from the end of the function. A parameter that cannot change is the same in both.
- `old` compares with the same value on each way out of the function: at its end, at a `return` and at a `?`. An `async fn` has old values too. Its parameters are values, so they are those from the call, also after an `await`.
- `old` keeps a copy. `E4010` refuses a value that has no copy: one with a single owner (a resource handle, a `Map`, a `Set`, a type with a `drop` method) and a reference. Keep a part of it, as in `old(m.size())` or `old(*r)`.
- `E4010` also refuses `result` and names that the clause itself binds inside of `old`, an `old` in another one, and `old` outside of `ensures`.
- For the old value of each element, keep the whole vector and put the index outside: `old(*xs)[i]`, and not `old(xs[i])`. When the function starts, `i` has no value yet. The error shows the text to write:

```liyana error=E4010
import std.vec;

fn clear(xs: RefMut[Vec[Int]], at: Int) -> ()
    ensures forall i in 0..xs.len() { i == at || xs[i] == old(xs[i]) }
{
    *xs = vec.set(*xs, at, 0);
}

fn main() -> Int { 0 }
```

```text
error[E4010]: `i` has no value when the function starts, so `old` cannot use it
      help: take the old value of the whole and use `i` outside: `old(*xs)[i]`
```

- Outside of `ensures` clauses, `old` is an ordinary name. In an `ensures` clause, `old(e)` never calls a function. So `E4010` refuses it when the program has a function `old` there, or a parameter `old` of a function type: give the function another name.

## Quantifiers

`forall x in values { condition }` is `true` when the condition is `true` for each value, and `exists x in values { condition }` when it is for one of them:

```liyana
import std.vec;

fn is_sorted(items: Vec[Int]) -> Bool {
    forall i in 1..items.len() { items[i - 1] <= items[i] }
}

fn index_of(items: Vec[Int], wanted: Int) -> Int
    ensures result >= 0 || !exists x in items { x == wanted }
    ensures result < 0 || items[result] == wanted
{
    for i in 0..items.len() {
        if items[i] == wanted { return i; }
    };
    -1
}

fn main() -> Int { if is_sorted([1, 2, 5]) { index_of([4, 7], 7) - 1 } else { 1 } }
```

- The values are a range or everything that a `for` loop accepts. `forall` over nothing is `true`, and `exists` over nothing is `false`.
- A quantifier is an ordinary expression of type `Bool`. It works in each clause and in each body. Its cost is that of a loop, and it stops at the first value that decides.
- The condition is a block of type `Bool` (`E4014`). `return`, `break`, `continue` and `?` cannot leave it (`E4014`).
- In a clause, the values and the condition only read (`E2002`): no call with an effect, and no iterator whose `next` has one.
- The panic of a clause names the value that breaks it, as `Debug` shows it: ``requires failed in total for `x` = -4``, and with an inner quantifier ``for `i` = 1, `c` = 30``. A type without `Debug` gives its name, such as `<Row>`. There is no value when `exists` finds nothing, and none where the quantifier does not decide alone, as on the left side of `||` or beside `==`.
- `forall` and `exists` are words of the language only before a name and `in`. Everywhere else they are ordinary names.
- The interval verifier proves a quantifier over a range when the condition follows from the limits of the range: `requires n > 0 && n < 100 ensures forall i in 0..n { i + n > 0 }`. All others stay checks at run time.

## Loops

A `while` loop can have clauses between its condition and its body:

```liyana
import std.vec;

fn position(sorted: Vec[Int], wanted: Int) -> Int {
    let mut low = 0;
    let mut high = sorted.len();
    while low < high invariant 0 <= low && high <= sorted.len() decreases high - low {
        let middle = low + (high - low) / 2;
        if sorted[middle] < wanted { low = middle + 1; } else { high = middle; }
    }
    low
}

fn main() -> Int { position([2, 3, 5, 7], 5) - 2 }
```

- `invariant i` is true each time before the loop looks at its condition: when the loop starts, after each pass, and after `continue`. It says nothing after a `break`. When it is false, the program panics with `contract_violation{kind:loop_invariant,owner:position}`.
- `decreases d` names the *measure*, a number that gets smaller, so the loop ends. Each time a pass starts, `d` must be 0 or more, and smaller than in the pass before. Else the program panics with `contract_violation{kind:decreases,owner:position}`. The measure is one number of type `Int`, or of a smaller integer type such as `UInt8`. Others are `E4011`, such as `UInt` or a tuple. When two numbers matter, write one for both, such as `(rows - i) + (columns - j)`.
- Both only read, like all clauses (`E2002`). They see the names of the loop, but not `result` and `old`: keep the value from before the loop in a `let`.
- `for`, `loop` and `while let` have no clauses (`E4011`). A `for` loop over a range always ends.

## Recursion

`decreases d` in the head of a function is the measure of its calls. When a call leads back into the function, the measure of the new call must be smaller than that of the running one, and the measure of the running one must be 0 or more:

```liyana
fn gcd(a: Int, b: Int) -> Int requires a >= 0 && b >= 0 decreases b {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn is_even(n: Int) -> Bool requires n >= 0 decreases n { if n == 0 { true } else { is_odd(n - 1) } }

fn is_odd(n: Int) -> Bool requires n >= 0 decreases n { if n == 0 { false } else { is_even(n - 1) } }

fn main() -> Int { if is_even(10) { gcd(48, 18) - 6 } else { 1 } }
```

- When functions call each other in a circle and one has a `decreases` clause, all of them need one (`E4011`). Their measures are compared with each other. A clause on a function that no call leads back to is a warning (`E4011`).
- The compiler sees calls by name, in the body and in its closures. It does not compare the measures when a function comes back to itself in another way: through a function value, a `dyn` value or a method of a bound (`T: Step`). Calls inside of `requires` and `ensures` clauses do not count either. So a `decreases` clause is no promise that such a function ends. A `total` function cannot call function values, `dyn` values and methods of bounds (`E2013`).
- The end of a value runs its `drop` method, and no measure is compared there. So a circle with a `decreases` clause that goes through a `drop` method is an error (`E4011`), and in a `total` function each such circle is (`E2014`).
- The first call from outside can have any measure, also a negative one. Only a call that goes on needs 0 or more.
- An `async fn` and a method of a trait have no `decreases` clause (`E4011`). A method of an `impl` can have one, also when the method is of a trait.
- A check at run time costs one comparison for each call. A call whose measure is proved costs nothing, and a tail call stays one.

## Proofs about loops and recursion

`liyana check` and `liyana build` prove what they can about these clauses, and leave out the checks of the proved ones (`E4005`). The compiler follows each way through the function. It knows integers as sums, such as `high - low - 1`, and the conditions on the way: of `if`, `while`, `match`, `&&`, `||`, `requires` and the invariants themselves. A clause that is wrong on each way is an error:

```liyana error=E4013
fn count(n: Int) -> Int {
    let mut i = 0;
    while i < n decreases n - i { n; }
    i
}

fn main() -> Int { count(0) }
```

```text
error[E4013]: the measure `n - i` does not get smaller in this loop
```

- After the first pass, the compiler knows about a name that the loop changes only what the invariants say, and simple limits that it finds itself: `i` that starts at 0 and only grows is 0 or more.
- A clause that can panic is never proved. `decreases 10 - i` needs a lower limit for `i`, because `10 - i` does not fit into an `Int` for each `i`. Add `invariant i >= 0`, or a `requires` clause.
- `liyana check --show-checks` finds more limits than a normal check, see [what the list knows](#what-the-list-knows-about-loops-and-results).
- What needs a product of two names, a value from a vector or the result of a longer function stays a check at run time, with the note `E4003`. `liyana check --solver` proves more of them.
- The work for the proofs of one function has a limit. It counts steps and no time, so a program has the same proofs on each computer. A function gets there only with very many conditions inside of each other; its clauses can stay checks.

A `total` function can have `while` loops and recursion when the compiler proves their measures. See [Total functions](./effects.md#total-functions).

Examples: `examples/verify/loops_and_recursion.liy` and `examples/verify/old_and_quantifiers.liy`; `examples/verify/loops_and_recursion_invalid.liy` and `examples/verify/old_and_quantifiers_invalid.liy` show the errors. `examples/verify/quantifier_violation.liy` panics and names the value.

## Tools and the contract language

- `liyana fmt`, `liyana doc` and the language server know all forms. Completion offers `old`, `forall`, `exists` and `decreases`, and the server marks them as keywords where they are clauses. Hover shows the head of a function without its clauses.
- `liyana diff --semantic` compares `requires` and `ensures` clauses, with old values and quantifiers in them. It does not report a change of a loop `invariant` or a `decreases` clause: they are no promise to a caller.
- `liyana testgen` makes tests for functions with `old` and quantifiers in their `ensures` clauses. It cannot work out a quantifier in a `requires` clause, so it finds no arguments for such a function and says so.
- `liyana suggest-contracts` suggests no `old`, no quantifier and no clause of a loop or of recursion. A suggested `requires` is the opposite of a check with which the function panics or returns `Err` or `None` (see the [CLI contract](../cli-contract.md#liyana-suggest-contracts-output-modes)).

## Calls

`liyana check` looks at each call of a function with `requires` clauses. It is an error when no value that the arguments can have there fulfills a clause:

```liyana error=E4006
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
- `Port(n)` of a [refinement type](./types.md#refinement-types) counts as a call of a function with the clause `requires <condition>`: `'Port' requires `1 <= self`, but `self` is `0` here`. `Port::try_new(n)` has no clause.

The functions of `std` that cannot use each argument have such clauses, too: `string.repeat("a", 0 - 1)` and `time.floor_div(n, 0)` are `E4006`. Every other function of `std` has a result, an `Option` or a `Result` for a wrong number. Two things are no clause: memory that is not there for a result (`string.repeat("ab", n)` with a very large `n`), and a `ThreadLocal` that could not be made.

Examples: `examples/verify/checked_calls.liy` and `examples/verify/checked_calls_invalid.liy`; for `std`, `examples/verify/std_clauses.liy` and `examples/verify/std_clauses_invalid.liy`.

## Contracts of trait methods

A contract on a trait method is a promise about every `impl`:

```liyana
import std.io;

trait Tank[T] {
    fn fill(self: T, liters: Int) -> Int requires liters > 0 ensures result >= liters;
}

struct Small { used: Int } invariant used >= 0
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

```liyana error=E4015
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

- When the compiler can neither prove that the clause of the `impl` is weaker nor find such values, it says so in a note (`E4016`), and the clause stays a check at run time. `liyana check --solver` also asks `z3`: a proof removes the note, and values that break the clause are `E4015`.
- **An `impl` keeps the promise.** An `ensures` clause of the trait that the body breaks is `E4002`, also with own `ensures` clauses. The clause counts for every call that the method allows, also for arguments that only the `impl` allows. The message names the trait method.
- **A call can rely only on the contract that it knows.** A call through a bound or on a `dyn` value must fulfill the `requires` clauses of the trait (`E4006`, with `--solver` also `E4007`), because another type can be behind it. A call on a value of a known type must fulfill those of its `impl`: `Large {}.fill(0)` above is right.
- **At run time a method checks its own contract**, once, for each kind of call. So a value that only the `impl` allows is no panic there, also when the call came through the trait. The panic has the owner `Type::method`: `contract_violation{kind:requires,owner:Small::fill}`. Its place is the clause, or the head of the method when the trait is in another file. A default body belongs to the trait, so there the owner is `Trait::method`.
- A clause of a trait can have [old values](#values-from-before-the-call) and [quantifiers](#quantifiers): `ensures self.left() == old(self.left()) - n`. A trait method has no `decreases` clause (`E4011`); write it at the methods of the `impl` blocks.
- The names in a clause mean what they mean in the module of the trait. A clause can use private functions and constants of that module, and an `impl` in another module takes the clause over. In a clause of a trait, `self` is any type with the trait: it can call the methods of the trait, but it cannot read a field (`E1229`).
- The type checker checks a clause once, with the trait, also when no `impl` exists (`E1200`, `E1201`, `E2002`).
- A `total fn` in an `impl` must prove the `ensures` clauses of the trait too (`E2015`), and it can count on the `requires` clauses that it takes over.
- `drop` of the trait `Drop` cannot have a `requires` clause (`E4017`), in the trait or in an `impl`: the owner of a value runs it when the value ends, so no caller can fulfill the clause. An `ensures` clause is allowed.

**Older programs.** Before, only the `impl` could have a contract. A `requires` clause there is `E4015` now when the trait method has none. Move the clause to the trait method, and every caller sees it; or test the value in the body, when only this type has the limit. An `ensures` clause in an `impl` needs no change. A `requires` clause on `drop` is `E4017`: test the condition in the body, or make it the `invariant` of the struct.

Examples: `examples/verify/trait_contracts.liy` and `examples/verify/trait_contracts_invalid.liy`.

## Contracts of C functions

An `extern` declaration can have `requires` and `ensures` clauses after its effects. They say what the C function needs and what it gives back. The compiler cannot read C code, so the program checks both at each call:

```liyana
extern "C" fn labs(x: Int) -> Int effects { }
    requires x > -1_000_000
    ensures result >= 0;

fn share(total: Int, x: Int) -> Int requires x > -100 {
    total / (unsafe { labs(x) } + 1)
}

fn main() -> Int { share(12, -3) }
```

- **`requires` is checked before the C function runs.** When a clause is false, the program stops and the C function does not start.
- **`ensures` is checked right after the C function returns.** It is a claim about C code, and nothing proves it. So the check is in each build, also with `--release`, and also where a proof uses the clause. No option switches it off.
- After the call, the clause is a fact for the proofs of the caller. In the example, the compiler knows that the division is right, because the program stops before it when `labs` gives back a negative number.
- The message names the clause and the C function, and the place is the call. When `labs` gives back a negative number, it is:

```text
Liyana panic at main.liy:6:23: contract_violation{kind:ensures,owner:labs}: ensures failed in labs, a C function: `result >= 0` is false
```

- `liyana check` reads the clauses like those of other functions: a call that always breaks one is `E4006`, two that are never true together are `E4001`, and one that says nothing is `E4018`. Each clause that stays a check has the note `E4003`. `liyana check --solver` proves calls, and uses `ensures` as a fact.
- `liyana check --show-checks` lists a call as open when `requires` has no proof there, and each `ensures` clause of a C function as open.
- A clause can use what other clauses can use: the parameters with their methods (`text.len() > 0`), `result`, `old`, quantifiers, and functions without effects. C functions often use the number 0 for "no handle": `ensures result != 0`.
- `liyana check` never calls C code when it [runs functions](#functions-that-fail-when-they-run). It only checks the `requires` clauses of such a call.
- `liyana diff --semantic` reports a changed clause.
- An `extern` function can have no `decreases` clause (`E4011`), and it cannot be `total`.

**Limits:**

- A clause cannot say that a handle is still open, that the C code keeps no pointer to a text, or that it ends. Write such a rule in a comment at the declaration.
- A clause that is wrong after the C code has written outside of its memory does not help: the damage is done.
- For a call through a function value (`let f = unsafe { labs };`), the checks run too, and the message names the clause and the C function, but not the place of the call.

Examples: `examples/verify/extern_contracts.liy`, and `examples/verify/extern_contract_violation.liy` for a wrong claim.

## The solver

`liyana check --solver` goes further than the interval verifier: it asks the program `z3` about each `ensures` clause that has the note `E4003`, about each call of a function with `requires` clauses, about each place that makes or changes a struct with an `invariant`, and about each clause of a loop and each measure that has the note `E4003`.

```liyana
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

- **Proved** (`E4005`): no argument breaks the clause. The check at run time stays, because `liyana build` does not use the solver: the same source gives the same program with and without `z3`.
- **Broken** (`E4007` for a call, `E4008` for an `ensures` clause or an invariant of a struct, `E4012` for an invariant of a loop, `E4013` for a measure): the message shows arguments that break the clause. Before the compiler reports an example, it runs the function with these arguments, so an example is always right.
- **Open** (`E4003`): the clause stays a check at run time, and the note says why, for example "the solver does not know the value of `k`". When a clause or the code before it uses a type that the solver does not look into, such as `Float64`, `Char`, `String` or a list, the note names the type: "the solver does not reason about `Float64` values".

The solver knows integers, `Bool`, structs, tuples, enums, `Option` and `Result`, with their parts, `match`, `?` and the changes of `mut` names:

```liyana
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
- After a loop, the solver knows its invariants and that its condition is false. So `while i < n invariant sum == i * i && i <= n { .. }` proves `ensures result == n * n`, when the function returns `sum`. A value that the loop changes and that no invariant names is unknown.
- An invariant of a struct is no fact about an argument, because a panic can leave a struct whose invariant is false: the check comes after the change, and a place that waits for its new value is empty. A `drop` method that the panic runs can see the struct then, and so can the code that opens a lock again with `clear_panic` (see [Memory](./memory.md)). A clause that is true only with it stays open, and the note says "the solver does not rely on the invariant of an argument". The list of places [counts on it in some programs](#an-invariant-of-a-value-from-other-code), and names the struct. Write a `requires` clause when the function needs the fact. The condition of a [refinement type](./types.md#refinement-types) or a newtype is a fact, because no code changes such a value: `fn f(port: Port)` counts on `1 <= port`.
- A part of an argument that has no role in an example is `..` or `_`: `Account { balance: -1, .. }`.

A `requires` clause itself keeps its note `E4003`: whether it is true depends on the caller, and the program checks it when the function starts.

In a project (a folder with `liyana.toml`), `z3` answers each question once. The answers are in `.liyana-cache/solver/`, so a second check of the same program starts no question. A question contains only what matters for its clause, so a change in one function leaves the answers for the others. You can delete the folder at any time; leave `.liyana-cache/` out of version control.

The answers do not depend on the computer or on time: the questions have fixed seeds and a fixed number of steps, and only one version of `z3` is right (`E4009`).

Examples: `examples/verify/solver_proofs.liy` and `examples/verify/solver_counterexamples.liy`. Both pass `liyana check`; with `--solver`, the first one has only proofs, and the second one has two errors.

### Input that breaks an operation

`liyana check --solver` also asks about the operations that [`--show-checks`](#the-places-that-can-stop-a-program) calls open: an overflow, a division, a shift, and the index of an element of a `Vec`.

```liyana
import std.vec;

fn percent(part: Int, whole: Int) -> Int requires whole > 0 { part * 100 / whole }

fn clamp(at: Int, count: Int) -> Int requires count > 0 {
    if at < 0 { 0 } else if at >= count { count - 1 } else { at }
}

fn name_at(names: Vec[String], at: Int) -> String requires names.len() > 0 {
    names[clamp(at, names.len())]
}

fn main() -> Int { percent(1, 2) }
```

```text
note[E4029]: 'percent' stops the program here for `part = 92233720368547759` and `whole = 1`: `92233720368547759 * 100` is not in -9223372036854775808..=9223372036854775807
      help: limit the values where they come in, with a `requires` clause or a type with a condition, or use a method such as `checked_add`, which returns an `Option`
note[E4005]: `names[clamp(at, names.len())]` never stops the program; the solver proved it, the compiler does not, and the check at run time stays
      help: add `ensures result >= 0 && result < count` to 'clamp': then the compiler proves this place too, without `z3`
```

- **`E4029`** has arguments with which the program stops at this place. The compiler runs the function with them first, and reports only what the run confirms. The function accepts these arguments, but your program can be one that never uses them.
- **`E4005`** says that `z3` proves the operation and the compiler does not. This is so when the reason is in a called function: `z3` looks into its body, and the compiler counts on its clauses.
- **The proposed clause.** `liyana` looks for the smallest limits of the result of each called function in the package, compiles the program with them and without `z3`, and proposes a clause only when the compiler proves it and the operation too. Read the clause: it is a promise to all callers from then on. No command writes it into the source. `liyana check --json` has it in `suggested_fixes` with the confidence `guess`, when the function is in the same file.
- Both are notes. A program is accepted or refused in the same way without them, and it is the same program.

An open place without a note is one where `z3` gave no answer, where no run confirmed the input, or that these questions leave out:

- a slice, the key of a `Map` and a character of a text;
- a place after an effect, such as a call of `print_int`, and a function with a parameter that has a `drop` method, because the compiler does not run them;
- a place in a test.

About a list, `z3` knows only the length. What a function of `std` does with it is in [the `ensures` clauses of `std`](#what-the-list-knows-about-lengths). The run gets lists with this length and with simple elements, so input that needs one certain element is not found, and neither is input that needs more than 64 elements. There is no proposal for a clause of a loop or a `requires` clause: whether a caller has to fulfill a condition is your decision.

Example: `examples/verify/solver_operations.liy`.

## Functions that fail when they run

`liyana check` runs the functions of your package that have no effects, with a few small arguments: `0`, `1`, `-1`, the numbers in the function and their neighbours, the ends of the type, short texts and short lists. It passes only arguments that `requires` allows. It reports what it sees:

```liyana error=E4027
import std.vec;

fn reversed(v: Vec[Int]) -> Vec[Int] ensures result.len() == v.len() {
    let mut out: Vec[Int] = [];
    let mut i = v.len() - 1;
    while i > 0 {
        out = vec.push(out, v[i]);
        i = i - 1;
    };
    out
}

fn main() -> Int { reversed([3, 4]).len() }
```

```text
error[E4027]: 'reversed' breaks its own `ensures vec.vec_len(result) == vec.vec_len(v)` for `v = [1]`: it returns `[]`
```

- `E4026`: a function without parameters always stops the program, for example at `v[5]` for a list with 3 elements.
- `E4027`: a result breaks `ensures` of the function itself. The message has the shortest arguments that were found.
- `E4028`: a function stops for each tried argument, always at the same place. `v[v.len()]` is one. This error needs at least 8 calls that stop, or all values of the type. For lists, it also needs calls with up to 300 elements. A function with a text or with a list of lists never gets it, because a few values cannot stand for all of them.

A function that stops only for some arguments is no error, because it can have a condition that nobody wrote down. `liyana check --show-panics` lists these functions with the arguments and the reason. The list also has the functions that did not run, each with the reason:

- a function with effects, with type parameters, with `async` or `unsafe`, or with a `&mut self` parameter, and a test
- a function with a parameter whose values only a function can make, such as a file, a `Map` or a function
- a function that uses something with a result that depends on the computer, such as `math.sin`, or the text of a float
- a function that needs more than 2,000 steps for a call (20,000 without parameters), or that calls itself more than 100 times. All calls of a function together get 5,000 steps, and more only for a function that stopped in each of them. A loop without an end is no error here, because no run can show that it has no end.

This is no proof. A function that stops in no tried call can still stop for another argument: `liyana check --solver` proves contracts, and `#[property]` tests try many more values. The tried calls are always the same, and the limits are numbers of steps, so each computer reports the same errors. `liyana build` and the editor do not run the functions.

Examples: `examples/verify/tried_calls_invalid.liy` has one function for each of the three errors, and `examples/verify/tried_calls.liy` has the right versions.

## What is proved, and what stays a check

| Clause | `liyana check` and `liyana build` | `liyana check --solver` also | At run time |
|---|---|---|---|
| `requires` of a function | true for each argument: `E4018`; never true: `E4001`; else `E4003` | nothing | a check when the function starts, unless the interval verifier proved the clause |
| `requires` at a call | always broken: `E4006`; else nothing | proved: `E4005`; can be broken: `E4007`; else `E4003` | no check of its own: the called function checks its clauses |
| `requires` of an `impl` against its trait | broken by values that the trait allows: `E4015`; proved: nothing; else `E4016` | the same for the clauses with `E4016` | no check of its own: the method checks its clauses |
| `ensures` | true for each result: `E4018`; proved: `E4005`; broken by some call: `E4002`; else `E4003` | the same for the clauses with `E4003`: `E4005`, `E4008` or `E4003` | a check at each exit, unless the interval verifier proved the clause |
| `requires` of a C function | as for a function; also `E4006` at a call | at a call: `E4005`, `E4007` or `E4003` | a check before each call of the C code, always |
| `ensures` of a C function | true for each result: `E4018`; never true: `E4002`; else `E4003` | nothing: no proof about C code | a check after each call of the C code, always |
| `invariant` of a struct | true for each value: `E4018`; never true: `E4004`; else `E4003` | proved at one place: `E4005`; can be broken there: `E4008`; else `E4003` | a check at each literal and each change, unless the interval verifier proved the clause, or `liyana build` proved it for this literal |
| the condition of a type | true for each value: `E4018`; never true: `E4004`; else `E4003` | nothing | a check for each `Port(n)`, unless the interval verifier proved the condition for all values |
| the condition of a type at `Port(n)` | always broken: `E4006`; else nothing | proved: `E4005`; can be broken: `E4007`; else `E4003` | the check of the line above, unless `liyana build` proved the condition there |
| `invariant` of a loop | proved when the loop starts and after each pass: `E4005`; always false at one of them: `E4012`; else `E4003` | proved: `E4005`; can be broken: `E4012`; else `E4003` | a check each time before the condition, unless `liyana build` proved the clause |
| `decreases` | proved: `E4005`; never gets smaller: `E4013`; else `E4003` | proved: `E4005`; can be broken: `E4013`; else `E4003` | a check at each pass, or at each call that leads back, unless `liyana build` proved it |

Only the interval verifier and the proofs about loops, recursion and values with a condition remove a check, and they run in each `liyana build`. A proof by the solver never does, for these reasons:

- `liyana build` works without `z3`, and the same source must give the same program everywhere.
- A proof about one call says nothing about the other callers. The check in the function is for all of them, also for calls through a function value.
- The solver follows much more of the language than the other two. If it is wrong about a rule, the program still stops at the broken clause.

So a clause of a `total` function needs a proof without the solver: a check that stays can panic (`E2015`), and a measure that is not proved is `E2014`. A `total` function can also call a function with a `requires` clause, or make a struct with an `invariant` or a value of a type with a condition, when the compiler proves the clause at this place. The called function still checks its clause, and the check cannot fail there.

## The places that can stop a program

A program stops when an operation overflows, an index is out of its list, a clause is broken or the code calls `panic`. `liyana check --show-checks` lists the places in the functions of a package where this can happen, and what the compiler does not know there:

```text
$ liyana check examples/verify/show_checks.liy --show-checks
show_checks.liy:17:5: index (element): `values[index]` in verify.show_checks::pick
    not proved: index >= 0
           and: index < values.len()
    known: index is any Int (a parameter); values.len() is from 0 to 72057594037927936
checks: 7 places, 5 proved (1 without a check), 1 needs more than 100 years, 1 open
  overflow  2 places, 1 proved (1 without a check), 1 needs more than 100 years, 0 open
  index     3 places, 2 proved, 1 open
  requires  2 places, 2 proved, 0 open
```

In a sum of calls that return `Int`, each addition has its own place.
For example, `f(x) + f(x) + f(x)` has two additions that can overflow. Use
`liyana check --show-checks=all --json` to see the answer for each one, including
those the compiler proved safe. The [trust report](#what-a-program-believes-without-a-proof)
uses the same answers.

To close an open place, make the missing condition true on each way to it: with an `if`, a `requires` clause, a type with a condition, or another operation such as `get` and `checked_add`. The condition of a `requires` clause has the names of the called function.

| Kind | A place |
|---|---|
| `overflow` | `+`, `-`, `*` and a negation with integers |
| `index` | an element, a slice, a character of a text, the key of a `Map`, and an assignment to an element |
| `division` | `/` and `%` with integers |
| `shift` | `<<`, `>>` and `>>>` |
| `requires` | a call of a function with `requires` clauses |
| `ensures` | an `ensures` clause |
| `invariant` | an `invariant` or `decreases` clause of a loop, a new or changed value with an `invariant`, and the condition of a type |
| `panic` | a call of `panic`, or of a function from another package with the effect `panic`, such as `assert` |

There are six answers:

- **proved**: this place cannot stop the program. `--show-checks=all` lists these places too. **Proved, without a check** says that the program does not test an overflow there ([which ones](#overflow-checks-that-a-build-leaves-out)).
- **proved, with the invariant of `Cursor`**: the same, when each `Cursor` that the function gets fulfills its `invariant`. The numbers at the end keep these places apart ([when it counts](#an-invariant-of-a-value-from-other-code)).
- **never reached**: no way through the function leads to the place. It counts as proved.
- **needs more than 100 years**: a counter such as `found += 1`. It can overflow, but not in the life of the program. The compiler says this for a local name with 64 bits or more that starts with a constant and that each pass of a loop changes by 1. A pass cannot be faster than a nanosecond, except when the optimizer replaces a loop without other work by its result. So this is no proof. It does not hold for a field, or for a name that a closure or a `&mut` can change, because the compiler does not see all changes of it.
- **accepted**: the compiler has no proof, and the function has a [`#[may_panic(..)]`](#a-package-that-cannot-stop-by-mistake) with a reason for this kind. The list shows the reason.
- **open**: the compiler has no proof. The place can be right.

What the list does not have:

- The functions of `std` and of dependencies, and the functions for `liyana test`. The last lines say how many test functions there are.
- What happens inside a function of `std` that does not have the effect `panic`. For example, `string.repeat` stops when the length of its result is too large for an `Int`. The list has only the `requires` clauses of such a function.
- What stops a program without a check of the compiler: no more memory, a stack that is too small, or C code.

The proofs are those of the section [above](#proofs-about-loops-and-recursion), and the list also uses [the length of lists and texts](#what-the-list-knows-about-lengths) and [more limits of loops and results](#what-the-list-knows-about-loops-and-results). They need no `z3` and have no time limit, so the list is the same on each computer. An open place is no error, and the exit code is 0, except in a [package with `panic = "deny"`](#a-package-that-cannot-stop-by-mistake). The command changes nothing in the program. Most checks stay in the program also when their place is proved. The exceptions are [clauses](#what-is-proved-and-what-stays-a-check) and overflow checks.

### Overflow checks that a build leaves out

A build uses the proofs of the list for one kind of place: `+`, `-`, `+=` and `-=` with integers of at most 64 bits. When such a step is proved, the program has no check there. This is so in each build, also without `--release`, and the list says which steps it is:

```liyana
import std.vec;

fn count_below(values: Vec[Int], limit: Int) -> Int {
    let mut found = 0;
    let mut i = 0;
    while i < values.len() {
        if values[i] < limit {
            found += 1; // no check: `found` is at most `i`
        };
        i += 1; // no check: `i` is less than the length
    };
    found
}
```

A proof counts only when each fact in it comes from the compiler, or from something that the program tests before the step. So the check stays, and the list says only "proved", when the proof needs one of these:

- the `ensures` clause of a C function, or of a function of the runtime of `std`, such as `string.index_of`;
- the [`invariant` of a value from other code](#an-invariant-of-a-value-from-other-code).

An overflow that needs more than 100 years has no proof, so its check stays too. All other kinds keep their checks. For an index this is a decision after a measurement: without the proved index checks, the programs of `make program-speed` need about 3 % more cycles, because LLVM then arranges some loops in a worse way.

`LIYANA_CHECK_PROOFS=1 liyana run` keeps all these checks, and stops the program with a message of its own when a proof is wrong. `make proofs-check` runs the examples and random programs this way.

`--json` gives the same as an object, see [the CLI contract](../cli-contract.md#diagnostics-output-modes).

Example: `examples/verify/show_checks.liy`.

### What the list knows about lengths

For the list, the compiler also follows the length of each `Vec`, `String` and `Bytes`. So an index in `for i in 0..v.len()` has a proof:

```liyana
import std.io;
import std.vec;

fn largest(values: Vec[Int]) -> Int {
    let mut found = 0;
    for i in 0..values.len() {
        if values[i] > found {
            found = values[i];
        };
    };
    found
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(largest([3, 8, 5]));
    0
}
```

- It knows what the functions of `std` do with a length. `vec.push(v, x)` has one element more than `v`, and `string.trim(s)` is not longer than `s`. When the result depends on an argument, the compiler looks at the argument: `vec.remove_at(v, i)` has one element less only when `i` is an index of `v`. It reads this in the `ensures` clauses of `std`, and `liyana doc` shows them at each function.
- An `ensures` clause of your own function tells the same to its callers. `ensures vec.vec_len(result) == vec.vec_len(v) + 1` says what the length is, and `ensures match result { Some(i) => i >= 0 && i < v.len(), None => true }` says something about one variant.
- It knows what is in a value of an enum. The index in `Some(i)` of `vec.index_of(v, x)` is an index of `v`, and when `vec.get(v, 3)` is `Some`, the list has at least four elements. This also works for `Some`, `Ok` and own enums that the function itself makes.
- After a check that did not stop the program, its condition is true. After `v[i]`, `i` is an index of `v`, and after a call, the `requires` clauses of the function were true.
- No list and no text has more than 2^56 elements, because no computer has the memory for them. So `v.len() + 1` and `i + 1` for an index `i` cannot overflow. This does not hold for elements that need no memory, such as those of a `Vec[()]`, and for a `Vec[T]` when `T` can be any type.
- A change of the list ends what the compiler knows about it. This includes a change by a method with `&mut self`, by a function with a `RefMut`, and by a closure. The old list that another name has does not change, so the facts about it stay.

The length of a text counts bytes, but `s[i]` counts characters. So the index in this loop has no proof, and it does stop the program for a text such as `"\u{e9}"`:

```liyana
import std.io;
import std.string;

fn last(s: String) -> String {
    let mut found = "";
    for i in 0..s.len() {
        found = s[i];
    };
    found
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(last("abc"));
    0
}
```

Use `string.char_count(s)` as the end of the loop. Then `s[i]` and `string.char_at(s, i)` have a proof, as long as nothing changes `s` between. For all characters in their order, `for c in char.chars(s)` (`std.char`) is faster, because `s[i]` counts from the start of the text each time. For the bytes, use `bytes.from_string(s)[i]`.

A normal `liyana check` does not follow the lengths, because this needs more time. `liyana build` follows them only for [steps of integers](#overflow-checks-that-a-build-leaves-out).

Example: `examples/verify/known_lengths.liy`.

### What the list knows about loops and results

After the first pass, a name that a loop changes can have many values. For the list, the compiler looks for limits that are true before the loop and stay true in each pass. So this search has a proof for each place, without an `invariant` clause:

```liyana
import std.io;
import std.vec;

fn first_not_below(sorted: Vec[Int], x: Int) -> Int {
    let mut low = 0;
    let mut high = sorted.len();
    while low < high {
        let middle = low + (high - low) / 2;
        if sorted[middle] < x {
            low = middle + 1;
        } else {
            high = middle;
        };
    };
    low
}

fn main() -> Int effects { io } capabilities { io } {
    print_int(first_not_below([1, 3, 5, 7], 4));
    0
}
```

- It compares a changed name with a number, with a name that the loop does not change, with the length of a list, and with another changed name. A list that gets one more element in each pass has the length of the counter. This also works for a field such as `reader.at`, and `v[i] = x` does not change the length of `v`.
- A limit with a product or with a factor, such as `at <= 2 * i`, needs an `invariant` clause.
- When a function has very many ways, the compiler puts them together and keeps what is true on each of them.
- `ensures !result || at < v.len()` says something about a `Bool` result, and the caller knows it where the result is `true`. `ensures match result { Some(n) => n >= 0, None => true }` says something about the value inside, and the caller knows it in the arm for `Some`.
- The results of operators have limits: `n % 8` is from -7 to 7, `n & 7` is from 0 to 7, also for a negative `n`, and `a | b` is not below `a` when both are 0 or more. A product of two values with limits has limits too.
- `a.saturating_sub(b)` is not above `a` when `b` is 0 or more, and it is `a - b` where that cannot be too large or too small. `saturating_add` has the same limits in the other direction.
- The `invariant` of a struct is true for a value that the function itself made or changed, because the program checked it there. For a value from other code, see the [next section](#an-invariant-of-a-value-from-other-code).

The work for one function has a limit here too. It counts steps and is 15 times as high as in a normal check, so a normal check does not need more time.

Example: `examples/verify/known_limits.liy`.

### An invariant of a value from other code

An argument, an element of a list or the result of a call can be a struct with an `invariant` that this function did not check. The list counts on the invariant then, and says so:

```liyana
import std.vec;

struct Cursor {
    items: Vec[Int],
    at: Int,
} invariant 0 <= at && at < items.len()

fn current(cursor: Cursor) -> Int {
    cursor.items[cursor.at]
}

fn main() -> Int { current(Cursor { items: [7], at: 0 }) }
```

```text
main.liy:9:5: index (element) proved, with the invariant of `Cursor`: `cursor.items[cursor.at]` in current
```

The program checks an invariant after each change, and a panic stops the code when it is false. So other code does not see a broken struct, with two exceptions. The list does not count on the invariant there, and the place is open:

- **A `drop` method.** The panic runs it, and it can read the broken struct, or give it to other code with a lock or a channel. So the list does not count on the invariant of a struct that can be in the value of a `drop` method of the program. A type parameter, a function and a `dyn` value can have each struct in them.
- **`clear_panic` and `clear_rwlock_panic`.** They open a lock again after a panic, and its value can be broken. The list counts on no such invariant in a program that uses one of them.

**A package that you check alone** does not see the programs that use it. Such a program can have a `drop` method or a `clear_panic` of its own, and then the places with "with the invariant of" have no proof there. To get a proof for each program, compare the values in the function, or write a `requires` clause.

## A package that cannot stop by mistake

A package can ask for a proof at each of its [places that can stop a program](#the-places-that-can-stop-a-program). It says so in `liyana.toml`:

```toml
[package]
name = "shop"

[checks]
panic = "deny"
```

Then an open place in the package is the error `E4021` of `liyana check`, `liyana build` and `liyana run`, and the editor shows it:

```text
error[E4021]: `a + b` can overflow, and this stops the program
  --> src/main.liy:4:39
      = not proved: a + b >= -9223372036854775808; a + b <= 9223372036854775807
      help: the compiler knows: a is any Int (a parameter); b is any Int (a parameter)
```

`panic = "warn"` gives a warning for each place and the number of all places (`E4024`). It is for a package on its way to `"deny"`. Without the key nothing changes, and `liyana init` does not write it.

There are three ways to close a place. Try them in this order:

1. **Limit the value where it comes in**, with a `requires` clause, or with a type such as `type Count = Int where 0 <= self && self <= 1_000_000`. Then the caller has the proof to give, and in a strict package each call needs one.
2. **Return an error.** `a.checked_add(b)`, `a.checked_div(b)`, `v.get(i)` and `m.get(key)` are `None` when there is no result.
3. **Accept the place**, when it is right for a reason that the compiler does not see:

```liyana
import std.io;
import std.vec;

#[may_panic(index, reason = "a square is 0 or more, and % 4 keeps it below 4")]
fn season(day: Int) -> String {
    let small = day % 100;
    let names = ["spring", "summer", "autumn", "winter"];
    names[small * small % 4]
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(season(3));
    0
}
```

- `#[may_panic(..)]` stands before a function or method with a body. It accepts all places of one kind in this function, and not those in the functions that it calls. For two kinds, write it twice.
- The kinds are those of the [table](#the-places-that-can-stop-a-program): `overflow`, `index`, `division`, `shift`, `requires`, `ensures` and `invariant`. Without a kind or without a reason, it is `E4022`.
- One that accepts nothing gets the warning `E4023`.
- `liyana check --show-checks` lists the accepted places with their reasons, and `liyana diff --semantic` shows a new one (`accepted_places_changed`).

What is allowed without an attribute:

- **A call of `panic`.** The code shows it, so it is no mistake. The list has it. The same is true for a call of a function from `std` or from another package that has the effect `panic`, such as `assert`.
- **A counter** that needs more than 100 years to overflow.
- **An `ensures` clause of a C function.** Nothing can prove what C code returns. The program checks the clause after each call.
- **The functions for `liyana test`**, and the files outside of `src`, such as tests and examples.

A proof that [counts on the invariant of a struct](#an-invariant-of-a-value-from-other-code) is enough in a package with a `main` function: the compiler sees the whole program. This holds for this program only, and `--show-checks` says so. In a package without `main`, and for `liyana build --artifact lib` or `obj`, such a place is an error, because other code can leave a broken struct. Compare the values in the function, or write a `requires` clause.

**Each package has a setting of its own.** Your setting says nothing about a dependency, and the setting of a dependency gives no errors in your program. `--show-checks` names the dependencies that are not strict:

```text
  shop has `panic = "deny"`
  packages without `panic = "deny"`: prices
```

A strict package with a `main` function can also be a dependency. Its own check looks at its own program only, and there a proof can count on an invariant. Your program can break this invariant, with a `drop` method that gets the struct or with `clear_panic`. So `--show-checks` looks at these packages again, as parts of your program, and names those with a place that has no proof there:

```text
  packages with a proof that this program can break: cursors
```

This is no error in your program. To close such a place, change the package: compare the values in the function, or write a `requires` clause. A package without `main` never has this problem.

The list also says how many calls of `panic`, `assert` and the like there are. They are no mistakes, but the program can stop there.

The program does not change: each check stays, also at a place with a proof. The answers need no `z3` and are the same on each computer. A new version of the compiler can prove more. The proofs need time, so a check of a strict package takes longer.

`liyana suggest-contracts` and `liyana check --show-checks` work with open places too, and help to close them.

Example: `examples/verify/strict_package/`.

## A function that never panics

`#[no_panic]` before a function or method with a body is a promise: no panic leaves a call of it. The compiler checks this for the function and for everything that it calls, also in other packages, in `std` and in the C code of the runtime. It needs no setting in `liyana.toml`.

The promise is for arguments that keep the function's own `requires` clause. **A call with a wrong argument still stops the program.** Only a caller that also has `#[no_panic]` has to prove the clause. The function's own `ensures` clause is different: when the compiler does not prove it, the promise is broken.

```liyana
import std.vec;

fn mean(sum: Int, count: Int) -> Int requires count > 0 {
    sum / count
}

#[no_panic]
fn mean_of(values: Vec[Int]) -> Option[Int] {
    let mut sum = 0;
    for value in values { sum = sum.saturating_add(value); };
    if values.len() > 0 { Some(mean(sum, values.len())) } else { None }
}

fn main() -> Int { mean_of([20, 64]).unwrap_or(0) }
```

The comparison with 0 proves the clause of `mean`. Without it, the promise is broken, also when another function has the call. The first span is the place in the function, and the next ones are the calls that lead to the panic:

```text
error[E1390]: `report` is marked `#[no_panic]`, and it can panic
  --> main.liy:20:5
      = this can run `mean_of`
  --> main.liy:14:5
      = the call `mean(sum, values.len())` can break a `requires` clause, and this stops the program
  --> main.liy:18:1
      = this is the promise
      help: not proved: count > 0
      help: the compiler knows: count is from 0 to 72057594037927936
```

| In a `#[no_panic]` function | |
|---|---|
| A [place that can stop a program](#the-places-that-can-stop-a-program) with a proof | allowed |
| Such a place without a proof, also in a function that it calls | `E1390` |
| A call of `panic`, and of functions such as `assert` that call it | `E1390` |
| Its own `requires` clause | allowed |
| Its own `ensures` clause without a proof | `E1390` |
| The `requires` clause of an `async fn`, also its own: it is a check when the call runs, and no call can have a proof for it | `E1390` |
| A call that can break the `requires` clause of the called function | `E1390` |
| A function with a `requires` clause as a value: nothing proves the clause where the value is called | `E1390` |
| A panic inside of `panic.catch`, or in a task that it starts: `join` and the other functions that wait return an error value | allowed |
| A panic in the function that `try_scoped` gets, or in the start function of a `ThreadLocal`, which `tl_get` runs: both run in the thread of the caller | `E1390` |
| A `drop` method that runs there and can panic | `E1390` |
| A C function, or a function value that code outside of the program can make | `E1385`, not proven |

- **What does not count.** The end of the memory and of the stack ends the program, and no analysis of the source knows when. The same is true for a text that is too long for any computer. A [counter](#the-places-that-can-stop-a-program) that needs more than 100 years to overflow does not count either. A function that never returns keeps the promise.
- **An accepted place counts.** `#[may_panic(..)]` says that somebody takes the responsibility for a place. It is no proof, so the place breaks the promise.
- **Checks stay.** The program does not change: a function with the attribute has the same checks as one without it.
- **Generic functions, traits and closures** follow the rules of [`#[no_alloc]`](./memory.md#no_alloc): each type that the program uses counts, a call through a trait bound or a `dyn` value counts what the methods of the program can do, and a closure counts where it is called. When nothing uses a generic function, there is the warning `E1385`.
- **A panic in a `drop` method.** The end of a value during a panic runs its `drop` method. A second panic there ends the program, and `panic.catch` does not stop it. So when a `drop` method of the program can panic, a panic inside of `panic.catch` and in a task counts too. The help names the method.
- **What an earlier panic left.** A proof can [count on the invariant of a struct](#an-invariant-of-a-value-from-other-code) in a program with a `main` function. The answer is for this program then. In a package without `main`, and in a build of a library, such a proof is not enough. A `Box`, a closure and a `dyn` value can be empty after a panic. This counts where a `drop` method can get such a value, or where the code uses `clear_panic` or `clear_rwlock_panic`, also in a package that is checked alone.

Each program checks the promise of a dependency again, with all of its code. When a `drop` method or a `clear_panic` of your program breaks it, the error names the function of the dependency.

`#[no_panic]` and `panic = "deny"` answer two questions. The setting is about each place in your own package, and allows a call of `panic`. The attribute is about one function with everything below it, and allows no panic at all. A strict package has more proofs, so it is easier to write such functions there.

The compiler makes the code of the whole program with all checks for this answer, and only when a function has the attribute. Then a check of a large program takes a few seconds longer. `liyana diff --semantic` reports a promise that is gone as a breaking change. On anything else than a function with a body, with arguments or twice, the attribute is `E1386`.

Examples: [`no_panic.liy`](../../examples/verify/no_panic.liy) and [`no_panic_invalid.liy`](../../examples/verify/no_panic_invalid.liy).

## What a program believes without a proof

`liyana check --trust` is for a person or an agent that reviews a program. It names the parts that the compiler only believes:

```text
$ liyana check examples/verify/trust_report.liy --trust
trust: trust_report.liy
C functions: 2
  trust_report.liy:14: extern "C" fn labs(value: Int) -> Int
    requires value > -9_223_372_036_854_775_808
    ensures result >= 0
    call at trust_report.liy:28:9: `labs(from - to)` in verify.trust_report::distance
    value at trust_report.liy:46:9: `labs` in verify.trust_report::main
  trust_report.liy:19: extern "C" fn toupper(letter: Int32) -> Int32
    no clause: nothing checks its calls
    call at trust_report.liy:23:5: `toupper(letter)` in verify.trust_report::upper
unsafe functions: 1
  trust_report.liy:22: unsafe fn upper(letter: Int32) -> Int32
    call at trust_report.liy:53:9: `upper(97)` in verify.trust_report::main
unsafe blocks: 3
  trust_report.liy:27:5: in verify.trust_report::distance, uses labs
  trust_report.liy:45:16: in verify.trust_report::main, uses labs
  trust_report.liy:52:17: in verify.trust_report::main, uses upper
accepted places: 1
  trust_report.liy:35:5: overflow: `points + more` in verify.trust_report::add_points
    reason: the points of one game are small
    not proved: points + more >= -9223372036854775808
    not proved: points + more <= 9223372036854775807
checks at run time without a proof: 4
  trust_report.liy:16:13: ensures: `result >= 0` in verify.trust_report::labs
    not proved: result >= 0
  trust_report.liy:28:9: requires: `labs(from - to)` in verify.trust_report::distance
    not proved: value > -9223372036854775808
  trust_report.liy:40:5: index (element): `values[index]` in verify.trust_report::pick
    not proved: index >= 0
    not proved: index < values.len()
  trust_report.liy:46:9: requires (function value): `labs` in verify.trust_report::main
    not proved: value > -9223372036854775808
  std: 308 places, 209 proved, 2 proved with an invariant (93 without a check), 97 open
    overflow  170 places, 120 proved, 1 proved with an invariant (93 without a check), 49 open
    index     66 places, 26 proved, 40 open
    division  38 places, 37 proved, 1 open
    shift     4 places, 2 proved, 2 open
    requires  25 places, 23 proved, 2 open
    ensures   1 place, 0 proved, 1 open
    invariant 2 places, 1 proved, 1 proved with an invariant, 0 open
    panic     2 places, 0 proved, 2 open
packages without `panic = "deny"`: 0
functions of the runtime that the program reaches: 4
  std.io: 1
  std.vec: 3
what no report can show: docs/reference/contracts.md#what-the-trust-report-cannot-show
```

- **C functions.** Each `extern` declaration with its signature, its effects, its clauses and each use. The compiler believes the types and the effects. The program checks the clauses at each call.
- **A use** is a `call`, or a `value` where the C function becomes a value. The report does not have the calls of such a value.
- **`unsafe` functions and blocks**, with the functions that a block uses.
- **Accepted places**: those with a [`#[may_panic(..)]`](#a-package-that-cannot-stop-by-mistake), with the reason.
- **Checks at run time without a proof.** The answers are those of [`--show-checks`](#the-places-that-can-stop-a-program). A counter that needs more than 100 years to overflow is in this list too, because this is no proof. In a package without `main`, the list also has the places whose proof [counts on an invariant](#an-invariant-of-a-value-from-other-code).
- **Packages without `panic = "deny"`**, other than your own.
- **Functions of the runtime** that the program reaches, as a number for each module of `std`. Their code is a part of the compiler or written in C. The language itself needs a part of the runtime too, for example for memory, and to join texts. This part is not in the numbers.

**Which code is in the report.** A package can have several entry files, and each one has a report of its own. It has the code of the program: the entry file and each module that it imports, directly or through another module, also from other packages. When a package has a module that nothing imports, its C functions are not in the report, because the program does not have them. A C function without a use is in the report when its module is imported. The report leaves out the functions for `liyana test` and says how many there are.

**Other packages.** The text lists their C functions, their `unsafe` code and their accepted places, and only counts their other places for each kind. `--json` lists each of these places too. For `std` there are only numbers, in both forms, for all functions of the imported modules.

**A package without `main`.** Its generic functions have no code before a program uses them. So the numbers of functions of the runtime do not have what these functions reach, and the report names them.

An entry is no error, and the exit code is 0. To refuse open places, use [`panic = "deny"`](#a-package-that-cannot-stop-by-mistake). The report is the same on each computer and has no path of it.

Example: `examples/verify/trust_report.liy`. For tools: [the schema](../agent-tooling/schemas/trust-report.schema.json).

### What the trust report cannot show

- **A wrong contract.** The compiler proves what a clause says, not what its author wanted.
- **No memory left, and no stack left.** Deep recursion can end a program.
- **A program that does not end**, or tasks that wait for each other. Only a `total fn` has a proof that it ends.
- **A wrong result without a panic**, for example after `saturating_add`.
- **Errors in C code**: in the C functions that the program calls, in the runtime and in libraries such as OpenSSL. A declaration can also have a wrong type or miss an effect.
- **The libraries and the C files of `[native]` in `liyana.toml`.** The report has only the declarations in the program, not what is linked to it.
- **Errors in the compiler, in its proofs, in LLVM and in `clang`.**
- **The world outside**: a lost connection, a full disk, a signal.

## Clauses that say nothing

A clause is a promise only when some value would break it. `liyana check` warns about one that is true for each value (`E4018`):

```liyana
fn half(n: Int) -> Int ensures result >= 0 || result < 0 { n / 2 }

fn main() -> Int { half(0) }
```

```text
warning[E4018]: ensures contract for 'half' is true for each result, so it says nothing
```

- For `ensures`, `result` can be each value of its type here, not only one that the body returns. So `ensures result >= 1` with the body `{ n + 1 }` is a proof (`E4005`) when `requires n >= 0` stands there: another body could break it.
- An `ensures` clause that only repeats what `requires` says is one too: `requires n > 3 ensures n > 1`.
- The limits of the type count: `requires n >= 0` says nothing about a `UInt8`, and `requires port >= 1` nothing about a `Port` with this condition.
- `requires true` in an `impl` has a meaning when the trait method requires something: the `impl` asks for nothing. So there is no warning.
- The clause of a trait gets the warning at the trait. An `impl` where such a clause happens to be always true has none.
- The program does not change: such a clause has no check at run time, as before.

[Tests](../std-api/testing.md#tests-that-check-nothing) that check nothing have warnings too (`E4019`, `E4020`). Example: `examples/verify/says_nothing.liy`.

## Diagnostic mapping

- `E1385`: a promise such as `#[no_panic]` is not proven, because the compiler does not know the code at a place
- `E1390`: a function marked `#[no_panic]` can panic
- `E2002`: a contract with an effect, or one that changes a value
- `E4001`: statically false `requires`, or several `requires` clauses that are never true together
- `E4002`: statically false `ensures`, or a call that returns a value which breaks it
- `E4003`: residual runtime obligation (note)
- `E4004`: statically false struct invariant, or condition of a refinement type
- `E4005`: statically discharged obligation, or an operation that only `z3` proves (note)
- `E4006`: a call that always breaks a `requires` clause
- `E4007`: a call that can break a `requires` clause, with an example (`--solver`)
- `E4008`: an `ensures` clause or an invariant that can be false, with an example (`--solver`)
- `E4009`: `--solver` without `z3` 5.5.0
- `E4010`: `old` at a wrong place, or of a value that it cannot keep
- `E4011`: a wrong `decreases` clause, a missing one in a circle of calls, or a clause at a loop that has none; a warning for a `decreases` clause without use
- `E4012`: an `invariant` of a loop that is not `Bool`, that is always false when the loop starts or after a pass, or that can be false, with an example (`--solver`)
- `E4013`: a measure that never gets smaller, or that can stay the same or be negative, with an example (`--solver`)
- `E4014`: a condition of `forall` or `exists` that is not `Bool`, or that a jump leaves
- `E4015`: an `impl` that requires more than its trait
- `E4016`: an `impl` that perhaps requires more than its trait (note)
- `E4017`: a `requires` clause on `drop` of the trait `Drop`
- `E4018`: a clause that no value breaks, so it says nothing (warning)
- `E4019`: a test that checks nothing (warning)
- `E4020`: an assertion that is always true (warning)
- `E4021`: a place that can stop the program, in a package with `panic = "deny"` (with `"warn"`, a warning)
- `E4022`: a `#[may_panic(..)]` without a kind or a reason, or at a wrong place
- `E4023`: a `#[may_panic(..)]` that accepts nothing (warning)
- `E4024`: the number of open places, with `panic = "warn"` (warning)
- `E4029`: an operation that stops the program, with an example (note, `--solver`)
