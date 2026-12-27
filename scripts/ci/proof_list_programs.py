"""Lists, texts and options for the random programs of `proof-fuzz.py`.

Each part changes a list or a text, saves lengths and indexes on the way, and then asks for
something that is only right with the exact length: an index near the end, or a condition
that is never true. `100 / half(0)` stops the program, so a proof that no program gets there
is wrong when one does.
"""

from __future__ import annotations

PRELUDE = """\
struct Store {
    items: Vec[Int],
    at: Int,
}

impl Store {
    fn put(&mut self, n: Int) -> () {
        self.items = vec.push(self.items, n);
    }

    fn drop_last(&mut self) -> Int {
        let old = self.items.len();
        self.items = vec.pop(self.items);
        old
    }

    fn next(&mut self) -> Option[Int] {
        if self.at < 0 || self.at >= self.items.len() {
            return None;
        };
        let found = self.items[self.at];
        self.at = self.at + 1;
        Some(found)
    }

    fn count(self) -> Int {
        self.items.len()
    }
}

enum Part {
    Nothing,
    Items(Vec[Int], Int),
    Words(String),
}

fn middle(v: Vec[Int]) -> Int {
    let n = v.len();
    if n == 0 {
        return -1;
    };
    n / 2
}

fn clip(n: Int, v: Vec[Int]) -> Int {
    if n < 0 {
        return 0;
    };
    if n >= v.len() {
        return v.len();
    };
    n
}

fn cut(v: RefMut[Vec[Int]]) -> Int {
    let n = (*v).len();
    *v = vec.pop(*v);
    n
}

fn cut_if(v: RefMut[Vec[Int]], n: Int) -> Bool {
    if n > 3 {
        return false;
    };
    *v = vec.pop(*v);
    true
}

fn after(n: Int, v: Vec[Int]) -> Option[Int] {
    let found = vec.get(v, n)?;
    if found < 0 {
        return None;
    };
    Some(n + 1)
}

fn checked(n: Int, v: Vec[Int]) -> Result[Int, String] {
    if n < 0 || n > v.len() {
        return Err("no index");
    };
    Ok(n)
}

fn inside(v: Vec[Int], n: Int) -> Int requires 0 <= n && n < v.len() {
    v[n]
}

fn part(n: Int, v: Vec[Int]) -> Part {
    if n < 0 { Nothing() } else if n < 5 { Items(v, v.len()) } else { Words("a=b") }
}

fn word(n: Int) -> String {
    let words = [
        "", "=", "a=b", " x ", "\\u{e9}=\\u{fc}", "=,=", "a,b,c", "  ",
        bytes.byte_substring("a\\u{e9}", 0, 2), bytes.byte_substring("\\u{e9}b", 1, 3),
    ];
    words[(n & 65535) % 10]
}

"""


