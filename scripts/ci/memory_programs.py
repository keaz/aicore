"""Random Liyana programs for `memory-fuzz.py`.

A case is a few functions with their own seed. They move, share, borrow and
change strings, vectors, tuples, structs, enums, closures, `dyn` values, maps
and values with a `drop` method, with branches, loops, guards and early exits.
The last function also lends its values to references (`Lender`), in every
second case also values in boxes that share their content (`Boxer`).
The case prints every value that it looks at. A program has many cases, because
most of the time goes into starting the compiler and building the runtime.

A case always passes the type checker and always ends: strings stay short, and
all loops of a function share one budget of turns.

The code is a tree of `Node`s, so that `reductions` can make a failing case
smaller without a parser.
"""

from __future__ import annotations

import random
import re
from collections.abc import Callable, Iterator
from dataclasses import dataclass

PRELUDE = '''module mem.fuzz;

import std.box;
import std.concurrent;
import std.io;
import std.map;
import std.string;
import std.traits;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }

trait Say { fn say(self: Self, z: String) -> String effects { io } capabilities { io }; }

type Level = Int where 1 <= self && self <= 9;

type Code = String where self.len() > 0;

struct User { name: String, tags: Vec[String], best: Option[String], level: Level, code: Code }

struct Home { one: Box[User], two: Box[User] }

struct Ints { items: Vec[Int], label: String }

struct Quiet { text: String }

struct Noisy { name: String, tags: Vec[String], who: User }

struct Hidden { name: String }

struct Crate { left: Noisy, right: Noisy, label: String }

enum Shape { Nothing, One(String), Pair(String, Vec[String]), Whole(User), Maybe(Option[String]) }

enum Slot { Vacant, Full(Box[String], String, Vec[String]) }

enum Cage { Open, Shut(Box[Noisy], Noisy, String) }

impl User { fn rename(&mut self, s: String) -> () { self.name = s; } fn tag(&mut self, s: String) -> () { self.tags = vec.push(self.tags, s); } fn title(self) -> String { self.name } }

impl Say[Quiet] { fn say(self: Quiet, z: String) -> String { both(self.text, z) } }

impl Say[User] { fn say(self: User, z: String) -> String { both(z, self.name) } }

impl Say[Hidden] { fn say(self: Hidden, z: String) -> String { both(self.name, z) } }

impl Drop[Noisy] { fn drop(self: Noisy) -> () effects { io } capabilities { io } { println_str(f"drop {self.name} {sv(self.tags)}"); right(self.who); } }

impl Drop[Hidden] { fn drop(self: Hidden) -> () effects { io } capabilities { io } { println_str(f"~drop {self.name}"); } }

fn sl(s: String) -> Int { string.len(s) }

fn right(u: User) -> () { let shown = f"{u.level}{u.code}"; same(string.substring(shown, 1, 2), "c"); same(if string.starts_with(shown, "0") { "0" } else { "" }, ""); }

fn cut(s: String) -> String { let n = sl(s); if n > 40 { f"{n}:{string.substring(s, n - 30, n)}" } else { s } }

fn both(a: String, b: String) -> String { cut(f"{a}/{b}") }

fn keep(s: String) -> String { match if sl(s) == 0 { Vacant() } else { Full(new_box(s), f"{s}.", [s]) } { Vacant => s, Full(one, _, _) => *one } }

fn at(v: Vec[String], k: Int) -> String { match vec.get(v, k) { Some(s) => s, None => "none" } }

fn no() -> Option[String] { None() }

fn so(o: Option[String]) -> String { match o { Some(s) => s, None => "-" } }

fn sv(v: Vec[String]) -> String { let mut r = f"{v.len}"; for s in v { r = both(r, s); }; r }

fn su(u: User) -> String { right(u); both(both(u.name, sv(u.tags)), so(u.best)) }

fn sw(v: Vec[User]) -> String { let mut r = f"{v.len}"; for u in v { r = both(r, su(u)); }; r }

fn st(t: (String, Vec[String])) -> String { let (a, b) = t; both(a, sv(b)) }

fn se(e: Shape) -> String { match e { Nothing => "nothing", One(s) => s, Pair(s, v) => both(s, sv(v)), Whole(u) => su(u), Maybe(o) => so(o) } }

fn mk(k: Int) -> User { User { name: f"n{k}", tags: [f"t{k}", f"u{k}"], best: if k % 2 == 0 { Some(f"b{k}") } else { None() }, level: Level(k % 9 + 1), code: Code(f"c{k}") } }

fn swap(u: User, s: String) -> User { User { name: s, tags: vec.push(u.tags, u.name), best: Some(u.name), level: u.level, code: u.code } }

fn pick[T](a: T, b: T, first: Bool) -> T { if first { a } else { b } }

fn first_or[T](v: Vec[T], other: T) -> T { match vec.first(v) { Some(x) => x, None => other } }

fn call[effect E](f: Fn(String) -> String effects { E }, s: String) -> String effects { E } { f(s) }

fn joiner(a: String, v: Vec[String]) -> Fn(String) -> String { |z: String| -> String { both(both(a, z), at(v, 0)) } }

fn check(s: String) -> Result[String, String] { if sl(s) % 5 == 4 { Err(both("E", s)) } else { Ok(s) } }

fn test(s: String, b: Bool, t: String) -> Bool { if b { sl(s) != sl(t) } else { sl(s) % 2 == 0 } }

fn flag(k: Int) -> Bool { (k * 31 + 7) % 3 == 0 }

fn noisy(s: String, v: Vec[String]) -> Noisy { let mut d = Noisy { name: s, tags: v, who: mk(sl(s)) }; grow_in(&mut d.who, s); d }

fn grown(u: User, s: String) -> User { let t = both(u.name, s); let mut v = swap(u, t); v.tags = [t]; v }

fn grow_in(u: RefMut[User], s: String) -> () { *u = grown(*u, s); }

fn peek(d: Noisy) -> String { d.name }

fn eat(d: Noisy) -> String effects { io } capabilities { io } { match Shut(new_box(d), noisy("in", ["cage"]), "c") { Open => "open", Shut(one, _, _) => { let kept = vec.vec_of(*one); f"ate {kept.len}" } } }

fn wrap(d: Noisy, k: Int) -> Option[Noisy] effects { io } capabilities { io } { if k % 2 == 0 { Some(d) } else { None() } }

fn less(v: Vec[String], k: Int) -> Vec[String] { if v.len > 1 { vec.take_at(v, k).1 } else { v } }

fn second(a: Noisy, b: Noisy) -> Noisy effects { io } capabilities { io } { let (taken, _) = vec.take_at([a, b], 1); match taken { Some(d) => d, None => noisy("none", ["none"]) } }

fn look(m: Map[String, String], k: String) -> String { so(map.get(m, k)) }

fn users(n: Int) -> Map[String, User] { let m: Map[String, User] = map.new_map(); for k in 0..n { map.insert(m, f"k{k}", mk(k)); }; m }

fn gaze(u: User) -> String { f"{u.name}+{u.tags.debug()}" }

fn lower(u: User) -> User { let mut v = u; v.tags[0] = "low"; v }

fn seen_users(n: Int) -> Map[String, User] effects { concurrency } capabilities { concurrency } { match try_arc_new(users(n)) { Ok(all) => arc_get(all).unwrap_or(map.new_map()), Err(_) => map.new_map() } }

fn have(m: RefMut[Map[String, User]], k: String) -> () { if map.contains_key(*m, k) { () } else { map.insert(*m, k, mk(sl(k))); }; }

fn redo(m: RefMut[Map[String, User]], k: String) -> () { *m = map.insert(*m, k, mk(7)); }

fn redone(m: RefMut[Map[String, User]], k: String) -> Int { redo(m, k); 1 }

fn drain(m: RefMut[Map[String, User]]) -> Int { let n = map.size(*m); map.clear(*m); for k in 0..3 { map.insert(*m, f"k{k}", mk(k + 3)); }; n }

fn small(n: Int) -> Map[String, Int] { let m: Map[String, Int] = map.new_map(); for k in 0..n { map.insert(m, f"a{k}", k); }; m }
fn nest(n: Int) -> Map[String, Map[String, Int]] { let m: Map[String, Map[String, Int]] = map.new_map(); for k in 0..n { map.insert(m, f"k{k}", small(k + 1)); }; m }
fn seen_nest(n: Int) -> Map[String, Map[String, Int]] effects { concurrency } capabilities { concurrency } { match try_arc_new(nest(n)) { Ok(all) => arc_get(all).unwrap_or(map.new_map()), Err(_) => map.new_map() } }
fn inner(m: Map[String, Map[String, Int]], k: String) -> Map[String, Int] { m[k] }
fn same_map(m: Map[String, Int]) -> Map[String, Int] { m }
fn put_in(m: RefMut[Map[String, Map[String, Int]]], k: String) -> () { map.insert((*m)[k], "ref", 1); }
fn must(found: Int, wanted: Int) -> () effects { io } capabilities { io } { if found != wanted { println_str(f"WRONG {found} {wanted}"); let _ = [0][found + 9]; } else { () } }
fn drained(m: Map[String, User]) -> (Map[String, User], Int) { let n = map.size(m); map.clear(m); for k in 0..3 { map.insert(m, f"k{k}", mk(k + 5)); }; (m, n) }

fn twice(a: Map[String, User], b: Map[String, User], k: String) -> (Map[String, User], String) { let u = map.get(a, k).unwrap_or(mk(2)); map.remove(b, k); map.insert(b, k, mk(sl(k) + 4)); (b, su(u)) }

fn during[effect E](m: Map[String, User], k: String, f: Fn(Int) -> Int effects { E }) -> String effects { E } { let u = m[k]; let n = f(1); both(gaze(u), f"{n}") }

fn around[effect E](u: User, f: Fn(Int) -> Int effects { E }) -> String effects { E } { let n = f(2); both(gaze(u), f"{n}") }

fn census(m: Map[String, User]) -> String { f"{map.size(m)} {map.contains_key(m, "k0")}" }

fn replaced(m: Map[String, User], r: RefMut[Vec[Map[String, User]]], i: Int) -> String { r[i] = users(i); census(m) }

fn emptied(m: Map[String, User], r: RefMut[Vec[Vec[Map[String, User]]]]) -> String { *r = [[users(3), users(1)], [users(2), users(3)]]; census(m) }

fn while_f[effect E](m: Map[String, User], f: Fn() -> Int effects { E }) -> String effects { E } { let n = f(); if n < 0 { "none" } else { census(m) } }

fn stash(m: Map[String, String]) -> String { let kept = vec.vec_of(m); f"kept {kept.len}" }

fn grow(v: RefMut[Vec[String]], s: String) -> () { *v = vec.push(*v, s); v[0] = both(v[0], s); }

fn dress(u: RefMut[User], v: Vec[String], s: String) -> () { let old = u.tags; u.tags = v; u.tag(s); u.name = at(old, 0); }

fn trade[T](a: RefMut[T], b: RefMut[T]) -> () { let old = *a; *a = *b; *b = old; }

fn put[T](a: RefMut[T], b: T) -> () { *a = b; }

fn same(now: String, was: String) -> () { let _ = ["ok"][if now == was { 0 } else { 1 }]; }

fn all(v: Vec[String]) -> Vec[String] { match Full(new_box("b"), f"{v.len}", v) { Vacant => [], Full(_, _, list) => list } }

fn fill(s: RefMut[String], v: Vec[String]) -> () { let was = sv(v); *s = both(*s, "+"); same(sv(v), was); }

fn see(u: Ref[User]) -> String { both(u.name, sv(u.tags)) }

fn change(all: User) -> String { let mut u = all; u.name = keep("gone"); u.tags = vec.push(u.tags, "gone"); see(&u) }

fn over(all: User, s: Ref[String]) -> String { let c = change(all); both(*s, c) }

fn under(v: Ref[Vec[String]], all: User) -> String { let c = change(all); both(sv(*v), c) }

fn late(all: User, f: Fn(Int) -> String) -> String { let c = change(all); both(f(1), c) }

fn mark(d: RefMut[Noisy], s: String) -> () { grow_in(&mut d.who, s); d.name = both(d.name, s); d.tags = vec.push(d.tags, s); }

fn renew(d: RefMut[Noisy], new: Noisy) -> () effects { io } capabilities { io } { *d = new; }

fn add(d: Noisy, s: String) -> Noisy { let mut e = d; grow_in(&mut e.who, s); e.tags = vec.push(e.tags, both(e.name, s)); e }

fn add_in(d: RefMut[Noisy], s: String) -> () { *d = add(*d, s); }

fn take_out[T](r: RefMut[T], new: T) -> T { let mut old = new; *r = { let next = old; old = *r; next }; old }

fn held(o: Ref[Option[Noisy]]) -> Int { match *o { Some(d) => d.tags.len, None => 0 } }

fn lots(v: Ref[Vec[Noisy]]) -> Int { let mut n = 0; for i in 0..v.len { n = n + v[i].tags.len; }; n }

fn sn(v: Vec[Int]) -> String { let mut r = f"{v.len}"; for n in v { r = both(r, f"{n}"); }; r }

fn sm(v: Vec[Vec[Int]]) -> String { let mut r = f"{v.len}"; for w in v { r = both(r, sn(w)); }; r }

fn sum(v: Vec[Int]) -> Int { let mut n = 0; for k in v { n = (n + k) % 1000003; }; n }

fn ints(v: Vec[Int]) -> Vec[Int] { v }

fn raise(v: RefMut[Vec[Int]], kept: RefMut[Vec[Vec[Int]]]) -> () { v[0] = v[0] + 1; *kept = vec.push(*kept, *v); }

fn show(r: Result[String, String]) -> () effects { io } capabilities { io } { match r { Ok(s) => println_str(both("ok", s)), Err(s) => println_str(both("err", s)) } }
'''

