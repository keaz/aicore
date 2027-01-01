# Generics Reference

See also: [Types](./types.md), [Expressions](./expressions.md), [Pattern Matching](./pattern-matching.md)

This page documents generic syntax and inference/coherence behavior. Equal `impl` blocks are found in `src/resolver.rs`, overlaps in `src/typecheck/impl_match.rs`, bounds and inference in `src/typecheck.rs`, and instantiation names come from `src/mangle.rs`.

## Grammar

```ebnf
generics         = "[" generic_param ("," generic_param)* ","? "]" ;
generic_param    = ident (":" trait_bounds)? ;
trait_bounds     = trait_name ("+" trait_name)* ;
trait_name       = (ident ".")* ident ;            (* `Show`, `a.util.Show` *)
where_clause     = "where" where_item ("," where_item)* ;
where_item       = ident ":" trait_bounds ;

type_args        = "[" type ("," type)* ","? "]" ;
call_type_args   = "::" type_args ;   (* before a call's arguments: f::[Int](x) *)

fn_generics      = "[" fn_generic_param ("," fn_generic_param)* ","? "]" ;
fn_generic_param = generic_param | "effect" ident ;    (* an effect variable *)
fn_decl          = "fn" ident fn_generics? "(" ... ")" "->" type where_clause? ... ;
struct_decl      = "struct" ident generics? "{" ... "}" ... ;
enum_decl        = "enum" ident generics? "{" ... "}" ;
trait_decl       = "trait" ident generics? supertraits? (";" | "{" (trait_method | trait_const)* "}") ;
supertraits      = ":" supertrait ("+" supertrait)* ;
supertrait       = trait_name type_args? ;         (* `Shape`, `Convert[T, Int]` *)
trait_method     = ("async" | "unsafe")* "fn" ident generics? "(" ... ")" "->" type where_clause? ... (";" | block) ;
trait_const      = "const" ident ":" type ("=" expr)? ";" ;
impl_decl        = "impl" generics? type where_clause? (";" | "{" (impl_method | const_decl)* "}") ;
```

## Semantics and Rules

- Generic parameters are supported on functions, structs, enums, traits, and `impl` blocks. Bounds can be written on function, method, struct, enum and type alias parameters (`struct S[T: Show]`, `enum E[T: Show + Size]`); `where` clauses only on functions, trait methods and `impl` blocks. Bounds on type alias parameters must name known traits (`E1259`), but an applied alias is checked through the type it expands to: `type H[T: Show] = Holder[T];` is needed for `Holder`'s bound, and `H[Bool]` is `E1258` because `Holder[Bool]` is.
- Type arguments use square-bracket syntax (`Name[T]`).
- Generic method declarations are supported inside both inherent impl blocks and trait impl blocks.
- Function and trait-method declarations support `where` clauses, and inline bounds are equivalent to the same constraints written in `where`.
- Generic arity is checked for all known generic families (`E1250`). A type that takes no type arguments, such as a primitive (`Int[Bool]`, `String[Int]`), a struct or enum without generic parameters, or a generic parameter itself (`T[Int]`), is also `E1250` wherever the type is written (see [types](types.md)).
- Function generic inference is constraint-based and deterministic:
  - from argument types
  - from expected return context when available
