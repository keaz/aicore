# Modules and Imports Reference

See also: [Syntax](./syntax.md), [Expressions](./expressions.md), [Architecture](../architecture.md)

This page documents module/import behavior from package loading, resolution, and call visibility checks. The `liyana` CLI implements them in `src/package_loader.rs` (entry and import loading), `src/toolchain.rs` (std roots), `src/resolver.rs` (namespaces, visibility, aliases) and `src/typecheck.rs` (call resolution).

## Grammar

```ebnf
module_decl      = "module" module_path ";" ;
import_decl      = "import" module_path ";" ;
module_path      = ident ("." ident)* ;

qualified_call   = module_ref "." ident "(" arg_list? ")" ;
module_ref       = module_path | ident ;   (* the full path `util.math`, or its last segment `math` when no other import ends in it *)
unqualified_call = ident "(" arg_list? ")" ;
visibility       = "pub" | "pub" "(" "crate" ")" | "priv" ;   (* before `fn`, `struct`, `enum`, `trait`, `impl`, `effect` *)
```

## The Ending Of A Source

A source file ends in `.liy`. The ending `.aic`, from before the language had the name Liyana, has the same meaning until version 1.0 ([rules](../compatibility-migration-policy.md#the-rename-to-liyana)). So `app/math.liy` below means `app/math.aic` too, and `src/main.liy` means `src/main.aic`.

- Files with both endings can import each other, in one package and across packages.
- `app/math.liy` next to `app/math.aic` is the error `E2105` when the program uses one of them, also for the main file and also when they declare two modules. The message names both files. Delete the one that is out of date, or give one of them another name. A symbolic link from one name to the other is one file, and no error.
- `main = "src/main.aic"` in the manifest does not find `src/main.liy`. The error `E2131` shows the line to write.
- A command without a path, such as `liyana build`, uses the main file that is there.

## Semantics and Rules

- Entry loading starts from:
  - file input path, or
  - directory input resolved to `liyana.toml` main entry, else `src/main.liy`
- The project root is the nearest directory at or above the entry file that contains `liyana.toml`. Without a manifest it is the entry file's own directory.
  - Every way to write the entry path gives the same root: `liyana build` (`src/main.liy`), `liyana build ./src/main.liy`, `liyana build .`, an absolute path, `liyana build main.liy` inside `src/`, and `liyana build ../src/main.liy` from another directory of the project. The search starts from the working directory for a relative path, and a `..` in the path leaves the directory before it.
  - The search follows the path as written, so a symlinked source directory belongs to the project that contains the link. Only when no `liyana.toml` is found that way does the search repeat from the real path, with symlinks resolved. The working directory is always its real path: inside a symlinked `src/`, `liyana check main.liy` sees only the link's target, so pass the project directory or an absolute path there.
  - All commands that take an entry path, a directory or `--project` use this root, also for the lockfile, dependencies, `[native]` paths, `[metrics]` limits and the `.liyana-cache/` directory. `examples/core/relative_entry_paths/` is a runnable project for it.
- `liyana check` of a directory with `liyana.toml` checks a package, not only a program: the main file with its imports, and then each other file under `src`, as `liyana check <file>` does.
  - So an error in a module that nothing imports is found, and a library needs no `src/main.liy`. A `main` with another name in `liyana.toml` must exist.
  - `liyana check` and `liyana check .` are the same. So are `liyana diag`, `liyana diag apply-fixes` and the `check` request of `liyana daemon` for a directory. A workspace checks each member like this.
  - A directory under `src` with its own `liyana.toml` is another package, and is left out. Files outside of `src` are checked only when something imports them, so an example that has an error on purpose belongs there.
  - `liyana check src/main.liy` checks the program with that main file, as `liyana build` compiles it. All other commands read only the program too.
  - Without `liyana.toml` a directory is only its `src/main.liy`.
- The loader parses only what the entry needs. It never walks the project directory up front, so checking a single file costs the same in a large or cluttered directory (for example `/tmp`) as in an empty one, regardless of path form or working directory.
- The entries of a package check share a list of module declarations for each resolved set of dependencies. Discovery reads the files and stops parsing at the end of the imports. The loader checks the body of an imported module even when its file name differs from the declared module name. Each new command sees edits, including changes to the lockfile.
- For example, `liyana check examples/pkg/workspace_demo --json` checks every member of the sample workspace. The output is `[]` when the check succeeds.
- Non-entry imported modules must declare `module ...;` (`E2101`).
- Import resolution order (first match wins):
  - modules already loaded, and modules declared by resolved package dependencies (not for `std.*` imports)
  - for `std.*` imports, the std roots (first match wins):
    - `LIYANA_STD_ROOT` when set
    - for an installed compiler, the shared std: `$LIYANA_HOME/toolchains/<version>/std`, with `LIYANA_HOME` defaulting to `~/.liyana`. All projects use this folder, and "go to definition" opens its files. When it is missing or empty, the compiler writes it from the files that it was built with
    - for a compiler that still runs from its build folder (`cargo run`, `cargo test`, `target/release/liyana`), the `std/` directory of its source tree. It does not look into `LIYANA_HOME`: when the source tree is gone, an import of `std` is the error `E2100`, which says so. An installed compiler never reads its source tree
  - The files of a std root can have each of the [two endings](#the-ending-of-a-source), also mixed. A file with `.liy` comes first in its folder. Two files of one module in the same folder are `E2105`
  - A std file that is not the one that the compiler was built with is reported as `E2127`. For the shared std it is an error, because nobody chose this std. For the other folders, which somebody named or edits, it is a warning. The text counts, and not the ending. No command but `liyana setup` replaces a std that is there
  - for other imports, the conventional file `<root>/a/b.liy` or `<root>/src/a/b.liy` for `import a.b;`, when that file declares `module a.b;`
  - otherwise the loader indexes the project root once, reading the declarations of the sources below it, and resolves the import by its `module` declaration. The index skips hidden files and directories (`.git`, `.liyana-cache`, `._main.liy`, ...), `target`, `node_modules`, unreadable directories and files, and visits symlinked directories at most once.
  - finally, the conventional file path even if its `module` declaration differs. That file is loaded, but its items belong to the module it declares, which the import does not name, so they are not reachable through this import.
- Only files under a std root may declare `module std.*;` (`E1314`). A module of `std` calls intrinsics and makes values out of addresses, so a folder of a project or of a package is never a std root. To work on the standard library itself, set `LIYANA_STD_ROOT` to its folder, or use a compiler from the build folder of that source tree.
- An import of `std.io` always finds the file of the standard library. When the project has a file with `module std.io;` in the place for it (`std/io.liy` or `src/std/io.liy`), or a package has such a module, nothing uses it, and the warning `E2127` names it.
- Errors in files that are never imported (syntax errors, invalid UTF-8) do not affect the check.
- Duplicate module declarations for the same module path are rejected with `E2105` when that module is imported. The conventional file counts first: one with the other ending in the other of the two folders is a duplicate, and any other file with the same module is not looked for. Duplicates of modules nobody imports are not reported. The entry file may declare the same module as another file (for example the copy `liyana test` checks); the entry shadows the other declaration.
- Import cycles are detected and reported deterministically (`E2103`, for example `import cycle detected: cy.a -> cy.b -> cy.a`).
- Resolver keeps separate namespaces:
  - value namespace: functions
  - type namespace: structs/enums/traits (equal names in two modules: see below)
  - module namespace: import aliases/full module paths
  - effect namespace: `effect` declarations. A name in `effects { .. }` and `capabilities { .. }` is looked up only there: see [Effects and modules](./effects.md#effects-and-modules)
- Within one module and namespace, duplicate declarations are rejected (`E1100`). Methods of traits are not duplicates: see [Methods with equal names](#methods-with-equal-names).
- A type has at most one `impl` of a trait with the same type arguments, over all modules of the program and its packages: a second `impl T[A]` is `E1105`, and two generic ones that fit one type are `E1351`. See [Overlaps](./generics.md#overlaps).
- Visibility: items (`fn`, `struct`, `enum`, `trait`, `impl`, `effect`) are private by default. Another module can use only items marked `pub` or `pub(crate)`; using a private item of another module is `E2102`. Std modules are exempt.
  - `pub` items are visible from every package.
  - `pub(crate)` items are visible from every module of the package that declares them, and from no other package. Using a `pub(crate)` function, method, struct, enum (its type or a variant, also in a pattern), trait (a bound, an `impl`, `dyn`, or a call of one of its methods) or field from another package is `E2102`, for example ``symbol 'dep.main.secret' is `pub(crate)` in package 'dep' and not accessible from package 'app'``. Mark the item `pub` to export it.
  - Private items follow the same rules one level lower: every use of the list above from another module is `E2102`, for example `type 'account.Entry' is private and not accessible from this module`.
  - A method of an `impl Type` block has its own modifier: without `pub` only its module calls it, also when the type is `pub`. The methods of an `impl Trait[Type]` block have none: they are visible where the trait is. The generated `Type::default()` is as visible as the type.
  - A public function can return a value of a private type. Another module can keep the value, pass it on and call its `pub` methods, but it cannot name the type, read or set a field, or match on it (`E2102`).
  - `std.json` follows the same rules: a type with a private field needs `Serialize` or `Deserialize` before another module can use its [JSON form](./json.md) (`E1319`).
  - `type` aliases and `const` items have no modifier (`E1091`); every module can use them.
  - A public trait with a private [supertrait](./generics.md#supertraits) can be used everywhere, and implemented only in the module of the supertrait.
- Package boundary: every loaded module belongs to exactly one package.
  - A file under the root of a dependency (a directory with its own `liyana.toml`, listed under `[dependencies]`) belongs to that dependency's package. When package roots nest (a dependency in `deps/util` inside the project), the deepest root that contains the file wins.
  - Every other file belongs to the project's package: the directory of the nearest `liyana.toml` above the entry file.
  - A project without `liyana.toml` is one package: the entry file's directory and every non-std module loaded from it. There `pub(crate)` and `pub` behave the same.
  - Std modules belong to no package and are exempt.
  - A package is named by `[package] name` in its `liyana.toml`, or by its directory when it has none. Diagnostics use this name.
- Direct-import visibility: each module sees its own functions, and those of the modules that it imports itself.
  - An `import` counts only for the module that has it. The imports of the main file say nothing about a name in another module, and an imported module does not pass its own imports on.
  - So a function of another module needs the import wherever its name is written alone: in a call, as a value (`apply(price)`), in a contract and in the invariant of a struct. Without the import it is `E2102`, in each module of the program. When only one module of the program has a function with the name, `liyana diag apply-fixes` adds the import to the file that needs it (for a name without a call, only where a function is expected). When several have one, the help names them, and the choice is yours.
  - A method needs no import of its module, because its type says where it is (see [Methods with equal names](#methods-with-equal-names)). The same holds for what the compiler calls itself: `drop`, the traits of an operator, a `for` loop and an f-string, and code from `#[derive]`.
  - A generic function, a default body of a trait and a contract use the names of the module that declares them, also when another module calls them.
  - `liyana check` of one file reads only that file and its imports. So a function of a module that nothing imports there is an unknown name (`E1218` for a call, `E1208` for a value), not `E2102`.
- Qualified module calls must reference directly imported modules, by full path (`util.math.f()`) or by last segment (`math.f()`). A qualifier that names no directly imported module is an unknown symbol (`E1208`).
- Unqualified function names resolve with a fixed shadowing order, so user code can reuse names that std also defines (`count`, `size`, `len`, `get`, ...):
  1. a function defined in the current module
  2. a function from a user or package (non-std) module that the current module imports
  3. a function from a std module that the current module imports
  A private function of an imported module does not count.
  If more than one candidate remains at the winning level (for example two imported user modules both define `size`, or `std.vec` and `std.map` both provide `get` and the program defines none), the call is ambiguous (`E2104`); qualify it as `module.name(...)`. The same order applies to a function used as a value (`apply(count, 1)`). Code generation lowers the call to the function the checker picked, with that function's own signature, so a user `first(v: Vec[Int]) -> Int` next to std `first[T](v: Vec[T]) -> Option[T]` builds and runs the user function; this holds when both functions are generic too.
- Method calls (`value.get()`) resolve to methods of the receiver's type and never to a free function from another module; effect and capability checks follow the method's own body. When several `impl` blocks have the method, see [Methods with equal names](#methods-with-equal-names).
- Unqualified callable names become diagnostics when ambiguous across imported modules (`E2104`).
- Equal names of types, traits and constants: two modules of a program can each declare an `Id`, and they stay two types, also when one module imports both. A value of one is never accepted for the other; messages then show the module, as in `expected 'a.util.Id', found 'b.util.Id'`. A name that is written means, in this order:
  1. a type parameter in scope (for a constant: a parameter or a local variable)
  2. the declaration of the module itself
  3. the declaration of a directly imported module. When two imports declare the name, its use is `E2104` and names both modules, for example ``type name 'Id' is ambiguous: module 'a.util' and module 'b.util' declare it``, with the help ``write `a.util.Id` or `b.util.Id` ``. This also holds for an import of the program next to one of `std`, unlike for functions: the program's own `Box` does not silently stand for the one of `std.box`.
  - The module can stand in front of the name wherever a type, a trait or a constant is written, like in a call: `let id: a.util.Id = util.Id::new(1);`, `a.util.Id { n: 1 }`, `a.util.Meters(5)`, `a.util.Shape::Circle(r) => ...`, `fn f[T: a.util.Show](x: T)`, `impl a.util.Show[Local]`, `a.util.LIMIT`. The path is the full path of a direct import, of the module itself, or the last segment of an import. A path always means that declaration: a type parameter, a variable or a type of the module with the same name does not hide it.
  - A path with a module that is not imported is `E2102`, and a name that the module does not declare is `E1228` (`E1224` in a struct literal, `E1259` for a trait). A variant needs its enum: `a.util.Shape::Dot`, not `a.util.Dot`. An unknown function or constant is `E1218` in a call and `E1208` as a value, and so is a module without a name behind it (`let m = a.util;`).
  - Only a name without a path can be ambiguous. A module can import both modules and pass their values on, as in `a.util.show(a.util.make())`, and a pattern without the name of the enum (`Dot => ...`) uses the type of the matched value.
  - The module tells the types apart, and a program has every module path once, also when it consists of several packages (`E2105`).
- Imports that share a last segment: a module can import two modules whose paths end in the same segment (`import a.util; import b.util;`, or a user `app.vec` next to `std.vec`). The imports themselves are not an error, even when nothing from either module is used.
  - Call each module by its full path: `a.util.one() + b.util.two()`. A function without a call is a value by the same path (`let f = a.util.one;`, `apply(b.util.two)`), with the rules of [function values](./expressions.md). This also holds when both modules declare a function of the same name; `a.util.same()` and `b.util.same()` reach their own module in `liyana check` and `liyana build`.
  - The short alias `util` names neither module. Using it (`util.one()`, or `util.one` as a value) is `E2104` at that use, for example ``ambiguous module alias 'util': imports 'a.util' and 'b.util' both end in 'util'``. When exactly one of the modules declares the called function, the help names it (``only 'a.util' declares 'one'; write `a.util.one(...)` ``) and the diagnostic carries a fix that replaces `util` with `a.util`. Otherwise the help lists the full paths to choose from.
  - Ambiguity is per module: only the imports of the module that uses the alias count. If `c.mid` imports both `util` modules and the entry module imports only `a.util`, `util.one()` works in the entry module and is `E2104` in `c.mid`.
  - A one-segment qualifier that is itself the full path of an imported module names that module: with `import util; import a.util;`, `util.f()` calls module `util` and `a.util.f()` calls `a.util`.
  - A local binding with the alias's name shadows it (`let util = 3; util + 1` is a local).

### Methods with equal names

A type can have several methods with one name: an inherent one, and one of each trait that declares the name. They can be in one module or in several. A call on a value (`p.show()`), a call by the path (`P::show(p)`) and the method as a value (`P::show`) choose in this order:

1. An inherent method (`impl P { fn show(self: P) .. }`). For a generic type this needs a block whose header fits the type, such as `impl[T: Eq] Pair[T]` for a `Pair[Int]`. When the header fits and a bound does not hold, the call is `E1258`, and the traits are not asked.
2. The method of a trait that the module sees and that the type has: an `impl[T: Shape] Describe[T]` counts only for a type with `Shape`. A module sees a trait that it declares, a trait of a module that it imports when the trait is not private there, and the trait of an `impl` in the module itself. For the traits of `std.traits` that a type has without an `impl`, `import std.traits;` counts.
3. The method of a trait that the module does not see, when there is no other method, no function of an imported std module and no field with the name.

- When two traits of one step have the method, the call is `E2104`, for example ``ambiguous method 'show' of 'P': it comes from trait 'a.one.ShowA' and trait 'b.two.ShowB'``. A function with a bound says which one: `fn show_of[T: ShowA](value: T) -> Int { value.show() }`. In a module that imports only one of the traits, the call needs no bound.
- A method that an `impl` takes from the [default body](./generics.md#default-method-bodies) in the trait is a method of that trait in this order too. So an inherent method with its name comes first in a call on a value, and the trait's method still runs through a bound and in the default bodies.
- A method of a trait hides the one with its name in a [supertrait](./generics.md#supertraits), so the two are not ambiguous.
- `impl` blocks of one trait for `Vec[Int]` and for `Vec[String]` are told apart by the type of the value. A path has no value, so `Vec::total` is `E2104` there.
- A type can have one trait with several type arguments, such as `impl Convert[Mile, Int]` and `impl Convert[Mile, String]`. The expected type does not choose, so `mile.convert()` is `E2104`. A supertrait says which one: `trait ToInt[T]: Convert[T, Int];` with `impl ToInt[Mile];`, and `value.convert()` in a function with the bound `T: ToInt`.
- A `for` loop calls an inherent `iter` or `next`, or the one of the traits of `std.iterator`. Other traits with such a method do not change the loop.
- Only the method of a trait `Drop` runs at the end of a value. Another trait can have a method `drop`.

`examples/core/equal_method_names/` is a runnable project; its `main_invalid.liy` has the ambiguous call. `examples/core/trait_method_types.liy` has such methods in one module.

## Example

A project with a `liyana.toml` (`main = "src/main.liy"`) and two files. Run it with `liyana run .` from the project directory:

```liyana fragment
// src/util/math.liy
module util.math;

pub fn triple(x: Int) -> Int { x * 3 }
fn helper(x: Int) -> Int { x }
```

```liyana fragment
// src/main.liy
import util.math;

fn main() -> Int {
    math.triple(2) + triple(1) - 9
}
```

`main` returns `0`. Calling `math.helper(1)` from `src/main.liy` is `E2102`, because `helper` is not `pub`.

`examples/core/private_items/` is a runnable project with a private struct, a private trait and a private method; its `main_invalid.liy` shows the `E2102` and `E1319` for a use from another module.

Two modules that end in the same segment are called by their full paths. `examples/core/shared_import_tails/` is a runnable project (`geometry.util` and `text.util`, both with a `scale` function); its `main_invalid.liy` shows the `E2104` for the short alias:

```liyana fragment
// src/main.liy
import geometry.util;
import text.util;

fn main() -> Int {
    geometry.util.scale(5) + text.util.scale(5)   // `util.scale(5)` is E2104
}
```

`examples/core/equal_type_names/` is a runnable project with two modules that both declare an `Item`, a `State` and a `LIMIT`; its `main_invalid.liy` writes one of the names without its module, which is `E2104`.

Each module has its own imports. `examples/core/imports_per_module/` is a runnable project in which two modules have a function `price`; `main_invalid.liy` imports a module that uses `price` without an import, which is `E2102` in that module:

```liyana fragment
// order_invalid.liy
module order_invalid;

pub fn total() -> Int { price(5) }   // E2102: add `import retail;`
```

An import that no file provides is `E2100`:

```liyana error=E2100
import missing.part;

fn main() -> Int { 0 }
```

For a module that `std` had in an older version, the error says so, and the help names the package that has it now, or what a program does without it:

```text
error[E2100]: `std.pool` is not a part of `std` any more
  help: a package has it: add https://github.com/keaz/aicore-pool to `[dependencies]` in `liyana.toml`, and write `import pool;`
```

## Diagnostic mapping

- `E2100`: import cannot be resolved
- `E2101`: non-entry module missing `module` declaration
- `E2102`: symbol not visible: a private item of another module, a `pub(crate)` item of another package, or a function of a module that the module with the name does not import itself
- `E2103`: import cycle detected
- `E2104`: ambiguous name: a module alias that several imports share (reported where it is used), an unqualified callable, a method that two visible traits have, an enum variant, or a type, trait, constant or effect that two imports declare
- `E2105`: duplicate module declaration
- `E2125` / `E2126`: workspace manifest and cycle errors for multi-package builds
- `E2127`: a std file of the program does not belong to the compiler (an error for the shared std, a warning for a std that somebody named), or a file of the project or of a package has the name of a module of `std` and is not used