# Statements that make the new value of the place behind the reference `@` from the
# old one, by the type of the place: how a value of it starts, how many tags it has,
# and the statements. Each one adds one tag. `both` can panic in them, also while the
# place is empty.
USE_UP = {
    "Noisy": ("$", "@.tags.len", [
        "*@ = add(*@, s);",
        "add_in(@, s);",
        "*@ = { let t = *@; let u = both(s, t.name); add(t, u) };",
        "*@ = { let mut t = *@; let u = both(s, \"m\"); t.tags = vec.push(t.tags, both(u, s)); t };",
        "*@ = if flag(sl(s)) { add(*@, s) } else { let t = *@; add(t, both(s, \"e\")) };",
        "*@ = { let mut t = *@; let mut i = 0; loop { i = i + 1; if i > 2 { break; } else { () }; "
        "t.name = both(t.name, s); }; add(t, s) };",
        "*@ = add(take_out(@, noisy(s, [s])), s);",
        "*@ = { let t = *@; *@ = noisy(both(s, \"i\"), [s]); add(t, s) };",
    ]),
    "Crate": ("Crate { left: $, right: $, label: \"crate\" }", "@.left.tags.len + @.right.tags.len", [
        "@.left = add(@.left, s);",
        "add_in(&mut @.right, s);",
        "@.right = { let t = @.right; add(t, both(@.left.name, s)) };",
        "*@ = Crate { left: @.right, right: add(@.left, s), label: both(s, \"l\") };",
        "*@ = Crate { left: add(@.left, both(s, @.right.name)), right: @.right, label: @.label };",
        "*@ = match *@ { Crate { left, right, label } => Crate { left: right, right: add(left, label), "
        "label: s } };",
    ]),
    "Option": ("Some($)", "held(&*@)", [
        "*@ = match *@ { Some(d) => Some(add(d, s)), None => Some(noisy(s, [s])) };",
        "*@ = match *@ { Some(d) => { let e = d; let u = both(s, \"o\"); Some(add(e, u)) }, None => None() };",
        "*@ = { let t = take_out(@, None()); match t { Some(d) => Some(add(d, s)), None => None() } };",
    ]),
    "Vec": ("[$, $]", "lots(&*@)", [
        "*@ = vec.push(*@, noisy(s, [both(s, \"v\")]));",
        "*@ = { let mut out: Vec[Noisy] = []; for d in *@ { out = vec.push(out, d); }; "
        "vec.push(out, noisy(both(s, \"w\"), [s])) };",
        "*@ = { let (x, rest) = vec.take_at(*@, 0); match x { Some(d) => vec.push(rest, add(d, s)), "
        "None => rest } };",
    ]),
    "Box": ("box.new_box($)", "(**@).tags.len", [
        "**@ = add(**@, s);",
        "add_in(&mut **@, s);",
        "*@ = box.new_box(add(**@, s));",
    ]),
}

# Where a program can panic, with the text of the prelude for it. `both` is in most
# expressions, so a panic in a call can come everywhere. A second panic, in a `drop`
# method that the first one runs, ends the program. So `drop` does not use `both`
# then, or panics only once in each case.
BOTH = "fn both(a: String, b: String) -> String { "
SAY_DROP = 'println_str(f"drop {self.name} {sv(self.tags)}"); '
PANICS = {
    "calls": {
        BOTH: BOTH + "let _ = [0][(sl(a) * 7 + sl(b) * 3) % 13 / 12]; ",
        SAY_DROP: 'println_str(f"drop {self.name} {self.tags.len}"); ',
    },
    "drops": {
        SAY_DROP: SAY_DROP
        + 'if sl(self.name) % 3 == 0 { match env.get("LIYANA_FUZZ_PANIC") '
        '{ Ok(_) => { let _ = env.remove("LIYANA_FUZZ_PANIC"); let _ = [0][1]; }, Err(_) => () } }; ',
    },
}

# Runs a case in a task of its own, which is where a panic ends.
GUARDED = '''fn guarded(work: Fn() -> () effects { io, env, concurrency }) -> () effects { io } capabilities { io } {
let _ = env.set("LIYANA_FUZZ_PANIC", "1");
match try_spawn(work) { Ok(task) => match join_value(task) { Ok(_) => (), Err(Panic) => println_str("panic"), Err(_) => println_str("no result") }, Err(_) => println_str("no task") }
}
'''

EFFECTS = "effects { io } capabilities { io }"
# For a map that threads share.
SHARED_EFFECTS = "effects { io, concurrency } capabilities { io, concurrency }"
PANIC_EFFECTS = "effects { io, env, concurrency } capabilities { io, env, concurrency }"

TYPES = {
    "S": "String",
    "V": "Vec[String]",
    "O": "Option[String]",
    "U": "User",
    "E": "Shape",
    "W": "Vec[User]",
    "T": "(String, Vec[String])",
    "F": "Fn(String) -> String",
    "Y": "dyn Say",
    "D": "Noisy",
    "C": "Crate",
    "M": "Map[String, String]",
    "B": "Bool",
}

# The smallest expression of each type, for `reductions`.
SMALLEST = {
    "S": 'f"{1}"',
    "V": '[f"{2}"]',
    "O": 'Some(f"{3}")',
    "U": "mk(1)",
    "E": 'One(f"{4}")',
    "W": "[mk(2)]",
    "T": '(f"{5}", [f"{6}"])',
    "Y": 'Quiet { text: f"{7}" }',
    "D": 'noisy(f"{8}", [])',
    "B": "true",
}

# The function that turns a value of a type into a string.
SHOW = {"S": "", "V": "sv", "O": "so", "U": "su", "E": "se", "W": "sw", "T": "st"}

# Values with one owner.
UNIQUE = "DCM"

# The turns that all loops of one function can take together.
TURNS = 24


class Node:
    """A part of a program. `kind` is a key of TYPES for an expression, or
    `block`, `stmt`, `function` or `code`. The parts of a block are its
    statements, those of any other node its text."""

    __slots__ = ("kind", "parts")

    def __init__(self, kind: str, *parts: Node | str):
        self.kind = kind
        self.parts = list(parts)

    def write(self, out: list[str]) -> None:
        if self.kind == "block":
            for part in self.parts:
                out.append("\n")
                part.write(out)
            out.append("\n")
            return
        for part in self.parts:
            if isinstance(part, str):
                out.append(part)
            else:
                part.write(out)

    def text(self) -> str:
        out: list[str] = []
        self.write(out)
        return "".join(out)

    def replace(self, index: int, *parts: Node | str) -> Node:
        return Node(self.kind, *self.parts[:index], *parts, *self.parts[index + 1 :])


@dataclass(frozen=True)
class Var:
    type: str
    mutable: bool = False
    # The loops around the declaration. A value with one owner cannot move out
    # of a loop that is deeper.
    loops: int = 0


Env = dict[str, Var]
Make = Callable[[], Node]


