# ADR 0002: Ownership with inferred borrowing and reported sharing

*For contributors to the compiler.*

- Status: accepted (2026-12-23), with the three [decisions](#decisions-for-the-user) as recommended. Implemented so far: the ownership summaries (plan 3.6) and one owner for types with a `drop` method (3.7), and the rules for threads (4.9).
- Date: 2026-12-22
- Applies to: the Rust reference compiler (`src/`), the C runtime (`src/codegen/runtime/`), `std/`. The self-host compiler is frozen and out of scope.
- Builds on: [ADR 0001](0001-memory-model.md), MEM-T2 ([#470]), MEM-T3 ([#471])
- Changes: rules 4, 5 and 6 of ADR 0001 and its concurrency section. See [What this record supersedes](#what-this-record-supersedes).
- Implementation plan: [ownership-implementation-plan.md](../prod-readiness/ownership-implementation-plan.md)

## Summary

Every value has exactly one owner. The compiler works out, from function bodies, who borrows a value and who takes it over. Programs carry no lifetimes and no ownership annotations.

When a program needs a second owner of ordinary data (`String`, `Bytes`, `Vec` and what contains them), the compiler adds one for O(1) cost and can report where and why. When it needs a second owner of something that must have only one (a resource handle, a future, a value with a `drop` method), that is a compile error.

Reference counts stay as the mechanism for that second owner only. They stop being the price of every call and every loop.

## Context

ADR 0001 chose hybrid reference counting. MEM-T2 implemented it, and memory is now freed. MEM-T3 adds two things: single ownership, with inferred parameter modes, for values that hold a resource handle; and last-use transfer for the other values.

Two facts lead to this record.

**Counting every copy is expensive in common code.** MEM-T2 measured `--release` programs before and after freeing was added:

| Program | Before MEM-T2 | After MEM-T2 |
|---|---|---|
| `for x in v` over 3,000 items, 10,000 times | 0.18 s | 0.84 s |
| pass a string through a small function, 50,000,000 times | 0.04 s | 0.47 s |
| `vec.push`, 30,000,000 times | 0.01 s | 0.26 s |

**Last-use transfer does not remove all of it.** Under ADR 0001 a function owns its parameters. So a call that is not the last use of its argument must add a reference, and the callee must remove it. A small check of the object code from a MEM-T3 work-in-progress build confirmed this (`aic build --artifact obj --release`):

- A `while` loop that calls `peek(s)`, where `peek` only reads the length, does one `aic_rt_retain` and one `aic_rt_release` for each turn.
- `for x in v { t += peek(x) }` adds a reference to `v` for the loop, calls `aic_rt_vec_take_at` for each item, and releases each item.

Neither function keeps anything. No count is needed. The missing information is that the callee and the loop only *borrow*.

## Evidence: how existing code uses values

### Method

The survey read the resolved IR (`aic ir`) of the repository. It put the operations of each function in evaluation order and computed which values are read later. A *kept site* is a place where something keeps a value that is not plain data: an argument, a `let`, a field, a capture, a pattern binding. A *reuse site* is a kept site whose value, or a part of it, is read again later. A reuse site needs a second owner.

The survey counted reuse sites at three levels:

- **L0**: Rust's rules with today's signatures. Every parameter that is not a reference takes its argument over.
- **L1**: L0, but a parameter borrows when the function body only reads it.
- **L2**: L1, and `let` aliases, pattern bindings, `for` items and closures that do not escape also borrow; a call takes its arguments after all operands are evaluated.

Scope: 386 files in `examples/`, of which 327 pass `aic check` and were analyzed (928 functions; nearly all the others fail on purpose), and the 40 modules of `std/` (1,588 functions, including intrinsics). Together they have 42,679 lines.

Checks of the method: all 18 functions of a hand-checked probe gave the expected result, and 20 of 20 randomly chosen L0 sites were real reuses.

Limits: contracts (`requires`, `ensures`) were not analyzed. The survey counts places in the source, not executions. The compiler was a MEM-T3 work-in-progress build. The code was written for value semantics, so it shows the cost of a change to existing programs and not how people would write new ones.

### Result

Reuse sites, with the functions and files that contain them:

| Level | `examples/`: sites / functions / files | `std/`: sites / functions / files | Total sites |
|---|---|---|---|
| L0, Rust rules | 281 / 91 / 65 | 249 / 93 / 21 | 530 |
| L1, borrowed parameters inferred | 35 / 14 / 12 | 53 / 23 / 9 | 88 |
| L2, locals, patterns, loops and closures borrow too | 20 / 11 / 10 | 34 / 19 / 9 | 54 |

- Rust's rules would stop 65 of 327 working examples (20%) and 21 of 40 `std` modules from compiling.
- Inference removes 90% of the reuse sites (530 to 54). Most of the gain comes from borrowed parameters: 275 of the 281 sites in the examples are arguments.
- 78% of the parameters that hold data (621 of 795, generic parameters left out) are only read by the function.
- The 54 sites that stay are real second owners. Examples: `vec.push(base, 100)` and then `vec.push(base, 200)`; a fallback value used in two results; a value put in a tuple and then used again.
- In addition, code copies an element out of a container and keeps it at 77 sites with L0 and at 56 sites with L2. Rust needs `.clone()` there.
- Values that must have one owner are rarely reused. At L2 the survey found two sites in the examples and none in `std`. The finer analysis of MEM-T3 accepts both.
- Two examples have a `Drop` impl. `std` has none.

## Options considered

### (a) Rust's rules: explicit borrows, explicit clones

- For: no hidden cost; well known.
- Against: 530 edits for reuse and 77 for element copies, in 86 files, plus lifetimes or a ban on stored references. AICore has no `clone` before [#481]. Most of the errors would not find a mistake: in AICore, two copies of a `Vec` are independent values, so the reuse is correct and the only question is its cost.

### (b) Inferred borrows, and an error for each second owner

The same inference as the recommended model. A second owner of data needs an explicit copy, as in Hylo, where [copies are explicit by default][hylo], and for Swift's [`borrowing` and `consuming` parameters][se0377], which need `copy x`.

- For: every cost is visible in the source.
- Against: 54 reuse sites and 56 element copies stop compiling. The fix is always the same mechanical edit, `x` to `copy x`, which changes no result. An error whose only correct answer is known to the compiler is noise, for people and for agents. The visibility is worth having, and a report gives it.

### (c) Inferred borrows, and automatic, reported shares (recommended)

- For: no program that uses only data changes its meaning or stops compiling. The cost of a second owner is O(1) and appears only where one is needed. The information is available on demand. Misuse of handles is still an error.
- Against: the cost is not visible in the source text alone. The runtime keeps the block header and the uniqueness test.

This is the default of [Lobster][lobster]: one owner for each allocation, everything else borrows, and the compiler adds a count where an owner is needed but only a borrow is available. Lobster's author reports that about 95% of the reference count operations disappear. Our static figure of 90% is close to that, but it counts places and not executions.

### (d) Keep ADR 0001 with last-use transfer

- For: MEM-T3 implements it.
- Against: the 530 places where a value is kept and read again keep a count, also when the callee only reads. That includes calls in hot loops, as the object code shows. Two sets of rules stay in the compiler: inferred borrow modes for handles, and callee-owned parameters for everything else.

### (e) Regions or arenas

- For: freeing a group of values at once is very fast.
- Against as a basis: region inference can keep values alive for longer than expected, and explicit arenas add a concept to every signature that allocates. Neither answers who closes a handle. An arena type can be added later as a library or an optimization.

## Decision

AICore uses option (c). The next section is the contract.

## Semantics

### Terms

- **Own**: be responsible for releasing the value. Each value has one owner: a local, a field or element of a value that has an owner, a temporary, or a runtime object such as a channel.
- **Borrow**: read a value that something else owns. A borrow has no run-time cost.
- **Take**: become the owner. The previous owner has nothing left to release. A take is a move.
- **Share**: add a second owner of the same data. It costs one count for each heap block that the value points to directly.

### Value categories

| Category | Types | A second owner | Released |
|---|---|---|---|
| Plain | integers, floats, `Bool`, `Char`, `()`, and aggregates of only these | bitwise copy | nothing to release |
| Data | `String`, `Bytes`, `Vec[T]`, closures, `dyn` values, `Box[T]` ([#473]), and aggregates that contain them | the compiler shares it | after the last owner is done, at the latest at the end of its scope |
| Unique | resource handles, futures, types with a `Drop` impl, and every aggregate or container of them | compile error | exactly once, at the end of the owner's scope or by an explicit close |

The type decides the category. For a generic type it depends on the arguments: `Vec[Int]` is data, `Vec[FileHandle]` is unique.

`Sender`, `Receiver`, `Mutex[T]` and `RwLock[T]` are data since MEM-T16: a second owner shares the channel or lock, which counts its owners and closes with the last one. The same is true for `Task[T]`, `AtomicInt`, `AtomicBool` and `ThreadLocal[T]`; a task without an owner runs to its end and drops its result. Sockets, listeners, TLS streams, processes and routers are resource handles since MEM-T16 and unique, like files. Only `Scope` stays a plain id, as in MEM-T3: `scoped` ends the scope.

### Rules

1. **Copies are independent values.** Changing one never changes another. (Unchanged from ADR 0001.)
2. **For data, borrow, take and share are not visible.** They change speed and memory use, never a result. When the compiler cannot prove that a borrow or a take is safe, it shares. No use of data is an ownership error.
3. **For unique values, a take is visible.** Using the value, or a part of it that moved, afterwards is `E1277`. Taking a value out of something that keeps it is `E1327`.
4. **A parameter borrows unless the body keeps it.** The body keeps a parameter when, on some path, it or a part of it is
   - returned,
   - stored in a value that is kept: a field, an element, a payload, a variable declared outside,
   - captured by a closure that escapes,
   - passed to a parameter that takes it, or closed,
   - changed, when it is a unique value: through a `let mut` of it or of a part of it. The owner would keep the old parts, and its `drop` would run with them. If the function returns the value, the argument moves into the result instead, also when the caller drops the result.

   The compiler computes the modes of all functions together, starting from "borrow" and adding "take" until nothing changes. `&mut self` and `RefMut` parameters are exclusive borrows and never take.
5. **A caller gives a taking parameter its value at the last use, and a share otherwise.** For a unique value, "otherwise" is `E1277` at the later use.
6. **Takes happen after all operands are evaluated.** So `f(v, vec.vec_len(v))` can hand `v` over. If another argument of the same call borrows the same value or a part of it, the taken one is shared. For a unique value that is an error.
7. **A local alias of a part borrows while its source stays the same.** This covers `let name = user.name;`, pattern bindings and the items of a `for` loop. If the source changes, moves or ends while the alias is still used, or if something keeps the alias, the alias becomes an owner: it takes the part if nothing reads the source again, and shares it otherwise. For a unique part, a `let` always moves it.
8. **`let mut` owns.** So do variables that are assigned later. A unique value that something else keeps (an element of a `Vec`, a shared value, the value in a `dyn` value) cannot change through such a variable: that is `E1327`.
9. **A mutation is in place when the owner is the only one.** Otherwise it copies first. The append rule for a `Vec` with a shared buffer is unchanged.
10. **Nothing is taken while it is borrowed.** So a count of one, in the hands of an owner, means that nobody else can see the block. In-place mutation, reuse of a block and handing a block to another thread all rely on this.
11. **Data is released early, unique values at a fixed point.** A local that holds data and whose last use is a borrow is released right after that statement. A unique value is released at the end of its owner's scope, in reverse order of declaration, so that `drop` and close run at a place that the source shows.
12. **There are no cycles.** Data cannot be changed through another owner, so it cannot come to point at itself. No cycle collector is needed. There is one exception since MEM-T16: a lock or channel can hold a copy of itself, because its content changes through every copy. Such a cycle is never released. It is a leak, not a memory error, and `--check-leaks` reports it by type.

### By construct

**Calls.** Rules 4 to 6 apply. What the compiler knows about the callee decides the convention:

| Callee | Convention |
|---|---|
| A known function or method | its inferred modes |
| A method through a trait bound or `dyn` | the join over all implementations: a parameter takes if one of them takes |
| A closure or function value (`Fn`) | the type decides: a parameter borrows when no part of the result has storage, because then the result cannot hold it, and takes otherwise. A unique value, and one with a channel, a lock, a closure or a `dyn` value in it, always takes (since #621; before, every parameter took) |
| `async fn` | every parameter takes, because the frame outlives the call |
| A runtime intrinsic | a fixed table in the compiler |
| A C function | every parameter borrows |

A function whose own modes differ from the convention gets a small wrapper that releases what the function only borrowed.

**Tail calls.** A borrowed argument must live until the callee returns, which prevents a guaranteed tail call when the caller owns it. So a parameter also takes when a recursive tail call passes it a value that the caller owns. [Lean 4 uses the same rule][beans] (section 5.3). Passing a borrowed parameter on in a tail call needs nothing, because the owner is further out.

**Returns.** A result belongs to the caller. Returning a local moves it. A function never returns a borrow.

**Fields.** `x.f` reads without a count. If something keeps it, rule 7 applies. Taking one field leaves the others usable. Assigning a field releases the old value and takes the new one. `next.flags = vec.push(next.flags, spec)` takes the field and puts the result back, in place.

**`Vec` elements.** `v[i]` and `vec.get(v, i)` borrow the element. Keeping it shares the element (data) or is `E1327` (unique), because the `Vec` still holds it. `v[i] = x` takes `x` and releases the old element.

**`match`.** Bindings borrow from the scrutinee. If a binding is kept and nothing reads the scrutinee again, the payload is taken out and the rest is released.

**Loops.** `for x in v` over a `Vec` borrows `v` and reads the elements by index. If the body keeps the items and `v` is not used after the loop, the loop takes `v` and hands each item over. A value declared outside a loop and kept in its body is shared on every turn unless the body assigns it again: a take would leave nothing for the next turn.

**Closures.** A closure captures by value when it is created, as today. A closure that does not outlive the variables it captures borrows them, if nothing assigns them while the closure is used. Otherwise the closure takes each captured value at its last use, and shares it if it is used again. Capturing a unique value always moves it.

**Closures, `dyn` values and hidden unique parts.** The type of a closure or a `dyn` value does not say whether it contains a unique value. If it does, that value belongs to the block and is released with it. The compiler lets these values be borrowed freely, but it does not release them early, so that a `drop` inside runs no earlier than the scope of the last owner ends. MEM-T3 has the same exception.

**`async`.** The frame owns its parameters and locals. Dropping a frame before it completes releases what it owns at that moment. An alias that lives across `await` may borrow, because its source is in the same frame.

**Threads and channels.** A value has owners on one thread only.
- Sending a value takes it. Each block with a single owner is handed over without copying, and each block with other owners is copied. The program sees an independent value in both cases, as today.
- `Arc[T]` gives several threads read access to one value without copying it. The blocks inside are marked as shared between threads, and from then on their counts are atomic. [Lean 4][beans] (section 7.2) and [Koka][perceus] (section 2.7.2) do the same, so that single-threaded code keeps plain counts.
- `Mutex[T]` owns its value. A guard is an exclusive borrow of it.

**Foreign functions.** C borrows its arguments for the time of the call. Data that C returns is copied into a new owned value. Handles stay owned by AICore.

**`Drop`.** A type with a `Drop` impl is unique. `drop` runs once, when the owner's scope ends, and then the fields are released. Moving a field out of such a value is `E1327`. This replaces rule 6 of ADR 0001, where `drop` runs for the last of several copies.

**Panics.** On the way to a recovery boundary ([#474]) each frame releases what it owns, in reverse order. It does nothing for what it borrows, because the owner is a frame further out. The boundary takes what it captures, so code after a caught panic cannot see a value that is half changed. A guaranteed tail call has already handed over its frame, so nothing is left to release there.

### References

`Ref[T]` and `RefMut[T]` become real borrows in [#472]. They are *second-class*:

- They can be parameters and locals.
- They cannot be stored in a struct, enum, tuple or container, returned from a function, captured by a closure that escapes, held across `await`, or sent to another thread.
- While a `RefMut` to a place is used, no other access to an overlapping place is allowed. The end of a borrow is its last use, not the end of the scope.
- A value with one owner stays behind the reference. Only a statement that gives the place a new value can use the old one up: `*m = map.insert(*m, k, v)`.

So a reference can never outlive its referent, and the language never needs lifetime parameters. `RefMut[T]` is `inout` in [Hylo][hylo] and in Swift. The survey found essentially no use of `Ref` or `RefMut` in signatures in `examples/` and `std/`, so the restriction costs existing code almost nothing. Code that would store a reference stores the value: for data this is a share, O(1).

## Improvements over Rust's ownership

| Topic | Rust | This model |
|---|---|---|
| Borrowed parameters | `&T` at each signature and call | inferred; the caller writes `f(x)` |
| Lifetimes | needed when references are stored or returned | never; references are second-class |
| Second owner of data | error; the author adds `.clone()`, often a deep copy | O(1) share; reported on request |
| Sharing | choose `Rc`, `Arc` or `Cow` in the type | an ordinary value; only sharing between threads has a type |
| Change of a value that is also used elsewhere | clone first, or restructure | copied only when it really has another owner |
| Tail calls | not guaranteed in stable Rust | guaranteed for self-recursion; modes adapt |
| Handles and `Drop` types | affine types, use after move is an error | the same |

What Rust does better: a signature shows the mode, every cost is visible in the text, and references can be stored. The first is handled by tools (documentation, `aic context`, the API baseline show the inferred modes). The second is handled by the report below. The third is given up on purpose.

## Worked examples

The examples marked as today's behavior were run with a MEM-T3 build of `aic`. The others show the planned result and are marked as planned.

### Accepted: borrowed twice, then handed over

```liyana
import std.io;
import std.vec;

struct User { name: String, tags: Vec[String] }

fn label(u: User) -> String { f"{u.name} ({vec.vec_len(u.tags)})" }

fn tagged(u: User, tag: String) -> User {
    User { name: u.name, tags: vec.push(u.tags, tag) }
}

fn main() -> Int effects { io } capabilities { io } {
    let user = User { name: "Ada", tags: ["admin"] };
    println_str(label(user));
    println_str(label(user));
    let more = tagged(user, "dev");
    println_str(label(more));
    0
}
```

It prints `Ada (1)`, `Ada (1)`, `Ada (2)`, today and in the new model.

- `label` only reads `u`, so it borrows. The first two calls do no counting. Under ADR 0001 the first adds and removes two references, one for each heap field.
- `tagged` keeps both fields, so it takes `u`. The call is the last use of `user`, so nothing is counted, and `push` changes the vector in place if it has room.
- Under Rust's rules the second `label(user)` is an error, unless the author writes `&User`.

### Accepted: a real second owner

```liyana
import std.io;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let base = [1, 2];
    let a = vec.push(base, 3);
    let b = vec.push(base, 4);
    println_int(vec.vec_len(a) + vec.vec_len(b));
    0
}
```

It prints `6`. The first `push` shares `base`, because the second one needs it. The second takes it. The report (planned) says:

```text
main.aic:6:22: 'base' gets a second owner here: 'vec.push' keeps it, and it is read again at 7:22
    type Vec[Int], one count; the storage is copied if both owners change it
```

### Accepted: an accumulator in a tail call

```liyana
import std.io;
import std.vec;

fn count_down(acc: Vec[Int], n: Int) -> Vec[Int] {
    if n == 0 { acc } else { count_down(vec.push(acc, n), n - 1) }
}

fn main() -> Int effects { io } capabilities { io } {
    println_int(vec.vec_len(count_down([], 1000)));
    0
}
```

`acc` is returned, so it takes. Each call hands the vector over, `push` works in place, and the call stays a guaranteed tail call.

### Rejected today and in this model: use after a take

```text
import std.map;

fn main() -> Int {
    let m: Map[String, Int] = map.new_map();
    map.insert(m, "k", 1);
    map.close_map(m);
    map.size(m)
}
```

```text
error[E1277]: use of moved value 'm'
      = value moved here, into 'close_map'
      help: 'close_map' takes over 'm'; use the value before the call, use what the call returns, or assign a new value to 'm' first
```

`map.insert(m, "k", 1);` borrows, because its result is not kept.

### Rejected today and in this model: a take out of a container

```text
import std.map;
import std.vec;

fn main() -> Int {
    let m: Map[String, Int] = map.new_map();
    let maps = [m];
    match vec.get(maps, 0) {
        Some(first) => { map.close_map(first); 0 },
        None => 1,
    }
}
```

```text
error[E1327]: cannot move 'first': it belongs to 'maps', which keeps it
      help: use the value while 'maps' holds it, or move 'maps' as a whole
```

### Rejected: a copy of a `Drop` value

```text
trait Drop[T] { fn drop(self: T) -> (); }
struct Lease { id: Int }
impl Drop[Lease] { fn drop(self: Lease) -> () { () } }

fn main() -> Int {
    let a = Lease { id: 1 };
    let b = a;
    a.id + b.id
}
```

Diagnostic (positions left out):

```text
error[E1277]: use of moved value 'a.id'
      = 'Lease' has a `drop` method, so a value of it has one owner
      = value moved here
      help: a value with a `drop` method has one owner: use the new owner, or assign a new value to 'a' before using it again
```

### Rejected in this model, accepted today: a reference that is stored or returned

```text
struct View { target: Ref[Int] }
fn keep(x: Int) -> Ref[Int] { &x }
```

`aic check` accepts both today, although the second dangles. Planned diagnostics, from the block of [#472]:

```text
error[E1332]: a reference cannot be stored in field 'target'
      help: store the value: 'target: Int'
error[E1332]: a reference cannot be returned from 'keep'
      help: return the value: '-> Int'
```

### Rejected on request: a function that must not share

An author can ask for a guarantee in a hot function (planned, `E1372`):

```text
#[no_share]
fn both(base: Vec[Int]) -> (Vec[Int], Vec[Int]) {
    (vec.push(base, 1), vec.push(base, 2))
}
```

```text
error[E1372]: 'base' needs a second owner in a function marked #[no_share]
      = 'vec.push' keeps it here
      = it is read again here
      help: remove the later use, or remove #[no_share]
```

## Diagnostics and fixes

- **Data never causes an ownership error**, so existing data code needs no fixes. This is the largest gain over options (a) and (b): the compiler applies the "fix" itself.
- **The share report** (`aic check --report-shares`, also as JSON) lists for each share the place, the type, what keeps the value, the later use, and whether it is inside a loop. An agent can read it when a program is too slow, and ignore it otherwise.
- **`E1277`, `E1278`, `E1327`, `E1328`** cover unique values and name both places. Their fixes are usually a choice (use the new owner, move the use up, restructure), so they are help text and not automatic edits.
- **`E1332`** carries an automatic edit when replacing `Ref[T]` with `T` in the field or result is enough for data types.
- **A mode change is visible.** Changing a function body can change a parameter from borrow to take. For data the callers do not notice. For unique types callers can stop compiling. Documentation shows the modes, and the `std` API baseline records them for parameters that can be unique, so that such a change shows up as an API change.

## Cost

Counts for each operation. The first two columns come from the generated code; the last one is what the rules give. No new benchmark was run for this record. The implementation steps have targets that must be measured.

| Operation | MEM-T2 | MEM-T3 | This model |
|---|---|---|---|
| Call that only reads a string, used again later | +1, −1 | +1, −1 | none |
| The same call at the last use | +1, −1, final release | final release | final release |
| `for x in v`, body only reads | +1, −1 for each item, and for `v` | one take and one release for each item, +1, −1 for `v` | none |
| `for x in v`, body keeps the items, `v` used later | +1 for each item | +1 for each item | +1 for each item |
| `v = vec.push(v, x)` | +1, −1, storage is shared | in place | in place |
| `let n = u.name`, only read | +1, −1 | +1, −1 | none |
| Closure that does not escape | +1, −1 for each capture | the same, or a take at the last use | none |
| `Drop` value without a handle | an extra heap block and a count | the same | no extra block, no count |

What stays:

- a count for each share;
- a uniqueness test before an in-place change (one load and one branch);
- a test on the final release, because the compiler does not know whether the value was shared;
- the 16-byte header of each heap block.

The header could go only if nothing ever shared a block. The 54 reuse sites and 56 element copies show that real programs do share.

## What stays from MEM-T2 and MEM-T3

| Part | Fate |
|---|---|
| Block header, `aic_rt_retain`, `aic_rt_release`, static data with a negative count | kept; used for shares |
| Copy-on-write, `Vec` append rule, front-removal views | kept |
| Release and copy routines for each type, `DropScope` | kept |
| Leak gate and open-handle report | kept; every step must pass them |
| `src/ownership.rs`: summaries, places, joins, `E1277`, `E1278`, `E1327`, `E1328` | kept and widened from values with handles to all data. For data the result is "share" instead of an error |
| `src/last_use.rs` and zeroed slots after a move | kept. The rule "releasing a zeroed value does nothing" also gives early release |
| Table of intrinsics (`known_summary`) | kept and extended to data parameters |
| "A function owns its parameters" | **changed** to inferred modes |
| `for` lowering that takes items one by one | **changed** to an index loop where the items are only read |
| Drop cells: a counted block for each `Drop` value | **removed**; a flag inside the value says whether it still has an owner |
| Alias bit on handles | kept; a borrow no longer needs it, so it can go when no user is left |

So MEM-T3 is the base of this model and not a detour. Finish it as planned.

## What this record supersedes

This record replaces these parts of ADR 0001:

- **Rule 4** (last use is a move): wider. Borrowing is the default, and transfer is one case.
- **Rule 5** (resource handles): wider. The unique category includes every type with a `Drop` impl.
- **Rule 6** (`drop` for the last copy): replaced. A `Drop` type has one owner.
- **Category table**: "shared values" become "data", which have one owner and are shared when needed. Plain aggregates are their own category.
- **Concurrency**: `Arc[T]` is allowed to share between threads with atomic counts. ADR 0001 left that out of scope.
- **Implementation outline**: a function no longer owns every parameter.

Rules 1, 2, 3 and 7, capture by value, and the rules for foreign functions stay. Rule 3 becomes more precise in rule 11 above: data can be released before the end of a scope.

ADR 0001 stays as the record of the earlier decision. Only its header changed: it points here.

## Migration

1. Programs that use only plain values and data need no change, and their results do not change.
2. Programs that copy a value with a `Drop` impl get `E1277`. No file in `examples/`, `std/` or the documentation copies such a value: the two examples with a `Drop` impl only use or move it. Several test programs in `tests/memory_management_tests.rs` were written for rule 6 of ADR 0001 and change with the rule.
3. Programs that store or return references get `E1332`.
4. `std` signatures do not change. No `std` module needs an edit for the new rules.
5. The change comes in steps that each leave `main` green and free of leaks. The plan lists them.

## Risks

| Risk | Answer |
|---|---|
| A wrong borrow is a use after free, which is worse than a leak | Unknown means share. `--check-leaks` already fills released blocks with a pattern, and the steps make CI compare the output of every example in that mode with a normal run |
| Compile time: the summaries now cover every function that handles data | Work on groups of functions that call each other instead of rounds over the whole program; `aic bench` budgets stay as they are |
| Memory lives longer because the caller owns it during the call | Rule 11 releases right after the last borrow. The loss is limited to the time of one call. Where a deep call chain matters, taking the value avoids it |
| A new implementation of a trait changes the mode of a trait method for all callers | For data it only costs a wrapper. For unique types the error names the implementation. An explicit marker in the trait can be added later without changing programs |
| An author does not see a costly share | The report, `#[no_share]`, and the "inside a loop" note |
| Two sets of rules during the migration | The first step computes modes for data without using them, so the analysis is tested against this survey before code generation depends on it |

## Decisions for the user

Only these change what existing programs mean or whether they compile. The owner accepted all three recommendations on 2026-12-23.

1. **A second owner of ordinary data: automatic share, warning or error?** Decided: automatic, with a report on request and `#[no_share]` where it matters. An error would stop 54 reuse sites and 56 element copies in this repository, and the fix would never change a result.
2. **Should a type with a `Drop` impl have one owner?** Decided: yes. Copies of such a value become `E1277`, and `drop` runs at a place the source shows. It affects no example, no `std` module and no documentation example, only test programs that check the present rule. Keeping today's rule means a hidden heap block for each value and a `drop` whose time depends on the last of several copies.
3. **Should references be second-class: never stored, returned or captured?** Decided: yes. It removes lifetimes from the language for good. The price is that a struct cannot hold a `Ref`. It holds the value instead.

## References

- Ullrich, de Moura: [Counting Immutable Beans: Reference Counting Optimized for Purely Functional Programming][beans], IFL 2019. Section 5.2 infers borrowed parameters, section 5.3 keeps tail calls, section 7.2 describes counts for several threads.
- [Lean Language Reference, Reference Counting](https://lean-lang.org/doc/reference/latest/Run-Time-Code/Reference-Counting).
- Reinking, Xie, de Moura, Leijen: [Perceus: Garbage Free Reference Counting with Reuse][perceus], PLDI 2021, extended technical report. Section 2.4 describes reuse, section 2.7.1 panics and exceptions, section 2.7.2 values shared between threads.
- Van Oortmerssen: [Memory Management in Lobster][lobster].
- Swift Evolution: [SE-0377, `borrowing` and `consuming` parameter ownership modifiers][se0377]; [SE-0414, Region based Isolation](https://github.com/swiftlang/swift-evolution/blob/main/proposals/0414-region-based-isolation.md), which allows sending a value that nothing else refers to.
- Hylo: [Functions and methods][hylo] (`let`, `inout`, `sink`), [Bindings](https://docs.hylo-lang.org/language-tour/bindings).
- [Memory reference](../reference/memory.md) for the behavior today.

[beans]: https://arxiv.org/abs/1908.05647
[perceus]: https://www.microsoft.com/en-us/research/uploads/prod/2020/11/perceus-tr-v4.pdf
[lobster]: https://aardappel.github.io/lobster/memory_management.html
[se0377]: https://github.com/swiftlang/swift-evolution/blob/main/proposals/0377-parameter-ownership-modifiers.md
[hylo]: https://docs.hylo-lang.org/language-tour/functions-and-methods
[#470]: https://github.com/keaz/aicore/issues/470
[#471]: https://github.com/keaz/aicore/issues/471
[#472]: https://github.com/keaz/aicore/issues/472
[#473]: https://github.com/keaz/aicore/issues/473
[#474]: https://github.com/keaz/aicore/issues/474
[#481]: https://github.com/keaz/aicore/issues/481
[#495]: https://github.com/keaz/aicore/issues/495
