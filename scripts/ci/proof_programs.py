"""Random programs for `proof-fuzz.py`. Each function calculates with values that nothing
limits except its own conditions, loops, clauses and calls, so a wrong proof in it panics
for one of the arguments."""

from __future__ import annotations

import random
from dataclasses import dataclass, field

import proof_limit_programs as limits
import proof_list_programs as lists

EDGES = [
    "0", "1", "2", "-1", "-2", "3", "7", "10", "63", "64", "100", "255", "-128",
    "4611686018427387904", "9223372036854775806", "9223372036854775807",
    "-9223372036854775807", "-9223372036854775807 - 1",
]  # fmt: skip

LARGEST = 9223372036854775807

PRELUDE = """\
import std.bytes;
import std.char;
import std.io;
import std.option;
import std.panic;
import std.range;
import std.string;
import std.vec;

struct Pair {
    a: Int,
    b: Int,
}

struct Span {
    low: Int,
    high: Int,
} invariant low <= high

struct Percent(Int) invariant 0 <= self.0 && self.0 <= 100;

enum Shape {
    Dot,
    Line(Int),
    Box(Int, Int),
}

impl Pair {
    fn shift(&mut self, by: Int) -> () {
        self.a = self.a.wrapping_add(by);
        self.b = by;
    }

    fn put(&mut self, a: Int) -> () {
        self.a = a;
    }

    fn first(self) -> Int {
        self.a
    }
}

impl Span {
    fn widen(&mut self, by: Int) -> () {
        self.high = self.high.saturating_add(if by > 0 { by } else { 0 });
    }

    fn width(self) -> Int {
        self.high.saturating_sub(self.low)
    }
}

fn change(x: RefMut[Int], by: Int) -> () {
    *x = by;
}

fn keep(x: RefMut[Int], by: Int) -> Int {
    if by > 5 {
        *x = by;
    };
    *x
}

fn change_pair(x: RefMut[Pair], by: Int) -> () {
    x.a = by;
}

fn grow(v: RefMut[Vec[Int]], by: Int) -> () {
    *v = vec.push(*v, by);
}

fn shrink(v: RefMut[Vec[Int]]) -> () {
    *v = vec.pop(*v);
}

fn small(n: Int) -> Int ensures 0 <= result && result < 10 {
    if n < 0 { 0 } else { n % 10 }
}

fn half(n: Int) -> Int requires n >= 0 ensures result <= n {
    n / 2
}

fn below(n: Int, limit: Int) -> Int requires 0 < limit ensures result < limit {
    if n < limit { n } else { limit - 1 }
}

fn find(v: Vec[Int], n: Int) -> Option[Int] {
    let mut i = 0;
    while i < v.len() {
        if v[i] == n {
            return Some(i);
        };
        i = i + 1;
    };
    None
}

fn shape(n: Int) -> Shape {
    if n < 0 { Dot() } else if n < 10 { Line(n) } else { Box(n, n - 1) }
}

"""


@dataclass
class Scope:
    ints: list[str]
    changing: list[str] = field(default_factory=list)
    vecs: list[str] = field(default_factory=list)
    own_vecs: list[str] = field(default_factory=list)
    pairs: list[str] = field(default_factory=list)
    spans: list[str] = field(default_factory=list)
    bytes: list[str] = field(default_factory=list)
    in_loop: bool = False
    labels: list[str] = field(default_factory=list)
    in_closure: bool = False

    def inner(self, **changes) -> Scope:
        lists = {
            name: list(value) for name, value in vars(self).items() if isinstance(value, list)
        }
        return Scope(**{**vars(self), **lists, **changes})