class Generator:
    """Makes one case."""

    def __init__(self, seed: int):
        self.seed = seed
        self.random = random.Random(seed)
        self.names = 0
        # The variables, and fields, whose value has moved.
        self.moved: set[str] = set()
        # The variables that moved into the value that a `match` looks at. The
        # compiler refuses a new value for them while a name of the arm is used
        # (`E1277`).
        self.matched: set[str] = set()
        # The helper functions of this case: name, parameter types, result.
        self.helpers: list[tuple[str, str, str]] = []
        # Whether the current function can print.
        self.prints = False
        self.loops = 0

    # Tools

    def name(self, prefix: str) -> str:
        self.names += 1
        return f"{prefix}{self.names}"

    def chance(self, share: float) -> bool:
        return self.random.random() < share

    def choose(self, options: list[tuple[float, Make]]) -> Node:
        """Runs one of the makers. The numbers are weights."""
        weights = [weight for weight, _ in options]
        return self.random.choices([make for _, make in options], weights)[0]()

    def branches(self, *makers: Make) -> list[Node]:
        """The nodes of branches of which one runs. What moves in one of them has
        moved after all of them."""
        before, after, nodes = set(self.moved), set(self.moved), []
        for make in makers:
            self.moved = set(before)
            nodes.append(make())
            after |= self.moved
        self.moved = after
        return nodes

    def variables(self, env: Env, types: str, mutable: bool = False) -> list[str]:
        return [
            name
            for name, var in env.items()
            if var.type in types
            and (var.mutable or not mutable)
            and not any(moved.split(".")[0] == name for moved in self.moved)
        ]

    def movable(self, env: Env, types: str) -> list[str]:
        return [name for name in self.variables(env, types) if env[name].loops == self.loops]

    def frozen(self, env: Env) -> Env:
        """What a closure sees: no assignments, and nothing with one owner."""
        return {name: Var(var.type) for name, var in env.items() if var.type not in UNIQUE}

    # Expressions

    def expr(self, kind: str, env: Env, depth: int = 0) -> Node:
        makers = {
            "S": self.string,
            "V": self.vector,
            "O": self.option,
            "U": self.user,
            "E": self.shape,
            "W": self.users,
            "T": self.pair,
            "Y": self.speaker,
        }
        return makers[kind](env, depth)

    def shared(self, kind: str, env: Env, depth: int) -> list[tuple[float, Make]]:
        """The ways to make a value that exist for every type of data."""
        options: list[tuple[float, Make]] = []
        if names := self.variables(env, kind):
            options.append((3, lambda: Node(kind, self.random.choice(names))))
        if depth >= 2:
            return options
        deeper = depth + 1

        def when() -> Node:
            test = self.condition(env, 2)
            left, right = self.branches(
                lambda: self.expr(kind, env, deeper), lambda: self.expr(kind, env, deeper)
            )
            return Node(kind, "if ", test, " { ", left, " } else { ", right, " }")

        def pick() -> Node:
            left, right = self.expr(kind, env, deeper), self.expr(kind, env, deeper)
            return Node(kind, "pick(", left, ", ", right, ", ", self.condition(env, 2), ")")

        def after_change() -> Node:
            change = self.change(env)
            if not change:
                return self.expr(kind, env, deeper)
            value = self.expr(kind, env, deeper)
            block = Node("block", change)
            other = Node(kind, SMALLEST[kind])
            return Node(kind, "if true {", block, value, " } else { ", other, " }")

        options += [(0.5, when), (0.4, after_change)]
        if kind != "Y":
            options += [(0.4, pick), (0.5, lambda: self.match_value(kind, env, deeper))]
        for name, params, result in self.helpers:
            if result == kind:
                options.append((0.8, lambda name=name, params=params: self.helper_call(
                    kind, name, params, env, deeper)))
        return options

    def helper_call(self, kind: str, name: str, params: str, env: Env, depth: int) -> Node:
        parts: list[Node | str] = [f"{name}("]
        for index, param in enumerate(params):
            parts += [", " if index else "", self.expr(param, env, depth)]
        return Node(kind, *parts, ")")

    def match_value(self, kind: str, env: Env, depth: int) -> Node:
        """A `match` with a guard on its first arm, as a value."""
        value = lambda inner: lambda: self.expr(kind, inner, 2)
        x, y = self.name("x"), self.name("y")
        one = {**env, x: Var("S")}
        form = self.random.randrange(4)
        if form == 0:
            head = self.option(env, depth)
            guard = self.condition(one, 1)
            first, second, third = self.branches(
                value(one), value({**env, y: Var("S")}), value(env)
            )
            return Node(
                kind, "match ", head, f" {{ Some({x}) if ", guard, " => ", first,
                f", Some({y}) => ", second, ", None => ", third, " }",
            )
        if form == 1:
            two = {**one, y: Var("O")}
            left, right = self.string(env, depth), self.option(env, depth)
            guard = self.condition(two, 1)
            first, second = self.branches(value(two), value(env))
            return Node(
                kind, "match (", left, ", ", right, f") {{ ({x}, {y}) if ", guard, " => ",
                first, ", _ => ", second, " }",
            )
        if form == 2:
            head = self.shape(env, depth)
            two = {**one, y: Var("V")}
            guard = self.condition(two, 1)
            first, second, third = self.branches(value(two), value(one), value(env))
            return Node(
                kind, "match ", head, f" {{ Pair({x}, {y}) if ", guard, " => ", first,
                f", One({x}) => ", second, ", _ => ", third, " }",
            )
        test, guard = self.condition(env, 1), self.condition(env, 1)
        first, second = self.branches(value(env), value(env))
        return Node(
            kind, "match ", test, " { true if ", guard, " => ", first, ", _ => ", second, " }"
        )

    def string(self, env: Env, depth: int = 0) -> Node:
        options = self.shared("S", env, depth)

        def of(types: str, *forms: str) -> None:
            if names := self.variables(env, types):
                name = self.random.choice(names)
                form = self.random.choice(forms)
                options.append((1, lambda: Node("S", form.replace("@", name))))

        index = self.random.randrange(3)
        of("U", "@.name", "@.name", "so(@.best)", f"at(@.tags, {index})", "@.title()", "@.tags[0]")
        of("V", f"at(@, {index})", 'first_or(@, "first")', "sv(@)")
        of("O", "so(@)")
        of("E", "se(@)")
        of("W", "sw(@)", "first_or(@, mk(3)).name")
        of("T", "@.0", "at(@.1, 0)", "st(@)")
        of("D", "@.name", "peek(@)", f"at(@.tags, {index})")
        of("C", "@.label", "@.left.name", "peek(@.right)")
        for types, form in (("F", "@("), ("F", "call(@, "), ("Y", "@.say("), ("M", "look(@, ")):
            if names := self.variables(env, types):
                name = self.random.choice(names)
                head = form.replace("@", name)
                options.append((0.7, lambda head=head: Node(
                    "S", head, self.string(env, depth + 1), ")")))
        if depth < 2:
            deeper = depth + 1
            inner = lambda: self.string(env, deeper)
            options += [
                (1, lambda: Node("S", "both(", inner(), ", ", inner(), ")")),
                (0.6, lambda: Node("S", "cut(", inner(), " + ", inner(), ")")),
                (0.6, lambda: Node("S", "keep(", inner(), ")")),
                (0.4, lambda: Node("S", "vec.vec_of(", inner(), ")[0]")),
                (0.5, lambda: Node("S", "so(", self.option(env, deeper), ")")),
                (0.3, lambda: Node("S", "swap(", self.user(env, deeper), ", ", self.literal(), ").name")),
                (0.3, lambda: Node("S", "at(", self.vector(env, deeper), ", 0)")),
                (0.3, lambda: Node("S", "se(", self.shape(env, deeper), ")")),
            ]
        options.append((0.6, lambda: Node("S", self.literal())))
        return self.choose(options)

    def literal(self) -> str:
        k = self.random.randrange(9)
        return f'f"c{{{k}}}"' if self.chance(0.7) else f'"lit{k}"'

    def vector(self, env: Env, depth: int = 0) -> Node:
        options = self.shared("V", env, depth)
        for types, form in (("U", "@.tags"), ("T", "@.1"), ("D", "@.tags")):
            for name in self.variables(env, types)[-2:]:
                options.append((1, lambda text=form.replace("@", name): Node("V", text)))
        if depth < 2:
            deeper = depth + 1
            options += [
                (1.5, lambda: Node("V", "vec.push(", self.vector(env, deeper), ", ",
                                   self.string(env, deeper), ")")),
                (1, lambda: Node("V", "[", self.string(env, deeper), ", ",
                                 self.string(env, deeper), "]")),
                (0.3, lambda: Node("V", "swap(", self.user(env, deeper), ", ", self.literal(), ").tags")),
                # Other forms read the first item, so no vector gets empty.
                (0.4, lambda: Node("V", "less(", self.vector(env, deeper),
                                   f", {self.random.randrange(3)})")),
                (0.4, lambda: Node("V", self.removal(), "vec.push(", self.vector(env, deeper), ", ",
                                   self.string(env, deeper), f"), {self.random.randrange(3)}).1")),
            ]
        options.append((0.3, lambda: Node("V", f"[{self.literal()}]")))
        return self.choose(options)

    def removal(self) -> str:
        return self.random.choice(("vec.take_at(", "vec.swap_remove("))

    def option(self, env: Env, depth: int = 0) -> Node:
        options = self.shared("O", env, depth)
        for name in self.variables(env, "U")[-2:]:
            options.append((1, lambda name=name: Node("O", f"{name}.best")))
        if depth < 2:
            deeper = depth + 1
            options += [
                (1.5, lambda: Node("O", "Some(", self.string(env, deeper), ")")),
                (0.6, lambda: Node("O", "vec.first(", self.vector(env, deeper), ")")),
                (0.6, lambda: Node("O", "vec.last(", self.vector(env, deeper), ")")),
                (0.4, lambda: Node("O", "vec.get(", self.vector(env, deeper), ", 1)")),
                (0.6, lambda: Node("O", self.removal(), self.vector(env, deeper),
                                   f", {self.random.randrange(3)}).0")),
            ]
            for name in self.variables(env, "M"):
                options.append((1, lambda name=name: Node(
                    "O", f"map.get({name}, ", self.string(env, deeper), ")")))
        options.append((0.3, lambda: Node("O", "no()")))
        return self.choose(options)

    def user(self, env: Env, depth: int = 0) -> Node:
        options = self.shared("U", env, depth)
        if depth < 2:
            deeper = depth + 1
            options += [
                (1, lambda: Node("U", "swap(", self.user(env, deeper), ", ",
                                 self.string(env, deeper), ")")),
                (1, lambda: Node("U", "User { name: ", self.string(env, deeper), ", tags: ",
                                 self.vector(env, deeper), ", best: ",
                                 self.option(env, deeper), ", level: Level(3), code: Code(\"cnew\") }")),
                (0.5, lambda: Node("U", "first_or(", self.users(env, deeper), ", ",
                                   self.user(env, deeper), ")")),
            ]
        options.append((0.6, lambda: Node("U", f"mk({self.random.randrange(9)})")))
        return self.choose(options)

    def shape(self, env: Env, depth: int = 0) -> Node:
        options = self.shared("E", env, depth)
        if depth < 2:
            deeper = depth + 1
            options += [
                (1, lambda: Node("E", "One(", self.string(env, deeper), ")")),
                (1, lambda: Node("E", "Pair(", self.string(env, deeper), ", ",
                                 self.vector(env, deeper), ")")),
                (0.7, lambda: Node("E", "Whole(", self.user(env, deeper), ")")),
                (0.7, lambda: Node("E", "Maybe(", self.option(env, deeper), ")")),
            ]
        options.append((0.3, lambda: Node("E", "Shape::Nothing")))
        return self.choose(options)

    def users(self, env: Env, depth: int = 0) -> Node:
        options = self.shared("W", env, depth)
        if depth < 2:
            deeper = depth + 1
            options += [
                (1, lambda: Node("W", "vec.push(", self.users(env, deeper), ", ",
                                 self.user(env, deeper), ")")),
                (1, lambda: Node("W", "[", self.user(env, deeper), ", ",
                                 self.user(env, deeper), "]")),
            ]
        options.append((0.4, lambda: Node("W", "[mk(5)]")))
        return self.choose(options)

    def pair(self, env: Env, depth: int = 0) -> Node:
        options = self.shared("T", env, depth)
        deeper = depth + 1
        options.append((1.5, lambda: Node(
            "T", "(", self.string(env, deeper), ", ", self.vector(env, deeper), ")")))
        return self.choose(options)

    def speaker(self, env: Env, depth: int = 0) -> Node:
        """A value that becomes a `dyn Say`. It needs a place with that type."""
        deeper = depth + 1
        options: list[tuple[float, Make]] = [
            (1, lambda: Node("Y", "Quiet { text: ", self.string(env, deeper), " }")),
            (1, lambda: Node("Y", "swap(", self.user(env, deeper), ", ",
                             self.string(env, deeper), ")")),
        ]
        if names := self.variables(env, "Y"):
            options.append((2, lambda: Node("Y", self.random.choice(names))))
        if self.prints:
            options.append(
                (0.7, lambda: Node("Y", "Hidden { name: ", self.string(env, deeper), " }"))
            )
        return self.choose(options)

    def noisy(self, env: Env) -> Node:
        """A value with a `drop` method: a new one, or one that moves here."""
        options: list[tuple[float, Make]] = [
            (2, lambda: Node("D", "noisy(", self.string(env, 1), ", ", self.vector(env, 1), ")")),
            (0.3, lambda: Node("D", "second(", self.noisy(env), ", ", self.noisy(env), ")")),
        ]

        def move(place: str) -> Node:
            self.moved.add(place)
            return Node("D", place)

        def either(name: str) -> Node:
            test = self.condition(env, 2)
            left, right = self.branches(lambda: move(name), lambda: self.noisy(env))
            return Node("D", "if ", test, " { ", left, " } else { ", right, " }")

        for name in self.movable(env, "D"):
            options += [(1, lambda name=name: move(name)), (0.5, lambda name=name: either(name))]
        for name in self.movable(env, "C"):
            side = self.random.choice(("left", "right"))
            options.append((1, lambda place=f"{name}.{side}": move(place)))
        return self.choose(options)

    def condition(self, env: Env, depth: int = 0) -> Node:
        """A condition or a guard, up to three levels deep."""

        def plain() -> Node:
            test = self.random.choice(
                ["> 0"] * 3 + [f"% 3 == {self.random.randrange(3)}", f"> {self.random.randrange(9)}"]
            )
            if self.chance(0.2):
                return Node("B", f"flag({self.random.randrange(9)})")
            return Node("B", "sl(", self.string(env, 2), f") {test}")

        if depth >= 3 or self.chance(0.4 + 0.15 * depth):
            return plain()
        deeper = depth + 1
        x, y = self.name("x"), self.name("y")
        one, two = {**env, x: Var("S")}, {**env, x: Var("S"), y: Var("O")}
        again = lambda inner=env: self.condition(inner, deeper)
        options: list[tuple[float, Make]] = [
            (1, lambda: Node("B", "match ", self.option(env, 1), f" {{ Some({x}) if ", again(one),
                             " => ", again(one), ", _ => ", again(), " }")),
            (1, lambda: Node("B", "match ", self.option(env, 1), f" {{ Some({x}) if ", again(one),
                             f" => true, Some({y}) => sl({y}) % 2 == 0, None => ", again(), " }")),
            (1, lambda: Node("B", "match (", self.string(env, 1), ", ", self.option(env, 1),
                             f") {{ ({x}, {y}) if ", again(two), " => ", again(two), ", _ => ",
                             again(), " }")),
            (0.6, lambda: Node("B", "match ", again(), " { true if ", again(), " => ", again(),
                               ", true => false, false => ", again(), " }")),
            (0.6, lambda: Node("B", "if ", again(), " { ", again(), " } else { ", again(), " }")),
            (0.8, lambda: Node("B", "if ", again(), f" {{ let {x} = ", self.string(env, 1), "; ",
                               again(one), " } else { false }")),
            (0.8, lambda: Node("B", "test(", self.string(env, 1), ", ", again(), ", ",
                               self.string(env, 1), ")")),
        ]

        def with_change() -> Node:
            change = self.change(env)
            if not change:
                return plain()
            block = Node("block", change)
            return Node("B", "if ", again(), " {", block, again(), " } else { ", again(), " }")

        options.append((1.5, with_change))
        return self.choose(options)

    # Statements

    def change(self, env: Env) -> Node | None:
        """An assignment to a local or to a part of one."""
        names = self.variables(env, "SVOUEWT", mutable=True)
        if not names:
            return None
        name = self.random.choice(names)
        kind = env[name].type
        deep = self.random.choice((0, 1, 1, 2))
        options: list[tuple[float, Make]] = [
            (1, lambda: Node("stmt", f"{name} = ", self.expr(kind, env, deep), ";"))
        ]
        if kind == "S":
            options.append((2, lambda: self.grow_text(name, env, deep)))
        if kind == "U":
            options += self.user_changes(name, env, deep)
        if kind == "V":
            options.append((1, lambda: Node(
                "stmt", f"if {name}.len > 0 {{ {name}[0] = ", self.string(env, deep),
                "; } else { () };")))
        if kind == "W":
            parts = self.random.choice((("name", "S"), ("tags", "V"), ("best", "O")))
            options.append((1.5, lambda: Node(
                "stmt", f"if {name}.len > 0 {{ {name}[0].{parts[0]} = ",
                self.expr(parts[1], env, deep), "; } else { () };")))
        if kind in "VW":
            options.append((2.5, lambda: self.renew_element(name, env, deep)))
        return self.choose(options)

    def grow_text(self, place: str, env: Env, depth: int) -> Node:
        """Puts text behind the one in `place`, which can use the same storage."""
        more = self.string(env, depth)
        grown = self.random.choice((
            Node("code", f"{place} += ", more, ";"),
            Node("code", f"{place} = {place} + ", more, ";"),
            Node("code", f"{place} = {place} + ", more, f" + {place};"),
            Node("code", "{ let t = ", more, f'; {place} = f"{{{place}}}{{t}}"; }};'),
        ))
        return Node("stmt", grown, f" {place} = cut({place});")

    def renew_element(self, name: str, env: Env, depth: int) -> Node:
        """An assignment to an element, or to a part of one, that uses the old value
        up. The rest of the new value can read the same element, also by another
        index."""
        kind = env[name].type
        first, last = f"{name}[0]", f"{name}[{name}.len - 1]"
        place = self.random.choice((first, last))
        element = {"V": "S", "W": "U"}[kind]
        if kind == "W" and self.chance(0.5):
            place, element = f"{place}.tags", "V"
        # Nothing changes the vector itself, so the element exists.
        inner = {**env, name: Var(kind)}
        if self.chance(0.4):
            inner |= {item: Var({"V": "S", "W": "U"}[kind]) for item in (first, last)}
        old = Node(element, place)
        string = lambda: self.string(inner, max(depth, 1))
        forms: dict[str, list[Make]] = {
            "S": [
                lambda: Node("S", "both(", old, ", ", string(), ")"),
                lambda: Node("S", "{ let t = ", string(), "; both(", old, ", t) }"),
                lambda: Node("S", "cut(", old, " + ", string(), ")"),
            ],
            "U": [
                lambda: Node("U", "swap(", old, ", ", string(), ")"),
                lambda: Node("U", "{ let mut t = ", old, "; t.tags = vec.push(t.tags, ",
                             string(), "); t.name = ", string(), "; t }"),
                lambda: Node("U", "if ", self.condition(inner, 2), " { swap(", old, ", ",
                             string(), ") } else { ", old, " }"),
            ],
            "V": [
                lambda: Node("V", "vec.push(", old, ", ", string(), ")"),
                lambda: Node("V", "{ let mut t = ", old, "; if t.len > 0 { t[0] = ", string(),
                             "; } else { () }; t }"),
                lambda: Node("V", "less(", old, ", 0)"),
            ],
        }
        value = self.random.choice(forms[element])()
        return Node("stmt", f"if {name}.len > 0 {{ {place} = ", value, "; } else { () };")

    def user_changes(self, name: str, env: Env, depth: int) -> list[tuple[float, Make]]:
        return [
            (1, lambda: Node("stmt", f"{name}.name = ", self.string(env, depth), ";")),
            (1, lambda: self.grow_text(f"{name}.name", env, depth)),
            (1, lambda: Node("stmt", f"{name}.tags = ", self.vector(env, depth), ";")),
            (1, lambda: Node("stmt", f"{name}.best = ", self.option(env, depth), ";")),
            (1, lambda: Node("stmt", f"{name}.rename(", self.string(env, depth), ");")),
            (1, lambda: Node("stmt", f"{name}.tag(", self.string(env, depth), ");")),
        ]

    def note(self, value: Node) -> Node:
        """Looks at a string: prints it, or adds it to the log of a function that
        cannot print."""
        if self.prints:
            return Node("stmt", "println_str(", value, ");")
        return Node("stmt", "log = both(log, ", value, ");")

    def look_at(self, env: Env) -> Node | None:
        names = self.variables(env, "".join(SHOW))
        if not names:
            return None
        name = self.random.choice(names)
        kind = env[name].type
        return self.note(Node("S", f"{SHOW[kind]}(", Node(kind, name), ")"))

    def turn(self) -> list[Node]:
        """The start of a loop body: ends the loop when the budget is used up."""
        return [
            Node("code", "turns += 1;"),
            Node("code", f"if turns > {TURNS} {{ break; }} else {{ () }};"),
        ]

    def body(self, env: Env, depth: int, before: list[Node] | None = None) -> Node:
        return Node("block", *(before or []), *self.block(env, depth).parts)

    def loop_body(self, env: Env, depth: int, before: list[Node] | None = None) -> Node:
        """A block that can run more than once, so nothing from outside moves in
        it."""
        self.loops += 1
        moved = set(self.moved)
        block = self.body(env, depth, self.turn() + (before or []))
        self.moved = moved
        self.loops -= 1
        return block

    def block(self, env: Env, depth: int) -> Node:
        env = dict(env)
        statements: list[Node] = []
        for _ in range(self.random.randrange(*((5, 11) if depth == 0 else (2, 5)))):
            statements += self.statement(env, depth)
        for _ in range(2):
            if last := self.look_at(env):
                statements.append(last)
        return Node("block", *statements)

    def statement(self, env: Env, depth: int) -> list[Node]:
        """One statement, or a few that belong together. Adds what it declares to
        `env`."""
        options: list[tuple[float, Callable[[], list[Node]]]] = [
            (5, lambda: self.let(env)),
            (4, lambda: [found] if (found := self.change(env)) else []),
            (1.5, lambda: self.closure(env)),
            (0.8, lambda: self.let_pattern(env)),
            (0.3 if depth == 0 else 0.8, lambda: self.leave(env)),
            (1, lambda: [self.note(self.string(env))]),
        ]
        if self.prints:
            options += [
                (2.5, lambda: self.one_owner(env, depth)),
                (0.8, lambda: self.speak(env)),
                (0.6, lambda: self.try_check(env)),
            ]
        if depth < 3:
            options += [
                (2.5, lambda: self.loop(env, depth)),
                (1, lambda: self.when(env, depth)),
                (2, lambda: self.match(env, depth)),
                (2.5, lambda: self.match_and_change(env, depth)),
            ]
        makers = [make for _, make in options]
        return self.random.choices(makers, [weight for weight, _ in options])[0]()

    def let(self, env: Env) -> list[Node]:
        kind = self.random.choice("SSSVVOUUEWT")
        value = self.expr(kind, env)
        name, mutable = self.name("v"), self.chance(0.5)
        env[name] = Var(kind, mutable, self.loops)
        return [Node("stmt", f"let {'mut ' * mutable}{name}: {TYPES[kind]} = ", value, ";")]

    def let_pattern(self, env: Env) -> list[Node]:
        a, b = self.name("a"), self.name("b")
        form = self.random.randrange(3)
        if form == 0:
            value = self.pair(env)
            env |= {a: Var("S"), b: Var("V")}
            return [Node("stmt", f"let ({a}, {b}) = ", value, ";")]
        if form == 1:
            value = self.user(env)
            env |= {a: Var("V"), b: Var("O")}
            return [Node("stmt", f"let User {{ tags: {a}, best: {b}, .. }} = ", value, ";")]
        value, other = self.option(env), self.result(env)
        env[a] = Var("S")
        return [Node("stmt", f"let Some({a}) = ", value, " else { return ", other, "; };")]

    def closure(self, env: Env) -> list[Node]:
        name = self.name("f")
        if self.chance(0.2):
            value = Node("F", "joiner(", self.string(env, 1), ", ", self.vector(env, 1), ")")
        else:
            inner = self.frozen(env)
            inner["z"] = Var("S")
            printing, self.prints = self.prints, False
            body = self.string(inner)
            self.prints = printing
            value = Node("F", "|z: String| -> String { ", body, " }")
        env[name] = Var("F")
        statements = [Node("stmt", f"let {name} = ", value, ";")]
        if self.chance(0.6):
            form = self.random.choice((f"{name}(", f"call({name}, "))
            statements.append(self.note(Node("S", form, self.string(env, 1), ")")))
        return statements

    def result(self, env: Env) -> Node:
        """The value of an early return of this function."""
        if self.prints:
            return Node("code", self.random.choice(("Ok(", "Err(")), self.string(env, 1), ")")
        return self.expr(self.result_kind, env, 1)

    def leave(self, env: Env) -> list[Node]:
        exits = ["return"] + ["break", "continue"] * (self.loops > 0)
        kind = self.random.choice(exits)
        parts: list[Node | str] = [kind]
        test = self.condition(env, 2)
        if kind == "return":
            parts += [" ", self.result(env)]
        return [Node("stmt", "if ", test, " { ", *parts, "; } else { () };")]

    def try_check(self, env: Env) -> list[Node]:
        value, name = self.string(env), self.name("t")
        env[name] = Var("S")
        return [Node("stmt", f"let {name} = check(", value, ")?;")]

    def speak(self, env: Env) -> list[Node]:
        name, mutable = self.name("d"), self.chance(0.5)
        statements = [Node("stmt", f"let {'mut ' * mutable}{name}: dyn Say = ",
                           self.speaker(env), ";")]
        env[name] = Var("Y", mutable, self.loops)
        statements.append(self.note(Node("S", f"{name}.say(", self.string(env, 1), ")")))
        if mutable and self.chance(0.5):
            statements.append(Node("stmt", f"{name} = ", self.speaker(env), ";"))
        return statements

    def one_owner(self, env: Env, depth: int) -> list[Node]:
        """Something with a value that has one owner."""
        form = self.random.randrange(9)
        name = self.name("n")
        if form <= 1:
            mutable = self.chance(0.5)
            value = self.noisy(env)
            env[name] = Var("D", mutable, self.loops)
            return [Node("stmt", f"let {'mut ' * mutable}{name} = ", value, ";")]
        if form == 2:
            left, right = self.noisy(env), self.noisy(env)
            value = [f"let {name} = Crate {{ left: ", left, ", right: ", right, ", label: "]
            statement = Node("stmt", *value, self.string(env, 1), " };")
            env[name] = Var("C", False, self.loops)
            return [statement]
        if form == 3:
            env[name] = Var("M", False, self.loops)
            return [
                Node("stmt", f"let {name}: Map[String, String] = map.new_map();"),
                Node("stmt", f"map.insert({name}, ", self.string(env, 1), ", ",
                     self.string(env, 1), ");"),
            ]
        if form == 4 and (names := self.movable(env, "M")):
            moved = self.random.choice(names)
            statement = self.note(Node("S", f"stash({moved})"))
            self.moved.add(moved)
            return [statement]
        names = [n for n, v in env.items() if v.type == "D" and v.mutable]
        names = [n for n in names if n not in self.matched]
        if form == 5 and names:
            # A new value, also for a variable whose old one moved.
            target = self.random.choice(names)
            value = Node("D", "noisy(", self.string(env, 1), ", ", self.vector(env, 1), ")")
            if env[target].loops == self.loops:
                self.moved.discard(target)
            return [Node("stmt", f"{target} = ", value, ";")]
        if form == 6 and (names := self.movable(env, "D")):
            # The value moves into the closure.
            moved = self.random.choice(names)
            closure = Node("F", "|z: String| -> String { both(z, ", f"{moved}.name", ") }")
            self.moved.add(moved)
            env[name] = Var("F", False, self.loops)
            return [
                Node("stmt", f"let {name} = ", closure, ";"),
                self.note(Node("S", f"{name}(", self.string(env, 1), ")")),
            ]
        if form == 7 and depth < 3:
            before, matched = set(self.moved), self.matched
            value = self.noisy(env)
            self.matched = matched | {place.split(".")[0] for place in self.moved - before}
            inner = {**env, name: Var("D", False, self.loops)}
            some, none = self.branches(
                lambda: self.block(inner, depth + 1), lambda: self.block(env, depth + 1)
            )
            self.matched = matched
            return [
                Node("stmt", "match wrap(", value, f", {self.random.randrange(4)}) {{ ",
                     f"Some({name}) => {{", some, "}, None => {", none, "} };"),
            ]
        if form == 8 and depth < 3:
            left, right = self.noisy(env), self.noisy(env)
            inner = {**env, name: Var("D", False, self.loops + 1)}
            block = self.loop_body(inner, depth + 1)
            return [Node("stmt", f"for {name} in [", left, ", ", right, "] {", block, "};")]
        return [self.note(Node("S", "eat(", self.noisy(env), ")"))]

    def loop(self, env: Env, depth: int) -> list[Node]:
        name = self.name("i")
        form = self.random.randrange(8)
        if form == 0:
            block = self.loop_body(env, depth + 1)
            return [Node("stmt", f"for {name} in 0..{self.random.randrange(1, 4)} {{", block, "};")]
        if form == 1:
            index = self.name("k")
            source = self.variables(env, "V")
            if source:
                vector = self.random.choice(source)
                step = [Node("code", f"{index} += 1;")]
                block = self.loop_body({**env, name: Var("S")}, depth + 1, step)
                return [
                    Node("code", f"let mut {index} = 0;"),
                    Node("stmt", f"while let Some({name}) = vec.get({vector}, {index}) {{",
                         block, "};"),
                ]
        if form <= 3:
            value = self.users(env)
            block = self.loop_body({**env, name: Var("U")}, depth + 1)
            return [Node("stmt", f"for {name} in ", value, " {", block, "};")]
        value = self.vector(env)
        block = self.loop_body({**env, name: Var("S")}, depth + 1)
        return [Node("stmt", f"for {name} in ", value, " {", block, "};")]

    def when(self, env: Env, depth: int) -> list[Node]:
        test = self.condition(env)
        left, right = self.branches(
            lambda: self.block(env, depth + 1), lambda: self.block(env, depth + 1)
        )
        return [Node("stmt", "if ", test, " {", left, "} else {", right, "};")]

    def match(self, env: Env, depth: int) -> list[Node]:
        x, y = self.name("x"), self.name("y")
        inner = lambda **names: {**env, **{n: Var(t) for n, t in names.items()}}
        block = lambda env: lambda: self.block(env, depth + 1)
        if self.chance(0.5):
            head = self.option(env)
            guard = self.condition(inner(**{x: "S"}))
            first, second, third = self.branches(
                block(inner(**{x: "S"})), block(inner(**{y: "S"})), block(env)
            )
            return [
                Node("stmt", "match ", head, f" {{ Some({x}) if ", guard, " => {", first,
                     f"}}, Some({y}) => {{", second, "}, None => {", third, "} };"),
            ]
        head = self.shape(env)
        two = inner(**{x: "S", y: "V"})
        guard = self.condition(two)
        first, second, third, fourth = self.branches(
            block(two), block(inner(**{x: "U"})), block(inner(**{x: "S"})), block(env)
        )
        return [
            Node("stmt", "match ", head, f" {{ Pair({x}, {y}) if ", guard, " => {", first,
                 f"}}, Whole({x}) => {{", second, f"}}, One({x}) => {{", third, "}, _ => {",
                 fourth, "} };"),
        ]

    def match_and_change(self, env: Env, depth: int) -> list[Node]:
        """A `match` whose guard and arms change the value that their names come
        from."""
        names = self.variables(env, "OU", mutable=True)
        if not names:
            return []
        name = self.random.choice(names)
        kind = env[name].type
        place = name if kind == "O" else f"{name}.best"
        x, y = self.name("x"), self.name("y")

        def change() -> Node:
            return self.choose([
                (1, lambda: Node("stmt", f"{name} = ", self.expr(kind, env), ";")),
                (1, lambda: Node("stmt", f"{place} = no();")),
                (1, lambda: Node("stmt", f"{place} = ", self.option(env), ";")),
            ])

        statements = []
        if self.chance(0.7):
            statements.append(Node("stmt", f"{place} = Some(", self.string(env, 1), ");"))
        head: list[Node | str] = [f"match {place} {{ Some({x}) if "]
        inner = {**env, x: Var("S")}
        is_pair = self.chance(0.3)
        if is_pair:
            head = ["match (", self.string(env, 1), f", {place}) {{ ({x}, {y}) if "]
            inner[y] = Var("O")
        guard = self.condition(inner)
        if self.chance(0.4):
            guard = Node("B", "if ", guard, " {", Node("block", change()),
                         self.condition(inner, 1), " } else { ", self.condition(inner, 1), " }")

        def first() -> Node:
            look = [self.note(Node("S", x)), self.note(Node("S", x))]
            return Node(
                "block", change(), look[0], *self.block(inner, depth + 1).parts, look[1]
            )

        def second() -> Node:
            if is_pair:
                return Node("block", change())
            return Node("block", change(), self.note(Node("S", y)))

        some, other = self.branches(first, second)
        tail: list[Node | str] = ["}, _ => {", other, "} };"]
        if not is_pair:
            nothing = Node("block", self.note(Node("S", '"none"')))
            tail = [f"}}, Some({y}) => {{", other, "}, None => {", nothing, "} };"]
        statements.append(Node("stmt", *head, guard, " => {", some, *tail))
        return statements

    # Functions

    def helper(self, index: int) -> Node:
        """A function that only computes a value."""
        params = "".join(self.random.choices("SVOUEWT", k=self.random.randrange(1, 4)))
        self.result_kind = self.random.choice("SSVOUE")
        name = f"h{self.seed}_{index}"
        env: Env = {f"p{number}": Var(kind) for number, kind in enumerate(params)}
        listed = ", ".join(f"p{number}: {TYPES[kind]}" for number, kind in enumerate(params))
        env["log"] = Var("S", True)
        self.moved, self.prints = set(), False
        block = self.block(env, 1 if self.chance(0.5) else 2)
        value = self.expr(self.result_kind, env)
        node = Node(
            "function", f"fn {name}({listed}) -> {TYPES[self.result_kind]} {{\n",
            'let mut log = "log";\nlet mut turns = 0;', block, value, "\n}\n",
        )
        self.helpers.append((name, params, self.result_kind))
        return node

    def case(self) -> list[Node]:
        lender = (Boxer if self.seed % 2 else Lender)(self.seed).function()
        nodes = [self.helper(index) for index in range(self.random.randrange(1, 3))]
        name = f"g{self.seed}"
        env = {"p": Var("S"), "u": Var("U"), "w": Var("V"), "e": Var("E"), "log": Var("S", True)}
        self.moved, self.prints = set(), True
        block = self.block(env, 0)
        nodes.append(Node(
            "function",
            f"fn {name}(p: String, u: User, w: Vec[String], e: Shape) -> Result[String, String]",
            ' effects { io } capabilities { io } {\nlet mut log = "log";\nlet mut turns = 0;',
            block, "Ok(log)\n}\n",
        ))
        nodes.append(Node(
            "function", f"fn run{self.seed}() -> () effects {{ io }} capabilities {{ io }} {{\n",
            f'let u = mk({self.seed % 7}); let w = [f"w{{1}}", f"xx{{2}}", "lit"]; let e = Pair(',
            'f"p{3}", w);',
            Node(
                "block",
                Node("stmt", f'show({name}(f"p{{4}}", u, w, e));'),
                Node("stmt", "println_str(su(u)); println_str(sv(w)); println_str(se(e));"),
                Node("stmt", f'show({name}("q", mk(3), [f"z{{5}}"], One(f"o{{6}}")));'),
                Node("stmt", f"let mut s = u; let mut v = w; show(l{self.seed}(e, &u, &mut s, &mut v));"),
                Node("stmt", "println_str(su(s)); println_str(sv(v));"),
                Node("stmt", "println_str(su(u)); println_str(sv(w)); println_str(se(e));"),
                Node("stmt", f"let k = [4, 5, 6]; show(w{self.seed}(k, {self.seed % 5})); println_str(sn(k));"),
                Node("stmt", f"println_str(m{self.seed}({self.seed % 5}));"),
                Node("stmt", f"println_str(o{self.seed}({self.seed % 5}));"),
            ),
            "}\n",
        ))
        nodes.insert(-1, lender)
        nodes.insert(-1, Writer(self.seed).function())
        nodes.insert(-1, Looker(self.seed).function())
        nodes.insert(-1, Nester(self.seed).function())
        return nodes


