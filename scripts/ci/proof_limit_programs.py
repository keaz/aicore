"""Loops, results and structs with limits for the random programs of `proof-fuzz.py`.

Each part gets a number whose limits follow from a loop, a `Bool` result, a clause with a
`match`, an operator or an invariant. Then it asks for something that is only right with
exactly these limits. Many of them are wrong by 1, or a change in the loop ends them.
"""

from __future__ import annotations

PRELUDE = """\
struct Zone {
    low: Int,
    high: Int,
    tag: Int,
} invariant 0 <= low && low < high && high <= 8

impl Zone {
    fn grow(&mut self) -> () {
        self.high = if self.high < 8 { self.high + 1 } else { 8 };
    }

    fn move_low(&mut self, n: Int) -> () {
        self.low = if n >= 0 && n < self.high { n } else { 0 };
    }

    fn mark(&mut self, n: Int) -> () {
        self.tag = n;
    }
}

struct Zones {
    zone: Zone,
    other: Option[Zone],
}

fn zone_of(n: Int) -> Zone {
    let mut zone = Zone { low: 0, high: 1, tag: n };
    for i in 0..8 {
        if i < n {
            zone.grow();
            zone.move_low(i);
        };
    };
    zone
}

fn zones_of(n: Int) -> Vec[Zone] {
    [zone_of(n), zone_of(7), Zone { low: 7, high: 8, tag: 0 }]
}

fn width_of(zone: Zone) -> Int {
    100 / (zone.high - zone.low)
}

fn width_in(pair: Zones) -> Int {
    let second = match pair.other { Some(zone) => 100 / zone.high, None => 0 };
    second + 100 / (pair.zone.high - pair.zone.low)
}

fn within(n: Int, limit: Int) -> Bool ensures !result || (0 <= n && n < limit) {
    let mut found = false;
    for i in 0..(if limit < 9 { limit } else { 9 }) {
        if i == n {
            found = true;
        };
    };
    found
}

fn outside(n: Int, limit: Int) -> Bool ensures result || (0 <= n && n < limit) {
    n < 0 || n >= limit
}

fn place_in(v: Vec[Int], n: Int) -> Option[Int]
    ensures match result { Some(at) => 0 <= at && at < v.len(), None => true }
{
    for i in 0..v.len() {
        if v[i] == n {
            return Some(i);
        };
    };
    None
}

fn limit_of(n: Int) -> Result[Int, Int]
    ensures match result { Ok(it) => it >= 1 && it <= 8, Err(it) => it < 0 }
{
    if n < 0 { Err(n) } else if n == 0 || n > 8 { Ok(8) } else { Ok(n) }
}

"""


