//! What lldb or gdb shows of a program with `--debug-info`.
//!
//! These tests need a debugger, so they are ignored; `make debugger-check` runs them.

#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

mod support;

const MAIN: &str = r#"import std.box;
import std.io;
import std.string;
import std.vec;

struct Point { x: Int, tall: Bool, y: Int }
struct Plant { variant: Int, leaves: Int }
struct Part { ptr: Int, len: Int, cap: Int }
struct Wide { small: Int8, big: Int128, tail: Char }
struct Node { value: Int, next: Option[Box[Node]] }
enum Tree { Leaf, Fork(Int, Box[Tree]) }
struct Long { a: Int, b: Int, c: Int, d: Int, e: Int, f: Int, g: Int, h: Int, i: Int, text: String }
enum Shape { Circle(Int), Named(String), Corner(Point), Empty }
enum Reading { Offset(Wide), Id(UInt128), Amount(Int, Int128, UInt32) }

impl Point {
    fn sum(self: Point) -> Int {
        let total = self.x + self.y;
        total // method
    }
}

fn stop(n: Int) -> Int { n }

fn values(n: Int, name: String, p: Point, s: Shape) -> Int effects { io } capabilities { io } {
    let twice = n * 2; // before
    let _names = ["ab", "cde"];
    let _wide = Wide { small: 3, big: 5, tail: 'x' };
    let _offset = Reading::Offset(Wide { small: 7, big: -18446744073709551619i128, tail: 'z' });
    // This number occupies the place of the inactive Offset.tail. It is no Unicode scalar.
    let _amount = Reading::Amount(23, 18446744073709551617i128, 2619334656u32);
    let _ratio = 2.5;
    let _pair = (7, "seven");
    let _node = Node { value: 1, next: Some(box.new_box(Node { value: 2, next: None })) };
    let _none = Shape::Empty;
    let _tree = Tree::Fork(12, box.new_box(Tree::Leaf));
    let _leaf = Tree::Leaf;
    let _plant = Plant { variant: 4, leaves: 6 };
    let _part = Part { ptr: 8, len: 7, cap: 6 };
    let long = Long { a: n, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: 9, text: int_to_string(n) };
    println_str(long.text);
    println_int(stop(twice)); // values
    let n = "hidden";
    println_int(stop(1)); // shadow
    let mut sum = 0;
    for item in [10, 20] {
        sum = sum + stop(item); // loop
    };
    let add = |k: Int| -> Int {
        let more = k + twice;
        stop(more) // closure
    };
    println_int(add(5));
    match s {
        Circle(radius) => println_int(stop(radius)), // arm
        _ => println_str(n),
    };
    println_int(stop(3)); // after
    println_str(name);
    p.sum() + sum
}

async fn wait_for(n: Int) -> Int {
    let one = n + 1;
    let two = await more(one);
    stop(one + two) // async
}
async fn more(n: Int) -> Int { n * 2 }

async fn main() -> Int effects { io } capabilities { io } {
    println_int(values(21, "hallo", Point { x: 4, tall: true, y: 6 }, Shape::Circle(9)));
    println_int(await wait_for(3));
    0
}
"#;

fn has(program: &str) -> bool {
    let output = Command::new(program).arg("--version").output();
    output.is_ok_and(|output| output.status.success())
}

/// gdb is the debugger of Linux, and lldb the one of macOS.
fn uses_gdb() -> bool {
    cfg!(target_os = "linux") && has("gdb")
}

/// A program is one object, or many as a large one is. A debugger shows the same.
const PARTS: [&str; 2] = ["1", "32"];

/// What the debugger prints about the variables at each line with one of `marks`, in the
/// order in which the program comes there.
fn stops(options: &[&str], marks: &[&str], parts: &str) -> Vec<Stop> {
    stops_with(options, marks, parts, false)
}