class Lender(Generator):
    """Makes the function of a case that lends its values to references. It has
    its own random numbers, so the other functions do not depend on it.

    The value behind the reference `r` is the variable `(*r)`. While a `RefMut`
    is in use, the place that it refers to is not in the environment."""

    def __init__(self, seed: int):
        super().__init__(seed)
        self.random = random.Random(f"references {seed}")
        # The values behind a `RefMut`.
        self.changeable = {"(*b)", "(*c)"}

    def function(self) -> Node:
        env = {
            "e": Var("E"), "(*a)": Var("U"), "(*b)": Var("U", True), "(*c)": Var("V", True),
            "log": Var("S", True),
        }
        self.prints = True
        first = self.lend(env, 2) + self.call_with_reference(env, 2)
        block = self.body(env, 1, first)
        return Node(
            "function",
            f"fn l{self.seed}(e: Shape, a: Ref[User], b: RefMut[User], c: RefMut[Vec[String]])",
            " -> Result[String, String] effects { io } capabilities { io } {\n",
            'let mut log = "log";\nlet mut turns = 0;', block, "Ok(log)\n}\n",
        )

    def frozen(self, env: Env) -> Env:
        # A closure with a `RefMut` keeps the place, also for the reference that
        # it was copied from.
        return super().frozen({n: var for n, var in env.items() if n not in self.changeable})

    def statement(self, env: Env, depth: int) -> list[Node]:
        if self.chance(0.3):
            forms = [
                self.lend, self.lend, self.lend_element, self.call_with_reference,
                self.change_element, self.give_and_lend, self.use_up, self.read_through,
            ]
            return self.random.choice(forms)(env, depth)
        return super().statement(env, depth)

    def lend(self, env: Env, depth: int) -> list[Node]:
        """A few statements with a reference to a variable or to its parts."""
        mutable = self.chance(0.7)
        names = self.variables(env, "SVOUEWT", mutable)
        if not names:
            return []
        name = self.random.choice(names)
        kind = env[name].type
        places = [("", kind)]
        parts = {"U": [(".name", "S"), (".tags", "V"), (".best", "O")], "T": [(".0", "S"), (".1", "V")]}
        if kind in parts and self.chance(0.5):
            places = self.random.sample(parts[kind], self.random.randrange(1, 3))
        inner = dict(env)
        if mutable:
            del inner[name]
        else:
            inner[name] = Var(kind)
        statements = []
        for part, part_kind in places:
            reference = self.name("r")
            inner[f"(*{reference})"] = Var(part_kind, mutable)
            if mutable:
                self.changeable.add(f"(*{reference})")
            form = "&mut " if mutable else "&"
            statements.append(Node("code", f"let {reference} = {form}{name}{part};"))
        known = set(inner)
        for _ in range(self.random.randrange(1, 4)):
            statements += self.statement(inner, depth)
        if last := self.look_at(inner):
            statements.append(last)
        # A closure can have the reference.
        env |= {name: var for name, var in inner.items() if name not in known and var.type != "F"}
        return statements

    def give_and_lend(self, env: Env, _depth: int) -> list[Node]:
        """The last use of a new variable gives it away and lends a part of it."""
        name = self.name("own")
        call = self.random.choice([
            f"over({name}, &{name}.name)", f"under(&{name}.tags, {name})",
            f"late({name}, |x: Int| -> String {{ {name}.name }})",
        ])
        value = Node("code", f"let {name} = ", self.expr("U", env, 1), ";")
        if self.chance(0.6):
            return [value, self.note(Node("S", call))]
        look = self.note(Node("S", f"over({name}, &{name}.tags[0])"))
        return [value, Node("stmt", f"if {name}.tags.len > 0 {{", Node("block", look), "} else { () };")]

    def read_through(self, env: Env, _depth: int) -> list[Node]:
        """A closure that only reads what is behind a `RefMut`. Other code reads
        the place between its calls."""
        # A closure has all of `h`, so no part of it may be lent.
        if "(*h.one)" not in env or "(*h.two)" not in env:
            env = {name: var for name, var in env.items() if not name.startswith("(*h.")}
        names = [name for name in self.variables(env, "SVOUEWT") if name in self.changeable]
        if not names:
            return []
        name = self.random.choice(names)
        shown = f"{SHOW[env[name].type]}({name})"
        seen = {other: Var(var.type) for other, var in env.items() if var.type not in UNIQUE}
        closure, z = self.name("f"), self.name("z")
        body = self.string({**seen, z: Var("S")}, 1)
        return [
            Node("code", f"let {closure} = |{z}: String| -> String {{ both({shown}, ", body, ") };"),
            self.note(Node("S", f"both({closure}({self.literal()}), {shown})")),
            self.note(Node("S", f"{closure}(", self.string(seen, 1), ")")),
        ]

    def use_up(self, env: Env, _depth: int) -> list[Node]:
        """Changes a value with one owner behind a `RefMut`, see `USE_UP`. The
        program stops when a statement loses or repeats a tag."""
        start, tags, forms = USE_UP[self.random.choice(list(USE_UP))]
        name, reference, was = self.name("own"), self.name("r"), self.name("was")
        first, *others = start.split("$")
        value: list[Node | str] = [first]
        for rest in others:
            value += ["noisy(", self.string(env, 1), ", ", self.vector(env, 1), ")", rest]
        text = lambda form: form.replace("@", reference)
        parts = [
            Node("code", f"let mut {name} = ", *value, ";"),
            Node("code", f"let {reference} = &mut {name};\nlet {was} = {text(tags)};"),
        ]
        steps = self.random.randrange(1, 4)
        for _ in range(steps):
            new = self.string({**env, "s": Var("S")} if len(parts) > 2 else env, 1)
            parts.append(Node("code", "let s = ", new, ";\n" + text(self.random.choice(forms))))
        parts.append(Node("code", f'same(f"{{{text(tags)}}}", f"{{{was} + {steps}}}");'))
        return [Node("stmt", "{", Node("block", *parts), "};")]

    def lend_element(self, env: Env, depth: int) -> list[Node]:
        """A block with a reference to the first element of a vector, or to a part
        of it. It runs only when the vector has an element."""
        mutable = self.chance(0.7)
        names = self.variables(env, "UVW", mutable)
        if not names:
            return []
        name = self.random.choice(names)
        vector, kind = (f"{name}.tags", "V") if env[name].type == "U" else (name, env[name].type)
        part, part_kind = "", "S"
        if kind == "W":
            parts = [("", "U"), ("", "U"), (".name", "S"), (".tags", "V"), (".best", "O")]
            part, part_kind = self.random.choice(parts)
        reference = self.name("r")
        inner = dict(env)
        if mutable:
            del inner[name]
        else:
            inner[name] = Var(env[name].type)
        inner[f"(*{reference})"] = Var(part_kind, mutable)
        if mutable:
            self.changeable.add(f"(*{reference})")
        form = "&mut " if mutable else "&"
        start = Node("code", f"let {reference} = {form}{vector}[0]{part};")
        block, _ = self.branches(
            lambda: self.body(inner, depth + 1, [start]), lambda: Node("block")
        )
        return [Node("stmt", f"if {vector}.len > 0 {{", block, "} else { () };")]

    def change_element(self, env: Env, _depth: int) -> list[Node]:
        """A call that changes the first element of a vector in its place. In
        half of the cases another variable keeps the vector, and the program
        stops when it has another value after the call. The builds of one program
        cannot show such a mistake when all of them make it."""
        start = []
        names = self.variables(env, "UVW", mutable=True)
        if not names or self.chance(0.3):
            names = [self.name("team")]
            users = self.user(env, 1), ", ", self.user(env, 1)
            start.append(Node("code", f"let mut {names[0]} = [", *users, "];"))
            env[names[0]] = Var("W", True, self.loops)
        kind = self.random.choice(sorted({env[name].type for name in names}))
        name = self.random.choice([name for name in names if env[name].type == kind])
        vector, kind = (f"{name}.tags", "V") if kind == "U" else (name, kind)
        rest = {other: var for other, var in env.items() if other != name}
        lent = f"&mut {vector}[0]"
        options: list[tuple[float, Make]] = []
        if kind == "V":
            options += [
                (1, lambda: Node("code", f"put({lent}, ", self.string(rest, 1), ");")),
                # The call reads the vector before it changes the element.
                (0.5, lambda: Node("code", f"put({lent}, keep({vector}[0]));")),
                # Another argument makes a second owner of the vector.
                (0.5, lambda: Node("code", f"fill({lent}, all({vector}));")),
            ]
        else:
            # The arguments of a method can read the vector, also the element.
            options += [
                (1, lambda: Node("code", f"{vector}[0].rename(", self.string(env, 1), ");")),
                (1, lambda: Node("code", f"{vector}[0].tag(", self.string(env, 1), ");")),
                (1, lambda: Node("code", f"dress({lent}, ", self.vector(rest, 1), ", ",
                                 self.string(rest, 1), ");")),
                (1, lambda: Node("code", f"grow({lent}.tags, ", self.string(rest, 1), ");")),
            ]
            if others := self.variables(rest, "U", mutable=True):
                other = self.random.choice(others)
                options.append((1, lambda: Node("code", f"trade({lent}, &mut {other});")))
        change = [self.choose(options)]
        if self.chance(0.5):
            kept, was = self.name("own"), self.name("was")
            shown = f"{SHOW[kind]}({kept})"
            change = [
                Node("code", f"let {kept} = {vector};\nlet {was} = {shown};"), *change,
                Node("code", f"same({shown}, {was});"),
            ]
        look = Node("stmt", f"if {vector}.len > 0 {{", Node("block", *change), "} else { () };")
        return [*start, look]

    def call_with_reference(self, env: Env, _depth: int) -> list[Node]:
        """A call that changes a variable of this function."""
        owned = [n for n in self.movable(env, "D") if env[n].mutable and n not in self.matched]
        if owned and self.chance(0.5):
            name = self.random.choice(owned)
            rest = {other: var for other, var in env.items() if other != name}
            if self.chance(0.5):
                return [Node("stmt", f"mark(&mut {name}, ", self.string(rest, 1), ");")]
            return [Node("stmt", f"renew(&mut {name}, ", self.noisy(rest), ");")]
        names = self.variables(env, "SVOUEWT", mutable=True)
        if not names:
            return []
        name = self.random.choice(names)
        kind = env[name].type
        rest = {other: var for other, var in env.items() if other != name}
        lent = f"&mut {name}"
        options: list[tuple[float, Make]] = [
            (1, lambda: Node("stmt", f"put({lent}, ", self.expr(kind, rest, 1), ");")),
        ]
        if others := self.variables(rest, kind, mutable=True):
            other = self.random.choice(others)
            options.append((1, lambda: Node("stmt", f"trade({lent}, &mut {other});")))
        if kind == "V":
            options += [
                (1, lambda: Node("stmt", f"grow({lent}, ", self.string(rest, 1), ");")),
                # The call reads the place before it changes it.
                (0.5, lambda: Node("stmt", f"grow({lent}, keep(at({name}, 1)));")),
            ]
        if kind == "U":
            options += [
                (1, lambda: Node("stmt", f"dress({lent}, ", self.vector(rest, 1), ", ",
                                 self.string(rest, 1), ");")),
                (1, lambda: Node("stmt", f"grow({lent}.tags, ", self.string(rest, 1), ");")),
                (0.5, lambda: self.note(Node("S", f"see(&{name})"))),
            ]
        return [self.choose(options)]