- Generic arguments flow into nested expressions:
  - an argument is checked against its parameter type with the callee's generic parameters replaced by what is already known, never by the callee's type-variable names
  - a generic struct literal or generic call used directly as an argument is inferred from its own fields or arguments (`unbox(Box { value: 41 })`)
  - an argument whose type is still incomplete after all arguments were checked is checked again once the sibling arguments have fixed the bindings, so generic constructors need no annotation: `vec.push(vec.new_vec(), 5)` is `Vec[Int]`
  - the expected result of a call fixes what its arguments leave open: in `let o: Vec[Option[Int]] = vec.vec_of(None());` the argument is an `Option[Int]`
  - a number literal without a suffix is checked after the arguments and parts that can say its type, so `pick(3, n)` and `pick(n, 3)` are the same call (see [Number literals](types.md#number-literals))
  - the parts of a struct literal or a variant give each other their types, in any order: `Node { kids: [], item: 1.5 }`, `Cons("a", box.new_box(Nil()))`. When no part says the type of an empty value, it needs an annotation (`E1212`)
- Type arguments are invariant in their integer width: lossless widening applies to values only. A type parameter is bound by its first occurrence, in argument order and then from the expected return type; number literals come last. A later value of another integer type is accepted only where the parameter is the whole parameter type (`b: T`) and the value widens losslessly into the binding (`pick(n, small)` with `n: Int`, `small: UInt8`), and a number literal without a suffix takes the type of the binding (`pick(a, 7)` with `a: Int32` is an `Int32` call); inside a type argument (`v: Vec[T]`) the width must match exactly, so `both(ints, bytes)` for `fn both[T](a: Vec[T], b: Vec[T])` is `E1214`. Code generation instantiates the function with the same bindings and widens the value at the call. The result is a value too: with `small: Int16`, `let r: Int = first(small, 300);` calls `first[Int16]` and widens the result.
- If generic inference is incomplete, checker reports inference failure and requests stronger type context (`E1204` for a `let`, `E1212` for a call).
- A `let` without an annotation whose initializer type is incomplete (`vec.new_vec()`, `map.new_map()`, `None`, `Ok(1)`, a call of `fn mk[T]() -> Option[T]`, or a struct literal with one of them such as `Row { cells: vec.new_vec() }`) takes its type from a later use: `let v = vec.new_vec(); let w = vec.push(v, 42);` makes `v` a `Vec[Int]`. A use is any place that expects a concrete type: a call argument, a later `let` with an annotation or one that hides the binding (`let v = vec.push(v, 42);`), an assignment, a struct field or a tail expression. It can come after other uses, and it can be inside an `if`, `while`, `loop` or `for` body or a `{ }` block. The checker then checks the initializer again with that type, as if it were the binding's annotation, so `liyana build` lowers the initializer as that type and instantiates the generic functions it calls (#513). A chain of bindings is typed together: in `let a = None; let b = a; take(b)`, both `a` and `b` take the type of `take`'s parameter.
- A text shows values of many types, so it decides a type only when no other use does. In `let v = mk(); let s = f"{v}"; half(v)` for `fn mk[T]() -> T`, `v` has the type of the parameter of `half`, wherever the text stands. With the text alone, `v` is a `String`. The same holds for the names of a pattern and for a parameter with the type `_`.
  For example, `liyana check --show-holes example.liy` reports `Int` for `p` in this program. The addition and the call agree on its type.

  ```liyana
  fn next(p: _) -> Int {
      let shown = f"{p}";
      p + 1
  }

  fn main() -> Int {
      if next(41) == 42 { 0 } else { 1 }
  }
  ```

- A binding no use fixes is `E1204` (`cannot infer concrete type for let binding`): it is never used where a concrete type is expected, a new `let` of the same name hides it first, or its only uses are in a closure body or a `match` arm, which check a copy of the bindings. The value of a `let` pattern takes no type from the later uses of its names: `let (a, b) = (None, 1);` needs the type after the whole pattern, `let (a, b): (Option[Int], Int) = (None, 1);`. A type parameter of the enclosing function does not fix it either: for `x: T`, `let v = vec.new_vec(); vec.push(v, x)` is `E1204`; write `let v: Vec[T] = vec.new_vec();`. Uses that disagree are reported at the second use (`E1214` for `ints(v) + strs(v)`). An initializer that is wrong on its own keeps its error, because a later use does not stand in for an annotation inside it: `let inc = |x| -> Int { x + 1 };` is still `E1280` (closure parameter without a type), and a unit variant of a user generic enum, `let t = Leaf;` for `enum Tree[T] { Leaf, Node(T) }`, is still `E1212`. Annotate those bindings, or build the value with a generic function (`fn leaf[T]() -> Tree[T] { Leaf }`, then `let t = leaf();`).
- A written type also reaches a generic call through `?` and `match`: in `let v: Vec[Int] = load()?;` the call is a `load::[Int]()`, and its error type is the one of the enclosing function. For a `match`, an arm that gives the payload unchanged passes the type on: `let ends: (Sender[Int], Receiver[Int]) = match try_channel() { Ok(ends) => ends, Err(_) => { return 1; } };`. The arms also fix what the matched value leaves open: `None()` is an `Option[String]` in `match None() { Some(x) => len(x), None => 0 }`, and in `match None() { Some(v) => v, None => "none" }`. A name of a pattern that an arm uses and that nothing fixes is `E1204`: `x` in `match None() { Some(x) => size(x), None => 0 }` for `fn size[T](x: T) -> Int`.
- A generic call whose type parameter nothing fixes is `E1212`, wherever its value goes: `mk();`, `match mk() { Some(_) => 1, None => 0 }` or `mk().0` for `fn mk[T]() -> ..`. The help shows the call with type arguments (`mk::[Int]()`). The same holds for an argument that does not say its whole type: `kind(Mark { n: 1 })` for `struct Mark[T] { n: Int }` and `fn kind[T](m: Mark[T]) -> Int`, or `has(None())`.
- A type parameter that neither a parameter nor the result names (`fn none_of[T: Shape](n: Int) -> Int`) is chosen by the call alone: `none_of::[Circle](3)`. Without type arguments the call is `E1212`. Each choice is an instance of its own, also when the values have the same types: `none_of::[Circle](3)` and `none_of::[Square](3)` run different code.
  - When the parameter has no bound and nothing in the contract or the body names it either (`fn conv[T, U](self: Counter)` in an `impl` of a trait whose method has two type parameters), every type gives the same code, and the call does not name it.
  - A call through a trait bound (`x.conv(3)` with `x: T` and `T: Conv`) has no place for type arguments. It is `E1212` when an `impl` of the trait uses a type parameter of the method that the method's signature does not name.
- Explicit type arguments: `f::[Int](x)`, `pair::[Int, Bool](1, true)`, `vec.new_vec::[Int]()`, `x.map_or::[Int, Int](0, f)`, `Some::[Int](5)`, `Ok::[Int, String](1)`, `Filled::[Int](5)`. They give the callee's generic parameters in declaration order (for a method, all of the method's generic parameters, including the ones its receiver fixes) and take precedence over inference, so arguments are checked against them (`E1214` on a mismatch). An integer argument widens into the parameter first: `show::[Int](small)` calls `show[Int]`. A wrong count, type arguments on a non-generic callee, on trait-bound or built-in methods, an empty list, or `::[..]` without call arguments is `E1312`. `::[` is used instead of `f[Int](x)` because `f[Int]` already means indexing.
- Trait bounds on generic params are validated:
  - bound traits must exist (`E1259`)
  - a bound `T: Show` needs a trait with exactly one type parameter, which stands for the implementing type: `trait Show[T] { fn show(self: T) -> Int; }` (`E1259` for other arities). A trait without type parameters, the kind `dyn` needs, cannot be a bound, and a trait with a type parameter cannot be used as `dyn` (`E1370`)
  - concrete substitutions must have a matching `impl` (`E1258`): `impl Trait[ConcreteType];`, or a [generic one](#generic-implementations) whose own bounds hold
  - a type parameter in scope satisfies a bound when its own bounds (inline or in a `where` clause) include the trait: `fn outer[T: Show](y: T) -> Int { inner(y) }` calls `fn inner[T: Show]`, and `fn outer[T](y: T)` or `fn outer[T: Size](y: T)` is `E1258` with the help ``add the bound to 'T' (`T: Show`)``. Inside a trait's method signatures, `Self` and the trait's own parameter satisfy that trait
- Bounds on struct and enum parameters are checked like function bounds (#515). The declaration reports an unknown trait or a trait whose arity is not 1 (`E1259`). Every type that applies the struct or enum needs type arguments that satisfy the bounds (`E1258`, `type 'Bool' does not satisfy trait bound 'T: Show' of struct 'Holder'`):
  - types written in parameters, return types, struct fields, enum payloads, type aliases (also where an alias is applied), `let` and closure annotations, `impl` headers, `as` targets and explicit type arguments, including nested ones (`Option[Holder[Bool]]`, `(Int, Choice[Bool])`, `Fn(Holder[Bool]) -> Int`)
  - struct literals (`Holder { v: true }`), tuple-struct constructors (`Pair(1.5, 2.5)`) and enum constructors (`One("x")`, `Choice::One::[Bool](true)`), for the type arguments they infer. A type argument that the expected type already fixed is reported once, where that type is written: `let h: Holder[Bool] = Holder { v: false };` is one `E1258`, at the annotation
  - a type parameter applied to a bounded type needs the bound itself, as in Rust: `fn wrap[U](x: U) -> Holder[U]`, `struct Outer[U] { h: Holder[U] }` and `impl Holder { fn get[T](self: Holder[T]) -> T { self.v } }` are `E1258`; write `U: Show` and `T: Show`. Bounds are not implied by the types a declaration mentions
- A method of the bound trait works on a field of a bounded type through the bound of the function or method that reads it: `fn shown[T: Show](h: Holder[T]) -> Int { h.v.show() }`.
- A method of a bound trait can be called on a bounded value (`x.show()`) whatever the type parameter is called. In the method's signature, the trait's own type parameter (and `Self`) stands for the bounded parameter: with `trait Combine[T] { fn combine(self: T, other: T) -> T; }`, `a.combine(b)` in `fn f[X: Combine](a: X, b: X)` takes an `X` and returns an `X`. This holds for bounds in `[...]` and in `where` clauses, for several bounds on one parameter (`X: Combine + Show`), for several parameters bounded by one trait (`fn two[A: Show, B: Show]`, where `A` and `B` stay different types, so `a.combine(b)` is `E1214`), and for bounded parameters of `impl` methods. A method that is not declared on any bound of the parameter is `E1228`.
- A method of a bound trait can have type parameters of its own. The arguments and the type that the code around the call expects say what they are, as in a call of a generic function: with `trait Pick[T] { fn choose[U](self: T, a: U, b: U) -> U; }`, `p.choose(1, 2) + 3` is an `Int` and `p.choose(1, "a")` is `E1214`. Their bounds hold too (`E1258`). A type parameter that stays open is `E1212`, or `E1204` at a `let` without a type. Such a call takes no type arguments (`p.choose::[Int](1, 2)`); bind the value with a type annotation instead.
- A call through a bound runs the method of the trait of that bound. When two traits have a method with the same name, also in two modules, `x.show()` in `fn f[T: ShowA](x: T)` always runs the one of `impl ShowA[..]`, whatever else the type of `x` has.
  - A method that several bounds of the parameter declare (`T: ShowA + ShowB`) is `E2104`. Pass the value to a function that has one of the bounds, and call the method there.
  - A call on a value of a known type follows the rules in [Modules](./modules.md#methods-with-equal-names).
- The core traits of `std.traits` (`Eq`, `Ord`, `Hash`, `Display`, `Debug`, `Clone`) are also what the operators and `f"{x}"` use, and the types of the language have them without an `impl`: `fn newest[T: Ord](a: T, b: T) -> T { if a > b { a } else { b } }` works for `Int`, `String` and tuples. `==` needs no bound. See [Core Traits](core-traits.md).
- Two `impl` blocks of a trait for one type are an error: see [Overlaps](#overlaps).
- Inherent impl targets are named types (`struct` or `enum`, `E1106` otherwise). The type parameters belong to the block, `impl[T] Box[T] { fn get(self: Box[T]) -> T { self.value } }`, or to each method, `impl Box { fn get[T](self: Box[T]) -> T { self.value } }`: see [Generic implementations](#generic-implementations).
- Trait methods participate in the same static resolution path as trait-bounded generic calls.
- A trait method can have a body, which an `impl` can leave out: see [Default method bodies](#default-method-bodies).
- A trait can ask for other traits: see [Supertraits](#supertraits).
- A trait can declare constants and functions without `self`, and `T::SIZE` and `T::zero()` use them: see [Associated constants](#associated-constants).
- A trait can declare types that each `impl` gives, and `T::Item` names them: see [Associated types](#associated-types).
- Built-in constructor behavior participates in generic inference:
  - `Some(v)` => `Option[T]`
  - `None` => `Option[<?>]` until constrained
  - `Ok(v)` / `Err(e)` => `Result[T, E]` forms with partial inference until constrained
- A function or method can have effect variables beside its type parameters: `fn twice[T, effect E](f: Fn(T) -> T effects { E }, x: T) -> T effects { E }`. They stand for the effects of the functions that a call hands over. A call never writes them, so `::[Int]` counts the type parameters only. [Effect variables](./effects.md#effect-variables) has the rules.
- Generic function values cannot be used as first-class values without specialization (`E1282`): `let f: Fn(Int) -> Int = id;` fails for `fn id[T](x: T) -> T`. Wrap the call in a closure with concrete types: `|x: Int| -> Int { id(x) }`.
- Concrete generic instantiations are recorded in IR metadata (`generic_instantiations`) with deterministic mangled keys.
- Mangled keys escape each component and join the type arguments with `_S`: `pair[Int, Bool]` is `fn_pair_SInt_SBool`. Generic functions that share a bare name across modules (a user `first[T]` and a `first[T]` in another module) are recorded as separate instantiations; their keys include the function symbol as `#<symbol>`, escaped as `_x23_` (`fn_first_x23_1_SInt`).
- Mangling is injective, so distinct instantiations never share a name. `E1255` (mangling collision) remains only as an internal backstop.

## Generic implementations

The type parameters of an `impl` come right after the word: `impl[T] Stack[T]`. They hold for the whole block, so the block is for every `Stack`.

```liyana
import std.io;
import std.vec;

struct Stack[T] { items: Vec[T] }

impl[T] Stack[T] {
    fn new() -> Stack[T] { Stack { items: vec.new_vec() } }
    fn push(&mut self, item: T) -> () { self.items = vec.push(self.items, item); }
    fn size(self: Stack[T]) -> Int { vec.vec_len(self.items) }
    fn with[U](self: Stack[T], other: U) -> (Int, U) { (self.size(), other) }
}

impl Stack[Int] {
    fn total(self: Stack[Int]) -> Int {
        let mut sum = 0;
        for item in self.items { sum += item; };
        sum
    }
}

trait Shape[T] { fn area(self: T) -> Int; }

trait Describe[T] { fn describe(self: T) -> String; }

struct Square { side: Int }

impl Shape[Square] { fn area(self: Square) -> Int { self.side * self.side } }

// A stack of shapes is a shape.
impl[T: Shape] Shape[Stack[T]] {
    fn area(self: Stack[T]) -> Int {
        let mut sum = 0;
        for item in self.items { sum += item.area(); };
        sum
    }
}

// Everything with an area can describe itself.
impl[T: Shape] Describe[T] {
    fn describe(self: T) -> String { f"area {self.area()}" }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut numbers = Stack::new::[Int]();
    numbers.push(4);
    numbers.push(5);
    println_int(numbers.total()); // 9
    println_int(numbers.with("more").0); // 2
    let mut squares: Stack[Square] = Stack::new();
    squares.push(Square { side: 3 });
    println_str(squares.describe()); // area 9
    0
}
```

- **The name decides.** `impl[T] Stack[T]` adds methods to a type, and `impl[T: Shape] Describe[T]` implements a trait. Both have one form; the name after `impl[..]` is that of a type or of a trait. A declaration in the module counts first, then the imported modules. When a type and a trait of two imported modules have the name, it is the trait, and the path says it otherwise: `impl[T] shapes.Stack[T]`. A name that is neither is `E1103`. An alias stands for its type: with `type Ints = Stack[Int]`, `impl Ints { .. }` is a block for `Stack[Int]`.
- **Bounds.** `impl[T: Shape] Describe[T]` and `impl[T] Describe[T] where T: Shape` are the same. The block is for the types whose arguments have the traits, and its methods can use them. A type satisfies a bound by such a block too: with the blocks above, a `Stack[Stack[Square]]` goes to a function with the bound `T: Describe`.
- **Every type parameter is declared, and named by the header.** `impl Shape[Stack[T]]` without `[T]` is `E1352`, and the fix adds it. `impl[T, U] Stack[T]` is `E1352` too, because nothing says what `U` is.
- **Type parameters of a method** come after those of the block: `Stack::with::[Int, Bool](numbers, true)`. A method cannot declare a name of the block again (`E1111`).
- **Blocks without type arguments.** In `impl Stack { fn get[T](self: Stack[T], n: Int) -> T { .. } }` each method declares what it needs. This form stays valid.
- **One instance.** `impl Stack[Int]` is for this instance. `impl Stack[Int]` and `impl Stack[String]` can both have a method `total`. A call on another instance is `E1214`, and the error names the instances that have the method. So a type parameter can say in which [state](./memory.md#states-of-a-value) a value is.
- **Traits with several type parameters** take any types: `impl[T] Convert[Stack[T], T]`.
- **Methods for all types** need a trait: `impl[T] T { .. }` is `E1106`.
- Everything else works as for other blocks: default bodies, supertraits, `dyn` values, `async` methods and [core traits](./core-traits.md). A block `impl[T] Drop[Lease[T]]` has rules of its own, see [Memory](./memory.md#what-is-freed-and-when).
- Types that need each other's bound do not have it: with only `impl[T: Left] Right[T]` and `impl[T: Right] Left[T]`, no type has one of the traits.
- A method that calls itself with a larger type each time, such as `Stack[Stack[T]]` in a method of `Stack[T]`, would need an endless number of functions. It is `E1293`, or `E5037` in `liyana build` when the call goes through another function.

### Overlaps

A type has one `impl` of a trait at most, so a call has one meaning. Two blocks that fit one type are `E1351`, and the message names the type and both places:

```text
impl[T: Shape] Describe[T] { .. }
impl Describe[Square] { .. }     // E1351 when `Square` has `Shape`
```

- There is no "more special" block that wins. Give the special type a struct of its own, or make the general block smaller with a bound.
- Bounds count. The two blocks above are fine as long as `Square` has no `Shape`, because the compiler sees the whole program. While the type is open, a bound counts as one that can hold: `impl[T: Shape] Describe[Stack[T]]` and `impl[T: Named] Describe[Stack[T]]` overlap, also while no type has both traits.
- Traits with several type parameters compare all of them. `impl[T] To[T, Int]` and `impl[U] To[Vec[U], U]` meet at `To[Vec[Int], Int]`.
- Two methods with one name for one type are `E1351` too when their blocks are in one module. In different modules each module calls its own.
- Two `impl` blocks without type parameters for the same types are `E1105`.

**What this costs.** Every module can implement every trait for every type, also when both come from other packages. The compiler checks the whole program and not each package, so:

- A new `impl` in a package can give a program that uses it an overlap error, although neither changed anything else. This also holds for a new `impl Shape[Square]` that makes a bound true.
- Two packages with an `impl` of one trait for one type cannot be used in one program.

A package for others should therefore implement its own traits, or traits for its own types, and avoid blocks for all types of a trait that others implement.

### Methods of the type come first

When the header of a block of the type fits the value and the block has the method, the traits are not asked:

- Among such blocks the bounds choose; the overlap check leaves one at most.
- When no bound holds, the call is `E1258`. It does not fall back to a trait, because then a new bound or `impl` elsewhere would silently change what the call runs. The help names the trait's method if there is one; a function with a bound calls it.
- Without a fitting header, the traits are asked. A block counts only when its bounds hold, and several are `E2104` ([Methods with equal names](./modules.md#methods-with-equal-names)).

`examples/core/generic_impls.liy` is a runnable program, and `examples/core/generic_impls_invalid.liy` shows the errors.

## Default method bodies

A method in a `trait` can have a body. An `impl` that leaves the method out takes this body; an `impl` that has the method uses its own.

```liyana
import std.io;

trait Shape[T] {
    fn area(self: T) -> Int;
    fn name(self: T) -> String { "shape" }
    fn describe(self: T) -> String { f"{self.name()} of {self.area()}" }
}

struct Square { side: Int }
struct Circle { radius: Int }

impl Shape[Square] {
    fn area(self: Square) -> Int { self.side * self.side }
}

impl Shape[Circle] {
    fn area(self: Circle) -> Int { 3 * self.radius * self.radius }
    fn name(self: Circle) -> String { "circle" }
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(Square { side: 4 }.describe()); // shape of 16
    println_str(Circle { radius: 2 }.describe()); // circle of 12
    0
}
```

- The compiler checks a default body once, with the trait, also when no `impl` uses it. Inside of it the first type parameter of the trait (and `Self`) is any type with the trait: the body can call the methods of the trait on `self`, and those of the bounds of the parameter (`trait Report[T: Shape]`), but it cannot read a field (`E1229`). Its effects and capabilities are those that the method declares (`E2001`, `E2009`).
- A call on `self` runs the method of the trait for the type, so `describe` above prints the `name` of `impl Shape[Circle]`. This also holds when the type has an inherent method with that name.
- A method without a default body stays required (`E1107`), and an own method of an `impl` must match the signature of the trait (`E1108`). The types have to match, not the words: with `type Num = Int`, `-> Num` in the trait and `-> Int` in the `impl` are the same, and the type parameters of a method can have other names in the `impl`. Their bounds can have another order.
- A method of an `impl` can have fewer effects and [capabilities](effects.md#capabilities) than the trait declares, but not more (`E1108`). A call that knows the type (`item.save()`) needs the effects of the `impl`. A call through a bound or on a `dyn` value needs those of the trait, and so does a call of a default body.
- The names in a default body mean what they mean in the module of the trait. It can use private functions, constants and types of that module, and the `impl` can be in another one. The method is as visible as the trait.
- Everything else works as for a method that the `impl` writes: calls through a bound, by the path (`Square::describe(s)`), as a function value and on a `dyn` value; `self`, `&self` and `&mut self`; type parameters of the method; `async`; `#[no_share]`. A value with one owner has one owner in the default body too, and its `drop` runs at the same place.
- An `impl` must fit the bodies that it takes. A type without a [supertrait](#supertraits) of the trait is `E1349` there, also when the `impl` takes no body. A type with one owner is `E1328` when a body copies a value of the type (`[self, self]`): write the method in this `impl`, or change the body so that it moves the value.
- The method `drop` of a trait `Drop` cannot have a default body (`E1342`), because each type needs its own end. It is always `fn drop(self: T) -> ();`.
- A method of a trait can have `requires` and `ensures` clauses, with a body or without one. A method that an `impl` writes takes them over, and the default body has them too: see [Contracts of trait methods](./contracts.md#contracts-of-trait-methods).
- When a type has the same method from the default bodies of two traits, a call on a value is `E2104`, as for [methods with equal names](./modules.md#methods-with-equal-names). A function with a bound says which one.
- A default body is a generic function, so a recursion through it needs stack for each call: there is no [guaranteed tail call](../runtime-performance/tail-call-optimization.md).

`examples/core/trait_default_methods.liy` is a runnable program, and `examples/core/trait_default_methods_invalid.liy` shows the errors.

## Supertraits

A trait can name supertraits after a colon. A type that implements the trait must implement the supertraits too, so everything that has the trait has their methods.

```liyana
import std.io;

trait Shape[T] {
    fn area(self: T) -> Int;
}

trait Solid[T]: Shape {
    fn height(self: T) -> Int;
    fn volume(self: T) -> Int { self.area() * self.height() }
}

struct Crate { side: Int }

impl Shape[Crate] {
    fn area(self: Crate) -> Int { self.side * self.side }
}

impl Solid[Crate] {
    fn height(self: Crate) -> Int { self.side }
}

fn area_of[S: Shape](shape: S) -> Int { shape.area() }

fn both[S: Solid](solid: S) -> Int { area_of(solid) + solid.volume() }

fn main() -> Int effects { io } capabilities { io } {
    println_int(both(Crate { side: 3 })); // 36
    0
}
```

- `trait Solid[T]: Shape + Named` has two supertraits. A supertrait is a trait name, with its module in front where needed. The bounds of the first type parameter mean the same: `trait Solid[T: Shape]`.
- **At the `impl`.** `impl Solid[Crate]` without `impl Shape[Crate]` is `E1349`, and the help names the missing `impl`. The two can be in any order and in different modules.
- **At a bound.** `S: Solid` gives the methods of `Shape`, also over several levels, and an `S` goes to a function with the bound `S: Shape`. A trait that two paths reach counts once: with `Left: Base` and `Right: Base`, `x.id()` of `Base` is not ambiguous for `T: Left + Right`.
- **In a default body** `self` has the methods of the supertraits.
- **Equal names.** A method of a trait hides the one with its name in its supertraits. This holds for a bound, for a `dyn` value and for a call on a value of a known type. For the method of the supertrait, pass the value to a function with the bound `T: Shape`. Two supertraits with the same method, when neither is a supertrait of the other, make the call `E2104`.
- **Type arguments.** A supertrait with several type parameters gets all its type arguments. The first one is the type that implements the trait: `trait Count[T]: Convert[T, Int]`. The name alone stands for `Shape[T]`. A trait without type parameters writes `Self` there: `trait Count: Convert[Self, Int]`. This is also the way to a bound for a trait with several type parameters, because `T: Count` is a bound and `T: Convert` is not (`E1259`).
  - One supertrait can stand there twice with different type arguments: `trait Dual[T]: Convert[T, Int] + Convert[T, String]`. A call `x.convert()` is then `E2104`. Declare a trait with only one of them, such as `trait Count[T]: Convert[T, Int];`, and use it as the bound of a function that makes the call.
- **Core traits.** `Eq`, `Ord`, `Hash`, `Display`, `Debug` and `Clone` work as supertraits: `trait Key[K]: Eq + Hash + Display` makes `a == b` and `f"{a}"` valid for a `K: Key`. A type of the language, such as `Int`, has them without an `impl`.
- **`Send` and `Sync`.** `trait Job[T]: Send` accepts only types that can go to another thread, and a `T: Job` can be sent. The types have the traits by the rules in [Memory](./memory.md#values-that-cross-threads).
- **`Drop`.** `trait Lease[T]: Drop` accepts only types with a `drop` method. It gives no way to call `drop`: that stays `E1374`.
- **`dyn`.** A `dyn Solid` has the methods of `Shape` and becomes a `dyn Shape`: see [Dyn Trait Objects](./dyn-trait-objects.md#supertraits).
- **Private supertraits.** A public trait can have a private supertrait. Then only the module of the supertrait can implement the public trait, and other modules can use it as a bound and call its methods. A private supertrait of another module is `E2102`.
- Wrong declarations are errors at the supertrait: an unknown trait is `E1259`. `E1350` is a cycle, a trait that is its own supertrait, a supertrait that is named twice with the same type arguments, a wrong number of type arguments, and a first type argument that is not the type of the trait (`trait Solid[T]: Shape[Int]`).
- The bounds of the other type parameters of a trait (`trait Convert[T, U: Shape]`) hold at each `impl` too. A type that does not satisfy one is `E1258` there.

`examples/core/supertraits.liy` is a runnable program, and `examples/core/supertraits_invalid.liy` shows the errors.

## Associated constants

A trait can declare constants. Each `impl` gives them a value, and a generic function uses the one of its type parameter.

```liyana
import std.io;

trait Packet[T] {
    const SIZE: Int;
    const BITS: Int = Self::SIZE * 8;
    fn empty() -> T;
}

struct Header { id: Int }

struct Pair[A, B] { first: A, second: B }

impl Packet[Header] {
    const SIZE: Int = 12;
    fn empty() -> Header { Header { id: 0 } }
}

impl[A: Packet, B: Packet] Packet[Pair[A, B]] {
    const SIZE: Int = A::SIZE + B::SIZE;
    fn empty() -> Pair[A, B] { Pair { first: A::empty(), second: B::empty() } }
}

impl Header {
    pub const FIRST_ID: Int = 100;
}

fn buffer_size[T: Packet](count: Int) -> Int { count * T::SIZE }

const FRAME: Int = Header::SIZE + 4;

fn main() -> Int effects { io } capabilities { io } {
    println_int(buffer_size::[Header](3)); // 36
    println_int(Packet::BITS::[Pair[Header, Header]]); // 192
    println_int(Header::FIRST_ID + FRAME); // 116
    println_int(Packet::empty::[Header]().id); // 0
    0
}
```

- **In the trait** a constant has a type, and can have a default value. **In the `impl`** it has the same type (`E1348`) and a value. An `impl` can leave out a constant with a default value and no other one. `E1345` is a constant that is missing, that the trait does not declare, that is a method on the other side, or that the trait declares twice.
- **Without a trait.** `impl Header { const FIRST_ID: Int = 100; }` gives a type constants of its own. Other modules see them with `pub const` (`E2102` otherwise). A constant of a trait is as visible as the trait.
- **The value** has the rules of a [module constant](./types.md): literals, operators, other constants, and lists, tuples, tuple structs and newtypes of them (`E1287`, `E1288`), computed by `liyana check` (`E1317` for an overflow, a division by zero or a false `invariant`). It can use the constants of `Self`, of the type parameters of the block, of other types and of the module. A module constant, a field default and a contract can use the constants of a type.
- **An open type.** The value in an `impl` with type parameters is known once they are. `liyana check` computes it for each type that the program writes out, as in `Packet::SIZE::[Pair[Header, Header]]`. When only a generic function knows the type, an overflow is a panic at run time, never a wrong number.
- **Cycles.** Constants that need each other are `E1347`, also when one of them is a default value, or when the way goes through a block for other types. The message shows the way: `Body::SIZE -> Body::HALF -> Body::SIZE`.
- `Header::SIZE` is a [pattern](./pattern-matching.md#constants-as-patterns) in a `match`. `T::SIZE` is none (`E1245`), because its value is another one for each type. Compare it in a guard: `n if n == T::SIZE => ..`.
- A trait with a constant, or with a function without `self`, cannot be `dyn` (`E1370`): the value of a `dyn` type does not say which one is meant.

### Paths by a type

A path names a constant or a function without `self`:

| Path | Meaning |
|---|---|
| `T::SIZE`, `T::empty()` | the one of the type parameter `T`, by a bound or its supertraits |
| `Self::SIZE`, `Self::empty()` | in a trait the one of the type that implements it, in an `impl` the one of its type |
| `Header::SIZE`, `Header::empty()` | the one of a type: first its own, then those of its traits |
| `Stack::SIZE::[Int]`, `Stack::empty::[Int]()` | the one of `Stack[Int]`; the type arguments come last |
| `Packet::SIZE::[Header]`, `Packet::empty::[Header]()` | the one that the trait `Packet` gives to `Header`, with all type arguments of the trait |

- A constant has no parentheses (`E1218`), and a function needs them.
- A path that fits two traits is an error that names the full form of both: `T::SIZE` with `T: Packet + Frame` is `E1347`, with the help ``name the trait: `Packet::SIZE::[T]` or `Frame::SIZE::[T]` ``. For a function it is `E2104`.
- `T::LENGTH` that no bound of `T` declares is `E1346`. A type that does not have the trait of the path is `E1258`.
- A module can stand in front: `shapes.Header::SIZE`, `shapes.Packet::SIZE::[Header]`.
- `Self::new()` in `impl[T] Stack[T]` is the function for this `Stack[T]`. For another type, name it: `Stack::new::[Int]()`.

`examples/core/associated_constants.liy` is a runnable program, and `examples/core/associated_constants_invalid.liy` shows the errors.

## Associated types

A trait can declare types. Each `impl` says what they are, and a generic function names the one of its type parameter.

```liyana
import std.io;
import std.traits;

trait Source[S] {
    type Item;
    fn next_item(self: S) -> Option[(Self::Item, S)];
}

struct Countdown { from: Int }

struct Words { text: String, times: Int }

impl Source[Countdown] {
    type Item = Int;
    fn next_item(self: Countdown) -> Option[(Int, Countdown)] {
        if self.from == 0 { None } else { Some((self.from, Countdown { from: self.from - 1 })) }
    }
}

impl Source[Words] {
    type Item = String;
    fn next_item(self: Words) -> Option[(String, Words)] {
        if self.times == 0 { None } else { Some((self.text, Words { text: self.text, times: self.times - 1 })) }
    }
}

// The items of two sources, side by side.
struct Both[A, B] { first: A, second: B }

impl[A: Source, B: Source] Source[Both[A, B]] {
    type Item = (A::Item, B::Item);
    fn next_item(self: Both[A, B]) -> Option[(Self::Item, Both[A, B])] {
        match (self.first.next_item(), self.second.next_item()) {
            (Some((a, first)), Some((b, second))) => Some(((a, b), Both { first: first, second: second })),
            _ => None,
        }
    }
}

fn first_or[S: Source](source: S, other: S::Item) -> S::Item {
    match source.next_item() {
        Some((item, _)) => item,
        None => other,
    }
}

fn line[S: Source](source: S) -> String where S::Item: Display {
    let mut rest = source;
    let mut text = "";
    while let Some((item, next)) = rest.next_item() {
        text = f"{text} {item}";
        rest = next;
    };
    text
}

fn sum[S: Source[Item = Int]](source: S) -> Int {
    let mut rest = source;
    let mut total = 0;
    while let Some((n, next)) = rest.next_item() {
        total += n;
        rest = next;
    };
    total
}

fn main() -> Int effects { io } capabilities { io } {
    println_int(sum(Countdown { from: 4 })); // 10
    println_str(line(Words { text: "ho", times: 3 })); //  ho ho ho
    let both = Both { first: Countdown { from: 2 }, second: Words { text: "go", times: 5 } };
    let pair: (Countdown::Item, String) = first_or(both, (0, "nothing"));
    println_int(pair.0); // 2
    0
}
```

- **In the trait** `type Item;` declares the type. It can have bounds, `type Item: Display + Eq;`, but no default type and no type parameters of its own. **In the `impl`** `type Item = Int;` says what it is. A trait with an associated type needs it in each `impl`: `E1345` is a type that is missing, that the trait does not declare, or that is there twice.
- **A bound in the trait** holds for each `impl`: `type Item = Socket;` for `type Item: Display;` is `E1258` when `Socket` has no `Display`. In return, a function with `S: Source` can use it without writing it again.
- An `impl` can write `Int` or `Self::Item` in its methods. The two are the same type.

### Paths of types

| Path | Meaning |
|---|---|
| `T::Item` | the one of the type parameter `T`, by a bound or its supertraits |
| `Self::Item` | in a trait the one of the type that implements it, in an `impl` the one of its type. `Item` alone is `E1346`, with a fix |
| `Countdown::Item`, `Both[Countdown, Words]::Item` | the one of a type; it is the same type as `Int` or `(Int, String)` |
| `T::Inner::Item` | the one of an associated type, when `type Inner: Source;` or `where T::Inner: Source` gives it the trait |
| `Source[T]::Item`, `Convert[T, Int]::Out` | the one that the trait gives to `T`, with all type arguments of the trait |

- A path can stand wherever a type can: in fields of structs and enums, parameters, results, `let`, closures, type arguments (`vec.new_vec::[S::Item]()`), type aliases and in the types of an `impl`.
- `T::Item` that no bound of `T` gives is `E1346`, and the help names a trait that has it. A path that fits two traits is `E1347`, and the help has the full forms: ``write `Left[T]::Out` or `Right[T]::Out` ``. A type that needs itself (`type Item = Self::Item;`) is `E1347` too.
- A method that takes `T::Item` in a generic function knows only what the bounds say about it. It follows the rules of a type parameter: the item can be a type with one owner, so it moves, and its `drop` method runs where its last owner ends. `examples/core/associated_type_owners.liy` shows this.

### Bounds with associated types

- `where S::Item: Display` asks for a trait of the associated type. It can stand at functions, methods, `impl` blocks, structs, enums and traits. A call with another type is `E1258`.
- `S: Source[Item = Int]` accepts only the types whose `Item` is `Int`, and inside of the function `S::Item` and `Int` are the same type. This form can stand in `[..]` and in `where`, at everything that has bounds, and the type can use other type parameters: `fn copy[T, S: Source[Item = T]](from: S, to: Vec[T]) -> Vec[T]`. A type with another `Item` is `E1348`.
- `B: Source[Item = A::Item]` says that two associated types are the same.
- An associated type can be a function type, and its [effects](./effects.md#effects-in-function-types) are a part of it. `S: Source[Item = Fn(Int) -> Int]` refuses a source with `type Item = Fn(Int) -> Int effects { io };` (`E1348`), and `S: Source[Item = Fn(Int) -> Int effects { E }]` with an [effect variable](./effects.md#effect-variables) accepts both.
- Inference uses both directions: in `copy(numbers, list)` the type of `numbers` says what `T` is.

### Limits

- `S: Source[Item: Display]` and `where S::Item = Int` are `E1059`; the help has the form to write instead.
- The bound of an associated type is a list of traits. It cannot have `[Item = ..]` (`E1084`).
- A type in an `impl` without a trait is `E1084`. Use a [type alias](./types.md) next to it.
- The header of an `impl` cannot name an associated type: `impl[S: Source] Show[S::Item]` is `E1352`, because the item does not say what `S` is.
- Two blocks that only differ in `[Item = ..]` [overlap](#overlaps): `impl[S: Source[Item = Int]] Show[S]` and `impl[S: Source[Item = String]] Show[S]` are `E1351`.
- A trait with an associated type cannot be `dyn` (`E1370`), because the value does not say which type it is. Use a type parameter with the trait as its bound.

`examples/core/associated_types.liy` is a runnable program, and `examples/core/associated_types_invalid.liy` shows the errors.

## Example

A bound trait takes the implementing type as its type parameter. The bounded function parameter can have any name (`T` in `eval`, `X` in `eval_where`):

```liyana
import std.vec;

trait Score[T] {
    fn score(self: T) -> Int;
}

struct Meter { value: Int }

impl Score[Meter] {
    fn score(self: Meter) -> Int { self.value }
}

impl Score[Int] {
    fn score(self: Int) -> Int { self }
}

struct Box[T] { value: T }

fn unbox[T](b: Box[T]) -> T { b.value }

fn eval[T: Score](x: T) -> Int { x.score() }

fn eval_where[X](x: X) -> Int where X: Score { x.score() + 1 }

fn pair[A, B](a: A, b: B) -> (A, B) { (a, b) }

fn main() -> Int {
    let items = vec.push(vec.new_vec(), 5);
    let p = pair::[Int, Bool](1, true);
    eval(Meter { value: 41 }) + eval_where(unbox(Box { value: 2 })) + vec.vec_len(items) + p.0
}
```