/// The same, with the script that `liyana build` puts into the debug information.
fn stops_with(options: &[&str], marks: &[&str], parts: &str, has_script: bool) -> Vec<Stop> {
    // Not in `TMPDIR`: macOS asks the user before a program that lldb starts can read a
    // removable disk, and the program waits for the answer.
    let dir = tempfile::tempdir_in("/tmp").expect("tempdir");
    let main = dir.path().join("main.aic");
    fs::write(&main, MAIN).expect("write main");
    let output = Command::new(support::liyana())
        .args(["build", "main.aic", "--debug-info", "-o", "program"])
        .args(options)
        .env("LIYANA_BUILD_PARTS", parts)
        .current_dir(dir.path())
        .output()
        .expect("run aic");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");

    let line_of = |mark: &&str| {
        let end = format!("// {mark}");
        let line = MAIN.lines().position(|line| line.ends_with(&end));
        line.expect(mark) + 1
    };
    let lines: Vec<usize> = marks.iter().map(line_of).collect();
    let text = match uses_gdb() {
        true => gdb(dir.path(), &lines, has_script),
        false => lldb(dir.path(), &lines, has_script),
    };
    let parts = text.split("== stop ").skip(1);
    let stops = parts.map(|part| {
        let at = part.find("main.aic:").expect("a place") + "main.aic:".len();
        let digits = part[at..].split(|c: char| !c.is_ascii_digit()).next();
        Stop {
            line: digits.expect("a line").parse().expect("a number"),
            // Debuggers break long values into lines in their own ways.
            text: part.split_whitespace().collect::<Vec<_>>().join(" "),
        }
    });
    let stops: Vec<Stop> = stops.collect();
    for (mark, line) in marks.iter().zip(&lines) {
        let is_there = stops.iter().any(|stop| stop.line == *line);
        assert!(is_there, "no stop at {mark}: {text}");
    }
    stops
}