class Boxer(Lender):
    """Lends values in boxes. The value in the box `k` is the variable `(*k)`.
    Several boxes share one content until one of them changes. Two boxes are
    behind a `RefMut`, the others are variables."""

    def __init__(self, seed: int):
        super().__init__(seed)
        self.changeable = {"(*h.one)", "(*h.two)"}

    def function(self) -> Node:
        env = {
            "e": Var("E"), "(*a)": Var("U"), "(*h.one)": Var("U", True),
            "(*h.two)": Var("U", True), "log": Var("S", True),
        }
        self.prints = True
        first = self.new_name(env) + self.lend(env, 2)
        block = self.body(env, 1, first)
        header = "-> Result[String, String] effects { io } capabilities { io } {\n"
        return Node(
            "function",
            f"fn boxed{self.seed}(e: Shape, a: Ref[User], h: RefMut[Home]) {header}",
            'let mut log = "log";\nlet mut turns = 0;', block, "Ok(log)\n}\n\n",
            f"fn l{self.seed}(e: Shape, a: Ref[User], b: RefMut[User], c: RefMut[Vec[String]]) {header}",
            "let first = box.new_box(*a);\nlet mut h = Home { one: first, two: first };\n",
            f"let result = boxed{self.seed}(e, a, &mut h);\n",
            "*b = *h.one; *c = (*h.two).tags;\nresult\n}\n",
        )

    def statement(self, env: Env, depth: int) -> list[Node]:
        if self.chance(0.3):
            forms = [self.new_name, self.change_box, self.change_box, self.move_away]
            return self.random.choice(forms)(env)
        return super().statement(env, depth)

    def boxes(self, env: Env, mutable: bool = False) -> list[str]:
        """The boxes whose content no `RefMut` has."""
        names = self.variables(env, "U", mutable)
        return [name[2:-1] for name in names if name.startswith(("(*h.", "(*k"))]

    def new_name(self, env: Env, _depth: int = 0) -> list[Node]:
        """A second owner of a box, or a name that borrows from the first one."""
        boxes = self.boxes(env)
        if not boxes:
            return []
        name, mutable = self.name("k"), self.chance(0.6)
        env[f"(*{name})"] = Var("U", mutable)
        return [Node("stmt", f"let {'mut ' * mutable}{name} = {self.random.choice(boxes)};")]

    def move_away(self, env: Env, _depth: int = 0) -> list[Node]:
        """A name looks into a box, the box gets a content of its own, and the
        other owners let the old content go."""
        boxes = self.boxes(env, mutable=True)
        if not boxes:
            return []
        box, name = self.random.choice(boxes), self.name("k")
        part, kind = self.random.choice([(".name", "S"), (".tags", "V"), (".best", "O"), ("", "U")])
        value = f"(*{box}){part}"
        look = self.note(Node("S", f"{SHOW[kind]}({name})"))
        if self.chance(0.3):
            value, look = box, self.note(Node("S", f"su(*{name})"))
        statements = [Node("stmt", f"{other} = {box};") for other in boxes if self.chance(0.3)
                      and other != box]
        statements.append(Node("stmt", f"let {name} = {value};"))
        if self.chance(0.5):
            statements.append(self.choose(self.user_changes(f"(*{box})", env, 1)))
        else:
            reference = self.name("r")
            statements.append(Node("code", f"let {reference} = &mut (*{box}).name;"))
            if self.chance(0.6):
                statements.append(self.note(Node("S", f"keep(*{reference})")))
        for other in boxes:
            if other != box:
                statements.append(Node("stmt", f"{other} = box.new_box(", self.user(env, 1), ");"))
        return [*statements, look]

    def change_box(self, env: Env, _depth: int = 0) -> list[Node]:
        """Gives a box another content."""
        boxes = self.boxes(env, mutable=True)
        if not boxes:
            return []
        box = self.random.choice(boxes)
        rest = {name: var for name, var in env.items() if name != f"(*{box})"}
        options: list[tuple[float, Make]] = [
            (2, lambda: Node("stmt", f"{box} = box.new_box(", self.user(env), ");")),
            (1, lambda: Node("stmt", f"put(&mut {box}, box.new_box(", self.user(rest), "));")),
        ]
        if others := self.boxes(rest):
            share = f"{box} = {self.random.choice(others)};"
            options.append((2, lambda: Node("stmt", share)))
        if others := self.boxes(rest, mutable=True):
            trade = f"trade(&mut {box}, &mut {self.random.choice(others)});"
            options.append((1, lambda: Node("stmt", trade)))
        return [self.choose(options)]


