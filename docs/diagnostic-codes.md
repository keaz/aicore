# Diagnostic Code Registry (MVP)

*For users of AICore.*

AICore diagnostics use stable codes in `E####` format.

Registry source of truth:

- `diagnostic registry` (`REGISTERED_DIAGNOSTIC_CODES`)

Per-code reference: [`docs/errors/catalog.md`](errors/catalog.md) gives every registered code a
precise description, a minimal trigger program and a fixed program (or, for codes that one source
file cannot produce, the command or fixture that produces them). `tests/diagnostic_catalog_tests.rs`
runs every trigger and fix, so the catalog is the authoritative per-code text; this page lists ranges,
policy and notable codes.

Codes that are registered but not reported by the Rust compiler:

- Reserved (never emitted): `E1056`, `E1057`, `E1207`.
- Retired: `E1085`, `E1283`, `E1292`, `E1336`, `E2006`, `E6007`.
- Unreachable backstops (`internal` in the catalog): for example `E0007`, `E1061`, `E1099`, `E1206`,
  and the code generation checks the type checker always pre-empts.
- Self-host only: `E1042`, `E1060`, `E1071`, `E1096` and `E1097` are emitted only by the self-host parser (with self-host
  meanings), and `E5101`-`E5105`, `E5200`-`E5205` only by the self-host backend and driver. `aicc` writes `E5200` too.
- Shared with another meaning: the self-host IR library reuses `E5001`-`E5004` and `E5010`-`E5013`.
  The self-host compiler is frozen, so the codes are not renumbered; the catalog's "Self-host
  meanings of shared codes" table records the self-host meaning as an alias.

## Subsystem ranges

- `E0001-E0099`: lexer
- `E1001-E1099`: parser
- `E1100-E1199`: resolver
- `E1200-E1399`: type checker and exhaustiveness
- `E2001-E2099`: effect checker, protocols of values (`E2025`-`E2029`), and capabilities (`E2030`-`E2034`)
- `E2100-E2199`: package/module loading and lockfile workflow
- `E4001-E4099`: contracts
- `E5001-E5099`: LLVM/codegen/runtime lowering
- `E6001-E6099`: std compatibility and deprecation policy

## Enforcement