class Writer(lists.Lists, limits.Limits):
    """Writes one function."""

    def __init__(self, choice: random.Random, name: str, earlier: list[str]):
        self.choice = choice
        self.name = name
        self.earlier = earlier
        self.count = 0
        self.lines: list[str] = []

    def one_of(self, *options):
        return self.choice.choice(options)

    def odds(self, percent: int) -> bool:
        return self.choice.randrange(100) < percent

    def fresh(self, start: str) -> str:
        self.count += 1
        return f"{start}{self.count}"

    # Values

    def number(self) -> str:
        n = self.one_of(0, 1, 1, 2, 3, 5, 7, 8, 9, 10, 16, 31, 32, 63, 64, 99, 100, 255, 1000)
        return str(n) if self.odds(85) else f"(-{n})"

    def atom(self, scope: Scope) -> str:
        kinds = [("int", 60), ("number", 20)]
        kinds += [("len", 12)] if scope.vecs else []
        kinds += [("pair", 10)] if scope.pairs else []
        kinds += [("span", 8)] if scope.spans else []
        kinds += [("byte", 8)] if scope.bytes else []
        names, weights = zip(*kinds)
        match self.choice.choices(names, weights)[0]:
            case "int":
                return self.choice.choice(scope.ints)
            case "len":
                return f"{self.choice.choice(scope.vecs)}.len()"
            case "pair":
                return f"{self.choice.choice(scope.pairs)}.{self.one_of('a', 'b')}"
            case "span":
                return f"{self.choice.choice(scope.spans)}.{self.one_of('low', 'high')}"
            case "byte":
                return f"({self.choice.choice(scope.bytes)} as Int)"
        return self.number()

    def int(self, scope: Scope, depth: int = 2) -> str:
        if depth == 0 or self.odds(25):
            return self.atom(scope)
        a = self.int(scope, depth - 1)
        b = self.atom(scope)
        kind = self.choice.randrange(100)
        if kind < 45:
            return f"({a} {self.one_of('+', '-', '+', '-', '*')} {b})"
        if kind < 55:
            return f"({a} {self.one_of('/', '%')} {self.one_of(b, self.number())})"
        if kind < 60:
            amount = self.one_of(b, self.number(), f"({b} & 63)")
            return f"({a} {self.one_of('<<', '>>', '>>>')} {amount})"
        if kind < 63:
            return f"({a} {self.one_of('&', '|', '^')} {b})"
        if kind < 66:
            return f"(-{self.atom(scope)})"
        if kind < 78 and scope.vecs:
            return f"{self.choice.choice(scope.vecs)}[{self.int(scope, depth - 1)}]"
        if kind < 84:
            condition = self.condition(scope)
            return f"(if {condition} {{ {a} }} else {{ {self.int(scope, depth - 1)} }})"
        if kind < 92:
            call = self.one_of(
                "small({a})",
                "half({a})",
                "below({a}, {b})",
                "(Pair {{ a: {a}, b: {b} }}).first()",
            )
            return call.format(a=a, b=b)
        if kind < 95 and self.earlier:
            other = self.choice.choice(self.earlier)
            byte = self.choice.choice(scope.bytes) if scope.bytes else "7u8"
            items = self.choice.choice(scope.vecs) if scope.vecs else "[1, 2]"
            return f"{other}({a}, {b}, {byte}, {items})"
        method = self.one_of(
            "wrapping_add", "saturating_add", "saturating_sub", "saturating_mul", "wrapping_mul"
        )  # fmt: skip
        return f"{a}.{method}({b})"

    def comparison(self, scope: Scope) -> str:
        a, b = self.atom(scope), self.int(scope, self.one_of(0, 0, 1))
        return f"{a} {self.one_of('<', '<=', '>', '>=', '==', '!=')} {b}"

    def condition(self, scope: Scope) -> str:
        kind = self.choice.randrange(100)
        first = self.comparison(scope)
        if kind < 55:
            return first
        if kind < 75:
            return f"{first} && {self.comparison(scope)}"
        if kind < 88:
            return f"{first} || {self.comparison(scope)}"
        if kind < 95:
            return f"!({first})"
        name = self.choice.choice(scope.ints)
        return f"0 <= {name} && {name} < {self.atom(scope)}"

    # Statements

    def write(self, depth: int, text: str) -> None:
        self.lines.append("    " * depth + text)

    def block(self, scope: Scope, depth: int, size: int) -> None:
        for _ in range(size):
            self.statement(scope, depth)

    def statement(self, scope: Scope, depth: int) -> None:
        kinds = [
            (self.let, 18), (self.let_mut, 12), (self.new_value, 10), (self.assign, 22),
            (self.change_part, 14), (self.lend, 8), (self.condition_block, 16),
            (self.leave, 7), (self.matched, 6), (self.closure, 5),
        ]  # fmt: skip
        if depth < 4:
            kinds += [(self.loop, 14), (self.count_loop, 10)]
        writers, weights = zip(*kinds)
        self.choice.choices(writers, weights)[0](scope, depth)

    def let(self, scope: Scope, depth: int) -> None:
        name = self.fresh("x")
        self.write(depth, f"let {name} = {self.int(scope)};")
        scope.ints.append(name)

    def let_mut(self, scope: Scope, depth: int) -> None:
        name = self.fresh("m")
        self.write(depth, f"let mut {name} = {self.int(scope, self.one_of(0, 1))};")
        scope.ints.append(name)
        scope.changing.append(name)

    def new_value(self, scope: Scope, depth: int) -> None:
        a, b = self.int(scope, 1), self.int(scope, 1)
        match self.choice.randrange(5):
            case 0:
                name = self.fresh("p")
                self.write(depth, f"let mut {name} = Pair {{ a: {a}, b: {b} }};")
                scope.pairs.append(name)
            case 1:
                name = self.fresh("s")
                high = self.one_of(b, f"({a}).saturating_add({self.number()})")
                self.write(depth, f"let mut {name} = Span {{ low: {a}, high: {high} }};")
                scope.spans.append(name)
            case 2:
                name = self.fresh("v")
                items = self.one_of(f"[{a}, {b}]", f"[{a}]", f"vec.push([1, 2, 3], {a})")
                if scope.vecs and self.odds(50):
                    items = self.choice.choice(scope.vecs)
                self.write(depth, f"let mut {name} = {items};")
                scope.vecs.append(name)
                scope.own_vecs.append(name)
            case 3:
                name = self.fresh("q")
                self.write(depth, f"let {name} = Percent({a}).0;")
                scope.ints.append(name)
            case 4:
                name = self.fresh("b")
                value = int(self.number().strip("(-)")) % 256
                old = self.choice.choice(scope.bytes) if scope.bytes else "3u8"
                op = self.one_of("+", "-", "*", "/", "%", "<<", ">>")
                byte = f"{old} {op} {value}u8"
                if self.odds(30):
                    byte = f"{old}.saturating_{self.one_of('add', 'sub')}({value}u8)"
                self.write(depth, f"let {name}: UInt8 = {byte};")
                scope.bytes.append(name)

    def assign(self, scope: Scope, depth: int) -> None:
        if not scope.changing or scope.in_closure:
            return self.let(scope, depth)
        name = self.choice.choice(scope.changing)
        if self.odds(45):
            op = self.one_of("+", "+", "-", "*", "/", "%")
            self.write(depth, f"{name} {op}= {self.int(scope, 1)};")
        elif self.odds(40):
            self.write(depth, f"{name} = {name} {self.one_of('+', '-')} {self.one_of('1', '2')};")
        else:
            self.write(depth, f"{name} = {self.int(scope)};")

    def change_part(self, scope: Scope, depth: int) -> None:
        options = []
        if not scope.in_closure:
            options += [("vec", name) for name in scope.own_vecs]
            options += [("pair", name) for name in scope.pairs]
            options += [("span", name) for name in scope.spans]
        if not options:
            return self.let(scope, depth)
        kind, name = self.choice.choice(options)
        a = self.int(scope, 1)
        if kind == "vec":
            text = self.one_of(
                f"{name}[{self.int(scope, 1)}] = {a}",
                f"{name}[{self.atom(scope)}] += {self.atom(scope)}",
                f"{name} = vec.push({name}, {a})",
                f"{name} = vec.pop({name})",
                f"{name} = [{a}]",
                f"{name} = {self.choice.choice(scope.vecs)}",
                f"grow(&mut {name}, {a})",
                f"shrink(&mut {name})",
            )
        elif kind == "pair":
            part = self.one_of("a", "b")
            text = self.one_of(
                f"{name}.{part} = {a}",
                f"{name}.{part} {self.one_of('+', '-')}= {self.atom(scope)}",
                f"{name}.shift({a})",
                f"change(&mut {name}.{part}, {a})",
                f"{name} = Pair {{ a: {a}, b: {name}.a }}",
            )
        else:
            text = self.one_of(
                f"{name}.{self.one_of('low', 'high')} = {a}",
                f"{name}.high += {self.atom(scope)}",
                f"{name}.widen({a})",
            )
        self.write(depth, f"{text};")

    def lend(self, scope: Scope, depth: int) -> None:
        if not scope.changing or scope.in_closure:
            return self.let(scope, depth)
        name = self.choice.choice(scope.changing)
        value = self.int(scope, 1)
        match self.choice.randrange(4):
            case 0:
                self.write(depth, f"change(&mut {name}, {value});")
            case 1:
                kept = self.fresh("x")
                self.write(depth, f"let {kept} = keep(&mut {name}, {value});")
                scope.ints.append(kept)
            case 2:
                self.write(depth, "{")
                self.write(depth + 1, f"let value = {value};")
                self.write(depth + 1, f"let place = &mut {name};")
                self.write(depth + 1, f"*place = {self.one_of('value', '*place + 1', '7')};")
                self.write(depth, "};")
            case 3:
                self.write(depth, "{")
                self.write(depth + 1, f"let place = &mut {name};")
                self.write(depth + 1, "let put = |n: Int| -> () { *place = n; };")
                self.write(depth + 1, f"put({self.number()});")
                self.write(depth, "};")

    def condition_block(self, scope: Scope, depth: int) -> None:
        self.write(depth, f"if {self.condition(scope)} {{")
        self.block(scope.inner(), depth + 1, self.one_of(1, 1, 2, 3))
        if self.odds(40):
            self.write(depth, "} else {")
            self.block(scope.inner(), depth + 1, self.one_of(1, 1, 2))
        self.write(depth, "};")

    def leave(self, scope: Scope, depth: int) -> None:
        self.write(depth, f"if {self.condition(scope)} {{")
        way = self.choice.randrange(3)
        if scope.in_loop and way < 2:
            label = self.choice.choice(scope.labels) if scope.labels and self.odds(40) else ""
            word = ["break", "continue"][way]
            self.write(depth + 1, f"{word} {label}".rstrip() + ";")
        elif scope.in_closure:
            self.let(scope.inner(), depth + 1)
        else:
            self.write(depth + 1, f"return {self.int(scope, 1)};")
        self.write(depth, "};")

    def matched(self, scope: Scope, depth: int) -> None:
        name = self.fresh("x")
        inner = scope.inner()
        match self.choice.randrange(3):
            case 0:
                items = self.choice.choice(scope.vecs) if scope.vecs else "[1, 2]"
                found = self.fresh("i")
                inner.ints.append(found)
                self.write(depth, f"let {name} = match find({items}, {self.atom(scope)}) {{")
                self.write(depth + 1, f"Some({found}) => {self.int(inner, 1)},")
                self.write(depth + 1, f"None => {self.int(scope, 1)},")
            case 1:
                a, b = self.fresh("i"), self.fresh("i")
                self.write(depth, f"let {name} = match shape({self.atom(scope)}) {{")
                self.write(depth + 1, f"Dot() => {self.int(scope, 1)},")
                inner.ints.append(a)
                self.write(depth + 1, f"Line({a}) => {self.int(inner, 1)},")
                inner.ints.append(b)
                self.write(depth + 1, f"Box({a}, {b}) => {self.int(inner, 1)},")
            case 2:
                low = self.one_of(0, 1, -5)
                bound = self.fresh("i")
                inner.ints.append(bound)
                self.write(depth, f"let {name} = match {self.atom(scope)} {{")
                high = low + self.one_of(3, 9, 100)
                self.write(depth + 1, f"{low}..={high} => {self.int(scope, 1)},")
                guard = f"{bound} if {bound} > {self.atom(scope)}"
                self.write(depth + 1, f"{guard} => {self.int(inner, 1)},")
                self.write(depth + 1, f"_ => {self.int(scope, 1)},")
        self.write(depth, "};")
        scope.ints.append(name)

    def closure(self, scope: Scope, depth: int) -> None:
        if scope.in_closure:
            return self.let(scope, depth)
        name, argument = self.fresh("g"), self.fresh("y")
        inner = scope.inner(in_closure=True, in_loop=False, labels=[], changing=[])
        inner.ints.append(argument)
        self.write(depth, f"let {name} = |{argument}: Int| -> Int {{")
        self.block(inner, depth + 1, self.one_of(0, 1, 2))
        self.write(depth + 1, self.int(inner, 1))
        self.write(depth, "};")
        result = self.fresh("x")
        self.write(depth, f"let {result} = {name}({self.int(scope, 1)});")
        scope.ints.append(result)

    def loop(self, scope: Scope, depth: int) -> None:
        """A `for` loop. Each one ends soon."""
        inner = scope.inner(in_loop=True)
        label = self.label(inner)
        item = self.fresh("i")
        inner.ints.append(item)
        if scope.vecs and self.odds(35):
            over = self.choice.choice(scope.vecs)
        elif scope.vecs and self.odds(35):
            over = f"0..{self.choice.choice(scope.vecs)}.len()"
        else:
            start = self.one_of("0", "1", self.atom(scope))
            over = f"{start}{self.one_of('..', '..', '..=')}{self.int(scope, 1)}"
        turns = self.fresh("t")
        self.write(depth, f"let mut {turns} = 0;")
        self.write(depth, f"{label}for {item} in {over} {{")
        self.write(depth + 1, f"{turns} = {turns} + 1;")
        self.write(depth + 1, f"if {turns} > 12 {{")
        self.write(depth + 2, "break;")
        self.write(depth + 1, "};")
        self.block(inner, depth + 1, self.one_of(1, 2, 3))
        self.write(depth, "};")

    def count_loop(self, scope: Scope, depth: int) -> None:
        """A `while` loop with a counter, which `turns` ends when the counter does not."""
        inner = scope.inner(in_loop=True)
        label = self.label(inner)
        name, turns = self.fresh("m"), self.fresh("t")
        up = self.odds(70)
        self.write(depth, f"let mut {name} = {self.one_of('0', '0', '1', self.atom(scope))};")
        self.write(depth, f"let mut {turns} = 0;")
        inner.ints.append(name)
        if self.odds(30):
            inner.changing.append(name)
        limit = self.atom(scope)
        condition = f"{name} < {limit}" if up else f"{name} > {limit}"
        if self.odds(20):
            condition = f"{name} != {limit}"
        clause = ""
        if self.odds(25):
            clause = f" invariant {self.comparison(inner)}"
        self.write(depth, f"{label}while {condition}{clause} {{")
        self.write(depth + 1, f"{turns} = {turns} + 1;")
        self.write(depth + 1, f"if {turns} > 12 {{")
        self.write(depth + 2, "break;")
        self.write(depth + 1, "};")
        step = f"{name} = {name} {'+' if up else '-'} {self.one_of('1', '1', '1', '2')};"
        is_first = self.odds(25)
        if is_first:
            self.write(depth + 1, step)
        self.block(inner, depth + 1, self.one_of(1, 1, 2, 3))
        if not is_first:
            self.write(depth + 1, step)
        self.write(depth, "};")
        scope.ints.append(name)
        scope.changing.append(name)

    def label(self, inner: Scope) -> str:
        if not self.odds(30):
            return ""
        label = f"'{self.fresh('l')}"
        inner.labels.append(label)
        return f"{label}: "

    # A test, then perhaps a change, then the use that the test is for. The limits are
    # exact, and sometimes wrong by 1.

    def near(self, right: int) -> int:
        """`right`, or a number next to it."""
        return right + self.one_of(0, 0, 0, 1, -1)

    def wrapped(self, depth: int, text: list[str]) -> None:
        """Writes the statements, perhaps in blocks that run them sometimes or often."""
        for _ in range(self.one_of(0, 0, 1, 1, 2)):
            kind = self.choice.randrange(4)
            if kind == 0:
                condition = self.one_of("a > b", "a != 1", "c > 3u8", "v.len() > 0")
                text = [f"if {condition} {{", *text, "};"]
            elif kind == 1:
                text = [f"for {self.fresh('i')} in 0..{self.one_of(1, 2, 3)} {{", *text, "};"]
            elif kind == 2:
                count = self.fresh("n")
                head = [f"let mut {count} = 0;", f"while {count} < 2 {{"]
                text = [*head, f"{count} = {count} + 1;", *text, "};"]
            else:
                text = ["match shape(a) {", "Line(_) => {", *text, "},", "_ => (),", "};"]
        for line in text:
            depth -= line.startswith("}")
            self.write(depth, line)
            depth += line.endswith("{")

    def tested_number(self, depth: int) -> None:
        """`x + 5` after `x <= MAX - 5`, for a local, a field or a value behind them."""
        step = self.one_of(1, 1, 2, 5, 100, LARGEST - 3)
        is_up = self.odds(60)
        limit = LARGEST - step if is_up else -LARGEST - 1 + step
        # One more is wrong for `+`, and one less for `-`.
        limit += self.one_of(0, 0, 1, -1) * (1 if is_up else -1)
        limit = max(-LARGEST, min(LARGEST, limit))
        start = self.one_of("a", "1", limit, limit, f"if a > b {{ a }} else {{ {limit} }}")
        name = self.fresh("w")
        largest = LARGEST if is_up else -LARGEST
        worst = self.one_of(largest, largest, "b", limit)
        if self.odds(55):
            place = name
            self.write(depth, f"let mut {name} = {start};")
            changes = [f"{name} = {worst};", f"let _ = keep(&mut {name}, {worst});"]
        else:
            place = f"{name}.a"
            value = self.fresh("x")
            self.write(depth, f"let {value} = {start};")
            self.write(depth, f"let mut {name} = Pair {{ a: {value}, b: b }};")
            other = self.fresh("w")
            self.write(depth, f"let mut {other} = [{name}];")
            if self.odds(25):
                place = f"{other}[0].a"
                name = f"{other}[0]"
            changes = [
                *[f"{name}.put({worst});"] * 3,
                f"{name} = Pair {{ a: {worst}, b: 1 }};",
                f"change_pair(&mut {name}, {worst});",
            ]
        changes += [f"{place} = {worst};", f"change(&mut {place}, {worst});"]
        test = f"{place} {'<=' if is_up else '>='} {limit}"
        if self.odds(20):
            test = f"{place} {'<' if is_up else '>'} {limit + (1 if is_up else -1)}"
        if self.odds(15):
            test = f"!({place} {'>' if is_up else '<'} {limit})"
        use = f"let {self.fresh('x')} = {place} {'+' if is_up else '-'} {step};"
        self.guarded(depth, test, changes, [use])

    def guarded(self, depth: int, test: str, changes: list[str], uses: list[str]) -> None:
        change = [self.choice.choice(changes)] if self.odds(55) else []
        order = self.choice.randrange(4)
        self.write(depth, f"if {test} {{")
        if order == 0 and change:
            # The change of one turn comes before the use of the next one.
            self.wrapped(depth + 1, ["for _ in 0..2 {", *uses, *change, "};"])
        else:
            if change:
                self.wrapped(depth + 1, change)
            self.wrapped(depth + 1, uses)
        self.write(depth, "};")

    def tested_index(self, depth: int) -> None:
        name, index = self.fresh("w"), self.fresh("i")
        count = self.one_of(0, 1, 2, 3)
        items = "[" + ", ".join(str(it) for it in range(1, count + 1)) + "]"
        self.write(depth, f"let mut {name} = {self.one_of('v', 'v', items if count else 'v')};")
        test = self.one_of(
            f"0 <= {index} && {index} < {name}.len()",
            f"0 <= {index} && {index} <= {name}.len()",
            f"-1 <= {index} && {index} < {name}.len()",
            f"{index} >= 0 && {name}.len() > {index} && {index} != 1",
        )
        at = self.one_of("a", "b", "b - 1", f"{name}.len() - 1", f"{name}.len()", "a % 4", "a & 3")
        if at == "b - 1":
            at = "if b > 0 { b - 1 } else { 0 }"
        self.write(depth, f"let mut {index} = {at};")
        changes = [
            f"{name} = vec.pop({name});", f"shrink(&mut {name});", f"{name} = v;",
            f"{name} = [1];", f"{index} = 1;", f"change(&mut {index}, 2);",
            f"{name} = vec.push({name}, 1);", f"{index} = {name}.len();",
        ]  # fmt: skip
        use = self.one_of(
            f"let {self.fresh('x')} = {name}[{index}];",
            f"{name}[{index}] = 4;",
            f"{name}[{index}] = {name}[{index}];",
            f"let {self.fresh('x')} = {name}[{index}..].len();",
            f"let {self.fresh('x')} = {name}[0..={index}].len();",
        )
        self.guarded(depth, test, changes, [use])

    def tested_divisor(self, depth: int) -> None:
        name = self.fresh("w")
        self.write(depth, f"let mut {name} = {self.one_of('a', 'b', 'a % 3', 'a & 1', -1)};")
        test = self.one_of(
            f"{name} != 0", f"{name} > 0", f"{name} >= 0", f"{name} > -1", f"{name} != 1",
            f"{name} != 0 && {name} != -1", f"{name} < 0", f"{name} != -1",
        )  # fmt: skip
        changes = [f"{name} = b;", f"change(&mut {name}, 0);", f"{name} = -1;"]
        value, op = self.one_of("a", "a", "b", 7), self.one_of("/", "%")
        use = f"let {self.fresh('x')} = {value} {op} {name};"
        self.guarded(depth, test, changes, [use])

    def tested_amount(self, depth: int) -> None:
        name = self.fresh("w")
        start = self.one_of("a", "b", 64, 63, "a & 63", "a & 64", "a % 64", "a % 65")
        self.write(depth, f"let mut {name} = {start};")
        test = self.one_of(
            f"0 <= {name} && {name} < 64",
            f"0 <= {name} && {name} <= {self.near(63)}",
            f"{self.near(0)} <= {name} && {name} <= 63",
        )
        changes = [f"{name} = b;", f"change(&mut {name}, 64);", f"{name} = 64;"]
        op = self.one_of("<<", ">>", ">>>")
        self.guarded(depth, test, changes, [f"let {self.fresh('x')} = 5 {op} {name};"])

    def tested_result(self, depth: int) -> None:
        """What the compiler knows about a result, against a divisor that is 0 when that
        is wrong by 1."""
        name = self.fresh("w")
        op = self.one_of("/", "/", "%", "%", ">>", "&")
        other = self.one_of("b", "b", "1", "2", "7", "64")
        test = self.one_of("a >= 0 && b > 0", "a > 0 && b > 0", "a > 0 && b > 1", "b > 0", "a > 0")
        if op == ">>":
            other = self.one_of("1", "2", "62")
        body = [f"let {name} = a {op} {other};"]
        off = self.one_of(0, 0, 0, 1, -1)
        base = self.one_of("a", other, "0", "1")
        divisor = f"{base}.wrapping_sub({name}).wrapping_add({off})"
        difference = f"{base} - {name}"
        kind = self.choice.randrange(3)
        if kind == 0:
            body.append(f"let {self.fresh('x')} = 100 / {divisor};")
        elif kind == 1:
            body.append(f"let {self.fresh('x')} = {difference};")
            body.append(f"let {self.fresh('x')} = 100 / ({difference});")
        else:
            body.append(f"let {self.fresh('x')} = below({name}, {base});")
        if op in "/%" and other == "b" and "b >" not in test:
            test = "a > 0 && b > 0"
        self.guarded(depth, test, ["let _ = small(a);"], ["if true {", *body, "};"])

    def tested_condition(self, depth: int) -> None:
        """The conditions of types and functions."""
        name = self.fresh("s")
        test = self.one_of("a <= b", "a < b", "a >= b", "a <= b && b < 100")
        self.write(depth, f"let mut {name} = Span {{ low: 0, high: 10 }};")
        changes = [
            f"{name}.widen(a);",
            f"{name} = Span {{ low: 5, high: 6 }};",
            f"{name}.high = 20;",
        ]
        use = self.one_of(
            [f"{name} = Span {{ low: a, high: b }};"],
            [f"{name}.high = a;"],
            [f"if a <= {name}.high {{", f"{name}.low = a;", "};"],
            [f"if {name}.low <= b {{", f"{name}.high = b;", "};"],
            [f"let {self.fresh('x')} = below(a, {name}.high);"],
            [f"let {self.fresh('x')} = half({name}.high - {name}.low);"],
            [f"let {self.fresh('x')} = Percent(b).0;"],
            ["if 0 <= a && a <= 100 {", f"let {self.fresh('x')} = 100 / (Percent(a).0 + 1);", "};"],
        )
        self.guarded(depth, test, changes, use)

    def tested_loop(self, depth: int) -> None:
        """An index that a turn of the loop can move in the wrong direction."""
        index, turns = self.fresh("w"), self.fresh("t")
        self.write(depth, f"let mut {index} = {self.one_of(0, 0, 1)};")
        self.write(depth, f"let mut {turns} = 0;")
        self.write(depth, f"while {index} < v.len() {{")
        self.write(depth + 1, f"{turns} = {turns} + 1;")
        self.write(depth + 1, f"if {turns} > 8 {{")
        self.write(depth + 2, "break;")
        self.write(depth + 1, "};")
        use = f"let {self.fresh('x')} = v[{index}];"
        step = f"{index} = {index} + 1;"
        move = self.one_of(step, f"{index} = {index} - 1;", f"{index} = -1;", f"{index} = b;")
        condition = self.one_of("a > b", f"{turns} == 2", f"v[{index}] > 2", "c > 3u8")
        leave = self.one_of("continue;", "continue;", "break;", "let _ = 0;")
        self.write(depth + 1, use)
        self.write(depth + 1, f"if {condition} {{")
        self.write(depth + 2, move)
        self.write(depth + 2, leave)
        self.write(depth + 1, "};")
        if self.odds(50):
            self.write(depth + 1, use)
        self.write(depth + 1, step)
        self.write(depth, "};")
        if self.odds(40):
            self.write(depth, f"let {self.fresh('x')} = 100 / ({index} + 1);")

    def tested(self) -> None:
        self.one_of(
            self.tested_number, self.tested_number, self.tested_number, self.tested_index,
            self.tested_index, self.tested_divisor, self.tested_divisor, self.tested_amount,
            self.tested_result, self.tested_result, self.tested_condition, self.tested_loop,
        )(1)  # fmt: skip

    def tested_all_lengths(self) -> None:
        self.tested_lengths(1)

    def function(self) -> str:
        if self.odds(60):
            for _ in range(self.one_of(1, 1, 2)):
                self.one_of(self.tested, self.tested_all_lengths, self.tested_limits)()
            clauses = ""
            result = "1"
            if self.odds(30):
                low = self.one_of(0, 1, 5)
                clauses = f" ensures result >= {low}"
                result = f"if a >= {low + self.one_of(0, 0, -1)} {{ a }} else {{ {low} }}"
                if self.odds(50):
                    self.write(1, f"if {self.one_of('a > b', 'b > 3', 'a > 0')} {{")
                    self.write(2, f"return {self.one_of('a', 'b', low)};")
                    self.write(1, "};")
            self.write(1, result)
            head = f"fn {self.name}(a: Int, b: Int, c: UInt8, v: Vec[Int]) -> Int{clauses} {{"
            return "\n".join([head, *self.lines, "}"]) + "\n"
        scope = Scope(ints=["a", "b"], vecs=["v"], bytes=["c"])
        clauses = ""
        for word in ("requires", "requires", "ensures"):
            if self.odds(22):
                inner = scope.inner()
                if word == "ensures":
                    inner.ints = ["result", "result", "a", "b"]
                clauses += f" {word} {self.comparison(inner)}"
        self.block(scope, 1, self.choice.randrange(3, 9))
        self.write(1, self.int(scope))
        head = f"fn {self.name}(a: Int, b: Int, c: UInt8, v: Vec[Int]) -> Int{clauses} {{"
        return "\n".join([head, *self.lines, "}"]) + "\n"