class Writer:
    """Makes the function of a case that changes elements of local lists in loops.

    Such a write asks whether the list has one owner, and the local can remember the
    answer (`src/codegen/owner_marks.rs`). So the loops also make new owners between
    the writes, in each way that a program has, and the function prints all owners at
    the end. A write that did not ask changes one that it should not. The function has
    its own random numbers, so the other functions of the case do not depend on it."""

    def __init__(self, seed: int):
        self.seed = seed
        self.random = random.Random(f"writes {seed}")
        self.names = 0

    def name(self, prefix: str) -> str:
        self.names += 1
        return f"{prefix}{self.names}"

    def function(self) -> Node:
        block = Node("block", *(part for _ in range(self.random.randrange(2, 4))
                                for part in self.loop(["n"], 0)))
        return Node(
            "function",
            f"fn w{self.seed}(start: Vec[Int], n: Int) -> Result[String, String] {EFFECTS} {{\n",
            "let mut a = start; let mut b = [n, 2, 3]; let mut t = [cut(\"t\"), cut(\"u\")];\n",
            "let mut g = [a, b, [4, n]]; let mut kept = [b]; let mut texts = [t];\n",
            "let mut h = Ints { items: a, label: \"h\" }; let mut turns = 0;",
            block,
            "println_str(both(sn(a), sn(b))); println_str(sv(t)); println_str(both(sm(g), sn(h.items)));\n",
            "println_str(sm(kept)); for v in texts { println_str(sv(v)); };\n",
            "Ok(sn(start))\n}\n",
        )

    def number(self, indexes: list[str]) -> str:
        index = self.random.choice(indexes)
        return self.random.choice([
            index, f"{index} + {self.random.randrange(9)}", f"{index} * 3 % 7",
            f"{self.list()}[0]", f"sum({self.list()}) % 100",
        ])

    def list(self) -> str:
        return self.random.choice(["a", "a", "a", "b"])

    def at(self, place: str, indexes: list[str]) -> str:
        """An element of the list `place`. No list is empty."""
        index = self.random.choice(indexes)
        return self.random.choice([f"{place}[0]", f"{place}[{index} % {place}.len]"])

    def loop(self, indexes: list[str], depth: int) -> list[Node]:
        index = self.name("i")
        inner = [*indexes, index]
        parts = [self.write(inner)]
        for _ in range(self.random.randrange(2, 6)):
            parts.append(self.statement(inner, depth + 1))
        self.random.shuffle(parts)
        turns = self.random.randrange(2, 5)
        limit = Node("stmt", f"turns = turns + 1; if turns > {TURNS} {{ break; }} else {{ () }};")
        body = Node("block", limit, *parts)
        kind = self.random.randrange(3)
        if kind == 0:
            return [Node("stmt", f"for {index} in 0..{turns} {{", body, "};")]
        if kind == 1:
            return [
                Node("code", f"let mut {index} = 0;"),
                Node("stmt", f"while {index} < {turns} {{ {index} = {index} + 1;", body, "};"),
            ]
        # The loop has an owner of its list, which the writes in it do not change.
        return [Node("stmt", f"for {index} in {self.list()} {{", body, "};")]

    def statement(self, indexes: list[str], depth: int) -> Node:
        share = self.random.random()
        if share < 0.35:
            return self.write(indexes)
        if share < 0.75:
            return self.new_owner(indexes)
        if share < 0.85 and depth < 3:
            return Node("stmt", f"if {self.condition(indexes)} {{",
                        Node("block", *self.loop(indexes, depth)), "} else { () };")
        return self.leave(indexes, depth)

    def condition(self, indexes: list[str]) -> str:
        index = self.random.choice(indexes)
        return self.random.choice([f"flag({index})", f"flag({self.at(self.list(), indexes)})",
                                   f"{index} % 2 == 0"])

    def write(self, indexes: list[str]) -> Node:
        """A change of an element of a local list, or of a list in it."""
        place, number = self.at(self.list(), indexes), self.number(indexes)
        row = self.at("g", indexes)
        return Node("stmt", self.random.choice([
            f"{place} = {number};",
            f"{place} = {number};",
            f"{place} += 1;",
            f"{self.at('t', indexes)} = both(t[0], f\"{{{number}}}\");",
            f"{self.at('t', indexes)} += \"x\";",
            f"{self.at(row, indexes)} = {number};",
            f"{self.at('h.items', indexes)} = {number};",
            f"{self.at('kept', indexes)} = {self.list()};",
        ]))

    def new_owner(self, indexes: list[str]) -> Node:
        """Gives the value of a list to another owner, or a new value to the list."""
        v, x, number = self.list(), self.name("x"), self.number(indexes)
        write = self.write(indexes).text()
        look = f"println_str(sn({x}));"
        return Node("stmt", self.random.choice([
            f"kept = vec.push(kept, {v});",
            f"texts = vec.push(texts, t); {self.at('t', indexes)} = \"new\";",
            f"g[{self.random.randrange(3)}] = {v};",
            f"{v} = {self.at('g', indexes)};",
            f"{v} = vec.push({v}, {number});",
            f"h.items = {v};",
            f"h = Ints {{ items: {v}, label: \"i\" }};",
            f"{v} = h.items;",
            f"let {x} = a; a = b; b = {x};",
            f"let {x} = {v}; {write} {look}",
            f"let {x} = ints({v}); {write} {look}",
            f"let {x} = pick(a, b, {self.condition(indexes)}); {write} {look}",
            f"let {x} = ({v}, {number}); {write} println_str(sn({x}.0));",
            f"let {x} = Some({v}); {write} match {x} {{ Some(v) => println_str(sn(v)), None => () }};",
            f"let {x} = box.new_box({v}); {write} println_str(sn(*{x}));",
            f"let {x} = Ints {{ items: {v}, label: \"x\" }}; {write} println_str(sn({x}.items));",
            f"let {x} = |z: Int| -> Int {{ sum({v}) + z }}; {write} println_str(f\"{{{x}(1)}}\");",
            f"let {x} = |z: Int| -> Vec[Int] {{ vec.push({v}, z) }}; {write} kept = vec.push(kept, {x}(2));",
            f"let {x} = if {self.condition(indexes)} {{ {v} }} else {{ [7] }}; {write} {look}",
            f"{{ let r = &mut {v}; r[0] = {self.random.choice(indexes)}; kept = vec.push(kept, *r); r[0] = 8; }};",
            f"raise(&mut {v}, &mut kept);",
            f"for y in {v} {{ {write} println_str(f\"{{y}}\"); }};",
        ]))

    def leave(self, indexes: list[str], depth: int) -> Node:
        condition = self.condition(indexes)
        return Node("stmt", self.random.choice([
            f"if {condition} {{ break; }} else {{ () }};",
            f"if {condition} {{ kept = vec.push(kept, a); continue; }} else {{ () }};",
            f"if {condition} {{ continue; }} else {{ () }};",
            f"println_str(check(f\"{{{self.at(self.list(), indexes)}}}\")?);",
        ]))


