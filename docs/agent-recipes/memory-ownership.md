# Memory And Ownership Recipe

*For AI agents that write Liyana programs.*

How to write Liyana code that passes the ownership checks at the first try. CI compiles every program on this page (`tests/doc_code_blocks_tests.rs`, part of `make docs-check`). The full rules are in the [Memory reference](../reference/memory.md).

## The Short Version

1. Pass values by name: `size_of(users)`. You need no `&` for arguments, no `.clone()`, no lifetime and no `move`.
2. `String`, `Vec`, `Bytes`, and structs, enums and tuples of them can be used any number of times. No use of them is ever an ownership error.
3. A value with a resource handle (`Map`, `Set`, `FileHandle`, ...) or with a `drop` method has one owner. It moves when something keeps it, and a later use is `E1277`.
4. The body of a function decides whether it takes such a value. The signature does not show it. Ask the compiler: `liyana context --for function map.close_map`.
5. Memory and handles are released automatically. Do not add close or free calls only to avoid a leak.

## Which Types Move And Which Are Shared

| Kind | Types | A second use |
|---|---|---|
| plain | `Int` and the other numbers, `Bool`, `Char`, structs and tuples of them | always allowed |
| data | `String`, `Bytes`, `Vec`, `Box`, closures, `dyn` values, and types that contain them | always allowed; the value may get a second owner |
| counted | `Sender`, `Receiver`, `Mutex`, `RwLock`, `Task`, `AtomicInt`, `AtomicBool`, `ThreadLocal`, `Pool`, `AsyncIntOp`, `AsyncStringOp`, `AsyncFsTextOp`, `AsyncFsBytesOp`, `AsyncFsBoolOp` | always allowed; every copy is the same channel, lock, task or operation, and it ends with the last copy |
| unique | `Map`, `Set`, `FileHandle`, `TcpListener`, `TcpStream`, `UdpSocket`, `TlsServer`, `TlsStream`, `ProcHandle`, `ByteBuffer`, `Secret`, `Arc`, `Async[T]`, a type with a `drop` method, and every type that contains one of these | `E1277` after it moved |

One unique field makes the whole struct unique.

```liyana
import std.map;
import std.string;
import std.vec;

struct User { name: String, tags: Vec[String] }            // data
struct Cache { name: String, entries: Map[String, Int] }   // unique, because of `entries`

fn main() -> Int {
    let user = User { name: "ada", tags: ["admin"] };
    let same = user;                    // shared: `user` stays usable
    let names = [user.name, same.name];

    let cache = Cache { name: "main", entries: map.new_map() };
    let owner = cache;                  // moves: from here on, use `owner`
    string.len(user.name) + vec.vec_len(names) + map.size(owner.entries)
}
```

A copy of data is a value of its own. After `let mut next = prices; next[0] = 5;`, `prices` still has its old element: a change copies the storage first when another value uses it. `v[i] = x`, `v[i].field = x` and `v[i][j] = x` change a `let mut` vector.