def program(seed: int, functions: int) -> str:
    """The program for this seed. It calls each function with many arguments and goes on
    after a panic."""
    choice = random.Random(seed)
    names: list[str] = []
    parts = [PRELUDE, lists.PRELUDE, limits.PRELUDE]
    for number in range(functions):
        name = f"f{number}"
        parts.append(Writer(choice, name, names[-3:]).function())
        names.append(name)
    calls = "".join(
        f"        {number} => {name}(a, b, c, v),\n" for number, name in enumerate(names)
    )
    parts.append(
        "fn run(n: Int, a: Int, b: Int, c: UInt8, v: Vec[Int]) -> Int effects { panic } {\n"
        f"    match n {{\n{calls}        _ => 0,\n    }}\n}}\n"
    )
    edges = ", ".join(EDGES)
    parts.append(
        "fn main() -> Int effects { io, panic } capabilities { io } {\n"
        f"    let edges = [{edges}];\n"
        "    let lists: Vec[Vec[Int]] = [[], [0], [5, -1, 9223372036854775807], "
        "[3, 2, 1, 0, 7, 9, 12]];\n"
        "    let bytes: Vec[UInt8] = [0u8, 1u8, 7u8, 200u8, 255u8];\n"
        "    let mut panics = 0;\n"
        "    let mut results = 0;\n"
        "    let mut all = 0;\n"
        f"    for n in 0..{functions} {{\n"
        "        for i in 0..edges.len() {\n"
        "            for j in 0..edges.len() {\n"
        "                let a = edges[i];\n"
        "                let b = edges[j];\n"
        "                let c = bytes[(i + j) % 5];\n"
        "                let v = lists[(i * 3 + j) % 4];\n"
        "                match panic.catch(|| run(n, a, b, c, v)) {\n"
        "                    Ok(value) => {\n"
        "                        results += 1;\n"
        "                        all = all.wrapping_mul(31).wrapping_add(value);\n"
        "                    },\n"
        "                    Err(info) => {\n"
        "                        panics += 1;\n"
        "                        let place = info.line * 1000 + info.column;\n"
        "                        let text = info.message.byte_length();\n"
        "                        all = all.wrapping_mul(31).wrapping_add(place * 1000 + text);\n"
        "                    },\n"
        "                };\n"
        "            };\n"
        "        };\n"
        "    };\n"
        '    println_str(f"{results} results, {panics} panics, {all}");\n'
        "    0\n"
        "}\n"
    )
    return "\n".join(parts)


if __name__ == "__main__":
    import sys

    print(program(int(sys.argv[1]), int(sys.argv[2])))