class Limits:
    """The parts of `Writer` about limits."""

    def rounds(self, depth: int, head: str, body: list[str]) -> None:
        """A loop with `body` that ends soon."""
        turns = self.fresh("t")
        self.write(depth, f"let mut {turns} = 0;")
        lines = [
            f"{head} {{",
            f"{turns} = {turns} + 1;",
            f"if {turns} > 12 {{",
            "break;",
            "};",
            *body,
            "};",
        ]
        self.lines_at(depth, lines)

    def lines_at(self, depth: int, lines: list[str]) -> None:
        for line in lines:
            depth -= line.startswith("}")
            self.write(depth, line)
            depth += line.endswith("{")

    def sometimes(self, change: str) -> list[str]:
        """`change` in one round, in many, or with a jump after it."""
        condition = self.one_of("a > b", "a > 2", "b == 1", "c > 3u8")
        jump = self.one_of([], [], [], ["continue;"], ["break;"])
        return self.one_of([change], [f"if {condition} {{", change, *jump, "};"])

    def asked(self, number: str, name: str) -> str:
        """Something that is wrong when `number` is no index of `name`, or is next to it."""
        off = self.one_of("", "", "", " + 1", " - 1")
        return self.one_of(
            f"let {self.fresh('x')} = {name}[{number}{off}];",
            f"let {self.fresh('x')} = 100 / ({name}.len() - {number}{off});",
            f"let {self.fresh('x')} = half({number}{off});",
        )

    def limited_names(self, depth: int) -> None:
        """Two or three names that move in each round."""
        low, high, items = self.fresh("w"), self.fresh("w"), self.fresh("v")
        self.write(depth, f"let mut {items} = {self.one_of('v', 'v', '[1, 2, 3]')};")
        self.write(depth, f"let mut {low} = {self.one_of(0, 0, 0, 1, 'a')};")
        end = self.one_of(f"{items}.len()", f"{items}.len()", f"{items}.len() - 1", "b")
        self.write(depth, f"let mut {high} = {end};")
        middle = self.fresh("x")
        step = self.one_of(1, 1, 1, 1, 2)
        moves = [
            f"{low} = {low} + {step};",
            f"{high} = {high} - {step};",
            f"{low} = {middle} + 1;",
            f"{high} = {middle};",
        ]
        body = [f"let {middle} = {self.one_of(f'{low} + ({high} - {low}) / 2', low, high)};"]
        parts = [
            [self.asked(self.one_of(low, middle, high), items)],
            [self.asked(self.one_of(low, middle, high), items)],
            [self.choice.choice(moves)],
            self.sometimes(self.choice.choice(moves)),
            [f"if {items}[{middle}] < a {{", moves[2], "} else {", moves[3], "};"],
        ]
        if self.odds(35):
            changes = [
                f"{items} = vec.pop({items});",
                f"{items} = vec.push({items}, a);",
                f"{items}[0] = 5;",
                f"{high} = b;",
                f"change(&mut {low}, a);",
            ]
            parts.append(self.sometimes(self.choice.choice(changes)))
        self.choice.shuffle(parts)
        body += [line for part in parts for line in part]
        head = self.one_of(f"while {low} < {high}", f"while {low} < {high}", f"while {low} <= {high}")
        self.rounds(depth, head, body)
        if self.odds(50):
            self.write(depth, self.asked(self.one_of(low, high), items))

    def limited_list(self, depth: int) -> None:
        """A list that gets longer together with a counter."""
        items, count = self.fresh("v"), self.fresh("w")
        self.write(depth, f"let mut {items}: Vec[Int] = {self.one_of('[]', '[]', '[7]')};")
        self.write(depth, f"let mut {count} = {self.one_of(0, 0, 1)};")
        push = self.one_of([f"{items} = vec.push({items}, a);"], [f"grow(&mut {items}, a);"])
        if self.odds(25):
            push = self.sometimes(push[0])
        step = [f"{count} = {count} + 1;"]
        if self.odds(20):
            step = self.sometimes(step[0])
        parts = [push, step, [self.asked(count, items)]]
        if self.odds(25):
            parts.append(self.sometimes(f"{items} = vec.pop({items});"))
        self.choice.shuffle(parts)
        body = [line for part in parts for line in part]
        self.rounds(depth, f"while {count} < {self.one_of(3, 5, 'v.len()')}", body)
        self.write(depth, self.asked(self.one_of(count, f"({count} - 1)"), items))

    def limited_field(self, depth: int) -> None:
        store = self.fresh("w")
        self.write(depth, f"let mut {store} = Store {{ items: v, at: {self.one_of(0, 0, 1)} }};")
        moves = [
            f"{store}.at = {store}.at + 1;",
            f"{store}.at = {store}.at + 1;",
            f"let _ = {store}.next();",
            f"{store}.at = a;",
            f"let _ = {store}.drop_last();",
            f"{store}.put(1);",
            f"{store}.items[0] = 3;",
            f"{store}.items = vec.pop({store}.items);",
        ]
        parts = [
            [self.asked(f"{store}.at", f"{store}.items")],
            [self.choice.choice(moves)],
            self.sometimes(self.choice.choice(moves)),
        ]
        self.choice.shuffle(parts)
        body = [line for part in parts for line in part]
        self.rounds(depth, f"while {store}.at < {store}.items.len()", body)

    def limited_ways(self, depth: int) -> None:
        """So many ways that they meet."""
        at = self.fresh("w")
        self.write(depth, f"let mut {at} = {self.one_of('v.len()', '0', 'v.len()')};")
        names = ["a", "b", "(a % 5)", "(b & 3)", "(a - 1)", "(c as Int)"]
        self.choice.shuffle(names)
        for name in names[: self.one_of(4, 5, 6)]:
            if name == "(a - 1)":
                name = "a.saturating_sub(1)"
            compared = self.one_of("<", "<", "<", "<", "<=")
            test = f"{name} >= 0 && {name} {compared} {at}"
            if self.odds(20):
                test = f"{name} >= 0 && {name} < v.len()"
            self.lines_at(depth, [f"if {test} {{", f"{at} = {name};", "};"])
        self.write(depth, f"if {at} {self.one_of('<', '<', '>')} v.len() {{")
        self.write(depth + 1, self.asked(at, "v"))
        self.write(depth, "};")
        self.lines_at(
            depth, [f"for {self.fresh('i')} in 0..{at} {{", self.asked(f"i{self.count}", "v"), "};"]
        )

    def limited_result(self, depth: int) -> None:
        """A `Bool`, an `Option` or a `Result` that says something about a number."""
        number = self.one_of("a", "b", "(a % 4)")
        kind = self.choice.randrange(4)
        if kind < 2:
            name = ["within", "outside"][kind]
            test = f"{name}({number}, v.len())"
            if self.odds(35):
                kept = self.fresh("x")
                self.write(depth, f"let {kept} = {test};")
                test = self.one_of(kept, kept, f"({kept} && b > 0)", f"({kept} || b > 0)")
            if self.odds(50):
                test = f"!{test}"
            lines = [f"if {test} {{", self.asked(number, "v"), "} else {", self.asked(number, "v"), "};"]
        elif kind == 2:
            at = self.fresh("i")
            lines = [
                f"match place_in(v, {number}) {{",
                f"Some({at}) => {{",
                self.asked(at, "v"),
                "},",
                "None => (),",
                "};",
            ]
        else:
            good, bad = self.fresh("i"), self.fresh("i")
            lines = [
                f"match limit_of({number}) {{",
                f"Ok({good}) => {{",
                f"let {self.fresh('x')} = 100 / {self.one_of(good, f'({good} - 9)', f'({good} - 8)')};",
                f"let {self.fresh('x')} = [1, 2, 3, 4, 5, 6, 7, 8][{good} - 1];",
                "},",
                f"Err({bad}) => {{",
                f"let {self.fresh('x')} = 100 / {self.one_of(bad, f'({bad} + 1)')};",
                "},",
                "};",
            ]
        self.lines_at(depth, lines)

    def limited_bits(self, depth: int) -> None:
        """An operator whose result is an index of a list with eight elements."""
        name = self.fresh("w")
        value = self.one_of(
            "(a & 7)", "(a % 8)", "((a & 3) | (b & 4))", "((a & 7) ^ (b & 7))", "(a >>> 61)",
            "(a >>> 60)", "((c as Int) / 32)", "((c as Int) >> 5)", "((a & 1) << 2)",
            "((a & 3) << 1)", "((a & 1) * (b & 7))", "((c as Int) * (c as Int) / 8129)",
            "(a / 1152921504606846976)", "((a & 7) | 8)", "(a | 7)", "((a & 2) * (b & 5))",
            "((a & 7) / ((b & 3) + 1))", "((a & 7) % ((b & 3) + 1))",
        )  # fmt: skip
        self.write(depth, f"let {name} = {value};")
        off = self.one_of("", "", "", " + 1", " - 1")
        use = self.one_of(
            f"let {self.fresh('x')} = [1, 2, 3, 4, 5, 6, 7, 8][{name}{off}];",
            f"let {self.fresh('x')} = 100 / ({self.one_of(7, 8, 6)} - {name});",
            f"let {self.fresh('x')} = half({name}{off});",
        )
        test = self.one_of("true", "a >= 0", "a < 0", "b >= 0 && a > 0")
        self.lines_at(depth, [f"if {test} {{", use, "};"])

    def limited_struct(self, depth: int) -> None:
        """A struct with an invariant that a loop changes."""
        name = self.fresh("s")
        self.write(depth, f"let mut {name} = Zone {{ low: 0, high: {self.one_of(1, 3, 8)}, tag: a }};")
        changes = [
            f"{name}.grow();",
            f"{name}.move_low(b);",
            f"{name}.mark(b);",
            f"{name}.tag = b;",
            f"{name}.low = a;",
            f"{name} = Zone {{ low: 1, high: 2, tag: 0 }};",
            f"{name} = zone_of(b);",
            f"{name} = {self.zone()};",
        ]
        uses = [
            f"let {self.fresh('x')} = 100 / ({name}.high - {name}.low);",
            f"let {self.fresh('x')} = 100 / ({name}.high - {name}.low - 1);",
            f"let {self.fresh('x')} = [1, 2, 3, 4, 5, 6, 7, 8][{name}.low];",
            f"let {self.fresh('x')} = [1, 2, 3, 4, 5, 6, 7, 8][{name}.high];",
            f"let {self.fresh('x')} = 100 / {name}.high;",
            f"let {self.fresh('x')} = 100 / ({name}.tag - 1);",
        ]
        body = [
            self.choice.choice(uses),
            *self.sometimes(self.choice.choice(changes)),
            self.choice.choice(uses),
            self.choice.choice(changes),
        ]
        if self.odds(70):
            self.rounds(depth, "while true", body)
        else:
            self.lines_at(depth, [line for line in body if line not in ("continue;", "break;")])
        self.write(depth, self.choice.choice(uses))

    def zone(self) -> str:
        """A struct that this function did not make."""
        return self.one_of("zone_of(a)", "zones_of(b)[1]", "zones_of(a)[2]", "Some(zone_of(b)).unwrap_or(zone_of(1))")

    def other_struct(self, depth: int) -> None:
        """A struct from other code: its invariant is true, and nothing more."""
        name, x = self.fresh("s"), self.fresh("x")
        self.write(depth, f"let {name} = {self.zone()};")
        uses = [
            f"let {x} = 100 / ({name}.high - {name}.low);",
            f"let {x} = 100 / ({name}.high - {name}.low - 1);",
            f"let {x} = [1, 2, 3, 4, 5, 6, 7, 8][{name}.low];",
            f"let {x} = [1, 2, 3, 4, 5, 6, 7, 8][{name}.high];",
            f"let {x} = [1, 2, 3, 4, 5, 6, 7, 8][{name}.high - 1];",
            f"let {x} = 100 / {name}.tag;",
            f"let {x} = width_of({name});",
            f"let {x} = width_in(Zones {{ zone: {name}, other: Some({self.zone()}) }});",
        ]
        self.choice.shuffle(uses)
        self.write(depth, uses[0])
        self.lines_at(depth, [f"if {name}.low {self.one_of('<', '==', '>=')} b {{", uses[1], "};"])

    def tested_limits(self) -> None:
        self.one_of(
            self.limited_names, self.limited_names, self.limited_list, self.limited_field,
            self.limited_ways, self.limited_result, self.limited_result, self.limited_bits,
            self.limited_bits, self.limited_struct, self.other_struct,
        )(1)  # fmt: skip