/// Runs `debugger` and gives what it prints. It ends after some minutes, because a
/// debugger can wait for a program forever.
fn run_in(dir: &Path, debugger: &str, args: &[&str]) -> String {
    let file = |name: &str| fs::File::create(dir.join(name)).expect("make a file");
    let mut child = Command::new(debugger)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(file("out"))
        .stderr(file("errors"))
        .spawn()
        .expect(debugger);
    let start = Instant::now();
    while child.try_wait().expect("wait").is_none() {
        if start.elapsed() > Duration::from_secs(240) {
            child.kill().expect("stop the debugger");
            child.wait().expect("wait");
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let read = |name: &str| {
        let bytes = fs::read(dir.join(name)).expect("read the output");
        String::from_utf8_lossy(&bytes).to_string()
    };
    let text = read("out");
    assert!(text.contains("== stop "), "{text}\n{}", read("errors"));
    text
}

/// How often a program can stop.
const STOPS: usize = 12;

/// After the last stop the commands fail, and that is all right.
fn lldb(dir: &Path, lines: &[usize], has_script: bool) -> String {
    let mut commands = String::from("settings set stop-line-count-before 0\n");
    commands += "settings set stop-line-count-after 0\n";
    for line in lines {
        commands += &format!("breakpoint set --file main.aic --line {line}\n");
    }
    commands += "run\n";
    for _ in 0..STOPS {
        // lldb prints the command too, so the command does not have the mark.
        commands += "script print('==', 'stop ')\nframe info\nframe variable\ncontinue\n";
    }
    fs::write(dir.join("commands"), commands).expect("write commands");
    // Before lldb opens the program.
    let setting = format!("settings set target.load-script-from-symbol-file {has_script}");
    let args = [
        "--no-lldbinit",
        "--batch",
        "-O",
        &setting,
        "-s",
        "commands",
        "program",
    ];
    until(&run_in(dir, "lldb", &args), "exited with status")
}

fn gdb(dir: &Path, lines: &[usize], has_script: bool) -> String {
    let mut commands = String::from("set pagination off\nset confirm off\nset width 0\n");
    commands += "set print frame-arguments none\nset disable-randomization off\n";
    for line in lines {
        commands += &format!("break main.aic:{line}\n");
    }
    commands += "run\n";
    for _ in 0..STOPS {
        commands += "echo == stop \\n\nframe\ninfo args\ninfo locals\ncontinue\n";
    }
    fs::write(dir.join("commands"), commands).expect("write commands");
    let folder = if has_script {
        dir
    } else {
        Path::new("/nowhere")
    };
    let setting = format!("set auto-load safe-path {}", folder.display());
    let args = [
        "-nx", "-q", "-batch", "-iex", &setting, "-x", "commands", "program",
    ];
    let text = until(&run_in(dir, "gdb", &args), "exited normally");
    // At each stop gdb shows the source line too, with its number and a tab.
    let is_source = |line: &&str| {
        let number = line.split_once('\t').map_or("", |parts| parts.0);
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    };
    let lines = text.lines().filter(|line| !is_source(line));
    lines.collect::<Vec<_>>().join("\n")
}

/// The text before the program ends.
fn until(text: &str, end: &str) -> String {
    text.split(end).next().expect("text").to_string()
}

struct Stop {
    line: usize,
    text: String,
}

impl Stop {
    /// The value of `name`, and all that follows it.
    #[track_caller]
    fn value(&self, name: &str) -> &str {
        let start = format!(" {name} = ");
        let found = self.text.split_once(&start);
        found
            .unwrap_or_else(|| panic!("no {name}: {}", self.text))
            .1
    }

    /// The value of `name` has these parts in this order.
    #[track_caller]
    fn check(&self, name: &str, parts: &[&str]) {
        let mut rest = self.value(name);
        for part in parts {
            let found = rest.split_once(part);
            rest = found
                .unwrap_or_else(|| panic!("{name} without {part}: {}", self.text))
                .1;
        }
    }

    #[track_caller]
    fn has_no(&self, name: &str) {
        let start = format!(" {name} = ");
        assert!(!self.text.contains(&start), "{name}: {}", self.text);
    }
}

#[test]
#[ignore = "needs lldb or gdb; `make debugger-check` runs it"]
fn a_debugger_shows_the_values_of_variables() {
    for parts in PARTS {
        let stops = stops(&[], &["values"], parts);
        let stop = &stops[0];
        assert!(stop.value("n").starts_with("21 "), "{}", stop.text);
        assert!(stop.value("twice").starts_with("42 "), "{}", stop.text);
        stop.check("name", &["ptr = ", "\"hallo\"", "len = 5", "cap = 5"]);
        stop.check("p", &["x = 4", "tall = true", "y = 6"]);
        stop.check("s", &["variant = Circle", "Circle = 9"]);
        stop.check("_none", &["variant = Empty"]);
        stop.check("_names", &["ptr = 0x", "len = 2", "cap = 2"]);
        stop.check("_wide", &["small = ", "big = 5", "tail = ", "'x"]);
        stop.check(
            "_offset",
            &[
                "variant = Offset",
                "Offset = ",
                "big = -18446744073709551619",
                "'z",
            ],
        );
        stop.check(
            "_amount",
            &[
                "variant = Amount",
                "_0 = 23",
                "_1 = 18446744073709551617",
                "_2 = 2619334656",
            ],
        );
        assert!(stop.value("_ratio").starts_with("2.5 "), "{}", stop.text);
        stop.check("_pair", &["_0 = 7", "_1 = ", "\"seven\""]);
        // The address of the box is the only thing that shows the variant.
        stop.check(
            "_node",
            &["value = 1", "next = ", "variant = ", "Some = ", "0x"],
        );
        stop.check(
            "_tree",
            &["variant = ", "Fork = ", "_0 = 12", "_1 = ", "0x"],
        );
        stop.check("_leaf", &["variant = Leaf"]);
    }
}

#[test]
#[ignore = "needs lldb or gdb; `make debugger-check` runs it"]
fn a_name_is_there_only_where_the_source_has_it() {
    for parts in PARTS {
        let marks = ["values", "shadow", "loop", "closure", "arm", "after"];
        let stops = stops(&[], &marks, parts);
        let [values, shadow, first, second, closure, arm, after] = &stops[..] else {
            let lines = stops.iter().map(|stop| stop.line).collect::<Vec<_>>();
            panic!("stops at {lines:?}");
        };
        for name in ["sum", "item", "add", "radius"] {
            values.has_no(name);
            shadow.has_no(name);
        }
        shadow.check("n", &["\"hidden\"", "len = 6"]);
        assert!(first.value("item").starts_with("10"), "{}", first.text);
        assert!(second.value("item").starts_with("20"), "{}", second.text);
        assert!(second.value("sum").starts_with("10"), "{}", second.text);
        for (name, value) in [("k", "5"), ("more", "47"), ("twice", "42")] {
            let found = closure.value(name);
            assert!(found.starts_with(value), "{name}: {}", closure.text);
        }
        arm.has_no("item");
        assert!(arm.value("radius").starts_with('9'), "{}", arm.text);
        after.has_no("radius");
        // The names that the compiler makes stay hidden.
        for stop in &stops {
            assert!(!stop.text.contains("aic_for"), "{}", stop.text);
            assert!(!stop.text.contains("__aic_for"), "{}", stop.text);
        }
    }
}

#[test]
#[ignore = "needs lldb or gdb; `make debugger-check` runs it"]
fn a_method_and_an_async_function_have_their_variables() {
    for parts in PARTS {
        let stops = stops(&[], &["method", "async"], parts);
        let [method, waiting] = &stops[..] else {
            panic!("{} stops", stops.len());
        };
        method.check("self", &["x = 4", "tall = true", "y = 6"]);
        assert!(method.value("total").starts_with("10"), "{}", method.text);
        for (name, value) in [("n", "3"), ("one", "4"), ("two", "8")] {
            let found = waiting.value(name);
            assert!(found.starts_with(value), "{name}: {}", waiting.text);
        }
    }
}

/// The script shows a text, the elements of a `Vec`, and only the variant that an enum has.
#[test]
#[ignore = "needs lldb or gdb; `make debugger-check` runs it"]
fn the_script_shows_values_as_the_source_has_them() {
    for parts in PARTS {
        if cfg!(target_os = "linux") && !uses_gdb() {
            // lldb finds the script only in a `.dSYM`.
            return;
        }
        let stops = stops_with(&[], &["values", "after"], parts, true);
        let [values, after] = &stops[..] else {
            panic!("{} stops", stops.len());
        };
        assert!(
            values.value("name").starts_with("\"hallo\""),
            "{}",
            values.text
        );
        values.check("_names", &["len = 2", "\"ab\"", "\"cde\""]);
        values.check("s", &["Circle", "Circle = 9"]);
        values.check("_offset", &["Offset", "big = -18446744073709551619", "'z"]);
        values.check(
            "_amount",
            &[
                "Amount",
                "_0 = 23",
                "_1 = 18446744073709551617",
                "_2 = 2619334656",
            ],
        );
        assert!(!values.text.contains("Named"), "{}", values.text);
        assert!(!values.text.contains("Corner"), "{}", values.text);
        assert!(
            values.value("_none").starts_with("Empty"),
            "{}",
            values.text
        );
        values.check("_pair", &["_0 = 7", "_1 = \"seven\""]);
        values.check("_node", &["value = 1", "next = Some", "0x"]);
        // Structs of the program with the names of members that the script looks for.
        values.check("_plant", &["variant = 4", "leaves = 6"]);
        values.check("_part", &["ptr = 8", "len = 7", "cap = 6"]);
        assert!(after.value("sum").starts_with("30"), "{}", after.text);
    }
}

/// The optimizer removes values. A debugger shows the right value, or says that there is
/// none.
#[test]
#[ignore = "needs lldb or gdb; `make debugger-check` runs it"]
fn an_optimized_program_shows_no_wrong_value() {
    // The numbers that each name can have.
    let numbers = [
        ("twice", &["42"][..]),
        ("_ratio", &["2.5"]),
        ("sum", &["0", "10", "30"]),
        ("item", &["10", "20"]),
        ("radius", &["9"]),
        ("k", &["5"]),
        ("more", &["47"]),
        ("total", &["10"]),
        ("one", &["4"]),
        ("two", &["8"]),
    ];
    let whole = [
        "name", "p", "s", "self", "_names", "_wide", "_pair", "_node", "_none", "long",
    ];
    let is_removed = |value: &str| {
        let words = ["optimized out", "not available", "unavailable"];
        let end = value.find('>').unwrap_or(0);
        value.starts_with('<') && words.iter().any(|it| value[..end].contains(it))
    };
    for level in ["1", "2", "3"] {
        let stops = stops(&["--opt-level", level], &["values", "after"], PARTS[0]);
        let mut shown = 0;
        for stop in &stops {
            for (name, allowed) in numbers {
                let Some((_, value)) = stop.text.split_once(&format!(" {name} = ")) else {
                    continue;
                };
                let first = value.split(' ').next().expect("a word");
                let is_right = allowed.contains(&first);
                shown += usize::from(is_right);
                assert!(is_right || is_removed(value), "-O{level}: {name} = {value}");
            }
            for name in whole {
                if let Some((_, value)) = stop.text.split_once(&format!(" {name} = ")) {
                    assert!(is_removed(value), "-O{level}: {name} = {value}");
                }
            }
            // A name that a later one hides has no value, because the later one can be gone.
            assert!(!stop.text.contains(" n = 21"), "-O{level}: {}", stop.text);
        }
        assert!(shown > 0, "-O{level} shows no value at all");
    }
}
