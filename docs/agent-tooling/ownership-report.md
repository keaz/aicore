# The Ownership Report

*For AI agents that write Liyana programs.*

`liyana check --report-ownership` says what each function of a package can cost: memory, copies and owners. The compiler finds this without running the program. The terms come from [ADR 0004](../adr/0004-cost-model.md).

```bash
liyana check . --report-ownership                                # one line for each function
liyana check . --report-ownership --json                         # the same for tools
liyana check . --report-ownership --function label --json        # all that is known about one function
liyana check . --report-ownership=full --json > ownership.json   # all functions with all details, to keep
```

A check without the option does no work for it.

## Which report for which question

| Question | Command |
|---|---|
| Where does a value get a second owner, and what keeps it? | `liyana check --report-shares` |
| What can this function do, together with all that it calls? Which call allocates? | `liyana check --report-ownership` |
| What does one function cost, next to its callers and what it calls? | `liyana context --for function <name> --ownership`, see [the reference](../cli-contract.md#costs-in-liyana-context-and-liyana-query) |
| Does a list grow in a loop although its length is known before? | `lists` in the full form of this report, see [below](#lists-that-a-loop-fills) |
| Can a map or set be emptied with one snapshot? | [`drains`](#loops-that-empty-a-map-or-set) in the full form |
| Does a function take or borrow its parameter? | `liyana context --for function <name>`, `liyana symbols --json`, and `parameters` in this report |
| What did a change of the source do to the owners? | `liyana diff --semantic`, see [its guide](commands/liyana-diff.md#ownership) |
| A function must never get a second owner of data | [`#[no_share]`](../reference/memory.md#no_share) |
| A function must never ask for memory, copy or count references | [`#[no_alloc]`](../reference/memory.md#no_alloc), [`#[no_copy]`](../reference/memory.md#no_copy) and [`#[no_rc]`](../reference/memory.md#no_rc) |

`--report-shares` lists decisions of the compiler. This report also lists the work that the program does for them, and the work without a decision, such as the new text of `a + b`. Use one of the two for a check. The words are the same in both.

## Read the answer

Each function has two lists:

- `possible`: a call of the function can do this, itself or in a function that it calls.
- `unknown`: the reasons why the compiler does not know all code that a call can run.

| `possible` has the operation | `unknown` | Answer |
|---|---|---|
| yes | any | The operation is possible. |
| no | empty | The operation is absent: no call does it. |
| no | not empty | Nobody knows. Do not read it as absent. |

The operations are `allocate`, `reallocate`, `copy`, `detach` (a copy because the value has another owner), `retain`, `release`, `free`, `check_unique`, `cross_thread` and `bookkeeping`. A panic does not count.

| Reason | Meaning |
|---|---|
| `function_value` | A closure or a method of a `dyn` value that comes from outside runs. |
| `contents` | A value of a type that the runtime does not know is released or copied. |
| `extern` | A C function of the program runs; `name` in the full form has it. |
| `library` | A function of the C library runs that can ask for memory. |
| `runtime` | The compiler cannot follow this code of its runtime. |
| `no_instance` | The program has no code for the function: a generic function that nothing uses, or one of `std` that nothing uses or that the compiler writes at each call, such as `vec.push`. |

A program with errors has no answers: `ok` and `complete` are `false`, `programs` is `null`, and `diagnostics` has the errors. The exit code is `1`. A broken promise such as `#[no_alloc]` is an error too, and its diagnostic says which call breaks it. `complete: true` means that `unknown` is empty for each function in the report.

A number in the report counts places in the source. It never says how often a place runs. `in_loop: true` says that a loop of its function can reach the place again. It is `false` for a value that leaves its loops, as in `return item`, also when the place is in the body of a loop.

## One function

`--function` takes a name (`label`, `Order::is_large`) of the package, or a key of any function in the program, also of `std` (`std.string::join`). The key without the types stands for all instances of a generic function. The report then has the full form:

- `sites`: the places of the function where something costs or where another function runs, with `operations` (`always` or `sometimes` when the place runs), `calls`, `span` and `origin`. `reaches` has the operations that the functions in `calls` can do.
- `shares`: the values that get a second owner, with `kept_by`, `reason`, `later_use`, the `site` with the code for it, and `hints`. They belong to the source of the function, so each instance of a generic function has them. Without `site`, the code is in a closure, or the instance has none: a second owner of an `Int` costs nothing.
- `lists`: the lists that a loop of the function fills with `push`, see [below](#lists-that-a-loop-fills).
- `witnesses`: for each possible operation, the calls that lead to one place that does it.
- `reasons`: the same for each reason in `unknown`.

| Hint | What to do |
|---|---|
| `move_later_use` | Read the value before this place, or remove the later read. |
| `only_read` | Only read the value here. |
| `build_new` | Build a new value for one of the two owners. |

A hint comes from the owners alone, so check what else the expression does before you follow it. For `move_later_use`, move only the read of what you need, such as `let before = list[i];` or `let count = list.len();`. Leave a later expression where it is when it writes or reads something outside, can panic before other work is done, waits for a lock or a task, or ends a value with a `drop` method: in another place the program does something else. Use `build_new` then, or accept the second owner.

`key` of a site is the longest expression or statement that starts at the place, with a number: `call:vec.push#1`, `for#1`, or `operator:gt#1` for `names.len() > 10`. It does not have the line, so it stays equal when lines move. The number counts the equal places of the function in the order of the source.

`key` of a function is its module and its name, and it does not have the line either. No two functions of a program have the same key:

| Key | Function |
|---|---|
| `shop::sum`, `shop::Order::total` | A function, and a method of `impl Order`. |
| `shop::first[Int]` | The instance of a generic function for these types. |
| `shop::Show[Order]::text`, `shop::Stack[Int]::total` | A method of `impl Show[Order]`, and of `impl Stack[Int]`. Two traits, or two blocks for a type, can have methods with the same name. |
| `shop::sum::closure#1` | The first closure in `sum`. The number goes by the order in the source, also for two closures on one line and for a closure in another one. |
| `shop::first::closure#1[Int]` | The same for the closure of an instance. |

`functions` also has the invariants, with keys such as `shop::Order::invariant`: a program checks the invariant of a struct each time when it makes or changes a value of the struct. An invariant that the compiler proves has no code, so it is not there. A constant is not in the list either: a function that uses the constant has the costs of its value.

A name that the program does not have gives `ok: false` and `error` with `code: "function_not_found"`. `details` then has the closest name, if one is similar.

## Lists that a loop fills

A list that grows asks for memory several times: 9 times for 1,000 elements. When the number of elements is known before the loop, one request is enough. The full form names each loop that fills a list with `push`, says how many elements it adds, and gives the statement to write before the loop:

```liyana
import std.vec;

fn squares(n: Int) -> Vec[Int] {
    let mut all: Vec[Int] = [];
    for i in 0..n {
        all = vec.push(all, i * i);
    }
    all
}
```

```text
squares.liy:3: squares: allocate, reallocate, copy, detach, retain, release, free, check_unique
  5:5 a loop fills 'all' with exactly n; before the loop: all = vec.reserve(all, n);
```

```json
{"list":"all","type":"Vec[Int]","loop":{"line":5,"column":5},"push":{"line":6,"column":15},"count":"exact","bound":"n","elements":null,"suggestion":"all = vec.reserve(all, n);","reasons":[]}
```

| `count` | Meaning |
|---|---|
| `exact` | The loop adds one element on each turn, so it adds `bound` elements. Only a panic can end it earlier. |
| `at_most` | The loop can add fewer, because a turn can leave the `push` out or end the loop. |
| `unknown` | The loop can add more, or nobody knows how many turns it has. |

`bound` is an expression for the place directly before the loop. A value that is not above 0 stands for a loop without a turn, and `reserve` then does nothing. `elements` has the number when both ends of the range are numbers or constants. When an `Int` cannot have the number, `bound` is `null` and `elements` still has it.

`suggestion` compiles as it is. It has the form of the `push`: `all.push(x)` gives `all = all.reserve(n);`, and `vec.push(all, x)` gives `all = vec.reserve(all, n);`. When `reserve` can mean something else, such as a method of a trait in the program, it has the whole path: `all = std.vec.reserve(all, n);`. It is `null` when a reason says that there is no statement or that it is of no use. The compiler never adds the statement itself. [`examples/core/reserve_before_loop.liy`](../../examples/core/reserve_before_loop.liy) has a loop without and with it.

| Reason | What the compiler found |
|---|---|
| `not_a_range` | A `while`, a `loop`, or a `for` over something else than `a..b` or `a..=b`. |
| `several_pushes` | More than one `push` for the list, also in a loop inside. |
| `list_used` | The loop does more with the list than reading an element (`v[i]`) or the length. It can keep the list, set it to another one, or read its capacity. |
| `conditional_push` | The `push` is in an `if`, a `match` or another block. |
| `early_exit` | `break`, `return`, `?` or `.await` in the loop, or a `continue` that jumps over the `push`. |
| `inner_loop` | The list is older than a loop or a closure around this loop, so each turn of that one adds to it. |
| `not_empty` | The list does not start as `[]` or `vec.new_vec()`. |
| `used_before` | Something uses the list between its `let` and the loop. |
| `has_room` | The program made room for the list already, with `vec.reserve` or `vec.new_vec_with_capacity`. |
| `few_elements` | At most 4 elements: the first `push` makes room for them. |
| `bound_not_int` | The ends of the range have another type than `Int`. |
| `bound_has_work` | An end of the range is a call. Give the result a name before the loop, and use the name in the range. |
| `count_can_overflow` | `b - a` can be too large for an `Int` when the loop has no turn. The statement would then stop a program that ran before. The same for a start such as `-9223372036854775808`, whose distance to 0 is no `Int`. |
| `count_too_large` | The loop adds more elements than a `Vec` can have, which are 1,099,511,627,775. |
| `name_taken` | The statement needs `std.vec.reserve`, and `std` is a variable at this place. |

`suggestion` is there when `count` is `exact` and no reason speaks against the statement. With `not_empty` and `used_before` it is still right, because `reserve` makes room for the elements that come.

**Do not follow the advice for a number from outside.** The loop asks for memory as the elements arrive, and `reserve` asks for all of it at once. A wrong length in a file or a request then ends the program before the first element. Compare the number with a limit of your own first, or use [`vec.try_reserve`](../reference/memory.md#vec-capacity-apis), which returns an error.

With the statement, a program without enough memory ends before the first turn, and not in the middle of the loop. So the output of the earlier turns is missing.

The report never changes the program, and the compiler never adds the statement itself. A loop in a closure belongs to the function around it.

## Loops that empty a map or set

Run `liyana check --report-ownership=full --json`. A function can have a `drains` array. Each element identifies one loop where a single snapshot plus removals can replace repeated `iterator.map_next` or `iterator.set_next` calls. There is no field when no such change is known.

- `collection` names the local map or set and `next` is `map_next` or `set_next`.
- `span` covers the loop expression in the function's file. The start (`line`, `column`) and exclusive end (`end_line`, `end_column`) count characters from 1. The following semicolon stays outside the span.
- `suggestion` is the complete replacement expression. Apply edits from the end of the file toward the start and check the program again.

The compiler looks for a loop in the function body that takes a step, assigns `step.iter` back to the collection and breaks on an empty `step.item` with `let Some(item) = step.item else { break; };`. The collection must be a local `Map[Int, Int]` or `Set[Int]` created here and filled without giving it to another owner. The rest of the loop may update local integer totals. The replacement removes each item before those updates and leaves the collection empty.

Calls that read or change the remaining collection, other exits, and values with cleanup can all make a rewrite unsafe. A single step and ordinary iteration get no hint. See [the efficient loops](../reference/maps-and-sets.md#empty-a-map-or-set-in-order).

## Compare two reports

Two reports of the same source are equal, also from two folders: files have names from the folder of the check, functions are in the order of their keys, and there are no times. `digest` is the hash of all files of the program, with `std` and the other packages.

`liyana diff --ownership` compares two saved reports, and says for each function what got worse and why:

```bash
liyana check --report-ownership=full --json > before.json
# ... change the program ...
liyana check --report-ownership=full --json > after.json
liyana diff --ownership --before before.json --after after.json
```

```text
src/main.liy:19: shop.main::total: worse
  new second owner: 'now', because 'raise' keeps it, and it is read again at 24:23, on every turn of a loop: call:raise#1 src/main.liy:23:29
src/main.liy:31: shop.main::title: worse
  more: copy, allocate: template#1 src/main.liy:32:17
src/main.liy:35: shop.main::receipt: worse
  because of shop.main::title
  new: copy, allocate: call:title#1 src/main.liy:36:5 > template#1 src/main.liy:32:17
ownership: 3 worse, 4 equal
```

[The guide of the command](commands/liyana-diff.md#compare-two-ownership-reports) has the kinds of changes, the exit codes and the limits. Use the full form for both reports: the short one has the answers of each function, but no places and no ways.

A tool that compares reports itself can only do it when these fields are equal in both:

- the first number of `schema_version`
- `model_version`, `target`, `profile`, `form` and `function`

## Versions of the form

`liyana contract --json` names the schema for the surface `cli.check --report-ownership --json`. It is [`ownership-report.schema.json`](schemas/ownership-report.schema.json).

- `schema_version` is `<first>.<second>`. A new field, a new hint or a new reason raises the second number. A reader ignores fields that it does not know, and takes a new reason as "unknown". A change that breaks a reader raises the first number, and a reader has to refuse a number that it does not know.
- Version `2.1` adds optional `drains` hints to full reports. Reports of version `2.0` remain comparable.
- Version `2.0` changed the keys of closures and methods. A report of version `1` can have one entry for two closures on one line, or for two methods with one name, so `liyana diff --ownership` refuses it. Make both reports again. It also has the reasons `count_too_large` and `name_taken`.
- `model_version` is the version of the cost model. With another one, the same source can have other answers.

## Limits

- `profile` is `program` for an executable. `--profile library` is for `liyana build --artifact lib`: C code can call each public function, so they own their parameters.
- `target` is always `native`. On `wasm32` the host has the memory functions, and nobody knows what they do.
- The report has the functions of the package in the folder, and not those of its dependencies. Ask for these with `--function`.
- A file that `main` does not import is a program of its own in `programs`. A function that several of them have is only in the first one. Two such files can each have a `main` without a module: `file` and `input` say which one an entry is about.
- `--report-ownership` needs the code of the whole program, so it takes longer than a check: about 0.1 s more for a small program, and 2.2 s more for one with 44,000 lines. It takes the same time after a small change, because the compiler keeps nothing between two runs. Save the JSON when you need the answers again.
