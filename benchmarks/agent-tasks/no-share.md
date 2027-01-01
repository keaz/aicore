# Repair a function that must not copy

## Task

`add_line` runs very often, so it has the attribute `#[no_share]`, and the program
does not compile. Repair the function. The attribute stays, and the function still
does the same.

With the `main` of the start file, the program prints:

```text
2 lines, longest 6
```

## Start

```liyana
import std.io;
import std.string;
import std.vec;

struct Page { lines: Vec[String], longest: Int }

#[no_share]
fn add_line(page: Page, line: String) -> Page {
    let lines = vec.push(page.lines, line);
    let width = string.len(line);
    let longest = if width > page.longest { width } else { page.longest };
    Page { lines: lines, longest: longest }
}

// ---- The end of your code. The check puts other code below this line. ----

fn main() -> Int effects { io } capabilities { io } {
    let page = add_line(add_line(Page { lines: [], longest: 0 }, "one"), "second");
    println_str(f"{vec.vec_len(page.lines)} lines, longest {page.longest}");
    0
}
```

## Keep

```liyana
#[no_share]
fn add_line(page: Page, line: String) -> Page {
```

## Check

```liyana
import std.io;
import std.traits;
import std.vec;

fn main() -> Int effects { io } capabilities { io } {
    let mut page = Page { lines: [], longest: 0 };
    for i in 0..2000 { page = add_line(page, f"line {i}"); };
    let longer = add_line(page, "the last line is long");
    println_str(f"{vec.vec_len(page.lines)} {page.longest} {vec.vec_len(longer.lines)} {longer.longest}");
    println_str(add_line(Page { lines: ["a"], longest: 9 }, "b").lines.debug());
    0
}
```

## Output

```text
2000 9 2001 21
["a", "b"]
```

## Answer

```liyana
import std.io;
import std.string;
import std.vec;

struct Page { lines: Vec[String], longest: Int }

#[no_share]
fn add_line(page: Page, line: String) -> Page {
    let width = string.len(line);
    let longest = if width > page.longest { width } else { page.longest };
    Page { lines: vec.push(page.lines, line), longest: longest }
}
```

## Mistake

```liyana changed what must stay
import std.io;
import std.string;
import std.vec;

struct Page { lines: Vec[String], longest: Int }

fn add_line(page: Page, line: String) -> Page {
    let lines = vec.push(page.lines, line);
    let width = string.len(line);
    let longest = if width > page.longest { width } else { page.longest };
    Page { lines: lines, longest: longest }
}
```

```liyana E1372
import std.io;
import std.string;
import std.vec;

struct Page { lines: Vec[String], longest: Int }

#[no_share]
fn add_line(page: Page, line: String) -> Page {
    let lines = vec.push(page.lines, line);
    let width = string.len(line);
    let longest = if width > page.longest { width } else { page.longest };
    Page { lines: lines, longest: longest }
}
```