A `Map` is an object with one owner. `map.insert(m, key, value)` changes `m` and returns the same map. A function that changes a map of its caller says so in its signature, see [Changing a Map of the Caller](#changing-a-map-of-the-caller).

## Loops, Errors And Library Calls

```liyana
import std.io;
import std.map;
import std.vec;

enum OrderError { NoNames, Unknown(String) }

struct Shop { prices: Map[String, Int], sold: Vec[String] }

fn price_of(shop: Shop, name: String) -> Result[Int, OrderError] {
    match map.get(shop.prices, name) {      // an `Option`
        Some(price) => Ok(price),
        None => Err(Unknown(name)),
    }
}

fn total(shop: Shop, names: Vec[String]) -> Result[Int, OrderError] {
    let Some(first) = vec.first(names) else { return Err(NoNames()); };
    let mut sum = 0;
    for name in names {
        if name == first && sum > 0 { continue; };
        sum += price_of(shop, name)?;       // `?` returns the error
    };
    Ok(sum)
}

// `shop` has one owner. Its parts can move into a new value.
fn sell(shop: Shop, name: String) -> Shop {
    Shop { prices: shop.prices, sold: vec.push(shop.sold, name) }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut shop = Shop { prices: map.new_map(), sold: [] };
    map.insert(shop.prices, "tea", 3);
    let mut round = 0;
    while round < 2 {
        shop = sell(shop, "tea");           // moves in, and comes back
        round += 1;
    };
    match total(shop, ["tea"]) {
        Ok(sum) => print_int(sum + vec.vec_len(shop.sold)),     // 5
        Err(_) => println_str("no price"),
    };
    0
}
```

| Call | Result |
|---|---|
| `map.get(m, key)` | `Option[V]`: a copy of the value |
| `map.insert(m, key, value)`, `map.remove(m, key)` | the same map; `m` has changed |
| `map.entries(m)` | a `Vec` of entries with the fields `key` and `value`; `m` stays usable |
| `vec.push(v, x)`, `vec.set(v, i, x)`, `vec.insert(v, i, x)`, `vec.remove_at(v, i)` | the new vector; `v` stays as it was, so write `v = vec.push(v, x);` (as a statement alone it does nothing, error `E6008`) |
| `vec.pop(v)` | the vector without its last element, and not the element: read `vec.last(v)` first |
| `vec.first(v)`, `vec.last(v)`, `vec.get(v, i)` | `Option[T]`; `v[i]` gives the element itself, and panics when there is none |
| `vec.take_at(v, i)`, `vec.swap_remove(v, i)` | `(Option[T], Vec[T])`: the element and the rest, or `None` and the whole vector when there is no element `i` |
| `string.len(s)` | the number of bytes |

`liyana context --for function vec.take_at` prints the signature of every other function.

## See What A Function Does With Its Parameters

`liyana context` prints the mode of every parameter that is not plain. The target can be a function of the project or of `std`:

```text
$ liyana context --for function map.close_map
context target: function std.map.close_map
signature: fn close_map[K, V](m: Map[K, V]) -> Unit
parameter modes:
  m takes: the caller loses the value
...
$ liyana context --for function map.size
...
parameter modes:
  m borrows: the caller keeps the value
```

With `--json` the modes are in `target.parameters`:

```json
[{ "name": "m", "mode": "takes", "value": "unique" }]
```

- `mode`: `borrows` (the function only reads the parameter) or `takes` (it keeps, closes or returns it).
- `value`: `unique` (for `takes`: a later use by the caller is `E1277`), `data` (for `takes`: the value gets a second owner when the caller uses it again, which is allowed) or `generic` (it depends on the type of the argument).
- `only_if_result_kept`: the result contains the parameter. The caller loses the value only when it keeps the result: `map.insert(m, "a", 1);` leaves `m` usable, and `let n = map.insert(m, "a", 1);` moves it into `n`.
- `uses_up`: the function closes, joins or cancels a shared value, such as `close_sender`. The caller cannot use the variable afterwards (`E1277`), but copies stay valid.
- `changes`: the function changes a `Map` or `Set` in the parameter, and the caller sees it.
- `implementations`: the method is called through a trait, and the mode covers this number of implementations in the program. Another implementation can change it.

A parameter that is not listed is plain. When `parameters` is missing, the modes are unknown, because the program has errors or no type implements the trait method. `liyana query --json`, `liyana symbols --json`, `liyana doc` and the hover text of `liyana lsp` show the same modes.

## Fix E1277

The error has three places: the use, the call or statement that moved the value, and the line in the called function that keeps it. Read the last one first: it says why the function takes the value.

```liyana error=E1277
import std.map;

fn finish(scores: Map[String, Int]) -> Int {
    let count = map.size(scores);
    map.close_map(scores);          // 3. 'finish' passes 'scores' to 'close_map' here
    count
}

fn main() -> Int {
    let scores: Map[String, Int] = map.new_map();
    let count = finish(scores);     // 2. value moved here, into 'finish'
    count + map.size(scores)        // 1. use of moved value 'scores'
}
```

Use the first of these that fits:

1. **The function does not have to keep the value.** Remove what keeps it. The owner closes a map at the end of its scope, so `map.close_map` is not needed above.
2. **The caller only needs a part of the value later.** Read it before the call. This also holds inside one expression: in `(scores, map.size(scores))` and in `keep(files, vec.vec_len(files))` the value is gone when it is read. Write `let size = map.size(scores);` first.
3. **The caller goes on with the value.** Return it from the function, and use the result.
4. **Both need a value of their own.** Create a second one. For a map this is a new map with the `map.entries` of the first one.

```liyana
import std.map;

// 1. Only reads `scores` now, so the caller keeps it.
fn count(scores: Map[String, Int]) -> Int { map.size(scores) }

// Takes `scores`, because it closes it.
fn finish(scores: Map[String, Int]) -> () { map.close_map(scores); }

// 3. Gives `scores` back.
fn add(scores: Map[String, Int], name: String) -> Map[String, Int] {
    map.insert(scores, name, 1)
}

fn main() -> Int {
    let scores: Map[String, Int] = map.new_map();
    let first = count(scores) + count(scores);
    let more = add(scores, "ada");      // `scores` moved into `more`
    let size = map.size(more);          // 2. read before the move
    finish(more);
    first + size
}
```

Do not wrap the value in a closure to get around the error: the closure keeps the value too, and taking it out is `E1327`. A task gets a value for good as an argument: `concurrent.try_spawn_with(value, |value| ..)`.

A `for` loop takes a vector of unique values: after `for m in maps { .. }`, `maps` is gone. Use an index to keep it: `for i in 0..vec.vec_len(maps) { total = total + map.size(maps[i]); }`. A loop over a `Map` or `Set` only reads it: the map is still there after `for entry in m { .. }`.

An element of a `Vec` also belongs to the `Vec`: `let m = maps[0];` only borrows it, and `map.close_map(m)` is then `E1327`. Take it out with a call that returns the element and the rest:

```liyana
import std.map;
import std.vec;

fn close_first(maps: Vec[Map[String, Int]]) -> Vec[Map[String, Int]] {
    let (first, rest) = vec.take_at(maps, 0);   // or vec.swap_remove: O(1) for every index, changes the order
    match first { Some(m) => map.close_map(m), None => () };
    rest
}

fn main() -> Int {
    let scores: Map[String, Int] = map.new_map();
    vec.vec_len(close_first([scores]))
}
```

## When `drop` Runs

- The owner runs `drop` once, at the end of its scope. Locals go in reverse order. Every way out of the scope counts: its end, `return`, `break`, `continue`, `?` and a panic. Files, sockets, locks and channels end in the same way.
- A value that nothing holds, such as the result of a statement, is dropped at the end of the statement.
- The right operand of `&&` and `||` runs only when the left one does not decide the result. What it makes is dropped when it ends, and what it moves counts as moved afterwards, as in a branch of an `if`.
- A function that only reads its argument does not drop it, also after `let mine = argument;`. One that keeps it drops it, or hands it on.
- A channel closes when its last `Sender` goes away, and `recv` then returns `Err(Closed)`. A function that gives a `Sender` to its tasks and then receives has to let its own one go first: make the channel in a block that returns only the `Receiver`.
- For an earlier `drop`, put the local into a block of its own. `let _ = x;` does not end `x`, and there is no `drop(x)` function.
- Implement `Drop` for a struct or enum of your program. For a `Vec`, a `String`, a tuple or a type of `std` it is `E1375`: put the value into a struct first.
- You cannot call the method: `x.drop()` is `E1374`, because the owner runs `drop` too. To do the work at a chosen point, write a method with another name that `drop` can also call, and record that the work is done: see [Calling `drop`](../reference/memory.md#calling-drop).

This program prints `drop inner`, `drop temporary`, `end of main`, `drop second`, `drop first`:

```liyana
import std.io;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Job { name: String }

impl Drop[Job] {
    fn drop(self: Job) -> () effects { io } capabilities { io } {
        println_str(f"drop {self.name}");
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let first = Job { name: "first" };
    let second = Job { name: "second" };
    {
        let inner = Job { name: "inner" };
    };
    Job { name: "temporary" };
    println_str("end of main");
    0
}
```

## Values That The Program Has To End

Use `#[must_end(..)]` for a value that needs a decision at its end, such as a transaction, and a `drop` method for one that always ends in the same way. The compiler then reports every path that forgets the value:

```liyana error=E2025
#[must_end(commit, rollback)]
struct Txn { id: Int }

impl Txn {
    fn commit(self) -> Int { self.id }
    fn rollback(self) -> () { () }
}

fn check(id: Int) -> Result[Int, String] { if id > 0 { Ok(id) } else { Err("no") } }

fn pay(id: Int) -> Result[Int, String] {
    let t = Txn { id: id };
    let n = check(id)?;             // E2025: the error leaves 'pay' without an end of 't'
    Ok(t.commit() + n)
}

fn main() -> Int { 0 }
```

Write the code of the help in the place of the `?`:

```liyana
#[must_end(commit, rollback)]
struct Txn { id: Int }

impl Txn {
    fn commit(self) -> Int { self.id }
    fn rollback(self) -> () { () }
}

fn check(id: Int) -> Result[Int, String] { if id > 0 { Ok(id) } else { Err("no") } }

fn pay(id: Int) -> Result[Int, String] {
    let t = Txn { id: id };
    let n = match check(id) { Ok(value) => value, Err(error) => { t.rollback(); return Err(error); } };
    Ok(t.commit() + n)
}

fn main() -> Int { 0 }
```

- When a value has states, such as an open and a closed connection, put the state into the type: `struct Conn[S]`, `impl Conn[Open] { .. }`. A call in the wrong state is then `E1214` with the way to the right one. See [States of a value](../reference/memory.md#states-of-a-value).
- Do what can fail first, and begin the transaction after it. Then there is no path to repair.
- `for t in open { t.rollback(); }` ends all values of a `Vec`. To stop earlier, take them out with `vec.take_at` and end the rest.
- `E2026` means that nobody can check the end there: in a closure that captures the value, a `dyn` value, a task, or a function such as `vec.pop` that drops a value. End the value before, and pass on data.
- A method that returns a changed value has to be in the list too, because it ends the old one.

All rules: [Values that must be ended](../reference/memory.md#values-that-must-be-ended).

## Lists And Trees With `Box`

A type that contains itself needs a `Box` (or a `Vec`) at that place. The error `E1294` shows the field to change.

```liyana
import std.box;
import std.io;
import std.vec;

enum List { Nil, Cons(Int, Box[List]) }
enum Tree { Leaf, Node(Box[Tree], Int, Box[Tree]) }

// Reads the list: a borrow, no counts. The call is in tail position.
fn sum(list: List, total: Int) -> Int {
    match list {
        Nil => total,
        Cons(value, rest) => sum(*rest, total + value),
    }
}

// Takes the tree. `left` or `right` moves into the new node.
fn insert(tree: Tree, key: Int) -> Tree {
    match tree {
        Leaf => Node(box.new_box(Leaf()), key, box.new_box(Leaf())),
        Node(left, found, right) => if key < found {
            Node(box.new_box(insert(*left, key)), found, right)
        } else {
            Node(left, found, box.new_box(insert(*right, key)))
        },
    }
}

fn smallest(tree: Tree) -> Int {
    match tree {
        Leaf => 0,
        Node(Leaf, key, _) => key,             // looks through the box
        Node(left, _, _) => smallest(*left),
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut list = Nil();
    let mut tree = Leaf();
    for n in [5, 3, 8] {
        list = Cons(n, box.new_box(list));
        tree = insert(tree, n);
    };
    print_int(sum(list, 0) + smallest(tree));  // 19
    0
}
```

- Make a box with `box.new_box(value)`. `Box::new(..)` and `Box { .. }` do not exist.
- `*b` reads or moves the contents. Write `(*b).field`, not `b.field`.
- In a pattern, write the pattern of the contents. `Cons(value, rest)` gives `rest` the type `Box[List]`.
- `box.new_box(insert(*left, key))` makes a new box and frees the old one. In code that runs often, keep the box: `let mut side = left; *side = insert(*side, key); Node(side, found, right)`. A cell with a second owner is copied first, so nobody else sees the change. See [`box_map_in_place.liy`](../../examples/core/box_map_in_place.liy).
- An empty variant is a call in an expression (`Nil()`) and a plain name in a pattern (`Nil`).
- Any number of children: `struct Folder { name: String, folders: Vec[Folder] }` needs no `Box`.
- No `Rc`, no `Option::take`, no `mem::replace`: use a part by name, and the compiler moves it when nothing reads it later.

## Changing a Value of the Caller

A method with `&mut self` changes its receiver, and a function with a `RefMut[T]` parameter changes the place that the caller lends with `&mut`:

```liyana
import std.vec;

struct Cart { items: Vec[String], total: Int }

fn add(cart: RefMut[Cart], item: String, price: Int) -> () {
    cart.items = vec.push(cart.items, item);
    cart.total += price;
}

fn main() -> Int {
    let mut cart = Cart { items: [], total: 0 };
    add(&mut cart, "pen", 2);
    add(&mut cart, "book", 9);
    cart.total
}
```

- `*r` is the value: `*count = *count + 1`, `*items = vec.push(*items, x)`. Fields, elements and methods need no `*`.
- A field and an element of a vector are places too: `add(&mut carts[i], "pen", 2);` and `carts[i].total += 5;` change the element, also when `carts` is a `RefMut[Vec[Cart]]`. All elements of a vector count as one place, so two of them in one call are `E1263`: change one after the other.
- A function with a parameter `cart: RefMut[Cart]` passes it on by its name: `add(cart, "pen", 2);`. A function that only reads a `Cart` gets `*cart`, which borrows it: `total_of(*cart)`.
- `let mut` makes a local name one that can change. A parameter cannot change (`E1266`): declare it as a `RefMut` to change the value of the caller, or start with `let mut cart = cart;`. The name of a `for` loop, a name in a pattern (`Some(cart) => ..`) and a parameter of a closure cannot change either: the same `let mut cart = cart;` gives a copy that can.
- A borrow ends at the last use of the reference. When `E1263`, `E1264` or `E1265` points at a later use, move that use before the conflicting line, or borrow again after it.
- A reference is a parameter or a local name only. For `E1332`, use the value: `T` in place of `Ref[T]` in a field or a result. A copy shares the storage.
- For `E1333`, give the other argument a name before the call: `let more = v; append(&mut v, more);`.

### Changing a Map of the Caller

A function that changes a `Map` or `Set` of its caller needs a `RefMut` too, or it returns the map. Otherwise it is `E1378`:

```liyana error=E1378
import std.map;

fn has_stock(stock: Map[String, Int], name: String) -> Bool {
    map.insert(stock, name, 0);         // 'has_stock' changes its parameter 'stock'
    true
}

fn main() -> Int {
    let stock: Map[String, Int] = map.new_map();
    if has_stock(stock, "pear") { map.size(stock) } else { 0 }
}
```

Ask first whether the caller should see the change:

1. **No, the function only asks.** Remove the change. This is the case above: `map.contains_key(stock, name)` is what the name says.
2. **No, the function needs a map to work with.** Make a new one with `map.new_map()`, and insert the `map.entries` that you need.
3. **Yes.** Write `stock: RefMut[Map[String, Int]]`, use `*stock` in the body, and call `add(&mut stock, "pear")`. A method takes `&mut self`. The name at the call needs `let mut`.
4. **Yes, and the caller goes on with the result.** Return the map: `stock = with(stock, "pear");`.

```liyana
import std.map;

fn add(stock: RefMut[Map[String, Int]], name: String) -> () { map.insert(*stock, name, 1); }

fn with(stock: Map[String, Int], name: String) -> Map[String, Int] { map.insert(stock, name, 1) }

fn main() -> Int {
    let mut stock: Map[String, Int] = map.new_map();
    add(&mut stock, "pear");
    stock = with(stock, "fig");
    map.size(stock) - 2
}
```

- `liyana diag apply-fixes` does not repair `E1378`, because it cannot know the answer. `liyana migrate` takes the third way for a whole project of older code.
- A closure that changes a captured map has the effect `change`. When `E2016` names it, write `f: Fn() -> Int effects { change }`, or `fn run[effect E](f: Fn() -> Int effects { E })`. The function itself declares nothing (`E1379`).
- In a closure, `&mut` of a captured map is `E1289`. Call a function there that takes the map and returns it.
- One object changes without a sign in the signature: the position of a `ByteBuffer`.

## When Code Panics

An index outside of a vector, an integer overflow, a division by zero, a failed contract and `io.panic(msg)` are panics. For an error that a caller handles, return a `Result`.

- A panic releases memory and handles as a normal end does, and it runs the `drop` methods. Write no cleanup code for it.
- A panic in a task ends only this task. `join_value` returns `Err(Panic)`, and the other tasks go on. A panic in `main` ends the program with exit code 1.
- Every panic writes its message (`Liyana panic ..`) to standard error, also one that `join_value` or `panic.catch` handles. The program goes on: only its exit code says whether it failed.
- `panic.catch(|| ..)` from `std.panic` stops a panic at this place: it returns `Ok(result)`, or `Err(info)` with `info.message`.
- The closure for `panic.catch` captures no `RefMut` (`E1340`) and changes no captured variable (`E1341`). Return the new value from it, and assign it in the `Ok` case.
- A panic that ends the guard of a lock marks the lock, because its value can be half changed. `lock` returns `Err(Panic)` until you call `clear_panic(mutex)`. Lock it again then, and check or replace the value.
- A function that calls `io.panic`, or a function with the effect `panic`, declares `effects { panic }`, also when it catches the panic.

```liyana
import std.concurrent;
import std.io;
import std.panic;
import std.vec;

fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let steps = [10, 20];
    let first = match panic.catch(|| steps[7]) {
        Ok(step) => step,
        Err(info) => { println_str(info.message); 0 },
    };
    let Ok(counter) = try_new_mutex(5) else { return 1; };
    let Ok(task) = try_spawn(|| -> Int {
        match lock(counter) {
            Ok(guard) => steps[guard.value],    // panics, and marks the lock
            Err(_) => 0,
        }
    }) else { return 1; };
    match join_value(task) {
        Err(Panic) => { let _ = clear_panic(counter); },
        _ => (),
    };
    match lock(counter) {
        Ok(guard) => first + guard.value - 5,
        Err(_) => 1,
    }
}
```

## Tasks, Locks And Channels

```liyana
import std.concurrent;
import std.io;
import std.vec;

fn record(seen: Mutex[Vec[Int]], n: Int) -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let mut guard = lock(seen)?;
    guard.value = vec.push(guard.value, n);
    Ok(vec.vec_len(guard.value))
}                                       // the guard ends, and gives the lock back

fn start(seen: Mutex[Vec[Int]]) -> Result[Receiver[Int], ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let (out, input) = try_channel::[Int]()?;
    for n in 1..4 {
        try_spawn(|| -> () {
            // Nobody waits for this task, so it ignores its errors on purpose.
            let _ = record(seen, n);
            let _ = send(out, n);
        })?;
    };
    Ok(input)                           // `out` ends; each task has its own copy
}

fn sum_of_all() -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let nothing: Vec[Int] = [];
    let seen = try_new_mutex(nothing)?;
    let input = start(seen)?;
    let mut sum = 0;
    while let Ok(n) = recv(input) {     // `Err(Closed)` after the last task
        sum += n;
    };
    let guard = lock(seen)?;
    Ok(sum + vec.vec_len(guard.value))
}

fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    match sum_of_all() {
        Ok(sum) => print_int(sum),      // 9
        Err(_) => println_str("no thread, no lock, or a task that panicked in the lock"),
    };
    0
}
```

- `guard.value` is the value in the lock, not a copy: the next `lock` sees the change. The guard gives the lock back at the end of its scope. For an earlier end use a block, or `unlock_guard(guard)`.
- To get the value when the tasks are done, let a block end with it: `let all = { let guard = lock(seen)?; guard.value };`. Data is copied out, and the lock stays usable. A value with one owner, such as a `Map`, moves out: the lock is closed then, and the next `lock` returns `Err(Closed)`.
- A closure for a task takes a copy of each `Sender` and `Receiver` that it uses, and the copy ends with the task. When `recv` never returns, some other `Sender` is still alive, mostly the one of the function that made the channel.

## Share One Connection

A `TcpStream` has one owner, and a program cannot make a second handle for it (`E2102`). When several values use one connection, such as the copies of a database client, keep it in a `Mutex`. The copies share the lock, and the connection closes when the last one goes away.

```liyana
import std.bytes;
import std.concurrent;
import std.io;
import std.net;

struct Client {
    conn: Mutex[Option[TcpStream]],     // `None`: no connection, or closed
}

fn send_text(client: Client, text: String) -> Result[Int, NetError] effects { concurrency, net } {
    let Ok(guard) = lock(client.conn) else { return Err(ConnectionClosed()); };
    match guard.value {                 // lends the stream to the arm
        Some(stream) => {
            let sent = tcp_send(stream, bytes.from_string(text))?;
            Ok(sent)                    // `?` gives the lock back, too
        },
        None => Err(ConnectionClosed()),
    }
}

fn close(client: Client) -> Bool effects { concurrency, net } {
    let Ok(held) = lock(client.conn) else { return false; };
    let mut guard = held;
    let taken = guard.value;            // moves the stream out
    guard.value = None();               // what every copy sees now
    match taken {
        Some(stream) => match tcp_close(stream) { Ok(done) => done, Err(_) => false },
        None => false,
    }
}

fn main() -> Int effects { concurrency, io, net } capabilities { concurrency, io } {
    let Ok(conn) = try_new_mutex(None()) else { return 1; };
    let first = Client { conn: conn };
    let second = first;                 // the same lock
    match send_text(second, "hello") {
        Ok(_) => print_str("sent"),
        Err(_) => print_str("no connection"),   // no connection
    };
    0
}
```

- Use `match guard.value { Some(stream) => .. }`. With `let Some(stream) = guard.value else { .. };` the stream moves out of the lock: the call works, then the connection closes, and the next `lock` returns `Err(Closed)`.
- After an early close, put `None()` into the lock, as `close` does. Without that line the lock is closed as well.
- Hold the lock for a request and its answer. Then the requests of two tasks do not mix.
- `Mutex[TcpStream]` is enough when each client has a connection: pass `guard.value` to the calls. `tcp_close(guard.value)` closes it for every copy, and the next `lock` returns `Err(Closed)`. A `ByteStream` of `std.tls` in the lock takes TCP and TLS.

[`examples/io/shared_connection.liy`](../../examples/io/shared_connection.liy) has the complete client with a server and an error in the middle. To give a listener to several tasks, use an `Arc`, see [Memory](../reference/memory.md#what-is-freed-and-when).

## Rust Habits That Are Not Needed

| Rust | Liyana |
|---|---|
| `fn show(user: &User)`, `show(&user)` | `fn show(user: User)`, `show(user)`. A function that only reads the parameter borrows it, without a count or a copy. `&User` is not a type (`E1325`), and `&user` for a `User` parameter is `E1214`. |
| `user.clone()`, `clone(user)` | Use `user` again; a copy shares the storage. `clone` is only a method of the trait `Clone` of `std.traits`, for generic code. Without it `user.clone()` is `E1228`, and `clone(user)` is `E1218`. |
| Lifetimes, `fn pick<'a>(..)` | Nothing to write; `<'a>` is `E1325`, with a fix that removes it. |
| `move \|\| ..` | `\|\| -> Int { .. }`; `move` is `E1325`, with a fix that removes it. A closure shares the data it captures and takes over unique values. |
| `drop(value)` | A block around the value; the function `drop` does not exist (`E1218`), and `value.drop()` is `E1374`. |
| `fn push(list: &mut Vec<Int>, ..)`, `push(&mut list, ..)` | `fn push(list: RefMut[Vec[Int]], ..)`, `push(&mut list, ..)`, or return the new value: `list = push(list, 1)`. See [Changing a Value of the Caller](#changing-a-value-of-the-caller). |
| `Rc<T>` for a value with several users | Use the value several times; data is counted already. |

`&x` creates a `Ref[T]`, the address of `x`. A parameter of type `T` that is only read is passed in the same way, so do not write `Ref` to save a copy.

```liyana
import std.string;
import std.vec;

struct User { name: String, tags: Vec[String] }

fn width(user: User) -> Int { string.len(user.name) }

fn with_tag(user: User, tag: String) -> User {
    User { name: user.name, tags: vec.push(user.tags, tag) }
}

fn main() -> Int {
    let user = User { name: "ada", tags: [] };
    let admin = with_tag(user, "admin");
    let name_width = || -> Int { width(user) };
    name_width() + width(admin) + vec.vec_len(admin.tags) - vec.vec_len(user.tags)
}
```

## Avoid Hidden Copies

A second owner of data is not an error, but the next change of the value then copies it. Three tools show this:

- `liyana check --report-shares --json` lists the places where a value gets a second owner. It does not list allocations: `text = add(text, word)` in a loop, with `text + word` in `add`, copies the whole text in each turn and is no share. Use `text += word` there.
- `liyana check --report-ownership --function <name> --json` lists what a call of one function can cost, also in the functions that it calls: `possible` has the operations, `witnesses` the calls that lead to them, and `sites` the places in the function itself. `unknown` has the reasons for code that the compiler does not know; do not read it as "costs nothing". See [The Ownership Report](../agent-tooling/ownership-report.md).
- `#[no_share]` before a function makes such a place in its body an error, `E1372`. It does not look into the functions that are called. Use it where a copy would be too slow.

After a change, compare the costs instead of reading all of them again. Save the full report before and after, and `liyana diff --ownership` has each function that is worse, with the reason and the place:

```bash
liyana check --report-ownership=full --json > before.json
# ... change the program ...
liyana check --report-ownership=full --json > after.json
liyana diff --ownership --before before.json --after after.json --json
```

Go through `functions` in their order, and start with the function in `begins_in`: when it is as before, its callers are too. A change of `kind` `share_added` has `later_use` and `hints`. An answer that changed from `absent` to `unknown` is worse, and not the same. Exit code `2` means that nothing was compared. See [the guide](../agent-tooling/commands/liyana-diff.md#compare-two-ownership-reports).

```liyana error=E1372
import std.vec;

#[no_share]
fn append(lines: Vec[String], line: String) -> Int {
    let more = vec.push(lines, line);           // `vec.push` keeps `lines`
    vec.vec_len(more) - vec.vec_len(lines)      // and here it is read again
}

fn main() -> Int { append([], "a") }
```

Read the value before the call that keeps it:

```liyana
import std.vec;

#[no_share]
fn append(lines: Vec[String], line: String) -> Int {
    let before = vec.vec_len(lines);
    let more = vec.push(lines, line);
    vec.vec_len(more) - before
}

fn main() -> Int { append([], "a") }
```

### Check the Costs of a Patch

A build can be green and the program slower, or a promise gone. For a function where speed matters:

1. **Save.** Write the full report of the project to `before.json`, as above.
2. **Apply** the patch in a copy of the project, or make a checkpoint first (`liyana checkpoint create`). Never change `before.json` afterwards.
3. **Check.** `liyana check` and `liyana test` have to pass. Do not take `#[no_share]`, `#[no_alloc]`, `#[no_copy]` or `#[no_rc]` away to get there.
4. **Compare both ways.** `liyana diff --semantic <old file> <new file> --fail-on-breaking` finds a promise that is gone (`cost_contracts_changed`), also when the costs are still the same. `liyana diff --ownership … --fail-on-regression` finds new costs, also in functions without a promise.
5. **Find the cause.** Take the first function that is `worse`. `liyana context --for function <name> --ownership --json` has its places, the most important ones first, and `evidence` with the command for all of them.
6. **Repair, then start again with step 3**, until both comparisons have nothing to say.

Follow a hint only when the program still does the same in the same order. Moving `let before = list[i];` up is fine. Do not move a call that writes, can panic, waits for a lock or ends a value with `drop`: accept the copy, or build a new value.

[`check_costs_of_patch.py`](../../examples/agent/check_costs_of_patch.py) does these steps with [a small project](../../examples/e7/ownership_patch/src/main.liy). It reads only fields, and never a text for people.

## Promise That a Function Never Allocates

`#[no_alloc]` before a function is checked together with everything that it calls. Use it for a reader or a step of a loop that runs very often.

```liyana error=E1382
import std.string;

fn label(number: Int) -> String { f"row {number}" }

#[no_alloc]
fn width(number: Int) -> Int { string.len(label(number)) }

fn main() -> Int { width(1) }
```

The spans of the error are the calls from the function to the memory. Let the caller make the value, and only read it here:

```liyana
import std.string;

fn label(number: Int) -> String { f"row {number}" }

#[no_alloc]
fn width(text: String) -> Int { string.len(text) }

fn main() -> Int { width(label(1)) }
```

- `vec.push` and `text += word` can grow, so they break the promise also when the storage is large enough. `v[i] = value` breaks it too, because it copies the vector first when a second variable has it. A field of a struct behind a `RefMut` can change.
- An `async fn` cannot have the attribute: each call makes a frame. Write it before the functions that the `async fn` calls.
- `E1385` means "not proven": the function reaches C code, the system, or a function value that the compiler does not know. Do this work outside of the function.
- Arithmetic and `v[i]` are fine: the way into a panic does not count.
- A generic function that nothing uses gets the warning `E1385`. Call it in a `#[test]` function.
- `#[no_copy]` (`E1383`) allows new values and forbids copies of a text or of elements. `#[no_rc]` (`E1384`) forbids each second owner and each value that ends in the function. Add them only where the counts or copies are the problem: `#[no_alloc]` finds the same places in most functions.

Examples to run: [`no_alloc.liy`](../../examples/core/no_alloc.liy), [`cost_promises.liy`](../../examples/core/cost_promises.liy), [`box_list.liy`](../../examples/core/box_list.liy), [`box_tree.liy`](../../examples/core/box_tree.liy), [`box_expression_ast.liy`](../../examples/core/box_expression_ast.liy), [`no_share.liy`](../../examples/core/no_share.liy), [`borrowed_parameters.liy`](../../examples/core/borrowed_parameters.liy), [`handle_ownership.liy`](../../examples/core/handle_ownership.liy), [`drop_single_owner.liy`](../../examples/core/drop_single_owner.liy). Values out of a vector: [`take_from_vec.liy`](../../examples/core/take_from_vec.liy). Errors: [`explicit_drop_invalid.liy`](../../examples/core/explicit_drop_invalid.liy), [`moved_by_call_invalid.liy`](../../examples/core/moved_by_call_invalid.liy), [`no_share_invalid.liy`](../../examples/core/no_share_invalid.liy), [`no_alloc_invalid.liy`](../../examples/core/no_alloc_invalid.liy).