class Looker:
    """Makes the function of a case that reads values of a map and changes the map
    while names and operands still need them.

    A value stays in the map as long as no change of the map can come before its last
    use (`src/ownership/data/map_reads.rs`). A change that the analysis does not see
    releases a value that the function prints later. The function has its own random
    numbers, so the other functions of the case do not depend on it.

    A map in a vector can have a second name, sometimes on one path only. Reads
    of an `Arc` or `ThreadLocal` give independent snapshots that can share entries.
    At the end, a closure with a reference to the map changes it, and calls change
    vectors of maps (`rack`)."""

    def __init__(self, seed: int):
        self.seed = seed
        self.random = random.Random(f"maps {seed}")
        self.names = 0

    def name(self, prefix: str) -> str:
        self.names += 1
        return f"{prefix}{self.names}"

    def function(self) -> Node:
        kind = "local" if self.seed // 40 % 4 == 3 else ["own", "arc", "name", "path"][self.seed % 4]
        self.make = "seen_users" if kind == "arc" else "users"
        self.snapshot = {
            "arc": "arc_get(cell).unwrap_or(map.new_map())",
            "local": "tl_get(cell)",
        }.get(kind)
        # The first statements, and the other ways to the map.
        start, self.others = {
            "own": ("let mut m = users(3);", []),
            "arc": (
                "let Ok(cell) = try_arc_new(users(3)) else { return \"\" }; "
                f"let mut m = {self.snapshot}; let other = {self.snapshot};",
                ["other"],
            ),
            "name": ("let shelf = [users(3), users(2)]; let mut m = shelf[0]; let other = shelf[0];", ["shelf[0]", "other"]),
            "path": (
                "let shelf = [users(3), users(2)]; let mut m = if flag(n) { shelf[0] } else { users(3) }; let other = shelf[0];",
                ["shelf[0]", "other"],
            ),
            "local": (
                f"let cell = thread_local(|| users(3)); let mut m = {self.snapshot}; let other = {self.snapshot};",
                ["tl_get(cell)", "other"],
            ),
        }[kind]
        return Node(
            "function",
            f"fn m{self.seed}(n: Int) -> String {EFFECTS} {{\n",
            f"{start} let mut kept = [mk(n)]; let mut turns = 0;",
            self.block([], 0),
            self.closure(),
            self.rack(),
            'println_str(sw(kept)); f"{map.size(m)}"\n}\n',
        )

    def closure(self) -> Node:
        """A closure with a reference to the map changes it while a call or a name needs a
        value of it. It has random numbers of its own, like the function."""
        chance = random.Random(f"closures {self.seed}")
        key = chance.choice(['"k0"', '"k1"', '"k2"', 'f"k{n % 3}"'])
        change = chance.choice([
            f"map.remove(*r, {key}); 1", "map.clear(*r); 2", "drained(*r).1", f"map.insert(*r, {key}, mk(z)); z",
            f"map.size(map.update(*r, {key}, mk(z), |u| lower(u)))",
        ])
        use = chance.choice([
            f"println_str(during(*r, {key}, f));", f"println_str(around((*r)[{key}], f));",
            f"let u = (*r)[{key}]; println_str(around(u, f));",
            f"let u = (*r)[{key}]; let _ = f(3); println_str(gaze(u));",
            f'println_str(both(gaze((*r)[{key}]), f"{{f(4)}}"));',
            f"match map.get(*r, {key}) {{ Some(u) if f(5) > 90 => println_str(u.name), Some(u) => println_str(gaze(u)), None => () }};",
        ])
        body = f"let f = |z: Int| -> Int {{ {change} }}; {use}"
        return Node("stmt", f"have(&mut m, {key}); {{ let r = &mut m; {body} }};")

    def rack(self) -> Node:
        """Vectors of maps, whose maps change while a call or a second name of the vector
        still has them. A map that closes too early is empty in each build, so `same`
        compares it with what it was before."""
        chance = random.Random(f"racks {self.seed}")
        parts = ["let mut rack = [[users(3), users(1)], [users(2), users(3)]];"]
        for _ in range(chance.randrange(2, 5)):
            i, j, k = (chance.randrange(2) for _ in range(3))
            spot = f"rack[{i}][{j}]"
            before = f"let was = census({spot}); let near = census(rack[{i}][{1 - j}]);"
            near = f"same(census(rack[{i}][{1 - j}]), near);"
            shown = chance.choice([
                f"same(replaced({spot}, &mut rack[{i}], {j}), was); {near}",
                f"let a = {spot}; same(replaced(a, &mut rack[{i}], {j}), was); {near}",
                f"same(emptied({spot}, &mut rack), was);",
                f"let a = {spot}; same(emptied(a, &mut rack), was);",
                f"let r = &mut rack; same(while_f({spot}, || -> Int {{ (*r)[{i}] = [users({k}), users(3)]; 1 }}), was);"
                .replace(spot, f"(*r)[{i}][{j}]"),
                f"let r = &mut rack; let a = (*r)[{i}][{j}]; "
                f"same(while_f(a, || -> Int {{ (*r)[{i}][{j}] = users({k}); 1 }}), was); {near}",
                f"{{ let a = rack[{i}]; rack[{i}][{j}] = users({k}); }}; {near}",
                f"{{ let a = rack[{i}]; let u = census(a[{j}]); same(u, was); map.insert(rack[{i}][{j}], \"k9\", mk(1)); }}; {near}",
            ])
            parts.append(f"{{ {before} {shown} }};")
        parts.append('println_str(f"{census(rack[0][0])} {census(rack[0][1])} {census(rack[1][0])} {census(rack[1][1])}");')
        return Node("stmt", " ".join(parts))

    def through(self, text: str) -> str:
        """`text`, where a call that changes `m` can name the map in another way."""
        if not self.others or self.random.random() < 0.5:
            return text
        other = self.random.choice(self.others)
        # Assigning the result of insert transfers the map to m. Later statements
        # (or the next loop iteration) can still need the named snapshot.
        if self.snapshot and other == "other" and text.startswith("m = map.insert("):
            other = self.snapshot
        return re.sub(r"\bmap\.(insert|update|remove|clear)\(m\b", rf"map.\1({other}", text)

    def shown(self, user: str) -> str:
        """`su` keeps parts of its argument, and `gaze` only looks at it."""
        return f"{self.random.choice(['su', 'gaze'])}({user})"

    def key(self) -> str:
        return self.random.choice(['"k0"', '"k1"', '"k1"', '"k2"', 'f"k{n % 3}"'])

    def block(self, seen: list[str], depth: int) -> Node:
        """`seen` has the texts that print a name for a value of the map."""
        seen, parts = list(seen), []
        for _ in range(self.random.randrange(4, 8) - 2 * depth):
            parts.append(self.statement(seen, depth))
        parts += [Node("stmt", f"println_str({text});") for text in seen[-3:]]
        return Node("block", *parts)

    def statement(self, seen: list[str], depth: int) -> Node:
        share = self.random.random()
        if share < 0.35:
            return self.read(seen)
        if share < 0.6:
            return Node("stmt", self.change())
        if share < 0.75:
            return Node("stmt", self.operands())
        if share < 0.85 and seen:
            return Node("stmt", f"println_str({self.random.choice(seen)});")
        if depth == 2:
            return Node("stmt", self.change())
        inner = self.block(seen, depth + 1)
        kind = self.random.randrange(3)
        if kind == 0:
            return Node("stmt", f"if flag(n + map.size(m)) {{", inner, "} else { () };")
        name = self.name("i")
        if kind == 1:
            leave = self.random.choice(["break", "continue"])
            limit = f"turns = turns + 1; if turns > {TURNS} {{ {leave}; }} else {{ () }};"
            return Node("stmt", f"for {name} in 0..3 {{", Node("code", limit), inner, "};")
        # The value of the map has a name in the arm.
        seen = [*seen, self.shown(name)]
        guard = self.random.choice(["", f" if sl({name}.name) > 1", " if drain(&mut m) > 1"])
        return Node(
            "stmt", f"match map.get(m, {self.key()}) {{ Some({name}){guard} => {{",
            self.block(seen, depth + 1), "}, _ => { ", self.change(), " } };",
        )

    def read(self, seen: list[str]) -> Node:
        x, y, key = self.name("x"), self.name("y"), self.key()
        # The next reads need the key, so `have` can change the map in front of them. That
        # hides what a read alone does to the names before it.
        if self.random.random() < 0.4:
            texts = [f"let {x} = map.get(m, {key});", self.change(key), f"let {y} = map.get(m, {self.key()});"]
            count = self.random.choice([1, 3])
            for name in [x, y][:count]:
                seen.append(f"(match {name} {{ Some(u) => {self.shown('u')}, None => \"-\" }})")
            return Node("stmt", "\n".join(texts[:count]))
        text, shown = self.random.choice([
            (f"let {x} = m[{key}];", self.shown(x)),
            (f"let {x} = m[{key}];", self.shown(x)),
            (f"let {x} = m[{key}].tags;", f"sv({x})"),
            (f"let {x} = m[{key}].name;", x),
            (f"let {x} = m[{key}].best;", f"so({x})"),
            (f"let {x} = map.get(m, {key}).unwrap_or(mk(9));", self.shown(x)),
            (f"let {x} = {{ let u = m[{key}]; u }};", self.shown(x)),
            (f"let {x} = if flag(n) {{ m[{key}] }} else {{ mk(5) }};", self.shown(x)),
            (f"let {x} = if flag(n) {{ m[{key}] }} else {{ kept[0] }};", self.shown(x)),
            (f"let {x} = match map.get(m, {key}) {{ Some(u) => u.tags, None => [\"none\"] }};", f"sv({x})"),
            (f"let {x} = match map.get(m, {key}) {{ Some(u) => u.name, None => \"none\" }};", x),
            (f"let {x} = (m[{key}], n);", f"su({x}.0)"),
            (f"let {x} = [m[{key}], mk(4)];", f"sw({x})"),
            (f"let {x} = pick(m[{key}], mk(6), flag(n));", self.shown(x)),
            (f"let {y} = m[{key}]; let {x} = {y};", self.shown(x)),
            (f"let {y} = m[{key}]; let {x} = &{y};", f"see({x})"),
            (f"let {y} = m[{key}]; let {x} = |z: String| -> String {{ both(z, su({y})) }};", f"{x}(\"z\")"),
            (f"let mut {x} = m[{key}]; {x}.tag(\"more\");", self.shown(x)),
            (f"let {x} = m[{key}]; kept = vec.push(kept, {x});", self.shown(x)),
        ])
        seen.append(shown)
        return Node("stmt", f"have(&mut m, {key}); {text}")

    def change(self, key: str = "") -> str:
        key, new = key or self.key(), self.random.randrange(9)
        return self.through(self.random.choice([
            f"m = map.insert(m, {key}, mk({new}));",
            f"redo(&mut m, {key});",
            "let _ = drained(m);",
            f"map.insert(m, {key}, mk({new}));",
            f"map.insert(m, {key}, kept[0]);",
            f"let _ = map.update(m, {key}, mk({new}), |u| swap(u, \"up\"));",
            f"let _ = map.update(m, {key}, mk({new}), |u| lower(u));",
            f"have(&mut m, {key}); map.insert(m, {key}, swap(m[{key}], \"new\"));",
            f"map.remove(m, {key});",
            "map.clear(m); for k in 0..3 { map.insert(m, f\"k{k}\", mk(k + 1)); };",
            "let _ = drain(&mut m);",
            f"{{ let r = &mut m; map.remove(*r, {key}); }};",
            f"for k in 0..20 {{ map.insert(m, f\"g{{k}}\", mk(k)); }};",
            f"m = {self.make}(2);",
            *(f"println_str(twice(m, {other}, {key}).1);" for other in self.others),
        ]))

    def operands(self) -> str:
        """An expression that changes the map after it read a value."""
        key = self.key()
        change = self.through(self.random.choice([
            "drain(&mut m)", f"map.size(map.update(m, {key}, mk(8), |u| lower(u)))", f"map.size(map.remove(m, {key}))", f"map.size(map.insert(m, {key}, mk(8)))",
            "drained(m).1", f"redone(&mut m, {key})",
        ]))
        text = self.random.choice([
            f"println_str(both(su(m[{key}]), f\"{{{change}}}\"));",
            f"println_str(both(m[{key}].name, f\"{{{change}}}\"));",
            f"println_str(f\"{{m[{key}].name}} {{{change}}}\");",
            f"println_str(at(m[{key}].tags, {change} % 2));",
            f"println_str(m[{key}].tags[{{ let _ = {change}; 1 }}]);",
            f"println_str(su(swap(m[{key}], f\"{{{change}}}\")));",
            f"kept = vec.push([m[{key}]], mk({change}));",
            f"kept = [pick(m[{key}], mk(1), {change} > 1)];",
            f"let (u, _) = (m[{key}], {change}); println_str(su(u));",
            f"for s in m[{key}].tags {{ println_str(s); let _ = {change}; }};",
        ])
        return f"have(&mut m, {key}); {text}"


