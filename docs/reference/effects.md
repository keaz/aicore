# Effects Reference

See also: [Expressions](./expressions.md), [Contracts](./contracts.md), [Modules](./modules.md)

This page documents declared effect syntax and enforcement. The Rust compiler implements it: `src/effects.rs` and `src/type_names/effects.rs` (names), `src/typecheck.rs` (rules) and `src/totality.rs` (loop and recursion facts). The frozen self-host checker does not know `panic`, `diverge`, `total` or declared effects.

## Grammar

```ebnf
effects_clause  = "effects" "{" effect_name ("," effect_name)* ","? "}" ;
capabilities_clause = "capabilities" "{" capability_name ("," capability_name)* ","? "}" ;
effect_name     = module_path ;   (* `io`, `db`, or with the module: `storage.db` *)
capability_name = module_path ;
effect_decl     = "effect" ident ";" ;
effect_param    = "effect" ident ;            (* after the type parameters: `[T, effect E]` *)
fn_type         = "Fn" "(" ( type ("," type)* )? ")" "->" type effects_clause? ;

fn_decl         = "total"? "unsafe"? "fn" ident ... "->" type effects_clause? capabilities_clause? ... block ;
async_fn_decl   = "async" "fn" ident ... "->" type effects_clause? capabilities_clause? ... block ;
extern_fn_decl  = "extern" string "fn" ident "(" params ")" "->" type extern_effects
                  (requires_clause | ensures_clause)* ";" ;
extern_effects  = "effects" "{" ( effect_name ("," effect_name)* ","? )? "}" ;
```

## Semantics and Rules