- `Diagnostic::error` validates code format and registry membership.
- New diagnostics must add a code to `diagnostic registry`, and a row to the [catalog](errors/catalog.md). A new code needs no line on this page. Change this page for a new range, a retired code, or a code of the build that `aic check` does not report ([parity](#checkbuild-parity)).
- Unit tests fail if emitted codes are not registered.
- `aic explain <CODE>` prints the catalog entry for every registered code: the cause, a wrong and a right example (or how the code is produced), the self-host meaning where the self-host compiler reuses the code, and a fix strategy.

Notes on some codes. The catalog has all of them:

- `E0004`: integer literal above `UInt128`'s maximum, which no integer type holds, or an integer attribute argument outside `Int`'s range. A literal outside its own type (`9223372036854775808` where an `Int` is expected, `256u8`) is `E1204`.
- `E0005`: unsupported escape sequence or malformed `\u{...}` escape in a string, char or template literal.
- `E0006`: string, char or template literal not closed before the end of the line or file.
- `E0007`: float literal text that does not convert to `f64`. Unreachable from source: the lexer only collects text Rust always parses.
- `E0009`: integer literal suffix other than `i8`-`i128` / `u8`-`u128`.
- `E0010`: float literal suffix other than `f32` / `f64`.
- `E0008`: invalid char literal (must contain exactly one Unicode codepoint).
- `E1052`: invalid `async` item form (expected `async fn`).
- `E1053-E1059`: trait/impl header syntax (`E1053` missing trait name, `E1054` missing `;`/`{` after a trait header or its supertraits, `E1055` body-less impl head that is not a nominal type, `E1058` missing `;` after a body-less impl, `E1059` missing trait name after `:`/`+` in a bound or a list of supertraits, a bound with type arguments as in `T: Convert[Int]`, or a statement about an associated type in the wrong place: `T: Source[Item: Show]` is `where T::Item: Show`, and `where T::Item = Int` is `T: Source[Item = Int]`); `E1056`-`E1057` are reserved.
- `E1062`: assignment statement not terminated by `;`. `E1060`/`E1061` are unreachable in the Rust parser, which only enters assignment parsing after seeing a place and an assignment operator (the self-host parser uses `E1060` for an invalid type-reference token).
- `E1063-E1068`: `extern`/`unsafe` parsing and declaration form errors.
- `E1084`: a form of an [associated type](reference/generics.md#associated-types) that the language does not have: a default type (`type Item = Int;` in a trait), type parameters (`type Item[U];`, `T::Item[Int]`), `pub` (with a fix), bounds in an `impl`, a bound with a type (`type Item: Source[Item = Int];`), or a type in an `impl` without a trait. The help has the form to write.
- `E1085` (retired): a trait or an `impl` declared a constant. Both can have [constants](reference/generics.md#associated-constants) now; see `E1345`-`E1348`.
- `E1093`: invalid `intrinsic fn` declaration form (signature-only rules).
- `E1094`: malformed source attribute delimiter or missing attribute name.
- `E1095`: malformed source attribute argument list or argument value.
- `E1096` (self-host only): an attribute of a web framework, such as `#[get("/path")]`, at a wrong place. The Rust compiler does not know these attributes now, see `E1376`.
- `E1097` (self-host only): an attribute of a web framework with wrong arguments. See `E1376`.
- `E1099`: parser stopped making progress and hit its token-proportional step budget. This is a compiler bug; parsing ends with this diagnostic instead of hanging.
- `E1069-E1074`: `Fn(...) -> ...` type and closure literal parsing errors (`E1071` is unreachable in the Rust parser; the self-host parser uses it for a missing `:` after a parameter name).
- `E1075`-`E1077`: type alias missing its name, `=`, or `;`; `E1076` and `E1077` also a `newtype` without `=` or `;`. `E1078`-`E1081`: const missing its name, `:` type, `=`, or `;`.
- `E1082`: trait/impl block member that does not start with `fn`, `async fn` or `unsafe fn`.
- `E1083`: `&` / `&mut` receiver not followed by `self`.
- `E1086`: trait or impl block not closed by `}`.
- `E1087`: impl block with a body whose target is `()`, `_` or `dyn Trait` instead of a named type.
- `E1088`: `::` in a path expression not followed by an identifier.
- `E1089`: trait method signature without its terminating `;` or a body. Trait methods can have [contracts](reference/contracts.md#contracts-of-trait-methods) now; before, `requires` and `ensures` there were this error too.
- `E1092`: positional call argument after a named argument.
- `E1100`: duplicate symbol in one module namespace, or a type with the name of a type of the language (`Int`, `Bool`, `Fn`, `Tuple`, ...). `E1101`: duplicate struct field. `E1102`: duplicate enum variant.
- `E1106`: inherent `impl` for an undeclared type, for a type of the language, or for a type parameter (`impl[T] T { .. }`).
- `E1107`: duplicate method in a trait, or a trait impl that is missing a trait method without a default body.
- `E1108`: trait impl method whose signature or receiver differs from the trait, one with an effect or a capability that the trait does not declare, or a method defined twice in one impl.
- `E1109`: trait impl method that the trait does not declare.
- `E1069-E1074`: `Fn(...) -> ...` type and closure literal parsing errors (`E1074`: a closure with `-> T` needs a block body).
- `E1103`: an `impl` names something that is neither a trait nor a type, or an `impl` without a block names no trait.
- `E1104`: trait impl arity mismatch.
- `E1105`: conflicting duplicate trait impl. For blocks with type parameters see `E1351`.
- `E1208`, `E1218`: an unknown variable or call target. The compiler looks for the name in `std` first (`min` is `math.min`, with `import std.math;`), then in the names of other languages (`println` is `println_str`, `vec.len` is `vec.vec_len`), then for a similar name (`countr` for `count`). Each fix has a `confidence`; `aic diag apply-fixes` applies only the `certain` ones, and a similar name is always a `guess`. See `docs/cli-contract.md`.
- `E1228`: unknown type name in a signature, field, payload, alias, annotation, impl header, or trait method signature; also an unknown struct field or out-of-range tuple index, an unknown method for the receiver type, an unknown `dyn` trait in a method call, or a `for` source without `iter()`/`next()`, which is also a type parameter without the bound `Iterator` or `Iterable` (and a `Range` value whose elements are not integers or chars, such as `Range[Float64]`). For an unknown type name the help names the closest known type (`Strng` -> `String`). A type of another language (`i32`, `bool`, `str`, `HashMap`) has a fix with the type of AICore and its import. Unknown fields and methods get a "did you mean" help line and a fix with a `confidence` (`p.agee` -> `p.age`, `s.to_uppercase()` -> `s.to_upper()`, `n.to_string()` -> `int_to_string(n)`).
- `E1250`: a generic type with the wrong number of type arguments (`Option[Int, Int]`, `Fn` without a return type), or type arguments on a type that takes none: a primitive (`Int[Bool]`, `Float64[Bool]`, `String[Int]`), a struct or enum declared without generic parameters, or a generic parameter (`T[Int]`). It is reported wherever a type is written, including `as` targets and explicit call type arguments. The message has the form `generic arity mismatch for 'Int': expected 0, found 1`.
- `E1256`: `await` used outside an async function.
- `E1290`: non-exhaustive match over a tuple, struct, integer, string, char, or other type outside the `Bool`/`Option`/`Result`/enum codes (`E1246`-`E1249`); the message lists witness patterns such as `(Red, false)` or `_`.
- `E1246`-`E1249`, `E1290`: the machine-applicable fix adds one `<pattern> => unreachable("...")` arm per missing pattern and declares `panic` on the function and its callers, so `aic diag apply-fixes` yields code that passes `aic check` in one run. There is no fix inside a `total fn`.
- `E1300`, `E1301`, `E1304`, `E1313`, `E2102` (missing import): the machine-applicable fix inserts `import <module>;` after the last import. `E2102` gets it only when one module is the answer (a module that is not directly imported, or a function that exactly one module defines).
- `E1289`: a closure assigns to, mutably borrows, or calls a `&mut self` method on a variable captured from an enclosing scope. Closures capture by value, so the change would be lost. A change through a captured `RefMut` is allowed.
- `E1340`: a closure that captured a `RefMut` runs in `panic.catch`, also when another function passes it on. `catch` goes on after a panic, so nobody outside of the closure may see a value that the panic left half changed. Everything else that a closure captures is its own, and the panic releases it.
- `E1341`: the closure in a call of `panic.catch` assigns to, mutably borrows, or calls a `&mut self` method on a captured variable. It takes the place of `E1289` there, so a line never gets both.
- `E1342`: the method `drop` of a trait `Drop` has a default body, or the trait does not declare it as `fn drop(self: T) -> ();`. `drop` ends a value of one type, so each `impl Drop[Type]` writes it. As a warning: a method `fn drop(self) -> ()` in an `impl` block without the trait, because the end of a value does not run it. Other trait methods can have a [default body](reference/generics.md#default-method-bodies).
- `E1345`: the constants or [types](reference/generics.md#associated-types) of an `impl` and of its trait do not go together: one is missing, is not one of the trait, is a method on the other side, or is there twice. Methods have `E1107`-`E1109` for this. An `impl` of `Iterator` or `Iterable` with the types in its head, `impl Iterator[Counter, Int]`, is the [former form](reference/iterators.md#from-the-former-traits) and has a fix.
- `E1346`: `T::SIZE`, `T::zero()` or `T::Item` for a type parameter without a bound that gives it the item, or `Counter::Item` for a type without a trait that has it. The help names the bound when one trait of the program has such an item. `Item` alone in a trait or an `impl` is this error too, with a fix that adds `Self::`.
- `E1347`: a path that fits the [constants](reference/generics.md#associated-constants) or types of two traits, such as `T::SIZE` with `T: Packet + Frame`; the help has the full forms, `Packet::SIZE::[T]` or `Frame::SIZE::[T]`, and for types `Left[T]::Out` or `Right[T]::Out`. Or an associated type or the value of a constant that needs itself: the message has the way, such as `Header::A -> Header::B -> Header::A`. A cycle of module constants alone is `E1316`.
- `E1348`: a constant of an `impl` with another type than the trait declares, or a type argument whose associated type is not the one that the bound says: `T: Source[Item = Int]` with a source of texts.
- `E1349`: an `impl` of a trait for a type that does not implement a [supertrait](reference/generics.md#supertraits) of the trait. The error is at the `impl`, and the help names the `impl` that is missing. For a core trait, `Send` or `Sync` it says why the type does not have the trait.
- `E1350`: a wrong supertrait in a trait declaration: a cycle, the trait itself, a supertrait named twice, a wrong number of type arguments, or a first type argument that is not the type of the trait. An unknown supertrait is `E1259`, and a private one of another module is `E2102`.
- `E1351`: two `impl` blocks fit one type, such as `impl[T: Shape] Describe[T]` and `impl Describe[Square]` for a `Square` with `Shape`. It names the type and both places. Two methods with one name for one type, in blocks of the type itself, get it too, and so does an `impl` of a trait that the type derives. See [Overlaps](reference/generics.md#overlaps).
- `E1352`: the header of an `impl` names a type parameter that the block does not declare (`impl Shape[Stack[T]]`; the machine-applicable fix adds `[T]` after `impl`), or it declares one that the header does not name (`impl[T, U] Stack[T]`).
- `E1353`: an `impl` for all types of a trait that the compiler itself uses, `Drop` or a core trait (`impl[T: Shape] Eq[T]`), or an `impl` of `Drop` with a bound that the declaration of the struct does not have.
- `E1279`: `return` outside a function or closure body (contract expressions, constant initializers).
- `E1291`: `==`/`!=` on a type without `Eq` (see [Core Traits](reference/core-traits.md)), or a generic call that instantiates a compared type parameter with such a type. The help names the field, payload or type argument that has none.
- `E1292` (retired): a `Map` stored only `String`, `Bytes`, `Int`, `UInt64` and `Bool`. See `E1361` and `E1362`.
- `E1293`: polymorphic recursion: a generic function calls itself with a type argument that grows (`f[T]` -> `f[Option[T]]`).
- `E1294`: recursive struct or enum without a finite size: it contains itself directly, or through other types, and no `Box` or `Vec` is on the way. The help shows the field with a `Box`.
- `E1337`: a generic type refers to itself with type arguments that grow at each step (`Grow[Vec[T]]` inside `Grow[T]`), so it needs an endless number of types.
- `E1338`: `*` before a value that is neither a `Box` nor a reference.
- `E1295`: invalid entry `main` signature (type parameters, parameters, or a return type other than an integer type, `Bool`, or `()`).
- `E1296`: a typed hole (`_`) whose type cannot be inferred, for example a parameter of a function that is never called.
- `E1297`: invalid assignment place: a field of a value without fields, an index into a value that is not a `Vec`, or a `Vec` index that is not `Int`.
- `E1298`: assignment through a `Ref` (`r.x = 1` where `r: Ref[P]`). A `RefMut` changes the value.
- `E1299`: an `async` method declares a `&mut self` receiver.
- `E1303`: a `&mut self` method used as a function value (`let f = C::bump;`).
- `E1300`: call to `print_int`, `print_str`, `print_float` or `panic` from a module that does not import `std.io`.
- `E1301`: call to `len` from a module that does not import `std.string`.
- `E1288`: const type/initializer mismatch, or a const without an initializer.
- `E1313`: a std type (`Vec`, `Map`, `Set`, `Deque`, `Bytes`, `ByteBuffer`, `JsonValue`, `Box`) is used in a type position, but its module (`std.vec`, `std.map`, `std.set`, `std.deque`, `std.bytes`, `std.buffer`, `std.json`, `std.box`) is not loaded. These types are not prelude types: code generation takes their layout from the std module. The help line names the `import` to add. A module loaded through another import (for example `std.vec` through `std.string`) is enough, and a user struct, enum, alias, or generic parameter with the same name is accepted.
- `E1304`: an index expression on a type that cannot be indexed, or indexing / a list literal without importing the std module that provides it. The value has no type then, so no other error is about it (`examples/agent/fixable_list_import.aic`).
- `E0002` (lexer): an unclosed block comment (`/*` without `*/`).
- `E0003` (lexer): a digit the literal's base does not allow (`0b102`, `0o9`), or a `0x`/`0b`/`0o` prefix without digits.
- `E1306` (parser): a loop label not followed by `:` and `while`, `loop` or `for`.
- `E1307`: `break 'label` / `continue 'label` where no enclosing loop has that label.
- `E1308`: a loop label that an enclosing loop already uses.
- `E1309`: a range pattern that matches no value (`5..=1`, `3..3`).
- `E1310` (parser): a malformed range pattern or range expression (`..5` in a pattern, `..=` without an end, mixed int/char bounds, float bounds).
- `E1390`: a function marked `#[no_panic]` can panic (see [Contracts](reference/contracts.md#a-function-that-never-panics)). Each place in the function is reported, with the calls that lead to the panic.
- `E1393` (warning): a new variable in a pattern has the name of a constant (`limit => ..` next to `const limit`).
- `E1394`: a constant that cannot be the pattern: another type than the matched value, a float or a value with parts, a value that depends on a type parameter, or an unknown name at the end of a range.
- `E1395`: two fields have one name in written data, because of `#[name("..")]`.
- `E1396`: `#[name(..)]` does not have exactly one text, or it is there twice.
- `E1311`: a range used as a value without both bounds (`2..`), or with bounds that are not integers or chars, as a value or in a `for` loop head (`for x in 0.5..2.5`).
- Tuple and unit structs reuse existing codes: `E1213` (wrong number of values in `Meters(..)`, or `Origin()`), `E1242` (wrong number of sub-patterns), `E1226` (field type mismatch).
- `E1312`: explicit type arguments (`f::[T](..)`) that do not fit the callee: wrong count, a non-generic callee, a trait-bound or built-in method, an empty list, or no call arguments after them.
- `E1305`: a numeric conversion that is not available: `x as T` that could change a value (narrowing, sign change, `Int64` to `Float64`, float to integer) or involves a non-numeric type, or a conversion method that does not exist for its target (`to_int`, `checked_to_f64`, `wrapping_to_` with floats).
- `E1302`: the `else` block of `let PATTERN = expr else { ... };` does not diverge (it must end in `return`, `break`, `continue` or `panic(...)`).
- `E1110`: refutable pattern in a plain `let` (`let Some(x) = o;`); use `let ... else` or `if let`. The parser reports literals and or-patterns, and the type checker variants, with a value that the pattern does not match.
- `E1111` (parser): a parameter list or type parameter list has the same name twice (`fn f(a: Int, a: Int)`, `fn f[T, T](..)`, `|a, a| ..`).
- `E1314` (package loader): a file outside every std root declares a `module std.*;` name. The `std.*` namespace is reserved for the standard library (see "Check/build parity" for the decision).
- `E1315`: an `intrinsic fn` names an intrinsic the code generator does not lower, or declares a signature its runtime binding does not expect.
- `E1316`: constants that depend on each other in a cycle.
- `E1317`: a const initializer or struct field default without a compile-time value: division or modulo by zero, an integer result that overflows the declared type, a shift by a negative amount or at least the bit width, or a tuple struct whose `invariant`, or a refinement type or newtype whose condition, is false (`const ZERO: Port = Port(0);`) or cannot be computed by the check.
- `E1318`: a type alias that expands to itself, directly or through other aliases or type arguments.
- `E1319`: a `std.json` serialization call (`encode`, `decode_with`, `schema`, or a generic function that passes its type parameter to one) instantiated with a type that contains a function value, `dyn` trait object, `Async` value, a type of `std` that stands for a resource (`FileHandle`, `Task`, ...), a `Set`, a `Deque`, or a `Map` with other keys than `String`, or a type of another module that is private or has a private field and no `Serialize` or `Deserialize`. The help names the part and the reason. See [JSON Forms of Types](reference/json.md).
- `E1320`: integer arithmetic (`+`, `-`, `*`, `/`) whose operands are all integer literals and whose result does not fit its type (`let b: UInt8 = 200 + 100;`), or a shift by an amount of literals that is negative or not smaller than the number of bits (`x << 64`). At run time the same operation traps (see `docs/reference/integer-arithmetic.md`); a `const` initializer or field default reports `E1317` instead.
- `E1321`: misuse of an integer overflow-policy method (`wrapping_*`, `checked_*`, `saturating_*`): a float receiver, an operand of another integer type, a method that does not exist (`wrapping_div`, `wrapping_rem`, `saturating_div`, `saturating_rem`), or `saturating_neg` on an unsigned type.
- `E1322`: a Rust-style macro call `name!(..)` (`println!`, `format!`, `vec!`, `assert!`). AICore has no macros. The fix writes the function or the f-string: `println!("x = {}", x)` becomes `println_str(f"x = {x}")`, with the import. A format that an f-string does not have (`{:>5}`, `{0}`) has only the help. For another name the fix removes the `!`, which is `certain` when the file has a function with this name.
- `E1323`: type arguments in angle brackets (`Option<Int>`, `Map<String, Vec<Int>>`). The fix rewrites each `<`/`>` pair to `[`/`]`; nested closers (`>>`, `>>>`) are split.
- `E1324`: `impl Trait for Type` (Rust). AICore writes `impl Trait[Type] { .. }`; the fix moves the type into the brackets.
- `E1325`: statement syntax from another language: `var x = ..` (fix: `let mut`), `elif`/`elsif`/`elseif` (fix: `else if`), `x++;`/`x--;` (fix: `x += 1;`/`x -= 1;`). Also about 50 other forms, such as `for (i, x) in v`, `a ? b : c`, and `x = 1` in a `match` arm. The message names the form of AICore; the list is in `docs/reference/syntax.md`.
- `E1326`: a parenthesized `for` header `for (x in items) { .. }`. The fix removes the parentheses.
- `E1327`: a value with a resource handle or a `drop` method is moved out of something that keeps it (a `Vec` element, the value inside an `Arc`, a captured variable, a field of a type with `drop` or of `&mut self`), or its owner ends first. Also a change of such a value through a second name (`let mut k = v[0]; k.n = 1;`), and a value whose method changes `self` in a `dyn` value.
- `E1328`: a generic function that copies values of a type parameter is called with a type that holds a resource handle or has a `drop` method.
- `E1355`: `<`, `<=`, `>` or `>=` on a type without `Ord` (see [Core Traits](reference/core-traits.md)). A struct or enum needs `#[derive(Ord)]` or an `impl Ord`, a type parameter the bound `T: Ord`.
- `E1356`: a core trait (`Eq`, `Ord`, `Hash`, `Display`, `Debug`, `Clone` of `std.traits`) is implemented for a type that is not a struct or enum of the program, or for a refinement type, which has them from its base.
- `E1357`: a method of a core trait keeps, returns or ends a parameter that has one owner. The methods only borrow their operands (see [Core Traits](reference/core-traits.md#memory)).
- `E1358`: `#[derive(..)]` has no names, an unknown name or one name twice, or is not before a struct or enum (see [Derive](reference/core-traits.md#derive)).
- `E1359`: a trait is derived for a struct or enum with a field or payload that does not have it. The error shows all of these parts. A type parameter is no error; the use is checked with its type.
- `E1360`: a trait is derived whose rule the parts do not give: `Display` for a type with several parts, `Clone` for a type with a `drop` method, `Hash` or `Ord` for a type with an `impl Eq`, `Serialize` or `Deserialize` for a type with an `impl` of the other one, `Arbitrary` for a struct with an `invariant`, for a newtype whose condition does more than compare `self` with constants, or for a type without a first value.
- `E1361`: a key of a `Map` or a member of a `Set` has a type without `Hash` or `Eq` (see [Maps and Sets](reference/maps-and-sets.md)).
- `E1362`: a key of a `Map` or a member of a `Set` has one owner, or a value of a `Map` must be ended. A reference is refused in each place.
- `E1365`: an `impl IntoError` between two types that are not structs or enums of the program, such as `impl IntoError[Int, String]`. The outer type counts, so `Vec[AppError]` is not one of them.
- `E1367`: the condition of a [refinement type](reference/types.md#refinement-types) stands on a type that cannot have one: only a number, `Bool`, `Char` and `String` can.
- `E1368`: code changes the value in a refinement type or a newtype with a condition (`p.0 = 0`, `&mut p.0`, a `&mut self` method of the base).
- `E1369`: an `impl` gives a type with a condition its own `try_new`, which the compiler makes.
- `E1370`: a trait used in a `dyn` type is not object-safe (trait generics, a constant or an associated type, a method without a `self: Self` receiver, a generic or `&mut self` method, or `Self` outside the receiver). The supertraits count too. An unknown trait in a `dyn` type is `E1228` with a "did you mean" hint.
- `E1371`: `total` written before `async fn`, `extern` or `intrinsic`, or on a trait method signature. `total` is a contextual keyword that marks `fn` and `unsafe fn` declarations (free functions and impl methods) only; the fix removes it.
- `E1372`: a function marked `#[no_share]` needs a second owner of a value. Each place is reported, with what keeps the value and the later use (see [Memory](reference/memory.md#ownership-of-data)). The functions it calls are not checked.
- `E1373`: `#[no_share]` on something that is not a function or method with a body (a type, constant, field, parameter, `extern` or `intrinsic` declaration, trait method signature), or with arguments.
- `E1374`: the `drop` method of a `Drop` implementation is called (`x.drop()`, `Type::drop(x)`, on a field, an element, a `dyn` value or a type parameter) or used as a function value. The owner of the value runs `drop`, so it would run twice (see [Memory](reference/memory.md#calling-drop)). A method named `drop` of another trait or of an inherent `impl` is not affected, but `fn drop(self) -> ()` of an inherent `impl` gets the warning `E1342`.
- `E1375`: `Drop` is implemented for a type that is neither a struct or enum of the program nor a resource handle such as `Map` (see [Memory](reference/memory.md#ownership-of-resource-handles)). `drop` would not run for it, or it would change every use of a type that `std` declares.
- `E1376`: an attribute that would do nothing: an unknown name, or `#[test]`, `#[should_panic]` or `#[property]` at a place or with arguments that `aic test` does not know. `aic test` reports it as a failed case, because a test that never runs looks like a test that passes. `#[unstable]` outside `std` has this code too.
- `E1377`: a struct literal without parentheses before a block, as in `for tag in User { tags: [1] }.tags { .. }`. The fix adds the parentheses.
- `E1378`: a function changes a `Map` or `Set` of its caller, and its signature does not say so (see [Memory](reference/memory.md#changes-of-a-map-or-set-of-the-caller)). One error for each parameter, at the first change; after several calls it names the last function too. The help shows the two forms: a `RefMut` (`&mut self` for a method), or the changed value as the result. The fix lends the value; `aic diag apply-fixes` leaves it to you, and `aic migrate` applies it.
- `E1379`: a function, method or `extern` declaration has the effect `change` in its `effects` clause. Only the type of a function value has it (see [Effects](reference/effects.md#the-effect-change)).
- `E1381`: the code has more levels than the compiler accepts: 2,000 in all, 500 blocks, 64 loops, or 256 levels of a type (see [Syntax](reference/syntax.md#parsing)). Nothing after this place is read, so there is no other error.
- `E1382`: a function marked `#[no_alloc]` can ask for heap memory (see [Memory](reference/memory.md#no_alloc)). Each place in the function is reported, with the calls that lead to the memory.
- `E1383`: a function marked `#[no_copy]` can copy the contents of a value (see [Memory](reference/memory.md#no_copy)). Each place in the function is reported, with the calls that lead to the copy.
- `E1384`: a value can get or lose an owner in a function marked `#[no_rc]` (see [Memory](reference/memory.md#no_rc)). The end of a block counts too.
- `E1385`: a promise such as `#[no_alloc]` is not proven, because the compiler does not know the code at a place: a C function, a function of the system, or a function value that other code can make. As a warning, nothing uses a generic function with the promise, so nothing checked it.
- `E1386`: a promise such as `#[no_alloc]` on something that is not a function or method with a body, with arguments, or there twice. The fix corrects the last two.
- `E1387`: `#[allocation_limit(N)]` on something that is no `#[test]`, with an argument that is not one number of bytes from 0 on, or there twice.
- `E1388`: a test requested more bytes of memory than its `#[allocation_limit(N)]`. Only `aic test` reports it.
- `E1389`: a test has a limit, and nobody knows how much memory it requested. Only `aic test` reports it.
- `E2012`-`E2015`: checks of `total` functions (see [Effects](reference/effects.md#total-functions)). `E2012`: the function declares `panic` or `diverge`, or calls a function that has one of them. `E2013`: it calls something that is not `total` (a function without `total`, a closure or function value, a trait or `dyn` method), or a value with a `drop` method that is not `total` goes away in it. `E2014`: it may not terminate (`loop`, a `for` over an iterator, and a `while` loop or recursion without a `decreases` clause that the compiler proves, and each way back to it through the `drop` method of a value; `for i in a..b` / `a..=b` loops always end). `E2015`: an operation in it can panic at run time (integer overflow or division the checker cannot rule out, indexing, a `requires` or `invariant` clause or the condition of a type that the compiler cannot prove there, a run-time `ensures` check, `assert`).
- `E2016`-`E2020`: effects in function types and effect variables (see [Effects](reference/effects.md#effects-in-function-types)). `E2016`: a function value has effects that the type of its place does not allow. `E2017`: the arguments of a call give an effect variable two values. `E2018`: a `dyn` value would hide the effects of a `drop` method (see [Effects of `drop` methods](reference/effects.md#effects-of-drop-methods)). `E2019`: an effect variable or an `effects` clause at a place that cannot have one. `E2020`: an effect variable that no parameter type and no bound uses.
- `E2021`-`E2024`: declarations of effects, `effect db;` (see [Effects](reference/effects.md#declared-effects)). `E2021`: a wrong form. `E2022`: the name of an effect of the language. `E2023`: a function that other modules can call has an effect that they cannot name. `E2024` (warning): no function has the effect.
- `E2025`-`E2027`: values that the program has to end, `#[must_end(commit, rollback)]` (see [Memory](reference/memory.md#values-that-must-be-ended)). `E2025`: a value is lost before one of the methods ended it, for example by a `?`. `E2026`: a value goes to a place where nobody can check its end, such as a closure, a `dyn` value, a task or a function that drops its argument. `E2027`: the attribute has a wrong place or list, no listed method ends a value for good, or its type has a `drop` method.
- `E2030`: warning of `aic check --warn-unused` for a `capabilities` clause that names more than the function needs (see [Capabilities](reference/effects.md#capabilities)).
- `E1257`: `await` operand is not `Async[T]`.
- `E1258`: generic trait bound (including the `Send` marker bound) not satisfied by the type argument of a call or of a struct or enum type, literal or constructor: a concrete type without the `impl`, or a type parameter whose own bounds lack the trait. An `impl` reports it for the bound of a second or later type parameter of its trait, and a function with `#[property]` for a parameter whose type has no `Arbitrary`.
- `E1259`: generic bound on a function, struct, enum or type alias parameter names an unknown trait or a trait whose arity is not 1, or a trait names an unknown supertrait.
- `E1260`: `?` operand is not `Result[T, E]`.
- `E1261`: `?` used outside a function body or in a function without a `Result` return type.
- `E1262`: `?` error type mismatch (`Result[_, E1]` in `Result[_, E2]` function) without an `impl IntoError[E1, E2]` (see [Error conversion](reference/core-traits.md#error-conversion)). An integer error type that would only widen (`Int8` to `Int`, `Int64` to `Int`) and a concrete error for a `dyn Trait` error type are rejected too. Write the `impl` that the help shows, or convert with `map_err` first.
- `E1263`: conflicting mutable borrow (`&mut x` or a `&mut self` method call while a reference to an overlapping place is still used).
- `E1264`: immutable borrow or read of a place while a `RefMut` to an overlapping place is still used.
- `E1265`: assignment while a reference to an overlapping place is still used; also a `match` guard that changes the matched value, when that value has a resource handle or a `drop` method.
- `E1266`: assignment to, or `&mut self` method call on, a binding not declared `let mut` (or `self` without a `&mut self` receiver, a parameter, or a name from a `for` loop or a pattern).
- `E1267`: mutable borrow of an immutable binding, or through a `Ref`.
- `E1268`: borrow operand is not a local variable, a field path or an element of a `Vec` (for example `&(1 + 2)`).
- `E1269`: assignment type mismatch; also a `for` loop over an iterator whose `next` returns a state of another type than the iterator (the message names both types).
- `E1270`: match guard expression must be `Bool`.
- `E1271`: or-pattern alternatives bind different variable sets, or an or-pattern has fewer than two alternatives.
- `E1272`: or-pattern alternatives bind a variable with incompatible types.
- `E1273`: `while` condition must be `Bool`.
- `E1274`: `break` expression type does not match enclosing loop break type (a `while` loop's break type is `()`).
- `E1275`: `break` used outside loop context.
- `E1276`: `continue` used outside loop context.
- `E1277`: use of a value with a resource handle or a `drop` method after it, or a part of it, was moved. All other values are shared and never moved. The variable that `close_sender`, `close_receiver`, `join`, `join_value`, `join_task` or `cancel_task` gets is gone too, although these values are shared. When a call moved it, the error also has the place in the called function that keeps the parameter, and for a chain of calls the place in the last function. An `intrinsic` or `extern` function and a function value have no such place.
- `E1278`: move of a value with a resource handle or a `drop` method while a reference to it or to a part of it is still used.
- `E1332`: a reference is stored, returned, captured by a closure that something keeps, held across `await`, given to another thread, or used as a type argument.
- `E1333`: an argument overlaps with what the same call can change through a `RefMut` argument.
- `E1334`: a binding goes out of scope while a reference to it is still used.
- `E1335`: `&mut` of a part of a struct with an `invariant`, which a change through the reference would not check.
- `E1336` (retired): a reference to the field `handle` of a file, socket, channel or another handle type of `std`. A program cannot use the field at all now, see `E2102`.
- `E1280`: closure parameter type must be explicit.
- `E1281`: closure body type does not match declared closure return type.
- `E1282`: generic function value cannot be used without specialization.
- `E1283` (retired): a function with effects could not be a function value. Its effects are a part of the type of the value now, see `E2016`.
- `E1284`: closure parameter count mismatches expected `Fn(...) -> ...` context.
- `E1285`: closure parameter type mismatches expected `Fn(...) -> ...` context.
- `E1286`: closure return type mismatches expected `Fn(...) -> ...` context.
- `E2100`: import names a module that does not resolve to any file. For a module that left `std`, the help names its successor.
- `E2101`: an imported (non-entry) file has no `module ...;` declaration.
- `E2102`: symbol not accessible: a private item, trait or field of another module, a `pub(crate)` item or field of another package, a module qualifier that is not directly imported, or a user-written call to a runtime intrinsic. Also what `std` keeps for itself: a literal of a handle type (`FileHandle { handle: 0 }`), a use of its number, of the memory of a `Vec` or of a payload number, and a change of `v.len`. `aic diag apply-fixes` changes a match arm `Err(_) => FileHandle { handle: 0 }` in `main` to `Err(_) => return 1`.
- `E2103`: module import cycle (including a module importing itself).
- `E2104`: ambiguous name: an unqualified enum variant declared by several enums, a callable exported by several imported modules, a method that several visible traits, several bounds of a type parameter or several supertraits of a `dyn` trait have, a type, trait or constant that two imports declare, or a short module alias that several imports end in (`util` for `import a.util; import b.util;`), reported where the alias is used. The imports themselves and full-path calls (`a.util.f()`) are not ambiguous.
- `E2105`: one module name declared by more than one file.
- `E2106`: `aic.lock` does not match the lockfile computed from `aic.toml`, or it cannot be read.
- `E2107`: the folder of a dependency is missing, or its checksum differs from `aic.lock`.
- `E2108`: `--offline` without `aic.lock`, or a locked dependency missing from the offline cache.
- `E2109`: offline cache checksum mismatch for a locked dependency.
- `E2110`: invalid package install spec or version requirement.
- `E2111`: package manifest read/write error for registry workflows.
- `E2112`: duplicate package version publish attempted.
- `E2113`: package metadata missing/invalid (`[package].name` or `[package].version`).
- `E2114`: semantic version resolution conflict across install requirements.
- `E2115`: package/version not found in configured registry.
- `E2116`: registry/index/package content IO or integrity failure.
- `E2117`: private registry authentication missing or invalid.
- `E2118`: registry configuration or credential source is invalid.
- `E2119`: trust policy denied package install (allow/deny/signature policy).
- `E2120`: invalid or unsupported extern ABI declaration.
- `E2121`: extern or `intrinsic fn` signature uses unsupported language features (generics, async, capabilities, an `ensures` clause of an `intrinsic fn` outside of `std`, or a missing runtime ABI).
- `E2122`: call to an extern or `unsafe fn`, or its use as a value, outside an `unsafe` boundary.
- `E2123`: unsupported type in extern C-ABI signature.
- `E2124`: package signature verification/trusted-key validation failure.
- `E2125`: workspace manifest/member metadata is invalid or inconsistent.
- `E2126`: workspace package dependency cycle detected.
- `E2127`: the program uses a standard library that does not belong to this compiler. It is an error for the shared one (run `aic setup`). It is a warning for one that somebody named or edits: the one of `AIC_STD_ROOT` or the one in the source folder of the compiler. The message has the folder and both versions. It is also a warning when a project or a package has a file with the name of a module of `std`, such as `std/io.aic`: nothing uses the file.
- `E2128`: a line of `aic.toml` cannot be used: a value of another form, a dependency without a `path` and a `git`, or an address, a tag or a commit of git that `aic` does not allow.
- `E2129`: warning: `aic.toml` has a key or a section that `aic` does not know; it does nothing.
- `E2130`: the package needs another version of `aic` (`aic = "..."` in `[package]`).
- `E2131`: the file or the folder on the command line is not there, or it has no program. `aic check` and `aic diag` take a package without `main` and `src/main.aic`, but with other files under `src`, as a library.
- `E2132`: the program needs two versions of one package. The error names both, and the way to each.
- `E2133`: a tag of a git repository points to another commit than `aic.lock`. The error names both commits.
- `E2134`: a git repository does not give the package: no connection, no such tag or commit, no `aic.toml`, or a submodule.
- `E2135`: the package is written in a language that this `aic` does not know (`language = 2` in `[package]`).
- `E2136`: warning, from version 1.0 of `aic`: `aic.toml` has no `language`. The fix adds the line.
- `E2137`: warning: a name in `unstable = [..]` of `[package]` is no unstable part of `std`; it does nothing.
- `E4001`: `requires` proved always false, or several `requires` clauses of a function that are never true together. `E4002`: `ensures` proved false, always or for a value that some call returns. `E4004`: struct `invariant`, or the condition of a refinement type, proved always false.
- `E4003` (note): contract neither proved nor refuted; kept as a runtime assertion. `E4005` (note): contract proved at compile time; no runtime check is emitted. With `aic check --solver` also a contract or an operation that only `z3` proves: its check stays.
- `E4006`: a call that always breaks a `requires` clause, or a constructor (`Port(0)`) that always breaks the condition of its type, with the values that are known there.
- `E4007`: with `aic check --solver`, a call that can break a `requires` clause, or a constructor that can break the condition of its type, with arguments that lead to it. `E4008`: with `--solver`, an `ensures` clause that can be false, with arguments and the result, or an invariant that a struct can break, with arguments.
- `E4009`: `aic check --solver` finds no `z3`, or one with another version than 5.5.0.
- `E4010`-`E4014`: the contract language (see [Contracts](reference/contracts.md#values-from-before-the-call)). `E4010`: `old` outside of `ensures`, in another `old`, with a name that has no value when the function starts, or with a value that has one owner; also `old(e)` in an `ensures` clause where the program has a function or a function parameter named `old`, because the clause does not call it. For `old(xs[i])` with the `i` of a quantifier, the help shows the right form, `old(xs)[i]`. `E4011`: `decreases` or a loop `invariant` at a place that has none, a second `decreases`, a measure that is not one `Int` (a tuple is none), a function without `decreases` in a circle of calls that has one, or such a circle through the `drop` method of a value; as a warning, a `decreases` clause without use. `E4012`: the `invariant` of a loop is not a `Bool`, or is always false when the loop starts or after a pass; with `--solver`, one that can be false, with arguments. `E4013`: a measure never gets smaller; with `--solver`, one that can stay the same or be negative, with arguments. `E4014`: the condition of `forall` or `exists` is not a `Bool`, or `return`, `break`, `continue` or `?` leaves it.
- `E4015`: a method of an `impl` requires more than the [trait method](reference/contracts.md#contracts-of-trait-methods), with values that the trait allows and the `impl` does not. It is also the error for a `requires` clause in an `impl` when the trait method has none: before, that was allowed. Move the clause to the trait method, or test the value in the body.
- `E4016` (note): a `requires` clause in an `impl` that the compiler cannot compare with those of the trait method. It stays a check at run time.
- `E4017`: a `requires` clause on `drop` of the trait `Drop`, in the trait or in an `impl`. Nobody can fulfill it, because the owner of a value runs `drop`.
- `E4018` (warning): a `requires`, `ensures` or `invariant` clause, or the condition of a refinement type, that no value breaks, so it says nothing. `ensures result >= 0 || result < 0` is one. It is not a proof about the function, so it does not get `E4005`.
- `E4019` (warning): a `#[test]` or `#[property]` function that checks nothing: no assertion, no contract, no `panic` and no returned `Result`, also not in the functions that it calls.
- `E4020` (warning): an assertion that is always true: about constants only (`assert(true)`), a comparison of a value with itself (`assert_eq(x, x)`), or one that is true for each value of its type. Not in an arm of a `match` or a branch of an `if` when another one can fail.
- `E4021`: a place that can stop the program, in a package with `panic = "deny"` ([rules](reference/contracts.md#a-package-that-cannot-stop-by-mistake)). With `panic = "warn"` it is a warning, and the warning `E4024` has the number of places.
- `E4022`: a `#[may_panic(..)]` without a kind or a reason, with a wrong kind, twice for one kind, or not before a function or method with a body. `E4023` (warning): a `#[may_panic(..)]` that accepts nothing.
- `E4026`: a function without parameters and without effects that always stops the program. `E4027`: a function whose result breaks its own `ensures` clause, with the arguments and the result. `E4028`: a function that stops for each argument that `aic check` tried. `aic check` and `aic diag` run the functions for these errors; `aic build` does not (see [Functions that fail when they run](reference/contracts.md#functions-that-fail-when-they-run)).
- `E4029` (note): with `aic check --solver`, an overflow, a division, a shift or an index that stops the program, with arguments that lead to it (see [Input that breaks an operation](reference/contracts.md#input-that-breaks-an-operation)).
- `E5021`: backend lowering failure for invalid `?` operand/result layout.
- `E5022`: backend lowering failure for incompatible function `Result` return layout.
- `E5023`: backstop for a const initializer the backend could not evaluate; the checker reports cycles (`E1316`), missing initializers (`E1288`), unsupported forms (`E1287`) and operand failures (`E1317`) first.
- `E5024`: backstop for an extern function with a non-`C` ABI or no native symbol name (the checker reports `E2120` first).
- `E5025`: backend encountered `break` outside a loop.
- `E5026`: backend encountered `continue` outside a loop.
- `E5031`: backstop for a closure that captures a name that is not a local where the closure is created; no program accepted by the checker reaches it.
- `E5032`: indirect call target is not a first-class `Fn(...) -> ...` value.
- `E5033`: closure parameter type is missing during backend lowering.
- `E5034`: backend cannot lower the referenced function as a first-class function value.
- `E5035`: closure helper return type mismatch during backend lowering.
- `E5036`: backstop for JSON encode/decode of a value without a JSON form, such as a function; the checker reports `E1319` first.
- `E5037`: generic instantiation exceeds the nesting depth limit (12) because of mutual polymorphic recursion that `E1293` does not catch. `aic build` reports it for functions that the program reaches, and `aic build --all-functions` for all.
- `E5038`: backstop for a `let` whose initializer code generation could not lower without reporting why; it is reported at the `let` instead of dropping the binding or storing a default value.
- `E5039`: an executable was asked for, but the entry file has no `main` function; build a library with `--artifact lib`, or run the tests with `aic test`.
- `E5040`: the program can open a TLS connection, and the build finds no OpenSSL or no `pkg-config`.
- `E5041`: the sandbox policy of `aic run` denies something, and the program has C code, which the runtime cannot stop.
- `E6003`: typed hole (`_`) warning with inferred type/context.
- `E6004`: unused import warning with safe remove-import autofix.
- `E6005`: warning for a function, a method, a constant or a type that no code can reach.
- `E6006`: unused variable warning with safe underscore-prefix autofix; reported without a flag.
- `E6007`: historical Windows build target net/TLS strategy guard (retained for compatibility; not emitted after Windows parity landed).
- `E6008`: a statement throws away the result of a call that does nothing else (`vec.push(v, x);`), with a safe autofix that keeps the new value.
- `E6009`: a statement ignores a `Result`, so an error is lost (`fs.write_text(path, text);`). Also for an `Ok(..)` or `Err(..)` that nothing uses, as in a branch of a `match` statement.
- `E6010`: a package uses a part of `std` with `#[unstable]` and does not name it in `unstable = [..]` of `aic.toml`. For packages with `language`, and from version 1.0 of `aic` for all programs.

## Check/build parity

A program that passes `aic check` must also build. `tests/check_build_parity_tests.rs` checks every `.aic` source under `examples/` and `tests/`: each one that passes the checker must lower through code generation without an `E5xxx` error. The only codegen errors that may follow a clean `aic check` are:

| Code | Why the checker cannot catch it |
|---|---|
| `E5037` | Mutual polymorphic recursion (`f[T]` -> `g[Option[T]]` -> `f`) needs whole-program instantiation; the checker catches the direct form (`E1293`). |

`E5039` does not belong to this list. It is about what the build makes: a file without `main` is right as a library, and `aic check` does not know that an executable is wanted. `E5040` does not belong to it either: the program is right, and the computer that builds it has no OpenSSL. `E5041` is about the policy that `aic run` has, and not about the program.

Any other `E5xxx` after a clean check is a compiler bug: add a checker rule (or fix code generation) and keep the gate green.

### Decisions behind the parity rules

- **`std.*` module names are reserved.** Code generation lowers functions in `std.*` modules to runtime builtins by name, so a user file that claimed a `std.*` name could reach those lowerings with arbitrary signatures (`E5010`, `E5011`). Such a module can also make values out of addresses. Only files under a std root (`AIC_STD_ROOT`, the installed std, or the one in the source folder of the compiler) may declare `module std.*;`; any other file reports `E1314`. A `std/` folder of a project or of a package is no std root: to use another std, set `AIC_STD_ROOT`.
- **User code may declare `intrinsic fn`, but only for intrinsics the compiler implements.** A declaration must name an intrinsic in the backend's binding or builtin-lowering tables and, for a runtime binding, use the signature the binding expects; otherwise it reports `E1315` at the declaration (the same rules as `aic verify-intrinsics`, `VI1002`/`VI1003`). Calling an intrinsic stays std-only (`E2102`), and an intrinsic declaration does not need `capabilities` (its callers carry the authority).
- **Constants are evaluated by the checker.** `aic check` runs the evaluator code generation uses (`src/const_eval.rs`) on every const initializer and struct field default. Integer values are exact and take the declared integer type, so `const A: Int8 = 1;` and `struct S { x: Int8 = 1 }` build, and a value that overflows its type is `E1317` instead of a wrapped value. String `==`, `!=`, ordering and `+` evaluate at compile time. So do tuple structs and newtypes with their invariants (`src/typecheck/struct_values.rs`), and code generation takes the value that the checker found.

The former "Known parity gaps" (`E5002`, `E5004`, `E5006`, `E5007`, `E5010`, `E5011`, `E5019`, `E5020`, `E5023`, `E5036`) are closed: each is an `internal` catalog row that names the checker code reporting its programs first.

## IO + Runtime Quick Reference

The table below captures high-frequency IO/runtime diagnostics with deterministic trigger guidance from the current implementation.

| Code | Trigger (current behavior) | Deterministic remediation |
|---|---|---|
| `E2001` | Effectful call is used without required `effects { ... }` declaration. | Add the missing effects to the enclosing function signature. |
| `E2002` | A contract (`requires`/`ensures`/invariant) calls something with effects, lets a value go whose `drop` method has effects, or changes a parameter, `self`, `result`, a field, or a `Map` or `Set` from outside of it. Contracts must remain pure. | Remove side effects from contracts; read values, or lend them with `&`; move checks into executable code paths. |
| `E2003` | Unknown effect name in a function signature. | Use an effect of the language (`io, fs, net, time, rand, env, proc, concurrency, panic, diverge`, and `change` in the type of a function value), or declare it: `effect db;`. |
| `E2004` | Duplicate effect listed in one function signature. | Remove duplicates; keep one declaration per effect. |
| `E2005` | Transitive effect required through call graph but not declared at caller boundary. | Declare the transitive effect at the root function or refactor call boundaries. |
| `E2006` (retired) | An operation on a handle after a call that closed it. | See `E1277`. |
| `E2007` | Unknown capability name in a function signature (`panic`, `diverge` and `change` are effects that need no capability). | Use a capability of the language (`io, fs, net, time, rand, env, proc, concurrency`) or a declared effect. |
| `E2008` | Duplicate capability listed in one function signature. | Remove duplicates; keep one declaration per capability. |
| `E2009` | A function uses a function that has a capability, and does not have it itself (see [Capabilities](reference/effects.md#capabilities)). A method, a closure, a function as a value and a `drop` method count too. | Add `capabilities { ... }`, as the fix does, or take a value that is open already, such as a `FileHandle`. |
| `E2010` | An `extern` function declaration has no `effects { ... }` clause. Foreign code is opaque to effect analysis, so every extern states its effects and callers inherit them. | Add `effects { ... }` naming what the C function does (for example `effects { io }` for `puts`), or `effects { }` if it has no side effects. |
| `E2012` | A `total` function declares `panic` or `diverge`, or calls a function that has one of them. | Handle the failure case without panicking (`match`, `unwrap_or`, `checked_*`), or remove `total`. |
| `E2013` | A `total` function calls something that is not `total` (a plain function, a closure, a trait method), or lets a value go whose `drop` method is not. | Mark the callee or the `drop` method `total` if it always returns, or remove `total` from the caller. |
| `E2014` | A `total` function may not terminate: `loop`, a `for` over an iterator, or a `while` loop or recursion whose measure is missing or not proved, or a `drop` method that leads back to it. | Use `for i in a..b`, or write a `decreases` clause that the compiler can prove, with an `invariant` or `requires` for the facts that it needs. For a `drop` method, give the value to the caller, or call none of the functions in it. |
| `E2015` | An operation in a `total` function can panic: overflow, division by zero, the amount of a shift, indexing, a run-time contract check, `assert`. | Use `wrapping_*`/`checked_*`/`saturating_*`, `get`, or bound operands with `requires`. |
| `E2016` | A function value has effects that the type of its place does not allow. | Write the effects in the type of the place (`f: Fn(Int) -> Int effects { io }`), as the fix does for a parameter and a `let`, or give the function an effect variable (`fn apply[effect E](f: Fn(Int) -> Int effects { E }) -> Int effects { E }`) when every caller should choose. |
| `E2017` | Two arguments of a call need different effects of one effect variable. | Give both arguments function types with the same effects, or declare a second variable. |
| `E2018` | A `dyn` value would hide the effects of the `drop` method of the value in it. | Declare the effects on a method of the trait, or keep the value outside of the `dyn` value. |
| `E2019` | An effect variable or an `effects` clause at a place that cannot have one. | Remove the clause of a closure; move the variable to a function or method. |
| `E2020` | No parameter type and no bound uses the effect variable. | Use it in the type of a parameter, or remove it. |
| `E2021` | An `effect` declaration has a wrong form (a body, type parameters, other effects, a missing `;`). | Write `effect name;`, one line for each effect. |
| `E2022` | A declared effect has the name of an effect of the language. | Choose another name. |
| `E2023` | A function is more visible than one of its declared effects, so callers in other modules cannot declare that effect. | Give the declaration the modifier of the function (`pub effect db;`), as the fix does, or make the function private. `aic diag apply-fixes` leaves that choice to you. |
| `E2024` | Warning (`--warn-unused`): no function has the declared effect. | Remove the declaration, or add the effect to the functions that it is about. |
| `E2025` | A value of a type with `#[must_end(..)]` is lost on one way out of a function: the end of a scope, `return`, `?`, `break`, `continue`, or a new value in its place. | Call one of the listed methods on this path too, as the help shows, or give the value to a function that ends it. |
| `E2026` | A value that must be ended goes to a place where nobody can check its end. | End the value before, and pass on data; the help names the other way for each place. |
| `E2027` | `#[must_end(..)]` is wrong: a place without values, no names, a name that is no method with `self`, or only methods that return the next value to end. | Name the methods with `self` that end a value of the struct or enum, and let one of them end it for good. |
| `E2030` | A `capabilities` clause names more than the function needs (`--warn-unused`). | Apply the fix, which makes the clause smaller. The effects stay. |
| `E5023` | Backstop: backend const evaluation failed after a clean check (the checker reports `E1316`, `E1317`, `E1288` or `E1287` first). | Report it as a compiler bug; the checker diagnostic names the fix. |
| `E5024` | Backstop for an extern function with a non-`C` ABI or no native symbol name; the checker reports `E2120` first. | Use `extern \"C\"` plain signatures and wrapper functions. |
| `E5025` | `break` reached backend outside loop context. | Ensure `break` is only emitted inside `loop`/`while`. |
| `E5026` | `continue` reached backend outside loop context. | Ensure `continue` is only emitted inside `loop`/`while`. |
| `E5101` | Self-host LLVM backend has no executable lowering hook for the IR statement or expression shape. | Keep backend-covered executable functions to supported primitive forms or implement the missing lowering case. |
| `E5102` | Self-host LLVM backend received an unsupported ABI or type form. | Use primitive backend-covered function parameters/returns or add aggregate ABI lowering. |
| `E5103` | Self-host LLVM backend received invalid native-link metadata. | Preserve non-empty native link names and required object/search-path paths from the package manifest or driver. |
| `E5104` | Self-host LLVM backend received invalid artifact input, such as an empty artifact name or missing required entry point. | Provide a deterministic artifact name and lower a checked program with the requested entry point. |
| `E5105` | Native object, archive, or executable materialization was requested from the LLVM-text backend package. | Emit LLVM text through `compiler.backend_llvm`, then let the driver materialize native artifacts. |
| `E5200` | Self-host driver received an unsupported command or malformed command shape, or `aicc` got a command that is not ported yet. | Use `check`, `ir <path> --emit json`, `build <path> -o <artifact>`, or `run` when the documented driver mode supports it. |
| `E5201` | Self-host driver could not parse an entry program from the provided source set. | Provide a readable `.aic` file or package manifest with a main source file. |
| `E5202` | `aic_selfhost` could not read the requested source input. | Check the file or package path and filesystem permissions. |
| `E5203` | `aic_selfhost build` could not write the requested backend artifact. | Check the output directory and filesystem permissions. |
| `E5204` | `aic_selfhost` could not materialize a native executable from the self-host LLVM artifact. | Ensure `clang` is available and the backend-covered program emitted valid LLVM IR. |
| `E5205` | Low-level self-host driver run execution is not enabled for direct library calls. | Use the `aic_selfhost run` executable path, which materializes and runs backend-covered programs. |
| `E6001` | Deprecated std API usage warning (for example `std.time.now`). | Migrate to replacement API shown in diagnostic help (for example `std.time.now_ms`). |
| `E6002` | `aic std-compat --check` detected baseline incompatibility. | Keep compatibility (or deprecate first), then regenerate baseline only for intentional additive API change. |
| `E6003` | Typed hole (`_`) was accepted and inferred from context. | Replace `_` with the inferred concrete type when finalizing API/contracts. |
| `E1296` | Typed hole (`_`) type could not be inferred, so the program cannot be built. | Write the concrete type, or call the function/use the field so the type can be inferred. |
| `E1297` | Invalid assignment place (`x.f` on a value without fields, `p[i]` on a non-`Vec`, non-`Int` index). | Assign to a struct field, tuple element (`t.0`) or `Vec` element with an `Int` index. |
| `E1298` | Assignment through a `Ref`. | Take a `RefMut` parameter and pass `&mut place`. |
| `E1299` | `async` method with a `&mut self` receiver. | Take `self` and return the updated value. |
| `E1303` | `&mut self` method used as a function value. | Call the method directly or wrap the call in a closure. |
| `E1304` | Index expression on a non-indexable type, or indexing / list literal without the std module import. | Index a `Vec`, `Map`, `String` or `Bytes`, and import its std module (`import std.vec;`). |
| `E1306` | Loop label not followed by `:` and a loop. | Write `'name: while ...`, `'name: loop ...` or `'name: for ...`. |
| `E1307` | `break`/`continue` label names no enclosing loop. | Label a surrounding loop or remove the label. |
| `E1308` | Loop label already used by an enclosing loop. | Give the inner loop a different label. |
| `E1309` | Range pattern matches no value. | Write the lower bound first; `a..b` excludes `b`. |
| `E1310` | Malformed range pattern or range expression. | Use `lo..=hi`, `lo..hi`, `lo..` or `..=hi` with integer or char bounds, or constants of these types. |
| `E1311` | Open range used as a value, or range bounds that are not integers or chars (also in a `for` loop head). | Give both bounds (`a..b`); use open ranges only as slice indexes; count integers or chars. |
| `E1312` | Explicit type arguments do not fit the callee. | Give one type per generic parameter, in order, directly before the call's arguments. |
| `E1305` | Lossy or non-numeric `as`, or an unavailable conversion method. | Use `checked_to_*` (Option), `saturating_to_*` or `wrapping_to_*` for integers, `to_f32` / `to_f64` for floats. |
| `E1302` | `let ... else` block does not diverge. | End the block with `return`, `break`, `continue` or `panic(...)`. |
| `E1110` | Refutable pattern in a plain `let`. | Use `let PATTERN = expr else { return ...; };` or `if let`. |
| `E1111` | Parameter or type parameter with the name of an earlier one in the same list. | Give each a name of its own. |
| `E1314` | User file declares a reserved `module std.*;` name. | Rename the module (`module app.name;`); only std roots may use `std.*`. |
| `E1315` | `intrinsic fn` without a backend lowering, or with the wrong signature. | Declare only intrinsics the compiler implements, with their expected signature, or write a plain function. |
| `E1316` | Cyclic const dependency. | Give one constant in the cycle an initializer that does not refer back. |
| `E1317` | Const initializer or field default has no compile-time value. | Avoid division by zero, keep the result in the declared type's range, and give a tuple struct or a refinement type a value that its condition allows. |
| `E1318` | Cyclic type alias. | Make one alias in the cycle name a concrete type. |
| `E1319` | JSON serialization of a type without a JSON form: it contains a function, `dyn` or `Async` value, a `std` type that stands for a resource, a `Set`, a `Deque`, or a `Map` with other keys than `String`, or it has private parts in another module. | Serialize plain data, use a `Vec` for a set or for a map with other keys, derive the traits for a type with private fields, or write `impl Serialize` and `impl Deserialize` for the type. |
| `E1320` | Integer arithmetic on literals always overflows its type, or a shift always has an amount that is not allowed. | Use a wider type, or an explicit `wrapping_*`, `checked_*` or `saturating_*` method. Shift by less than the number of bits. |
| `E1321` | Invalid integer overflow-policy method call. | Call it on an integer, with an operand of the same type; use `checked_div` / `checked_rem` for division. |
| `E1322` | Macro call `name!(..)`. | Call the function (`println!("{}", x)` -> `println_str(f"{x}")`, `format!` -> `f"..{x}.."`, `vec![1]` -> `[1]`). |
| `E1323` | Type arguments in `<..>`. | Write `Vec[Int]`, `Option[T]`, `Map[K, V]`. |
| `E1324` | `impl Trait for Type`. | Write `impl Trait[Type] { .. }`. |
| `E1325` | A form of another language: `var`, `elif`, `x++`, `a ? b : c`, `T[]`. | Write the form that the message names. |
| `E1326` | `for (x in items)` with parentheses. | Write `for x in items { .. }`. |
| `E1327` | Moving a handle or a value with a `drop` method out of a `Vec` element, an `Arc`, a closure capture, or a type with `drop`, or changing it through a second name. | Use or change the value in place, or move its owner as a whole. `vec.take_at` and `vec.swap_remove` take an element out of a `Vec`. |
| `E1328` | Generic function copies a value that has a single owner. | Call a function that moves the value. |
| `E1332` | A reference gets away from its place. | Store, return or capture the value: `T` in place of `Ref[T]`. |
| `E1333` | An argument overlaps with a `RefMut` argument. | Read the value into a variable before the call. |
| `E1334` | A reference outlives its place. | Declare the variable before the reference, or use the value. |
| `E1335` | `&mut` of a part of a struct with an `invariant`. | Lend the whole struct: `&mut value`. |
| `E1336` (retired) | Reference to the field `handle` of a handle type of `std`. | See `E2102`. |
| `E1337` | Type arguments that grow at each step of a recursive type. | Refer to the type with the same type parameters. |
| `E1338` | `*` on a value that is neither a `Box` nor a reference. | Remove the `*`. |
| `E1340` | A closure with a captured `RefMut` runs in `panic.catch`. | Read the value before the closure, return the new value from it, and assign it after `catch`. A closure that only reads it can capture a `Ref`: `let value = &*r;`. |
| `E1341` | The closure for `panic.catch` changes a captured variable. | Return the new value from the closure, and assign it in the `Ok` case. |
| `E1342` | `drop` of a trait `Drop` has a default body or another form than `fn drop(self: T) -> ();`, or (warning) a method `fn drop(self) -> ()` is not in an `impl Drop[Type]`. | Move the method into an `impl Drop[Type]`, or give it another name. End the method in the trait with `;`, and write `drop` in each `impl`. Work that types share goes into a function that each `drop` calls. |
| `E1345` | The constants or types of an `impl` and of its trait differ. | Add `const NAME: Type = value;` or `type Name = Type;` to the `impl`, or remove the one that the trait does not declare. For the former form of `impl Iterator[Counter, Int]`, run `aic diag apply-fixes`. |
| `E1346` | `T::NAME` without a bound that has `NAME`. | Add the bound to the type parameter: `[T: Packet]`. |
| `E1347` | `T::NAME` fits two traits, or a constant or a type needs itself. | Name the trait: `Packet::SIZE::[T]`, `Source[T]::Item`. For an item that needs itself, give one of those on the way a value or a type of its own. |
| `E1348` | A constant has another type than its trait declares, or a type has another `Item` than a bound says. | Write the type of the trait. For a bound `T: Source[Item = Int]`, use a type with this `Item`. |
| `E1349` | The type of an `impl` has no `impl` of a supertrait. | Add the `impl` that the help names, such as `impl Shape[Crate] { .. }`. |
| `E1350` | Wrong supertrait in a trait declaration. | Break the cycle: put the methods that both traits need into a third trait. Name each supertrait once, and write all its type arguments with the type itself first: `Convert[T, Int]`. |
| `E1351` | Two `impl` blocks fit one type. | Remove one (or the name in `#[derive(..)]`), give one a bound that the type does not have, or put the special case into a struct of its own. |
| `E1352` | Type parameter of an `impl` that is not declared, or that the header does not name. | Write `impl[T] Shape[Stack[T]]`; `aic diag apply-fixes` adds the `[T]`. Remove a parameter that the header does not need, or give it to the method. |
| `E1353` | `Drop` or a core trait for all types. | Write the `impl` for a struct or enum. For `Drop` with a bound, add the bound to the struct: `struct Lease[T: Show]`. |
| `E1355` | `<`, `<=`, `>` or `>=` on a type without `Ord`. | Implement `Ord` from `std.traits` for the struct or enum, or add the bound `T: Ord`. |
| `E1356` | A core trait is implemented for a type that is not a struct or enum of the program. | Put the value into a struct of the program and implement the trait for the struct. |
| `E1357` | A method of a core trait takes a value with one owner over. | Read the fields of the parameter; in `clone`, build a new value. |
| `E1358` | `#[derive(..)]` is written wrong. | Name one or more of `Eq`, `Ord`, `Hash`, `Display`, `Debug`, `Clone`, `Serialize` and `Deserialize`, each once, before a struct or enum. Write an `impl` for a trait of the program. |
| `E1359` | A part of the type has no trait that is derived. | Derive the trait for the type of the part too, change the part, or write the `impl`. |
| `E1360` | The parts of the type do not decide what the derived trait does. | Write the `impl` that the help shows. For a text of all parts, derive `Debug`. |
| `E1361` | A key type of a `Map` or a member type of a `Set` has no `Hash` or no `Eq`. | Derive or implement `Hash` for the struct or enum that the help names. Use a number, a text or a rounded value in place of a `Float`. |
| `E1362` | A key of a `Map` or a member of a `Set` has one owner, a value of a `Map` must be ended, or one of them is a reference. | Use a number or a text as the key. Keep values that must be ended in a `Vec` and store the index of each value in the map. |
| `E1365` | `IntoError` between two types that are not of the program. | Convert the error with `map_err` before `?`, or return a struct or enum of the program as the error. |
| `E1367` | A condition stands on a type that cannot have one. | Use a struct with an `invariant` for a value with parts. For another refinement type, write the whole condition over its base. |
| `E1368` | Code changes the value in a type with a condition. | Make a new value: `p = Port(p + 1);`. |
| `E1369` | A type with a condition has a `try_new` of its own. | Give the function another name, such as `parse`. |
| `E1370` | Trait in `dyn` is not object-safe. | Use `self: Self` receivers, no generic or `&mut self` methods, no trait generics, constants or associated types. |
| `E1371` | `total` before `async fn`, `extern`, `intrinsic`, or on a trait method signature. | Remove `total`; it marks `fn` and `unsafe fn` only. |
| `E1372` | A `#[no_share]` function needs a second owner of a value. | Read the value before something keeps it, or build the second value; remove `#[no_share]` when a copy is fine. |
| `E1373` | `#[no_share]` on something that is not a function with a body. | Move it before a function or method; it takes no arguments. |
| `E1374` | The `drop` method of a `Drop` implementation is called. | Put the local into a block of its own for an earlier end, or move the work into a method with another name that the program and `drop` can both call. |
| `E1375` | `Drop` is implemented for a type that cannot have a `drop` method. | Put the value into a struct of the program and implement `Drop` for the struct. |
| `E1376` | An attribute would do nothing. | Correct the name (the help names the nearest one), or move the attribute of a test before a function that is not `async` and not in an `impl` block. Write `#[property]` for a function with parameters. |
| `E1377` | A struct literal in a head (`for`, `if let`, `while let`, ..) has no parentheses. | Write `for tag in (User { tags: [1] }).tags { .. }`. |
| `E1378` | A function changes a `Map` or `Set` of its caller, and its signature does not say so. | When the caller should see the change, take a `RefMut` (`&mut self`) and call with `&mut`, or return the changed value. When it should not, work on a new map. For a whole project of older code, run `aic migrate`. |
| `E1379` | A function declares the effect `change`. | Remove it. The parameters show what the function changes. |
| `E1381` | The code has too many levels in each other. | Put an inner part into a binding or a function. Write a loop over a list for a very long chain. |
| `E1382` | A `#[no_alloc]` function can ask for heap memory. | Follow the spans: they are the calls from the function to the memory. Let the caller make the value and hand it over, or remove `#[no_alloc]`. |
| `E1383` | A `#[no_copy]` function can copy the contents of a value. | Read the value where it is, or hand it over. Make a changed text or `Vec` in the caller, or remove `#[no_copy]`. |
| `E1384` | A value can get or lose an owner in a `#[no_rc]` function. | Let the caller keep the value and only read it, or move it on. Remove `#[no_rc]` when a value has to end here. |
| `E1385` | A promise about costs is not proven. | Do the work that the compiler does not see outside of the function: a C function, a file, a function value from other code. For the warning, call the function in a `#[test]`. |
| `E1386` | A promise about costs is in a wrong place, has arguments, or is there twice. | Write it once before a function or method with a body: `#[no_alloc]`. |
| `E1387` | A limit for the memory of a test is in a wrong place, has a wrong number, or is there twice. | Write it once next to `#[test]`: `#[allocation_limit(1_000)]`. For a promise about a function, write `#[no_alloc]`. |
| `E1388` | A test requested more memory than its limit. | Request less at the places in the message, or write a larger number. |
| `E1389` | Nobody knows how much memory a test with a limit requested. | Wait for all threads and tasks in the test. |
| `E1390` | A `#[no_panic]` function can panic. | Prove the place with a comparison, a `requires` clause or a type with a condition, or return an error. `panic.catch` stops a panic inside. |
| `E1393` | A new variable in a pattern has the name of a constant (warning). | Compare in a guard, `value if value == limit`, or write the name of the constant with capital letters. |
| `E1394` | A constant cannot be the pattern. | Use a constant of the type of the matched value, or compare in a guard: `value if value == LIMIT`. |
| `E1395` | Two fields have one name in written data. | Give one of them another name with `#[name("..")]`. |
| `E1396` | `#[name(..)]` has wrong arguments, or it is there twice. | Write one text: `#[name("userId")]`. |
| `E6004` | Import was declared but never used. | Remove the import or use a symbol from that module. |
| `E6005` | Function, method, constant or type is unreachable from entrypoint or otherwise unused. | Remove it, or use it in code that can run. |
| `E6006` | Nothing reads or assigns a variable, a parameter or a name in a pattern. | Prefix with `_` to mark intentional non-use, or remove the binding. |
| `E6007` | Historical compatibility code for the retired Windows net/TLS build guard. Current builds should not emit it after Windows parity landed. | If it appears, you are likely using stale tooling or stale generated artifacts; rebuild with the current compiler/runtime. |
| `E6008` | The result of a call that does nothing else is not used. | Keep the new value (`v = vec.push(v, x);`), or write `let _ = f(x);`. |
| `E6009` | A statement ignores a `Result`. | Return the error with `?`, handle it with `match`, or write `let _ = f(x);` to ignore it on purpose. |
| `E6010` | A part of `std` that can change in each version. | Use another function, or add the name to `unstable = [..]` in `[package]`. The help has the line. |

## Change policy

- Never reuse a retired code for a different semantic error.
- Avoid deleting codes once published; keep compatibility for tooling.
- Diagnostic code changes are breaking for machine consumers and require migration notes.