class Lists:
    """The parts of a `Writer` about lengths."""

    def near_end(self, sizes: list[str]) -> str:
        """A number that is a size in many programs, or next to one."""
        size = self.choice.choice(sizes)
        kind = self.choice.randrange(10)
        if kind < 3:
            return f"{size} - {self.one_of(1, 1, 2, 3)}"
        if kind < 5:
            return size
        if kind < 6:
            return f"{size} + 1"
        if kind < 7 and len(sizes) > 1:
            return f"{size} + {self.choice.choice(sizes)} - {self.one_of(0, 1, 2)}"
        if kind < 8:
            return f"{size} - {self.choice.choice(sizes)}"
        return str(self.one_of(0, 0, 1, 2))

    def test_of(self, sizes: list[str]) -> str:
        left, right = self.near_end(sizes), self.near_end(sizes)
        first = f"{left} {self.one_of('<', '<=', '>', '>=', '==', '==', '!=')} {right}"
        if self.odds(30):
            more = f"{self.choice.choice(sizes)} {self.one_of('>', '>=', '<')} {self.near_end(sizes)}"
            return f"{first} {self.one_of('&&', '&&', '||')} {more}"
        return first

    def ask(self, depth: int, sizes: list[str], lists: list[str], texts: list[str]) -> None:
        """Uses that are right for some lengths only."""
        for _ in range(self.one_of(1, 2, 2, 3)):
            uses = [f"let {self.fresh('x')} = 100 / half(0);"]
            if lists and self.odds(60):
                name = self.choice.choice(lists)
                index = self.near_end([*sizes, f"{name}.len()"])
                uses = [
                    self.one_of(
                        f"let {self.fresh('x')} = {name}[{index}];",
                        f"let {self.fresh('x')} = {name}[{index}];",
                        f"let {self.fresh('x')} = {name}[{index}..].len();",
                        f"let {self.fresh('x')} = {name}[{self.one_of(0, 1)}..{index}].len();",
                        f"let {self.fresh('x')} = inside({name}, {index});",
                    )
                ]
            elif texts and self.odds(70):
                name = self.choice.choice(texts)
                index = self.near_end([*sizes, f"{name}.len()"])
                uses = [
                    self.one_of(
                        f"let {self.fresh('x')} = bytes.from_string({name})[{index}];",
                        f"let {self.fresh('x')} = {name}[{index}];",
                    )
                ]
            if self.odds(75) or "half" in uses[0]:
                self.write(depth, f"if {self.test_of(sizes)} {{")
                self.write(depth + 1, uses[0])
                self.write(depth, "};")
            else:
                self.write(depth, uses[0])

    def ask_after_change(self, depth: int, old: str, name: str, use: str) -> None:
        """Compares the length of `name` with the length `old` before one change."""
        for _ in range(3):
            more = self.one_of("- 2", "- 1", "- 1", "+ 0", "+ 0", "+ 1", "+ 2")
            size = f"{name}.len()"
            if self.odds(50):
                test = self.one_of(f"{old} > 1", f"{old} > 2", f"{old} >= 1", f"{size} > 0")
                self.write(depth, f"if {test} {{")
                self.write(depth + 1, use.format(index=f"{old} {more}"))
            else:
                compared = self.one_of("==", "==", "<", ">")
                self.write(depth, f"if {size} {compared} {old} {more} {{")
                self.write(depth + 1, f"let {self.fresh('x')} = 100 / half(0);")
            self.write(depth, "};")

    def list_value(self, name: str) -> str:
        """A list that `name` or no other list makes."""
        i = self.one_of("a", "b", "0", "1", "2", f"{name}.len()", f"{name}.len() - 1", "-1")
        j = self.one_of("a", "b", "1", "2", "3", f"{name}.len()", f"{name}.len() - 1")
        return self.one_of(
            f"vec.push({name}, a)", f"vec.pop({name})", f"vec.insert({name}, {i}, 7)",
            f"vec.remove_at({name}, {i})", f"vec.slice({name}, {i}, {j})",
            f"vec.append({name}, v)", f"vec.append({name}, {name})", f"vec.reverse({name})",
            f"vec.clear({name})", f"vec.set({name}, {i}, 3)", f"vec.vec_of(b)",
            f"vec.reserve({name}, 4)", f"vec.shrink_to_fit({name})", "vec.new_vec()",
            f"{name}[{self.one_of(0, 1)}..]", f"{name}[..{j}]", "[a, b]", "[1, 2, 3, 4]",
            f"vec.take_at({name}, {i}).1", f"vec.swap_remove({name}, {i}).1",
            f"vec.filter_vec({name}, |n: Int| -> Bool {{ n > 1 }})", f"vec.range(0, 3)",
            f"vec.map_vec({name}, |n: Int| -> Int {{ n & 1 }})", f"{name}", "v",
            f"if a > b {{ {name} }} else {{ vec.push({name}, 1) }}",
            f"match vec.try_reserve({name}, 3) {{ Ok(more) => more, Err(_) => v }}",
        )  # fmt: skip

    def start_list(self, depth: int) -> tuple[str, str]:
        name, size = self.fresh("w"), self.fresh("n")
        start = self.one_of("v", "v", "v", "[1, 2, 3]", "vec.push(v, 2)")
        self.write(depth, f"let mut {name}: Vec[Int] = {start};")
        self.write(depth, f"let mut {size} = {name}.len();")
        return name, size

    def tested_length(self, depth: int) -> None:
        name, size = self.start_list(depth)
        if self.odds(40):
            other = self.fresh("w")
            self.write(depth, f"let {other}: Vec[Int] = {self.list_value(name)};")
            use = f"let {self.fresh('x')} = {other}[{{index}}];"
            return self.ask_after_change(depth, size, other, use)
        sizes, lists = [size], [name]
        for _ in range(self.one_of(1, 1, 2)):
            value = self.list_value(name)
            kind = self.choice.randrange(8)
            if kind < 3:
                other = self.fresh("w")
                self.write(depth, f"let mut {other}: Vec[Int] = {value};")
                lists.append(other)
                sizes.append(f"{other}.len()")
            elif kind < 5:
                self.wrapped(depth, [f"{name} = {value};"])
                sizes.append(f"{name}.len()")
            elif kind == 5:
                old = self.fresh("n")
                self.write(depth, f"let {old} = cut(&mut {name});")
                sizes += [old, f"{name}.len()"]
            elif kind == 6:
                text = self.one_of(
                    f"let _ = cut_if(&mut {name}, a);",
                    f"grow(&mut {name}, 1);",
                    f"if cut_if(&mut {name}, b) {{ {size} = {size} - 1; }};",
                )
                self.write(depth, text)
                sizes.append(f"{name}.len()")
            else:
                put = self.one_of(f"vec.pop({name})", f"vec.push({name}, 1)", "[1]")
                self.write(depth, "{")
                self.write(depth + 1, f"let place = &mut {name};")
                self.write(depth + 1, f"*place = {put};".replace(name, "*place"))
                self.write(depth, "};")
                sizes.append(f"{name}.len()")
        self.ask(depth, sizes, lists, [])

    def tested_option(self, depth: int) -> None:
        name, size = self.start_list(depth)
        i = self.one_of("a", "b", "0", "1", f"{name}.len() - 1", f"{name}.len()")
        found = self.fresh("i")
        value, is_index = self.one_of(
            (f"vec.get({name}, {i})", False),
            (f"vec.first({name})", False),
            (f"vec.last({name})", False),
            (f"vec.index_of({name}, {self.one_of('a', 'b', '1', '0', '5')})", True),
            (f"after({i}, {name})", True),
            (f"find({name}, {self.one_of('a', '1', '7')})", True),
            (f"if a > b {{ Some({name}.len()) }} else {{ None }}", True),
        )
        sizes = [size, f"{name}.len()"]
        inner = [*sizes, found] if is_index else sizes
        if self.odds(50):
            self.write(depth, f"if {self.test_of(sizes)} {{")
            self.write(depth + 1, f"{name} = {self.list_value(name)};")
            self.write(depth, "};")
        if is_index and self.odds(20):
            value = f"checked({i}, {name})"
        elif self.odds(30):
            saved = self.fresh("o")
            self.write(depth, f"let mut {saved} = {value};")
            if self.odds(40):
                self.write(depth, f"if a > 5 {{ {saved} = None; }};")
            value = saved
        no = "_" if value.startswith("checked") or self.odds(30) else "None"
        yes = "Ok" if value.startswith("checked") else "Some"
        self.write(depth, f"match {value} {{")
        self.write(depth + 1, f"{yes}({found}) => {{")
        if self.odds(25):
            self.write(depth + 2, f"{name} = {self.list_value(name)};")
        self.ask(depth + 2, inner, [name], [])
        self.write(depth + 1, "},")
        self.write(depth + 1, f"{no} => {{")
        self.ask(depth + 2, sizes, [name], [])
        self.write(depth + 1, "},")
        self.write(depth, "};")

    def tested_taken(self, depth: int) -> None:
        """A tuple of an option and the list without the element."""
        name, size = self.start_list(depth)
        i = self.one_of("a", "b", "0", "1", f"{name}.len() - 1", f"{name}.len()")
        taken, rest = self.fresh("o"), self.fresh("w")
        function = self.one_of("take_at", "swap_remove")
        self.write(depth, f"let ({taken}, {rest}) = vec.{function}({name}, {i});")
        sizes = [size, f"{rest}.len()"]
        self.write(depth, f"match {taken} {{")
        self.write(depth + 1, "Some(_) => {")
        self.ask(depth + 2, sizes, [name, rest], [])
        self.write(depth + 1, "},")
        self.write(depth + 1, "None => {")
        self.ask(depth + 2, sizes, [name, rest], [])
        self.write(depth + 1, "},")
        self.write(depth, "};")

    def tested_part(self, depth: int) -> None:
        """An own enum, and a struct with a list that its methods change."""
        if self.odds(50):
            items, count, text = self.fresh("w"), self.fresh("n"), self.fresh("t")
            self.write(depth, f"match part({self.one_of('a', 'b', 1, 9)}, v) {{")
            self.write(depth + 1, f"Items({items}, {count}) => {{")
            self.ask(depth + 2, [count, f"{items}.len()", "v.len()"], [items, "v"], [])
            self.write(depth + 1, "},")
            self.write(depth + 1, f"Words({text}) => {{")
            self.ask(depth + 2, [f"{text}.len()"], [], [text])
            self.write(depth + 1, "},")
            self.write(depth + 1, "_ => (),")
            self.write(depth, "};")
            return
        name, size = self.fresh("s"), self.fresh("n")
        at = self.one_of("0", "1", "a", "clip(a, v)", "middle(v)")
        self.write(depth, f"let mut {name} = Store {{ items: v, at: {at} }};")
        self.write(depth, f"let {size} = {name}.count();")
        sizes = [size, f"{name}.at", f"{name}.items.len()"]
        for _ in range(self.one_of(1, 2, 2)):
            old = self.fresh("n")
            text = self.one_of(
                f"{name}.put(a);",
                f"let {old} = {name}.drop_last();",
                f"let {old} = match {name}.next() {{ Some(_) => {name}.at, None => 0 }};",
                f"{name}.items = {self.list_value('v')};",
                f"grow(&mut {name}.items, 2);",
                f"let {old} = cut(&mut {name}.items);",
            )
            self.write(depth, text)
            if text.startswith("let"):
                sizes.append(old)
        self.ask(depth, sizes, [f"{name}.items"], [])

    def text_value(self, name: str) -> str:
        i = self.one_of("a", "b", "0", "1", f"{name}.len()", f"{name}.len() - 1", "-1", "2")
        j = self.one_of("a", "b", "1", "2", "3", f"{name}.len()", f"{name}.len() - 1", "0")
        return self.one_of(
            f"string.trim({name})", f"string.trim_start({name})", f"string.trim_end({name})",
            f"string.substring({name}, {i}, {j})", f"bytes.byte_substring({name}, {i}, {j})",
            f"{name} + {name}", f'{name} + "ab"', f'f"<{{{name}}}>"', f'f"{{{name}}}{{a}}"',
            f"string.to_upper({name})", f'string.replace({name}, "=", "")', '"a\\u{e9}b"',
            f"string.repeat({name}, 2)", 'f"a{b}"', '"x\\n"', 'f"\\{{a}\\}"',
            f'string.join(string.split({name}, "="), "")',
        )  # fmt: skip

    def tested_text(self, depth: int) -> None:
        name, size = self.fresh("t"), self.fresh("n")
        start = self.one_of("word(a)", "word(b)", "word(b)", '"a=\\u{e9}"')
        self.write(depth, f"let mut {name}: String = {start};")
        self.write(depth, f"let {size} = {name}.len();")
        if self.odds(30):
            other = self.fresh("t")
            self.write(depth, f"let {other}: String = {self.text_value(name)};")
            use = f"let {self.fresh('x')} = bytes.from_string({other})[{{index}}];"
            return self.ask_after_change(depth, size, other, use)
        sizes, texts = [size, f"{name}.len()"], [name]
        if self.odds(60):
            other = self.fresh("t")
            self.write(depth, f"let mut {other}: String = {self.text_value(name)};")
            sizes.append(f"{other}.len()")
            texts.append(other)
        elif self.odds(50):
            self.wrapped(depth, [f"{name} = {self.text_value(name)};"])
        elif self.odds(50):
            self.write(depth, f'{name} += {self.one_of(name, chr(34) + "ab" + chr(34))};')
        kind = self.choice.randrange(6)
        text = self.choice.choice(texts)
        if kind == 0:
            found = self.fresh("i")
            needle = self.one_of('"="', '"b"', '""', '"\\u{e9}"')
            value = self.one_of(
                f"string.index_of({text}, {needle})",
                f"string.last_index_of({text}, {needle})",
                f"bytes.find_byte(bytes.from_string({text}), 61u8)",
            )
            self.write(depth, f"match {value} {{")
            self.write(depth + 1, f"Some({found}) => {{")
            self.ask(depth + 2, [*sizes, found, found], [], texts)
            self.write(depth + 1, "},")
            self.write(depth + 1, "None => {")
            self.ask(depth + 2, sizes, [], texts)
            self.write(depth + 1, "},")
            self.write(depth, "};")
        elif kind == 1:
            parts = self.fresh("q")
            value = f'string.split({text}, {self.one_of(chr(34) + "=" + chr(34), chr(34) * 2)})'
            self.write(depth, f"let {parts} = {value};")
            self.ask(depth, [*sizes, f"{parts}.len()"], [], texts)
            self.write(depth, f"let {self.fresh('x')} = {parts}[{self.one_of(0, 0, 1)}].len();")
        elif kind == 2:
            parts = self.fresh("q")
            self.write(depth, f'match string.split_first({text}, "=") {{')
            self.write(depth + 1, f"Some({parts}) => {{")
            index = self.one_of(0, 1, 1, 2)
            self.write(depth + 2, f"let {self.fresh('x')} = {parts}[{index}].len();")
            self.ask(depth + 2, [*sizes, f"{parts}.len()"], [], texts)
            self.write(depth + 1, "},")
            self.write(depth + 1, "None => (),")
            self.write(depth, "};")
        elif kind == 3:
            values = self.fresh("q")
            self.write(depth, f"let {values} = bytes.to_byte_values(bytes.from_string({text}));")
            self.ask(depth, [*sizes, f"{values}.len()"], [], texts)
        elif kind == 4:
            index = self.one_of("a", "b", "0", "1")
            self.write(depth, f"match string.char_at({text}, {index}) {{")
            self.write(depth + 1, "Some(_) => {")
            self.write(depth + 2, f"let {self.fresh('x')} = {text}[{index}];")
            self.ask(depth + 2, sizes, [], texts)
            self.write(depth + 1, "},")
            self.write(depth + 1, "None => (),")
            self.write(depth, "};")
        else:
            self.ask(depth, sizes, [], texts)
            item, other = self.fresh("i"), self.choice.choice(texts)
            # Each byte of a cut character counts as one for `char_count` and `text[i]`.
            end, use = self.one_of(
                (f"{text}.len()", f"bytes.from_string({other})[{item}]"),
                (f"{text}.len()", f"{other}[{item}]"),
                (f"string.char_count({text})", f"{other}[{item}]"),
                (f"string.char_count({text})", f"char.chars({other})[{item}]"),
                (f"string.char_count({text})", f"bytes.from_string({other})[{item}]"),
                (f"char.chars({text}).len()", f"string.substring({other}, 0, {item} + 1)"),
            )
            self.write(depth, f"for {item} in 0..{end} {{")
            self.write(depth + 1, f"let {self.fresh('x')} = {use};")
            self.write(depth, "};")

    def tested_lengths(self, depth: int) -> None:
        self.one_of(
            self.tested_length, self.tested_length, self.tested_length, self.tested_option,
            self.tested_option, self.tested_taken, self.tested_part, self.tested_part,
            self.tested_text, self.tested_text, self.tested_text,
        )(depth)  # fmt: skip