- Functions are pure by default when no `effects { ... }` clause is present.
- The effects of the language are fixed by `KNOWN_EFFECTS`. A program can add [its own](#declared-effects).
  - `io`, `fs`, `net`, `time`, `rand`, `env`, `proc`, `concurrency`
  - the control effects `panic` and `diverge` (see [Panic and divergence](#panic-and-divergence))
  - the control effect `change`, in the types of function values only (see [The effect `change`](#the-effect-change))
- Frontend normalization canonicalizes effect signatures:
  - unknown effect names are rejected
  - duplicate effect names are rejected
  - accepted effect sets are sorted by name, and equal names by module
- Frontend normalization canonicalizes capability signatures:
  - unknown capability names are rejected
  - duplicate capability names are rejected (`E2008`)
  - accepted capability sets are sorted deterministically
- Direct-call rule: callee declared effects must be a subset of caller declared effects. For a function value they are in [its type](#effects-in-function-types).
- Drop rule: a function needs the effects of the `drop` methods that run in it, see [Effects of `drop` methods](#effects-of-drop-methods).
- Trait rule: a method of an `impl` can have fewer effects than the method of the trait, but not more (`E1108`). Which of the two sets a call needs is in [Default method bodies](./generics.md#default-method-bodies).
- Transitive rule: call-graph closure is analyzed; if caller can reach an effect transitively, that effect must be declared on the caller.
- Capability rule: a function needs `capabilities { ... }` when it uses a function that has the clause, see [Capabilities](#capabilities).
- Contract purity rule: `requires`, `ensures`, and struct `invariant` expressions are pure contexts; effectful calls inside them are rejected.
- Async does not bypass effect accounting:
  - calling `async fn` still contributes the callee effect set
  - `await` does not erase effect obligations
- A call that closes, joins or consumes a handle is the last use of it. A use afterwards is `E1277`:
  - `IntMutex`, `FileHandle`, `TcpStream`, `UdpSocket`, `TlsStream` and `ProcHandle` have one owner, and `close_mutex`, `file_close`, `wait` and the other closing functions take them over
  - `Sender[T]`, `Receiver[T]` and `Task[T]` are shared, and `close_sender`, `close_receiver`, `join`, `join_value`, `join_task` and `cancel_task` use up the variable that they get; see [Ownership of resource handles](./memory.md#ownership-of-resource-handles)
- Diagnostics are stable and machine-readable: `E2001`..`E2010` for effect, capability and `extern` checks, `E2012`..`E2015` for [total functions](#total-functions), `E2016`..`E2020` for [effects in function types](#effects-in-function-types), `E1379` for [`change`](#the-effect-change), and [of `drop` methods](#effects-of-drop-methods), `E2021`..`E2024` for [declared effects](#declared-effects), and `E2009`, `E1108` and `E2030` for [capabilities](#capabilities).

## Capabilities

`effects { fs }` says that a function uses files. **`capabilities { fs }` says that it can use every file of the computer.** A function that works only on values it gets, such as an open file, has the effect and needs no capability (VERIFY-T11, #497):

```aic
import std.fs;
import std.io;
import std.string;

// Any path is possible here.
fn open(path: String) -> Result[FileHandle, FsError] effects { fs } capabilities { fs } {
    fs.open_read(path)
}

// Reads the file that the caller opened, and no other.
fn first_line(file: FileHandle) -> String effects { fs } {
    match fs.file_read_line(file) {
        Ok(Some(line)) => line,
        _ => "",
    }
}

fn main() -> Int effects { fs, io } capabilities { fs, io } {
    let Ok(file) = open("/dev/null") else { return 1; };
    print_int(string.len(first_line(file)));
    0
}
```

**A function needs a capability when it uses a function that has it** (`E2009`). It uses the function when it

- calls it, by its name, as a method, through a bound or through a `dyn` value,
- writes its name as a value,
- does one of the two in a closure,
- lets a value go whose [`drop` method](#effects-of-drop-methods) has the capability.

The other rules:

- **In `std` a function has the clause when it takes a path, an address or a command, or makes something from nothing**: `fs.read_text(path)`, `net.tcp_connect(addr, 100)`, `proc.run(command)`, `env.get(key)`, `time.now_ms()`, `rand.random_bool()`, `print_int(x)`, `concurrent.try_channel()`. The functions on a file, a socket, a process, a channel or a lock have none. A receive with a timeout reads the clock for itself, so it has the effect `time` and no `capabilities { time }`.
- The functions of `std.io` on a `Reader` or a `Writer` have `capabilities { io }`. Everybody can write `Reader::ReadStdin`, so the value is no proof of a right.
- **Methods follow the same rule**, also `drop` methods and default bodies. The clause of a default body is the one of the method in the trait.
- **A method of an `impl` cannot have a capability that the method of the trait does not have** (`E1108`). So a trait without the clause says: each `impl` works with what it has inside.
- **Who writes a closure needs the capability, and who calls it does not.** The closure carries the right with it, as an open file does. The same holds for the name of a function as a value. A `Fn` type has no `capabilities` clause (`E2019`).
- **An `extern` function has no clause**, so each of its effects needs the capability at the caller. The same holds for an intrinsic outside of `std`.
- For a [declared effect](#declared-effects) the author decides: the function that does the work has `capabilities { db }`, or it has only `effects { db }` when everybody may call it.
- `panic` and `diverge` are no capabilities (`E2007`).
- **A clause that is too large is valid.** `aic check --warn-unused` reports it (`E2030`), and the fix makes it smaller. It does not report the methods of traits and declared effects.

```aic error=E2009
import std.fs;

fn is_there(path: String) -> Bool effects { fs } { fs.exists(path) }

// Who writes the closure needs `capabilities { fs }`, not `ask`.
fn checker(path: String) -> (Fn() -> Bool effects { fs }) { || fs.exists(path) }

fn ask(check: Fn() -> Bool effects { fs }) -> Bool effects { fs } { check() }

fn main() -> Int { 0 }
```

`aic diag apply-fixes` writes the missing clauses, also the one in the trait.

**The clause protects against mistakes, not against hostile code.** `extern "C" fn unlink(path: String) -> Int32 effects { };` lets a function without any effect delete a file, because the compiler cannot look into C. `aic run` refuses such a program when its [sandbox](../security-ops/sandbox-operations.md#c-code-is-refused) denies something (`E5041`). Read [what the sandbox does not stop](../security-ops/sandbox-operations.md#what-the-sandbox-does-not-stop) before you run code that you do not trust.

### A directory as a value

`Dir` and `ReadDir` of `std.fs` are open directories. **A function with a `Dir` can use the files below this directory and no others**, so it needs no `capabilities { fs }`. A `ReadDir` has no method that writes (`E1228`).

```aic
import std.fs;

fn save(data: Dir, text: String) -> Result[Bool, FsError] effects { fs } {
    data.create_dir("notes")?;
    data.write_text("notes/today.txt", text)
}

fn load(data: ReadDir, name: String) -> Result[String, FsError] effects { fs } {
    data.read_text(name)
}

fn main() -> Int effects { fs } capabilities { fs } {
    match fs.open_dir("data") {
        Ok(data) => if save(data, "hello").is_ok() { 0 } else { 1 },
        Err(_) => 1,
    }
}
```

- Only two functions make a `Dir` from nothing. `fs.open_dir(path)` has `capabilities { fs }`, because any path is possible. `fs.scratch_dir()` has none: it makes a new, empty directory for temporary files, and it works in `aic test` too.
- `dir.subdir(name)` gives a smaller right, and `dir.read_only()` one that only reads. There is no way back (`E1202`, `E2102`).
- **The program checks the name when it runs.** `..`, an absolute path or a link that leads out of the directory gives `Err(PermissionDenied())`. The operating system does this check at each step of the name, so it also holds when another program changes a link at the same time.
- A `Dir` keeps no path. It stays the same directory when somebody renames it, and `env.set_cwd` does not change it.
- The directory of `scratch_dir` goes away with the value that `scratch_dir` returned, also after a panic. A `subdir` or a `read_only` view does not keep it. After `env.exit` or a crash it can stay.
- A hard link or a mounted disk below the directory counts as a part of it.
- macOS and Linux 5.6 or newer have the check. On another system `open_dir` and `scratch_dir` return `Err(Io())`, and never a weaker check.

`examples/io/scoped_directory.aic` runs, and `examples/io/scoped_directory_invalid.aic` shows the errors.

### Values of your own

A program can protect values of its own in the same way: a `pub struct` with private fields, and one function with a clause that makes it. The decision behind these rules is in [ADR 0003](../adr/0003-capabilities.md). `examples/core/capability_clause.aic` runs, and `examples/core/capability_clause_invalid.aic` shows the errors.

## Declared effects

The effects of the language say which part of the system a function touches. A program can declare effects of its own for what matters to it, such as its database, its payments or its audit log (VERIFY-T8, #493):

```aic
import std.io;

/// Reads or changes the rows of the order database.
effect db;

fn count_orders() -> Int effects { db } capabilities { db } { 40 }

// E2001 without `db`: the caller of `report` sees that it reads the database.
fn report() -> Int effects { db } capabilities { db } { count_orders() + 2 }

fn main() -> Int effects { db, io } capabilities { db, io } {
    print_int(report());
    0
}
```

- `effect db;` stands at the top level of a file, with `pub` or `pub(crate)` before it if needed. It has a name and nothing else (`E2021`). `effect` is a word of the language only there, so a function or a variable can have the name `effect`.
- Every rule on this page treats a declared effect like one of the language: `E2001`, `E2005`, contracts (`E2002`), `extern` functions, methods and trait methods. It is allowed in a `total fn`, because it does not say how control leaves a function.
- It is a capability too. When a function has `capabilities { db }`, each function that uses it needs the clause (`E2009`).
- A declared effect does not include another one. A function that writes to the database over the network has `effects { db, net }`. The effect `db` alone says that a function touches the database, and `aic check` does not know how.
- The compiler cannot see on its own that a function has a declared effect. It comes from the clauses of the functions that do the work: give them `effects { db }`, and the rules carry it to every caller.
- The names of the language cannot be declared again (`E2022`). Two declarations of one name in a module are `E1100`. Effects have a namespace of their own, so a function or a type can have the name of an effect.

### Effects and modules

An effect belongs to the module that declares it, and its name follows the rules of other items ([Modules](./modules.md)):

- Without a modifier only its module can name it. `pub(crate) effect db;` is for the modules of the package, and `pub effect db;` for all.
- Another module imports the module of the effect and writes the short name, or a path: `effects { db }`, `effects { storage.db }`, `effects { app.storage.db }`. Without the import the name is `E2102`, and the fix adds the import.
- Two modules can declare effects with one name. They are two effects: `billing.db` does not allow a call that needs `storage.db`. When a module sees both, the short name is `E2104`, and a path tells them apart. The own declaration of a module goes before an imported one. `aic` prints an effect with its module when the program has several with that name.
- Whoever can call a function must be able to write its effects. So a function that is more visible than one of its effects is `E2023`: a `pub fn` with a private effect, for example. This counts for free functions, `extern` functions, `pub` methods, and the methods of a `pub` trait. The fix changes the declaration of the effect.
- That holds over packages too. If `app` depends on `a`, and `a` on `b`, a function of `a` can have an effect of `b`. `app` can `import` the module of `b` that declares it, without `b` in its own manifest.
- The fixes for `E2001`, `E2005` and `E2009` write the name that is right in the file, and add the import when it is missing.

```aic error=E2023
effect cache;

pub fn cached_total() -> Int effects { cache } capabilities { cache } { 40 }

fn main() -> Int { 0 }
```

`aic check --warn-unused` reports an effect that no function has (`E2024`). A `///` comment before the declaration is its documentation: `aic doc`, `aic context` and the hover of the language server show it at every function with the effect.

`examples/core/user_effects/` is a runnable project with two effects in two modules; its `main_invalid.aic` shows the errors.

## Effects in function types

The type of a function value says which effects a call of the value can have (#492):

```aic
import std.io;

fn apply(f: Fn(Int) -> Int, x: Int) -> Int { f(x) }

struct Button { on_click: Fn(Int) -> Int effects { io }, clicks: Int }

fn click(b: Button) -> Int effects { io } capabilities { io } {
    let act = b.on_click;
    act(b.clicks)
}

fn main() -> Int effects { io } capabilities { io } {
    let shout = |x: Int| { print_int(x); x };     // Fn(Int) -> Int effects { io }
    click(Button { on_click: shout, clicks: apply(|x| x + 1, 1) })
}
```

- `Fn(Int) -> Int` without a clause is a pure function, as `fn f(x: Int) -> Int` is. `apply(shout, 1)` is `E2016`.
- **The effects count where the value is called**, and not where a closure is written. `click` needs `io`, because it calls `act`. A function that only returns a closure with `io` does not.
- A closure has no clause of its own (`E2019`). Its effects come from its body, as its return type can.
- A function with effects can be a value like every other one. Its clause is a part of the type of the value.
- A call of a value follows the rules for a call by name: `E2001`, and contracts, which can call only pure values (`E2002`). It needs no capability. A `total fn` cannot call a value at all (`E2013`), because no type says that a function ends.
- `panic` and `diverge` are effects here too: a closure that calls `panic(..)` is not pure. So is [`change`](#the-effect-change).

**Fewer effects fit.** A value can go where its type allows more effects than the value has: into a parameter, a `let` with a type, an assignment, a field, a result, behind a `Ref`, and into a part of a literal whose type is known, such as `Some(|x| x)` for `Option[Fn(Int) -> Int effects { io }]`. **Inside of a type the effects must be equal.** A finished `Vec[Fn() -> Int]` is no `Vec[Fn() -> Int effects { io }]`, as a `Vec[UInt8]` is no `Vec[Int]`. So the type of a collection decides which functions it takes: `vec.push(v, f)` with an `f` that prints needs a `v` of the second type, and the error has the fix for the `let` of `v`. The same holds for the parameters and the result of a `Fn` type: `Fn(Fn() -> Int) -> Int` and `Fn(Fn() -> Int effects { io }) -> Int` are two types.

The paths of an `if` or a `match`, the `break` values of a `loop` and the elements of a list literal have all effects together: `if quiet { plain } else { shout }` has `io`. For a trait, function types that differ only in their effects are one type, so two `impl` blocks for them are `E1351`.

**A clause after the return type of a function belongs to that function.** Parentheses give it to a `Fn` type that is returned:

```aic
import std.io;

fn printer(prefix: Int) -> (Fn(Int) -> Int effects { io }) capabilities { io } {
    |x| { print_int(prefix + x); x }
}

fn main() -> Int effects { io } capabilities { io } {
    let show = printer(100);
    show(1) - 1
}
```

A `Fn` type has no `capabilities` clause. `printer` needs the capability, because it writes the closure. Whoever calls the value needs only the effects, see [Capabilities](#capabilities).

`E2016` has a fix that adds the effects to the type of a parameter or a `let` in the same file. When the function does not have them itself yet, a second run of `aic diag apply-fixes` adds its clause.

```aic error=E2016
import std.io;

fn twice(f: Fn(Int) -> Int) -> Int { f(1) + f(2) }

fn main() -> Int effects { io } capabilities { io } {
    twice(|x| { print_int(x); x })
}
```

### Effect variables

A function that calls a value for its caller often does not care which effects the value has. It says so with an effect variable, `effect E`, after its type parameters:

```aic
import std.io;
import std.vec;

fn each[T, effect E](items: Vec[T], f: Fn(T) -> () effects { E }) -> () effects { E } {
    for item in items { f(item); };
}

fn total(items: Vec[Int]) -> Int { vec.fold_vec(items, 0, |sum, x| sum + x) }   // no effects

fn main() -> Int effects { io } capabilities { io } {
    let items = [20, 22];
    each(items, |x| print_int(x));      // `E` is `io`
    total(items) - 42                   // the variable of `fold_vec` is empty
}
```

- The variable can stand in the `effects` of the function and in the `Fn` types of its signature and body, alone or beside other names: `effects { concurrency, E }`. In the function it is an effect like others: a call of `f` needs it.
- A call never writes it. `each::[Int](items, f)` has one type argument. The compiler takes the smallest set that fits: all effects of the arguments whose types name `E`, without the names that stand beside `E` there.
- Two arguments can need two values, because inside of a type the effects must be equal: `a: Option[Fn() -> Int effects { E }]` and `b: Option[Fn() -> Int effects { E }]` with `io` in one and nothing in the other. That is `E2017`.
- It is no capability (`E2019`). The function that makes the argument has the capability.
- Some parameter type must use it, otherwise no call can say what it is (`E2020`). The associated type of a bound can say it too: `S: Source[Item = Fn(Int) -> Int effects { E }]`.
- A method and a method of a trait can have effect variables. The method of the `impl` has the same number of them, and they go by their place, not by their name.
- Structs, enums, traits, `impl` heads and `type` aliases have none (`E2019`). A field has fixed effects, or the type parameter of the struct is the whole function type: `Holder[Fn() -> Int effects { db }]`.
- A function with an effect variable cannot be a value (`E1282`), as a generic one cannot. Wrap the call in a closure.

`std` uses effect variables where it takes a function: `Option`, `Result`, `std.vec` and `std.concurrent`. A task runs its closure later and in another thread. The effects count for the function that hands the closure over. `panic.catch` and the functions that start a task take the effect `panic` away, because no panic leaves them: `body: Fn() -> T effects { panic, E }` with `effects { E }` for the function.

`iter.map` and `iter.filter` of `std.iterator` take pure closures only: the iterator that they return keeps the closure in a field, and a field has no effect variable. Use a `for` loop.

`examples/core/effect_polymorphism.aic` runs, and `examples/core/effect_polymorphism_invalid.aic` shows the errors.

### The effect `change`

`Fn() -> Int` without a clause promises that two calls have the same result and leave nothing behind. A closure that changes something it captured cannot promise this. Its type has the effect `change` (#549):

```aic
import std.io;
import std.map;

fn counter() -> (Fn() -> Int effects { change }) {
    let calls: Map[Int, Int] = map.new_map();
    || -> Int {
        map.insert(calls, map.size(calls), 0);
        map.size(calls)
    }
}

fn sum(next: Fn() -> Int effects { change }) -> Int { next() + next() }

fn main() -> Int effects { io } capabilities { io } {
    println_int(sum(counter()));    // 1 + 2
    0
}
```

- A closure has it when it changes a captured `Map` or `Set`, or any value through a captured `RefMut` (`*total = *total + n`), and when it calls a captured closure that has it. A closure that changes only its arguments, or a map that it made, does not have it.
- A place without `change` in its type does not take such a closure: `fn pure(next: Fn() -> Int)` and `pure(counter())` are `E2016`. The help shows both ways out, the effect in the type or an effect variable.
- An [effect variable](#effect-variables) takes it as every other effect. So `vec.map_vec` and the other functions of `std` work with these closures.
- **It ends in a named function.** `sum` and `main` do not declare it. For a function, the [signature shows what it changes](./memory.md#changes-of-a-map-or-set-of-the-caller): a `RefMut`, or a changed value as the result. `effects { change }` on a function is `E1379`.
- A contract cannot call a value with `change` (`E2002`).
- It is no capability, and a program cannot declare an effect of its own with this name (`E2022`).
- `panic.catch` takes closures with `change` for a captured map. A captured `RefMut` stays `E1340` there.

A function without effects can still move the position of a `ByteBuffer` of its caller. The signature does not show it, see [What the rule does not cover](./memory.md#changes-of-a-map-or-set-of-the-caller).

## Effects of `drop` methods

No call in the program names a [`drop` method](memory.md#ownership-of-resource-handles). The owner of the value runs it, so **a function needs the effects of every `drop` method that runs in it** (#492). `E2001` stands at the place, with the name of the variable and the type that has the method:

```aic error=E2001
import std.io;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Lease { id: Int }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } { print_int(self.id) }
}

fn quiet() -> Int {
    let g = Lease { id: 1 };    // 'g' goes away in 'quiet', and the `drop` method of 'Lease' requires `io`
    g.id
}

fn main() -> Int { quiet() - 1 }
```

A clause solves it, as for a call: `fn quiet() -> Int effects { io } capabilities { io }`. The other way is to give the value away, for example as the result.

| In the function | Does it run `drop`? |
|---|---|
| `fn desk(l: Lease) -> Int { l.id }` reads a parameter | No, the caller keeps the value. |
| `let g = l;` or `Some(l)` for a parameter `l`, and the function only reads the result | No, that is a second name for the value of the caller. |
| `let v = [l];`, `vec.push(v, l)`, or anything else that [takes the parameter over](memory.md#ownership-of-resource-handles) | Yes, when nothing takes `v` over. |
| `fn make() -> Lease { Lease { id: 1 } }` returns the value | No, the caller gets it. |
| A local that nothing takes over, `let _ = make();`, `make().id` | Yes. |
| `slot = make();` | Yes, for the old value, unless it moved before. |
| `let p = make_pair(); p.a` as the result | Yes, for the other parts of `p`. |
| `fn first(p: Pair) -> Lease { p.a }` | No, the caller keeps the other parts of `p`. |
| `for l in v { .. }` | Yes, for the items that the body does not give away. |
| `if keep { Some(l) } else { None }` | Yes, on the path that does not keep `l`. |
| `Ok(pair(make(), read()?))` | Yes, for the value of `make()` when `read()` fails. `let n = read()?; Ok(pair(make(), n))` runs none. |
| `async fn desk(l: Lease) -> Int { l.id }` | Yes, an `async fn` owns its parameters. |

- **The parts of a value count**: a field, a payload, an element, and what an `Option`, a `Vec`, a `Box`, a lock, a task or the receiver of a channel has inside.
- **The method of the `impl` counts**, not the one of the trait. An `impl` can have [fewer effects than its trait](#semantics-and-rules).
- **Behind a type parameter the caller needs the effects.** `fn swallow[T](x: T) -> Int { let kept = [x]; kept.len() }` needs none, because `T` has none. The compiler knows that the function lets a `T` go, so a call with a `Lease` needs `io`. The same holds for `S::Item` of a type parameter `S`, and for functions of `std` such as `vec.clear`.
- **A method of a trait stands for all its implementations.** With `d: dyn Shelf` or `[T: Shelf]`, the caller gives an argument away when one of them takes it over. Where another one only reads it, the value goes away after the call, so the caller needs the effects.
- **A default body has its clause in the trait.** An `impl` that inherits the method cannot add effects, so `E2001` stands at the `impl` and names the method of the trait.
- **A `total` function** runs a `drop` method like a call. So the method must be `total` too (`E2013`), it must not have `panic` or `diverge` (`E2012`), and it must not lead back to the function (`E2014`). A `decreases` clause does not help there, because the end of a value hands no measure over. A `dyn` value counts with the `drop` methods of all types that implement the trait, and a closure with those of the values that closures of the program captured.
- **A contract is pure**, so no value with such a `drop` method can go away in `requires`, `ensures`, `invariant` or `decreases` (`E2002`): `requires open(n).id > 0` makes a lease and lets it go. A clause does not let its parameters and `result` go, so `requires l.id > 0` is fine.
- **A panic does not count.** It releases everything on its way and can come from nearly every line.
- **A handle of `std` does not count.** The end of a `FileHandle` closes it without an effect, as the end of a `String` releases its memory. Only written `drop` methods count.

**A function value and a `dyn` value hide the type of what they own**, so their own types show the effects:

- A closure that owns a value has the effects of its `drop` method, also when its body does not use them. `Fn() -> Int` does not take such a closure (`E2016`).
- A named function that is used as a value owns its arguments, also the ones that it only reads. So `desk` of the table has the type `Fn(Lease) -> Int effects { io }` in `Some(make()).map(desk)`, although a call `desk(l)` needs no effect.
- A value can become a `dyn` value only when a method of the trait, or of one of its supertraits, declares the effects of its `drop` method. Otherwise it is `E2018`.

```aic error=E2018
import std.io;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
trait Named { fn id(self: Self) -> Int; }
struct Lease { number: Int }
impl Drop[Lease] {
    fn drop(self: Lease) -> () effects { io } capabilities { io } { print_int(self.number) }
}
impl Named[Lease] { fn id(self: Lease) -> Int { self.number } }

fn hide(l: Lease) -> dyn Named { l }    // nothing in `dyn Named` says that its end needs `io`

fn main() -> Int { 0 }
```

**Limit:** a function that gets such a function value or `dyn` value, never calls it and lets it go runs the `drop` method without the effect in its own clause. The effect is in the type of its parameter then. To need it in the clause too would be wrong for nearly every function with a callback.

`examples/core/drop_effects.aic` runs, and `examples/core/drop_effects_invalid.aic` shows the errors.

## Foreign (`extern`) functions

The checker cannot see inside C code, so an `extern` declaration must state its effects. Callers then inherit them through the normal rules above. This closes the hole where a pure function could print through `puts` inside `unsafe { ... }` (VERIFY-T7, #488).

- Every `extern "C" fn` declaration needs an `effects { ... }` clause. A declaration without one reports `E2010`.
- `effects { }` (empty) declares a pure C function, such as `abs`. It is a trusted claim, like the effects on an `intrinsic fn`: the compiler cannot verify it, so only use it for functions with no observable side effects.
- Extern effects use the same names as other functions (`E2003` for an unknown name, `E2004` for a duplicate).
- `requires` and `ensures` clauses can follow the effects: see [Contracts of C functions](./contracts.md#contracts-of-c-functions).
- `capabilities` stay off extern declarations (`E1066`). Authority belongs to the callers: the direct-call rule (`E2001`), the transitive rule (`E2005`), the [capability rule](#capabilities) (`E2009`) and contract purity (`E2002`) apply to an extern call exactly as to any other call.
- `unsafe` still marks the call boundary (`E2122`); it does not waive effects.

Design note: the alternative was one implicit `ffi` effect on every extern call. Declared per-function effects were chosen because they reuse the existing effect and capability names, let a pure C helper stay callable from pure code, and tell callers what the foreign code actually does (`io`, `fs`, `net`, ...) instead of one opaque bucket.

```aic
extern "C" fn putchar(c: Int32) -> Int32 effects { io };
extern "C" fn abs(x: Int32) -> Int32 effects { };

fn magnitude(x: Int32) -> Int32 {
    unsafe { abs(x) }              // pure: allowed in a pure function
}

fn newline() -> Int32 effects { io } capabilities { io } {
    unsafe { putchar(10i32) }      // without `effects { io }` this reports E2001
}
```

Runnable example: `examples/core/extern_effects.aic`.

## Panic and divergence

Two effects describe how control can leave a function instead of what it touches (VERIFY-T2, #487):

- `panic`: the function may panic on purpose. A panic ends the task that it comes from, or the program when that is `main`, and releases everything on its way ([Panics](memory.md#panics)). `std.panic.catch` stops it earlier, but does not remove the effect: a function with `panic.catch(|| io.panic("no"))` declares `panic` too. `std.io.panic(msg)` has `effects { panic }`, so every function that can reach an explicit panic declares it, through the direct-call (`E2001`) and transitive (`E2005`) rules. A function that can fail no longer needs `io` for it, so it can stay otherwise pure.
- `diverge`: the function may never return. A `loop` (or `while true`) that no `break`, `return` or `?` can leave requires `diverge` (`E2001` at the loop and on the function), and callers inherit it like any other effect. Loops inside closures count for the closure, and a `break` of a nested loop does not leave the outer one.

Neither effect is a capability. Both are rejected in contracts like any other effect (`E2002`).

`unreachable(msg)` is a builtin for code that must never run: it needs no import, never returns (so it fits any expected type, for example a `match` arm) and panics with `msg` when it does run. It has the `panic` effect. The machine-applicable fix for a non-exhaustive `match` adds arms that call it (DIAG-T2, #465); see `aic diag apply-fixes` in `docs/cli-contract.md`.

```aic
import std.io;

fn checked(x: Int) -> Int effects { panic } {
    if x < 0 { panic("negative input") } else { x }
}

fn serve_forever() -> () effects { diverge } {
    loop {
        ()
    }
}
```

What the effects do not track: run-time traps that every function can hit without declaring anything (integer overflow, division by zero, a shift by too many bits, an index out of range, a failed run-time contract check), and loops or recursion that end only for some inputs. Use a `total` function when a caller needs the guarantee that a call returns.

## Total functions

`total fn` (or `total unsafe fn`, with `pub` before it, also on impl methods) declares that the function returns a value for every input that satisfies its `requires`: it never panics and never runs forever. `total` is a contextual keyword, so it stays usable as a name (`let total = 0;`). It cannot mark `async fn`, `extern` or `intrinsic` declarations, or trait method signatures (`E1371`).

The checker accepts a total function only when every part of its body is known to finish:

| Rule | Code |
|---|---|
| It does not declare `panic` or `diverge`, and calls no function that has either. | `E2012` |
| It calls only `total` functions and methods, enum variant and struct constructors, casts, and the integer `wrapping_*`/`checked_*`/`saturating_*` and conversion methods. Closures, function values, trait and `dyn` methods and functions without `total` are rejected. The same holds for the `drop` methods of the values that go away in it. | `E2013` |
| Its loops are `for i in a..b` or `for i in a..=b` (the counter only grows toward an end fixed at the start), or `while` loops with a `decreases` clause that the compiler proves. The same holds for recursion, a call that leads back to the caller through total functions: each function needs a proved `decreases` clause. `loop` and `for` over an iterator are rejected. See [Contracts](./contracts.md#loops). | `E2014` |
| No operation can trap: integer `+`, `-`, `*`, unary `-` and `op=` must provably fit their type; `/` and `%` need a divisor that cannot be zero (and, for signed types, cannot be `-1` while the dividend can be the minimum); `<<`, `>>` and `>>>` need an amount from 0 to the number of bits minus 1, such as `n & 63`; no indexing or element assignment; no call to a function whose `requires` stays a run-time check, unless the compiler proves the clause for this call; no own `ensures` that stays a run-time check; no new struct with an `invariant` or [refinement type](./types.md#refinement-types) without such a proof for its values, and no change of one, also by a `&mut self` method on a part of it; no `assert`; no [constant of a trait](./generics.md#associated-constants) that an `impl` with type parameters computes with arithmetic, because its value is not known before the program runs. | `E2015` |

Overflow and division are proven with the facts code generation uses to drop checks: integer literals, the declared type of a local or parameter (`UInt8` is `0..=255`), a cast of a local (`b as Int`), division or remainder by a literal, and `requires` bounds on parameters that the body never rebinds or assigns (`requires n >= 0 && n <= 1000`). The compiler also uses the conditions on the way to the operation, and the invariants of loops: `i += 1` is fine below `while i < n`, and `a % b` after `if b <= 0 { return a; }`. A field and a call result count with their type's full range. Write `wrapping_*`, `checked_*` or `saturating_*` when no such bound exists.

```aic
total fn clamp(x: Int, lo: Int, hi: Int) -> Int {
    if x < lo { lo } else if x > hi { hi } else { x }
}

total fn sum_to(n: Int) -> Int requires n >= 0 && n <= 1000 {
    let mut total = 0;
    for i in 0..=n {
        total = total.saturating_add(i);
    };
    total
}

total fn gcd(a: Int, b: Int) -> Int decreases b {
    if b <= 0 { a } else { gcd(b, if a < 0 { 0 } else { a % b }) }
}

total fn half(n: Int) -> Int requires n > 1 { n / 2 }

total fn half_or_zero(n: Int) -> Int {
    if n > 1 { half(n) } else { 0 }
}

total fn count_to(n: Int) -> Int {
    let mut i = 0;
    while i < n invariant i >= 0 decreases n - i { i += 1; }
    i
}
```

Limits of the current rules, each tracked by a later roadmap item:

- A measure that only a check at run time could confirm is not enough, also when `aic check --solver` proves it.
- A call of a function with `requires` clauses needs a proof of the compiler, as in `half_or_zero` above. A proof by `aic check --solver` does not count. The called function still checks its clauses at run time, but the check cannot fail there. The compiler knows what the conditions, the `requires` clauses and the `ensures` clauses of called functions say about integers, and what a pattern says about the names in it, such as `x` in `Some(x @ 1..=9)`. For another clause, such as `requires name.len() > 0`, an `Option` or a `Result` as the return type is the way to say that an argument is wrong.
- The compiler does not take the `invariant` of an argument as a fact, because a panic can leave a struct that breaks it.
- In std only the `Option` and `Result` methods that take no closure are `total` (`unwrap_or`, `is_some`, `is_none`, `ok_or`, `or`, `zip`, `is_ok`, `is_err`, `ok`, `err`). Collection and string functions are backed by runtime intrinsics, which cannot be marked `total`, so total code works on integers, `Bool`, `Char`, `Option`, `Result`, and user structs and enums.
- Allocation failure and stack exhaustion still stop the program.

Runnable example: `examples/core/total_functions.aic`. The errors about `drop` methods are in `examples/core/total_drop_invalid.aic`.