class Nester:
    """Makes the function of a case with a map whose values are maps.

    The generator follows what the maps have in them, so the program compares each number
    with the right one. A map that ended too early has no entries. A name for an inner map
    is over with each change of the outer map, and a later use would be `E1277`."""

    def __init__(self, seed: int):
        self.seed = seed
        self.random = random.Random(f"nested {seed}")
        self.names = 0
        self.all = {f"k{k}": {f"a{i}" for i in range(k + 1)} for k in range(3)}

    def name(self, prefix: str) -> str:
        self.names += 1
        return f"{prefix}{self.names}"

    def function(self) -> Node:
        make = "seen_nest" if self.seed % 2 else "nest"
        return Node(
            "function",
            f"fn o{self.seed}(n: Int) -> String {EFFECTS} {{\n",
            f"let mut m = {make}(3);",
            self.block({}, 0),
            f'must(map.size(m), {len(self.all)}); f"{{map.size(m)}}"\n}}\n',
        )

    def block(self, seen: dict[str, str], depth: int) -> Node:
        """`seen` has the names for inner maps, with their keys."""
        parts, outer = [], seen
        seen = dict(seen)
        for _ in range(self.random.randrange(5, 10) - 3 * depth):
            parts.append(Node("checked", self.statement(seen, depth)))
            parts += [Node("checked", self.check(name, key)) for name, key in list(seen.items())[-3:]]
        for name in [name for name in outer if name not in seen]:
            del outer[name]
        # The smaller versions of a case would need other numbers.
        return Node("fixed", *parts)

    def check(self, name: str, key: str) -> str:
        return f"must(map.size({name}), {len(self.all[key])});"

    def statement(self, seen: dict[str, str], depth: int) -> str | Node:
        key = self.random.choice(sorted(self.all))
        share = self.random.random()
        if share < 0.4:
            return self.read(seen, key)
        if share < 0.65:
            return self.change_inner(seen, key)
        if share < 0.85 or depth == 2:
            return self.change_outer(seen, key)
        # The condition always holds. The other path only ends names.
        inner = self.block(seen, depth + 1)
        other = self.random.choice(["()", "map.clear(m);", f'm = map.remove(m, "{key}");'])
        if other != "()":
            seen.clear()
        return Node("fixed", "if n < 99 {", inner, f"}} else {{ {other} }};")

    def read(self, seen: dict[str, str], key: str) -> str:
        x, y = self.name("x"), self.name("y")
        named = self.random.choice([
            f'let {x} = m["{key}"];',
            f'let {x} = inner(m, "{key}");',
            f'let {x} = map.get(m, "{key}").unwrap_or(small(9));',
            f'let {x} = if n > 99 {{ small(9) }} else {{ m["{key}"] }};',
            f'let {x} = same_map(m["{key}"]);',
            f'let {x} = {{ let {y} = m["{key}"]; same_map({y}) }};',
            f'let {x} = match map.get(m, "{key}") {{ Some(u) => u, None => small(9) }};',
            "",
        ])
        if named:
            seen[x] = key
            return named
        size = len(self.all[key])
        return self.random.choice([
            f'must(map.size(m["{key}"]), {size});',
            f'match map.get(m, "{key}") {{ Some({x}) => must(map.size({x}), {size}), None => must(0, 1) }};',
            f'must(vec.vec_len(map.keys(m["{key}"])), {size});',
            'match map.get(m, "none") { Some(_) => must(0, 1), None => () };',
        ])

    def change_inner(self, seen: dict[str, str], key: str) -> str:
        named = [name for name, of in seen.items() if of == key]
        place = self.random.choice([*named, f'm["{key}"]'])
        item = self.random.choice([*sorted(self.all[key]), f"b{self.random.randrange(4)}"])
        kind = self.random.randrange(5)
        if kind == 0:
            self.all[key].discard(item)
            return f'map.remove({place}, "{item}");'
        if kind == 1:
            self.all[key].clear()
            return f"map.clear({place});"
        self.all[key].add(item)
        if kind == 2:
            y = self.name("y")
            seen[y] = key
            return f'let {y} = map.insert({place}, "{item}", 5);'
        if kind == 3:
            return f'let _ = map.update({place}, "{item}", 1, |v| v + 1);'
        return f'map.insert({place}, "{item}", 5);'

    def change_outer(self, seen: dict[str, str], key: str) -> str:
        seen.clear()
        new = self.random.choice([key, f"g{self.random.randrange(3)}"])
        back = self.random.choice(["m = ", "let _ = ", ""])
        size = self.random.randrange(4)
        fresh = {f"a{i}" for i in range(size)}
        kind = self.random.randrange(7)
        if kind == 0 and len(self.all) > 1:
            del self.all[key]
            return f'{back}map.remove(m, "{key}");'
        if kind == 1:
            self.all = {"k0": fresh}
            return f'map.clear(m); map.insert(m, "k0", small({size}));'
        if kind == 2:
            self.all.setdefault(new, set(fresh)).add("up")
            return f'{back}map.update(m, "{new}", small({size}), |u: Map[String, Int]| -> Map[String, Int] {{ map.insert(u, "up", 1) }});'
        if kind == 3:
            self.all[new] = {"a0", "a1"}
            return f'{back}map.update(m, "{new}", small({size}), |u: Map[String, Int]| -> Map[String, Int] {{ small(2) }});'
        if kind == 4:
            self.all[key].add("ref")
            return f'put_in(&mut m, "{key}");'
        if kind == 5:
            self.all.update({f"h{i}": {"a0"} for i in range(20)})
            return 'for k in 0..20 { map.insert(m, f"h{k}", small(1)); };'
        self.all[new] = fresh
        return f'{back}map.insert(m, "{new}", small({size}));'


@dataclass
class Case:
    seed: int
    functions: list[Node]

    def text(self) -> str:
        return "\n".join(node.text() for node in self.functions)


def make_case(seed: int) -> Case:
    return Case(seed, Generator(seed).case())


# The line that a program prints before each case.
MARKER = "=== case "


def program(cases: list[Case], prelude: str = PRELUDE) -> str:
    """The source of a program that runs `cases` one after the other."""
    calls = "".join(f'println_str("{MARKER}{case.seed}"); run{case.seed}();\n' for case in cases)
    main = f"fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n{calls}0\n}}\n"
    source = "\n".join([prelude, *(case.text() for case in cases), main])
    return source.replace(EFFECTS, SHARED_EFFECTS)


def with_panics(source: str, place: str) -> str:
    """A program of `program`, where a case can panic at a `place` of `PANICS`."""
    for text, other in PANICS[place].items():
        source = source.replace(text, other)
    source = source.replace("import std.io;", "import std.io;\nimport std.env;")
    source = re.sub(r"^(println_str\(.*\); )(run\d+)\(\);$", r"\1guarded(|| -> () { \2(); });", source, flags=re.MULTILINE)
    return source.replace(SHARED_EFFECTS, PANIC_EFFECTS) + GUARDED.replace(EFFECTS, PANIC_EFFECTS)


def reductions(node: Node) -> Iterator[Node]:
    """Smaller versions of `node`, the ones that remove most first. Some of them
    are no valid programs."""
    if node.kind == "block":
        size = len(node.parts)
        while size:
            for start in range(0, len(node.parts), size):
                yield Node("block", *node.parts[:start], *node.parts[start + size :])
            size //= 2
        for index, part in enumerate(node.parts):
            # Puts the content of a statement in its place.
            for inner in part.parts if isinstance(part, Node) else ():
                if isinstance(inner, Node) and inner.kind == "block":
                    yield node.replace(index, *inner.parts)
    if smallest := SMALLEST.get(node.kind):
        if node.parts != [smallest]:
            yield Node(node.kind, smallest)
        yield from inner_values(node, node.kind)
    for index, part in enumerate(node.parts):
        if isinstance(part, Node):
            for smaller in reductions(part):
                yield node.replace(index, smaller)


def inner_values(node: Node, kind: str) -> Iterator[Node]:
    """The expressions of type `kind` inside of `node`."""
    for part in node.parts:
        if isinstance(part, Node):
            if part.kind == kind:
                yield part
            else:
                yield from inner_values(part, kind)


def indented(source: str) -> str:
    """`source` with one indent for each open brace."""
    lines, level = [], 0
    for line in source.splitlines():
        line = line.strip()
        closing = len(line) - len(line.lstrip("}"))
        lines.append("    " * max(level - closing, 0) + line if line else "")
        level += line.count("{") - line.count("}")
    return "\n".join(lines) + "\n"
