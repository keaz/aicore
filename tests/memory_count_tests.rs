//! `liyana run --count-memory` and `liyana build --count-memory` (#581): the exact numbers of
//! memory operations, and what the report says when it cannot have them.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use jsonschema::JSONSchema;
use serde_json::{json, Value};
use tempfile::{tempdir, TempDir};

mod support;

const SCHEMA: &str = "docs/agent-tooling/schemas/memory-counts.schema.json";

const MAIN: &str = "fn main() -> Int effects { concurrency, env, io, proc, time } \
    capabilities { concurrency, env, io, proc, time }";

/// The end of a run with its report, which fits the schema.
struct Counted {
    folder: TempDir,
    output: Output,
    report: Value,
}

impl Counted {
    fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.output.stdout).into_owned()
    }

    fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.output.stderr).into_owned()
    }

    /// `allocate.count` of the counts, for example.
    fn number(&self, name: &str) -> u64 {
        let (operation, field) = name.split_once('.').expect("operation.field");
        let number = &self.report["counts"][operation][field];
        number.as_u64().unwrap_or_else(|| panic!("no {name}"))
    }

    /// How many blocks the program got. The runtime also asks for memory for itself.
    fn blocks(&self) -> u64 {
        self.number("allocate.count") - self.number("bookkeeping.count")
    }

    /// Each block that the program got went back.
    fn is_balanced(&self) -> bool {
        self.blocks() + self.number("reallocate.count") == self.number("free.count")
    }
}

fn write_program(folder: &Path, body: &str) -> PathBuf {
    let file = folder.join("program.liy");
    let modules = "box char concurrent io map panic proc string time vec".split(' ');
    let imports = modules.map(|module| format!("import std.{module};\n"));
    let source = format!("module program;\n{}{body}\n", imports.collect::<String>());
    fs::write(&file, source.replace("fn main() -> Int", MAIN)).expect("write the program");
    file
}

fn read_report(path: &Path) -> Value {
    let report = fs::read_to_string(path).expect("read the report");
    let report: Value = serde_json::from_str(&report).expect("a report in JSON");
    let schema = fs::read_to_string(SCHEMA).expect("read the schema");
    let schema: Value = serde_json::from_str(&schema).expect("a schema in JSON");
    let schema = JSONSchema::compile(&schema).expect("a schema");
    let problems = schema
        .validate(&report)
        .err()
        .into_iter()
        .flatten()
        .map(|problem| problem.to_string())
        .collect::<Vec<_>>();
    assert!(problems.is_empty(), "{problems:#?}\n{report:#}");
    if report["counts"] != Value::Null && report["overflowed"] == json!([]) {
        check_sums(&report);
    }
    report
}

/// The numbers that are not 0, with names like `allocate.count`.
fn numbers(counts: &Value) -> BTreeMap<String, u64> {
    let mut numbers = BTreeMap::new();
    for (operation, fields) in counts.as_object().expect("counts") {
        for (field, number) in fields.as_object().expect("fields") {
            let number = number.as_u64().expect("a number");
            if number != 0 {
                numbers.insert(format!("{operation}.{field}"), number);
            }
        }
    }
    numbers
}

/// The places, with what belongs to none, have all of the counts.
fn check_sums(report: &Value) {
    let places = report["places"].as_array().expect("places");
    for part in ["counts", "counts_while_unwinding"] {
        let counts = places.iter().chain([&report["unattributed"]]);
        let mut sums = BTreeMap::new();
        for (name, number) in counts.flat_map(|place| numbers(&place[part])) {
            *sums.entry(name).or_default() += number;
        }
        assert_eq!(sums, numbers(&report[part]), "{part}\n{report:#}");
    }
    let all = growth_numbers(&report["vector_growth"]);
    let mut sums = BTreeMap::new();
    let growths = places.iter().chain([&report["unattributed"]]);
    for growth in growths.filter_map(|place| place.get("vector_growth")) {
        for (name, number) in growth_numbers(growth) {
            *sums.entry(name).or_default() += number;
        }
    }
    assert_eq!(sums, all, "{report:#}");
    // Each request has one outcome, and each transfer has one reason.
    let number = |name: &str| all.get(name).copied().unwrap_or_default();
    let group = |group: &str| {
        let of_group = |name: &str| name.split('.').next() == Some(group);
        let numbers = all.iter().filter(|(name, _)| of_group(name));
        numbers.map(|(_, number)| number).sum::<u64>()
    };
    let resized = number("resize.count");
    let moved = number("transfer.count");
    let new = number("first_buffer.count") + number("shared_copy.count");
    let ended = new + resized + moved + group("failed");
    assert_eq!(number("requests.count"), ended, "{report:#}");
    assert_eq!(group("transfer_reasons"), moved, "{report:#}");
    assert_eq!(group("allocator"), resized, "{report:#}");
    // The counts have the same work, so nobody has to add the two.
    let counts = |name: &str| {
        let parts = ["counts", "counts_while_unwinding"].map(|part| numbers(&report[part]));
        let of_part = |part: &BTreeMap<String, u64>| part.get(name).copied().unwrap_or_default();
        parts.iter().map(of_part).sum::<u64>()
    };
    assert!(counts("reallocate.count") >= resized + moved, "{report:#}");
    assert!(counts("allocate.count") >= new, "{report:#}");
    assert!(counts("copy.bytes") >= number("shared_copy.copied_bytes"));
}

/// The numbers of `vector_growth` that are not 0. The copy of the allocator is no number:
/// it is unknown as soon as a buffer has another address.
fn growth_numbers(growth: &Value) -> BTreeMap<String, u64> {
    let mut growth = growth.clone();
    if let Some(allocator) = growth.get_mut("allocator") {
        let allocator = allocator.as_object_mut().expect("fields");
        let copied = allocator.remove("copied_bytes").expect("copied_bytes");
        let expected = match allocator["new_address"] == 0 {
            true => json!(0),
            false => json!("unknown"),
        };
        assert_eq!(copied, expected);
    }
    numbers(&growth)
}

fn count_with(body: &str, options: &[&str], variables: &[(&str, &str)]) -> Counted {
    let folder = tempdir().expect("a folder");
    let program = write_program(folder.path(), body);
    let path = folder.path().join("counts.json");
    let output = Command::new(support::liyana())
        .args(["run", "--propagate-exit-code", "--count-memory"])
        .arg("--count-memory-output")
        .arg(&path)
        .args(options)
        .arg(&program)
        .env("RUST_BACKTRACE", "0")
        .envs(variables.iter().copied())
        .output()
        .expect("run aic");
    assert!(
        path.exists(),
        "no report: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report = read_report(&path);
    Counted {
        folder,
        output,
        report,
    }
}

/// The numbers that are not 0, without the memory of the runtime for itself. That is a
/// part of `allocate`.
fn shown(counts: &Value) -> String {
    let mut numbers = numbers(counts);
    for field in ["count", "bytes"] {
        let own = numbers.remove(&format!("bookkeeping.{field}"));
        let all = numbers.entry(format!("allocate.{field}")).or_default();
        let blocks = all.checked_sub(own.unwrap_or_default());
        *all = blocks.expect("`allocate` has the `bookkeeping`");
    }
    let shown = numbers.iter().filter(|(_, number)| **number != 0);
    let shown = shown.map(|(name, number)| format!("{name}={number}"));
    shown.collect::<Vec<_>>().join(" ")
}

/// Runs `body` with and without the optimizer. The program ends with 0 and has these
/// operations.
fn check(body: &str, expected: &str) {
    for options in [&[][..], &["--release"]] {
        let counted = count_with(body, options, &[]);
        assert_eq!(
            counted.output.status.code(),
            Some(0),
            "{}{}",
            counted.stdout(),
            counted.stderr()
        );
        assert_eq!(
            shown(&counted.report["counts"]),
            expected,
            "{options:?}\n{body}"
        );
        assert_eq!(shown(&counted.report["counts_while_unwinding"]), "");
        assert_eq!(counted.report["complete"], true);
        assert!(counted.is_balanced());
        assert_eq!(counted.stderr(), "");
    }
}

#[test]
fn byte_views_keep_the_source_without_allocating_a_slice() {
    // The source is made at run time and outlives the function through the view.
    let body = r#"
import std.bytes;
fn field(prefix: String) -> Result[ByteView, BytesError] {
    let data = bytes.from_string(prefix + "a\0bc");
    let section = bytes.byte_view(data, 1, 5)?;
    bytes.subview(section, 1, 3)
}
fn main() -> Int {
    let Ok(v) = field("x") else { return 1 };
    if bytes.view_len(v) != 2 || bytes.view_at(v, 0).unwrap_or(1u8) != 0u8
        || bytes.view_at(v, 1).unwrap_or(0u8) != 98u8 { return 2 };
    let Ok(empty) = bytes.subview(v, 2, 2) else { return 3 };
    if bytes.view_at(empty, 0).is_ok() || bytes.view_at(v, -1).is_ok()
        || bytes.view_at(v, 2).is_ok() || bytes.subview(v, 1, 0).is_ok()
        || bytes.subview(v, 0, 9223372036854775807).is_ok()
        || bytes.subview(v, -1, 0).is_ok() { return 4 };
    0
}
"#;
    for options in [&[][..], &["--release"]] {
        let run = count_with(body, options, &[]);
        assert!(
            run.output.status.success(),
            "{}{}",
            run.stdout(),
            run.stderr()
        );
        assert!(run.is_balanced());
        assert_eq!(run.blocks(), 1, "only the source allocates: {}", run.report);
    }
}

#[test]
fn borrowed_and_moved_values_count_no_reference() {
    check(
        "fn size(v: Vec[Int]) -> Int { v.len() }
         fn main() -> Int { let v = vec.vec_of(1); size(v) + size(v) - 2 }",
        "allocate.bytes=8 allocate.count=1 free.count=1 release.last=1 release.local=1",
    );
    check(
        "fn pass(v: Vec[Int]) -> Vec[Int] { v }
         fn main() -> Int { let v = vec.vec_of(1); pass(pass(v)).len() - 1 }",
        "allocate.bytes=8 allocate.count=1 free.count=1 release.last=1 release.local=1",
    );
}

#[test]
fn a_last_use_can_give_away_a_record_of_plain_closures() {
    let body = r#"
struct Step { add: Fn(Int) -> Int }
struct Plan { step: Step, end: Fn(Int) -> Int }
fn pass[T](x: T) -> T { x }
fn make(n: Int) -> Plan {
    Plan { step: Step { add: |i: Int| -> Int { i + n } }, end: |i: Int| -> Int { i * n } }
}
fn main() -> Int {
    let p = make(3);
    let q = pass(p);
    q.end(q.step.add(4)) - 21
}
"#;
    for options in [&[][..], &["--release"]] {
        let counted = count_with(body, options, &[]);
        assert_eq!(
            counted.output.status.code(),
            Some(0),
            "{}",
            counted.stderr()
        );
        assert!(counted.is_balanced());
        assert_eq!(counted.number("retain.local"), 0);
        assert_eq!(counted.number("release.last"), 2);
    }
    let reference = count_with(body, &["--count-every-copy"], &[]);
    assert_eq!(
        reference.output.status.code(),
        Some(0),
        "{}",
        reference.stderr()
    );
    assert!(reference.is_balanced());
    assert!(reference.number("retain.local") >= 4);
}

#[test]
fn a_function_value_borrows_what_its_result_cannot_hold() {
    let count = |call: &str, expected: &str| {
        let body = format!(
            "struct User {{ name: String, tags: Vec[Int] }}
             fn user(n: Int) -> User {{ User {{ name: \"name\", tags: [n] }} }}
             fn is_first(u: User) -> Bool {{ u.tags[0] == 1 }}
             fn keeps(u: User) -> Bool {{ let all = [u]; all[0].tags[0] == 1 }}
             fn count_in(users: Vec[User], f: Fn(User) -> Bool) -> Int {{
                 let mut n = 0;
                 for u in users {{ if f(u) {{ n += 1; }}; }};
                 n
             }}
             fn main() -> Int {{ let users = [user(1), user(2)]; {call} - 1 }}"
        );
        check(&body, expected);
    };
    let none = "allocate.bytes=112 allocate.count=3 check_unique.count=1 check_unique.unique=1 free.count=3 release.last=3 release.local=3 static_data.release=2";
    count("count_in(users, is_first)", none);
    count(
        "vec.count(users, |u: User| -> Bool { u.tags[0] == 1 })",
        none,
    );
    // The function that keeps its argument adds an owner itself.
    count("count_in(users, keeps)", "allocate.bytes=208 allocate.count=5 check_unique.count=1 check_unique.unique=1 free.count=5 release.last=5 release.local=7 retain.local=2 static_data.release=4 static_data.retain=2");
    // The result can hold the list, so each call gets the only owner and gives it back.
    check(
        "fn main() -> Int {
             let start: Vec[Int] = vec.new_vec_with_capacity(4);
             let add = |out: Vec[Int], x: Int| -> Vec[Int] { vec.push(out, x) };
             vec.fold_vec([1, 2, 3], start, add).len() - 3
         }",
        "allocate.bytes=56 allocate.count=2 check_unique.count=5 check_unique.unique=5 free.count=2 release.last=2 release.local=2",
    );
}

#[test]
fn a_name_for_a_number_in_a_value_does_not_keep_the_value() {
    // `n` is a copy of the number, so `next` gets the only owner of the list.
    check(
        "struct Bag { count: Int, items: Vec[Int] }
         fn change(bag: Bag) -> Bag {
             let n = bag.count;
             let mut next = bag;
             next.items[0] = n;
             next
         }
         fn main() -> Int { change(Bag { count: 0, items: [1] }).items[0] }",
        "allocate.bytes=8 allocate.count=1 check_unique.count=1 check_unique.unique=1 \
         free.count=1 release.last=1 release.local=1",
    );
}

#[test]
fn a_write_copies_a_shared_block_once() {
    let unique = "fn main() -> Int {
        let mut v = vec.new_vec_with_capacity(4);
        v = v.push(1).push(2);
        v = v.set(0, 5);
        v[0] - 5
    }";
    check(
        unique,
        "allocate.bytes=32 allocate.count=1 check_unique.count=3 check_unique.unique=3 \
         free.count=1 release.last=1 release.local=1",
    );
    // The first `set` finds `before` as the other owner. The next two find none. Two of the
    // six reads belong to it: one asks whether to copy, one whether the elements can move.
    let shared = "fn main() -> Int {
        let mut v = vec.new_vec_with_capacity(4);
        v = v.push(1).push(2);
        let before = v;
        v = v.set(0, 5);
        v = v.set(1, 6);
        v = v.set(0, 7);
        v[0] + before[0] - 8
    }";
    check(
        shared,
        "allocate.bytes=64 allocate.count=2 check_unique.count=6 check_unique.unique=4 \
         copy.bytes=16 copy.count=1 detach.count=1 free.count=2 release.last=2 release.local=3 \
         retain.local=1",
    );
    // The contents of a `Box` have a known size, so they are no `copy`.
    let boxed = "struct Cell { value: Int }
    fn main() -> Int {
        let mut cell = box.new_box(Cell { value: 1 });
        let before = cell;
        (*cell).value = 5;
        (*cell).value = 6;
        (*cell).value + (*before).value - 7
    }";
    check(
        boxed,
        "allocate.bytes=16 allocate.count=2 check_unique.count=2 check_unique.unique=1 \
         detach.count=1 free.count=2 release.last=2 release.local=3 retain.local=1",
    );
}

/// The local remembers the answer of the first question, until its list gets another owner.
#[test]
fn a_loop_that_writes_asks_once_for_an_owner() {
    let writes = "fn main() -> Int {
        let mut v = [0, 0, 0, 0];
        for i in 0..100 { v[i % 4] = v[i % 4] + 1; };
        v[0] - 25
    }";
    // Three questions belong to the list with four elements.
    check(
        writes,
        "allocate.bytes=32 allocate.count=1 check_unique.count=4 check_unique.unique=4 \
         free.count=1 release.last=1 release.local=1",
    );
    // Four more owners: each one costs a copy at the next write, with two questions as above.
    // The other four questions belong to `push`.
    let shares = "fn main() -> Int {
        let mut v = [0, 0, 0, 0];
        let mut kept = vec.new_vec_with_capacity(4);
        for i in 0..100 {
            if i % 25 == 24 { kept = vec.push(kept, v); };
            v[i % 4] = v[i % 4] + 1;
        };
        v[0] + kept[3][3] - 25 - 24
    }";
    check(
        shares,
        "allocate.bytes=256 allocate.count=6 check_unique.count=16 check_unique.unique=8 \
         copy.bytes=128 copy.count=4 detach.count=4 free.count=6 release.last=6 \
         release.local=10 retain.local=4",
    );
    // The build that counts every copy asks at each write.
    let counted = count_with(writes, &["--count-every-copy"], &[]);
    assert_eq!(counted.number("check_unique.count"), 103);
}

/// The question for the owner belongs to the first write, not to the start of the loop.
#[test]
fn a_loop_without_a_write_asks_nothing_and_copies_nothing() {
    for writes in [
        "",
        "let mut at = list.len; while at < 4 { list[at] = 0; at += 1; };",
        "for at in 0..4 { if kept[at] > 4 { list[at] = 0; }; };",
        "for at in 0..4 { for next in at..at { list[next] = 0; }; };",
    ] {
        let body = format!(
            "fn main() -> Int {{
                let kept = [1, 2, 3, 4];
                let mut list = kept;
                {writes}
                list[0] + kept[3] - 5
            }}"
        );
        check(
            &body,
            "allocate.bytes=32 allocate.count=1 check_unique.count=3 check_unique.unique=3 \
             free.count=1 release.last=1 release.local=2 retain.local=1",
        );
    }
}

/// A read of a map leaves the value where it is. The value gets one owner when the map comes
/// from an `Arc`, except in a function that cannot see this: only this thread has that map.
/// A value that the program keeps gets one too, also in a map of its own.
#[test]
fn a_read_of_a_map_makes_no_owner_without_need() {
    let own = "let m = table();";
    let shared = "let Ok(all) = try_arc_new(table()) else { return 1 };
        let Ok(m) = arc_get(all) else { return 1 };";
    for (turn, in_own, in_shared) in [
        ("n += m[i].list[0];", 0, 3),
        ("let it = m[i]; n += it.list[0];", 0, 3),
        ("let list = m[i].list; n += list[0];", 0, 3),
        (
            "let it = m[i]; if i == 1 { continue; }; n += it.list[0];",
            0,
            3,
        ),
        (
            "let it = if i > 1 { m[i] } else { m[0] }; n += it.list[0];",
            0,
            3,
        ),
        (
            "match map.get(m, i) { Some(it) => { n += it.list[0]; }, None => () };",
            0,
            3,
        ),
        (
            "let Some(it) = map.get(m, i) else { return 1 }; n += it.list[0];",
            0,
            3,
        ),
        // A generic function that lends the value to a closure.
        (
            "n += with(m, i, |it: Info| -> Int { it.list[0] }).unwrap_or(0);",
            0,
            0,
        ),
        // The value has another owner after the change. The first change of the map from the
        // `Arc` also gives each of the three values an owner in the copy of the entries.
        ("let it = m[i]; map.remove(m, i); n += it.list[0];", 3, 6),
        // The program keeps the whole value on each path that uses it.
        ("let it = m[i]; kept = vec.push(kept, it);", 3, 3),
        (
            "match map.get(m, i) { Some(it) => { kept = vec.push(kept, it); }, None => () };",
            3,
            3,
        ),
    ] {
        for (map, expected) in [(own, in_own), (shared, in_shared)] {
            let body = format!(
                "struct Info {{ name: String, list: Vec[Int] }}
                fn table() -> Map[Int, Info] {{
                    let m: Map[Int, Info] = map.new_map();
                    for i in 0..3 {{ map.insert(m, i, Info {{ name: \"n\", list: vec.vec_of(i) }}); }};
                    m
                }}
                fn with[R](m: Map[Int, Info], key: Int, look: Fn(Info) -> R) -> Option[R] {{
                    match map.get(m, key) {{ Some(it) => Some(look(it)), None => None }}
                }}
                fn main() -> Int {{
                    {map}
                    let mut n = 0;
                    let mut kept: Vec[Info] = [];
                    for i in 0..3 {{ {turn} }};
                    n * 0
                }}"
            );
            let counted = count_with(&body, &[], &[]);
            assert_eq!(
                counted.output.status.code(),
                Some(0),
                "{}",
                counted.stderr()
            );
            let made = counted.number("retain.local") + counted.number("retain.atomic");
            assert_eq!(made, expected, "{turn} {map}");
            assert!(counted.is_balanced(), "{turn} {map}");
        }
    }
}

#[test]
fn bytes_order_and_string_search_use_no_scratch_blocks() {
    let body = format!(
        r#"import std.bytes;
        fn main() -> Int {{
            let text = "{}";
            let needle = "{}ba";
            let order = bytes.compare_bytes(bytes.from_string(text), bytes.from_string(needle));
            if order == -1 && string.index_of(text, needle) == None()
                && string.last_index_of(text, needle) == None() {{
                0
            }} else {{
                1
            }}
        }}"#,
        "a".repeat(2048),
        "a".repeat(126)
    );
    let run = count_with(&body, &["--release", "--count-every-copy"], &[]);
    assert_eq!(run.output.status.code(), Some(0), "{}", run.stderr());
    assert_eq!(run.blocks(), 0);
    assert_eq!(run.number("copy.bytes"), 0);
    // Access to a literal need not retain its storage once for each byte.
    assert!(run.number("static_data.retain") <= 16);
}

#[test]
fn texts_and_growing_vectors_count_their_bytes() {
    // The two literals are static data. A text with one owner would grow in place, so `+`
    // asks for that.
    check(
        "fn main() -> Int { let mut t = \"ab\"; t = t + \"cde\"; t.len() - 5 }",
        "allocate.bytes=6 allocate.count=1 check_unique.count=1 copy.bytes=5 copy.count=2 \
         free.count=1 release.last=1 release.local=1 static_data.release=1",
    );
    // Each part and each separator is a copy, also a short one.
    check(
        "fn main() -> Int {
            string.join([\"ab\", \"cde\", \"a text of 20 bytes..\"], \"-\").len() - 27
        }",
        "allocate.bytes=100 allocate.count=2 check_unique.count=2 check_unique.unique=2 \
         copy.bytes=27 copy.count=5 free.count=2 release.last=2 release.local=2 \
         static_data.release=3",
    );
    // From 1 element to 4 and to 8: the elements move, so nothing is copied. A `push`
    // that needs a larger block asks a second time whether they can.
    check(
        "fn main() -> Int {
            let mut v = vec.vec_of(0);
            for i in 1..5 { v = v.push(i); };
            v.len() - 5
        }",
        "allocate.bytes=8 allocate.count=1 check_unique.count=6 check_unique.unique=6 \
         free.count=3 reallocate.bytes=96 reallocate.count=2 release.last=1 release.local=1",
    );
    // The last two of these growths use `realloc`, and count as the others do.
    check(
        "fn main() -> Int {
            let mut v = vec.vec_of(0);
            for i in 1..5000 { v = v.push(i); };
            v.len() - 5000
        }",
        "allocate.bytes=8 allocate.count=1 check_unique.count=5011 check_unique.unique=5011 \
         free.count=13 reallocate.bytes=131040 reallocate.count=12 release.last=1 \
         release.local=1",
    );
}

/// One pattern, one input copy and one array of offsets per scan. Each result
/// owns its full text, a vector and the two group texts. Only the first group
/// participates. The input is static so making it adds no traffic.
#[test]
fn regex_find_all_sets_up_once_even_for_dense_matches() {
    let pattern = "([0-9]+)(a)?";
    for (text, matches) in [
        ("1 ".repeat(256), 256),
        (format!("1{}1 ", " ".repeat(509)), 2),
        (" ".repeat(512), 0),
    ] {
        let body = format!(
            r#"import std.regex;
            fn main() -> Int {{
                let re = Regex {{ pattern: "{pattern}", flags: 0 }};
                let Ok(items) = regex.find_all(re, "{text}") else {{ return 1 }};
                items.len - {matches}
            }}"#
        );
        let run = count_with(&body, &["--release"], &[]);
        assert_eq!(run.output.status.code(), Some(0), "{}", run.stderr());
        assert!(run.is_balanced());
        let setup = (pattern.len() + text.len()) as u64;
        assert_eq!(run.number("copy.bytes"), setup + 2 * matches);
        // The first push makes the result vector. Further growth is a resize.
        assert_eq!(run.blocks(), 3 + u64::from(matches > 0) + 4 * matches);
    }
}

/// What `vector_growth` says about `body`, without the part that depends on the allocator.
/// It is the same with and without the optimizer, and in a second run.
fn growth_of(body: &str) -> String {
    let [first, second, optimized] = [&[][..], &[], &["--release"]].map(|options| {
        let counted = count_with(body, options, &[]);
        let status = counted.output.status.code();
        assert_eq!(status, Some(0), "{}{body}", counted.stderr());
        assert!(counted.is_balanced());
        let mut growth = growth_numbers(&counted.report["vector_growth"]);
        growth.retain(|name, _| !name.starts_with("allocator."));
        let growth = growth
            .iter()
            .map(|(name, number)| format!("{name}={number}"));
        growth.collect::<Vec<_>>().join(" ")
    });
    assert_eq!(first, second, "{body}");
    assert_eq!(first, optimized, "{body}");
    first
}

#[test]
fn a_growing_vector_says_how_it_got_its_room() {
    // Room for 4, 8, and so on to 8192. The buffers with 2048 and 4096 numbers have 16 KB
    // and more, so the allocator gives them another size. The runtime moves the smaller ones.
    let growing = "fn main() -> Int {
        let mut v = vec.vec_of(0);
        for i in 1..5000 { v = v.push(i); };
        v.len() - 5000
    }";
    assert_eq!(
        growth_of(growing),
        "requests.bytes=131040 requests.capacity=16380 requests.count=12 resize.count=2 \
         transfer.copied_bytes=16360 transfer.count=10 transfer_reasons.small_buffer=10"
    );
    // With the room from the start there is no growth.
    let reserved = "fn main() -> Int {
        let mut v = vec.new_vec_with_capacity(5000);
        for i in 0..5000 { v = v.push(i); };
        v.len() - 5000
    }";
    assert_eq!(growth_of(reserved), "");
    // `reserve` asks once. The empty vector has no buffer that anything could move from.
    let asked = "fn main() -> Int {
        let start: Vec[Int] = vec.new_vec();
        let mut v = start.reserve(5000);
        for i in 0..5000 { v = v.push(i); };
        v.len() - 5000
    }";
    assert_eq!(
        growth_of(asked),
        "first_buffer.count=1 requests.bytes=65536 requests.capacity=8192 requests.count=1"
    );
    // `insert` and `append` need room too.
    let inserted = "fn main() -> Int {
        let v = [1, 2, 3, 4].insert(0, 0).append([5, 6, 7, 8]);
        v.len() - 9
    }";
    assert_eq!(
        growth_of(inserted),
        "requests.bytes=192 requests.capacity=24 requests.count=2 transfer.copied_bytes=72 \
         transfer.count=2 transfer_reasons.small_buffer=2"
    );
}

#[test]
fn a_shared_vector_that_grows_is_a_shared_copy() {
    // The size does not matter: `before` keeps the old buffer, so it cannot change.
    let full = "fn main() -> Int {
        let mut v = vec.new_vec_with_capacity(4096);
        for i in 0..4096 { v = v.push(i); };
        let before = v;
        v = v.push(1);
        v.len() - before.len() - 1
    }";
    assert_eq!(
        growth_of(full),
        "requests.bytes=65536 requests.capacity=8192 requests.count=1 \
         shared_copy.copied_bytes=32768 shared_copy.count=1"
    );
    // A write to an element changes no length, so it is a `detach` and no growth.
    let set = "fn main() -> Int {
        let mut v = [1, 2, 3];
        let before = v;
        v = v.set(0, 5);
        v[0] - before[0] - 4
    }";
    assert_eq!(growth_of(set), "");
}

#[test]
fn a_transfer_names_what_kept_the_allocator_from_a_new_size() {
    let transfer = |change: &str, reason: &str, copied: usize, capacity: usize| {
        let body = format!(
            "fn numbers(room: Int, len: Int) -> Vec[Int] {{
                 let mut v = vec.new_vec_with_capacity(room);
                 for i in 0..len {{ v = v.push(i); }};
                 v
             }}
             fn shorter() -> Vec[Int] {{
                 let v = numbers(4096, 4096);
                 let shorter = v.pop();
                 if v.len() == 4096 {{ shorter }} else {{ [] }}
             }}
             fn main() -> Int {{ {change} }}"
        );
        assert_eq!(
            growth_of(&body),
            format!(
                "requests.bytes={} requests.capacity={capacity} requests.count=1 \
                 transfer.copied_bytes={} transfer.count=1 transfer_reasons.{reason}=1",
                capacity * 8,
                copied * 8
            ),
            "{change}"
        );
    };
    transfer(
        "let v = numbers(2047, 2047).push(1); v.len() - 2048",
        "small_buffer",
        2047,
        4094,
    );
    // The first element is gone, but its slot is still there.
    transfer(
        "let v = numbers(4096, 4096).remove_at(0).push(1); v.len() - 4096",
        "skipped_elements",
        4095,
        8190,
    );
    // `v` still used the last element when `shorter` got the buffer too.
    transfer(
        "shorter().reserve(5000).len() - 4095",
        "elements_behind",
        4095,
        16384,
    );
    // Few elements in much room: the allocator would copy the room too.
    transfer(
        "let v = numbers(4096, 10).reserve(5000); v.len() - 10",
        "mostly_empty",
        10,
        8192,
    );
    // Several threads could use the texts, so their counts need atomic operations.
    let crossed =
        "fn filled() -> Vec[String] effects { concurrency } capabilities { concurrency } {
        let mut v = vec.new_vec_with_capacity(1024);
        for i in 0..1024 { v = v.push(f\"text {i}\"); };
        let Ok(shared) = try_arc_new(v) else { return []; };
        arc_get(shared).unwrap_or([])
    }
    fn main() -> Int { let v = filled().push(\"last\"); v.len() - 1025 }";
    // An element of such a list can hold the list itself, so a block that has it marks it.
    let in_block = "struct State { id: Int, past: Vec[State] }
    fn filled() -> Vec[State] {
        let mut v = vec.new_vec_with_capacity(1024);
        for i in 0..1024 { v = v.push(State { id: i, past: [] }); };
        let kept = box.new_box(State { id: 1, past: v });
        (*kept).past
    }
    fn main() -> Int { let v = filled().push(State { id: 1, past: [] }); v.len() - 1025 }";
    for (body, reason) in [(crossed, "crossed_threads"), (in_block, "was_in_block")] {
        let growth = growth_of(body);
        let end = format!(" transfer.count=1 transfer_reasons.{reason}=1");
        assert!(growth.starts_with("requests."), "{growth}");
        assert!(growth.ends_with(&end), "{growth}");
    }
}

#[test]
fn nested_and_sliced_vectors_grow_on_their_own() {
    // The outer vector has 5 elements of 24 bytes, each inner one goes from 1 to 4 numbers.
    let nested = "fn main() -> Int {
        let mut rows: Vec[Vec[Int]] = vec.new_vec_with_capacity(4);
        for i in 0..5 { rows = rows.push(vec.vec_of(i).push(i)); };
        rows.len() - 5
    }";
    assert_eq!(
        growth_of(nested),
        "requests.bytes=352 requests.capacity=28 requests.count=6 transfer.copied_bytes=136 \
         transfer.count=6 transfer_reasons.small_buffer=6"
    );
    // A slice has a buffer of its own with room for its elements only.
    let sliced = "fn main() -> Int {
        let v = [1, 2, 3, 4, 5, 6];
        let part = v.slice(1, 5).push(9);
        part.len() + v.len() - 11
    }";
    assert_eq!(
        growth_of(sliced),
        "requests.bytes=64 requests.capacity=8 requests.count=1 transfer.copied_bytes=32 \
         transfer.count=1 transfer_reasons.small_buffer=1"
    );
}

#[test]
fn a_refused_growth_is_a_failure_and_changes_nothing() {
    let refused = "fn room(v: Vec[Int], count: Int) -> Int {
        match vec.try_reserve(v, count) {
            Ok(more) => more.len(),
            Err(TooLarge) => 100,
            Err(OutOfMemory) => 200,
        }
    }
    fn main() -> Int {
        let empty: Vec[Int] = vec.new_vec();
        let v = [1, 2, 3];
        room(empty, 9223372036854775807) + room(v, 9223372036854775807) + room(v, 1)
            + v.len() - 206
    }";
    // The last request finds `v` in use, so its elements are copied.
    assert_eq!(
        growth_of(refused),
        "failed.too_large=2 requests.bytes=32 requests.capacity=4 requests.count=3 \
         shared_copy.copied_bytes=24 shared_copy.count=1"
    );
    // No process has so many addresses. The first buffer is small, the second one is large.
    let without_memory = "struct Four { a: Int, b: Int, c: Int, d: Int }
    struct Sixteen { a: Four, b: Four, c: Four, d: Four }
    struct Wide { a: Sixteen, b: Sixteen, c: Sixteen, d: Sixteen }
    fn wide(n: Int) -> Wide {
        let four = Four { a: n, b: n, c: n, d: n };
        let sixteen = Sixteen { a: four, b: four, c: four, d: four };
        Wide { a: sixteen, b: sixteen, c: sixteen, d: sixteen }
    }
    fn main() -> Int {
        let mut failed = 0;
        for room in [4, 64] {
            let mut v = vec.new_vec_with_capacity(room);
            for i in 0..room { v = v.push(wide(i)); };
            match vec.try_reserve(v, 1000000000000) {
                Err(OutOfMemory) => { failed += 1; },
                _ => (),
            };
        };
        failed - 2
    }";
    assert_eq!(
        growth_of(without_memory),
        "failed.no_memory=2 requests.count=2"
    );
}

/// A reversal needs an extra ownership check at every change of direction.
/// The first element of a plain view needs none until the buffer can shrink.
#[test]
fn alternating_deque_pops_do_not_reverse_the_remainder() {
    for n in [1024_u64, 2048, 4096] {
        let body = format!(
            "import std.deque;
            fn main() -> Int {{
                let mut d: Deque[Int] = deque.new_deque();
                for i in 0..{n} {{ d = deque.push_back(d, i); }};
                for j in 0..{n} {{
                    let (item, rest) = if j % 2 == 0 {{ deque.pop_front(d) }} else {{ deque.pop_back(d) }};
                    let expected = if j % 2 == 0 {{ j / 2 }} else {{ {n} - 1 - j / 2 }};
                    if item != Some(expected) {{ return 1; }};
                    d = rest;
                }};
                deque.deque_len(d)
            }}"
        );
        let counted = count_with(&body, &[], &[]);
        assert_eq!(
            counted.output.status.code(),
            Some(0),
            "{}",
            counted.stderr()
        );
        assert!(counted.is_balanced());
        assert!(
            counted.number("check_unique.count") < 3 * n,
            "{:#}",
            counted.report
        );
        assert_eq!(counted.number("copy.bytes"), 0);
    }
}

/// The 32nd push after the first removal can reuse all the slots before the view.
/// Each subsequent turn of 31 items costs one move of 31 numbers and no allocation.
#[test]
fn a_steady_deque_reuses_the_front_of_its_buffer() {
    let body = "import std.deque;
    fn main() -> Int {
        let mut d: Deque[Int] = deque.new_deque();
        for n in 0..32 { d = deque.push_back(d, n); };
        for i in 0..3101 {
            let (item, rest) = deque.pop_front(d);
            if item != Some(i) { return 1; };
            d = deque.push_back(rest, i + 32);
        };
        deque.deque_len(d) - 32
    }";
    for options in [&[][..], &["--release"]] {
        let counted = count_with(body, options, &[]);
        assert_eq!(
            counted.output.status.code(),
            Some(0),
            "{}",
            counted.stderr()
        );
        assert!(counted.is_balanced());
        // Room for 4, 8, 16, 32, then 62 after the first removal.
        let growth = &counted.report["vector_growth"];
        assert_eq!(growth["requests"]["count"], 5, "{growth:#}");
        assert_eq!(growth["requests"]["capacity"], 4 + 8 + 16 + 32 + 62);
        assert_eq!(counted.number("copy.bytes"), 100 * 31 * 8);
    }
}

/// One full turn past the largest packed offset. Keep more than a quarter of the
/// buffer so that it does not shrink before the offset runs out.
#[test]
fn a_deque_can_take_past_the_last_view_offset() {
    let body = "import std.deque;
    fn main() -> Int {
        let mut d: Deque[UInt8] = deque.new_deque();
        for i in 0..6291460 { d = deque.push_back(d, i.wrapping_to_u8()); };
        for i in 0..4194306 {
            let (item, rest) = deque.pop_front(d);
            if item != Some(i.wrapping_to_u8()) { return 1; };
            d = rest;
        };
        let (last, left) = deque.pop_back(d);
        if last != Some(3u8) { return 2; };
        deque.deque_len(left) - 2097153
    }";
    let counted = count_with(body, &["--release"], &[]);
    assert_eq!(
        counted.output.status.code(),
        Some(0),
        "{}",
        counted.stderr()
    );
    assert!(counted.is_balanced());
}

/// A longer drain could otherwise copy the remainder on each overflow of the view offset.
#[test]
fn a_large_deque_splits_once_for_alternating_ends() {
    let body = r#"
import std.deque;
fn drain(n: Int, from_front: Bool) -> Int {
    let mut d: Deque[UInt8] = deque.new_deque();
    for i in 0..n {
        d = if from_front { deque.push_front(d, i.wrapping_to_u8()) } else { deque.push_back(d, i.wrapping_to_u8()) };
    };
    for i in 0..n {
        let oldest = i % 2 == 0;
        let (item, rest) = if from_front != oldest { deque.pop_front(d) } else { deque.pop_back(d) };
        let expected = if oldest { i / 2 } else { n - 1 - i / 2 };
        if item != Some(expected.wrapping_to_u8()) { return 1; };
        if i == 0 && (rest.front.len == 0 || rest.back.len == 0) { return 2; };
        d = rest;
    };
    deque.deque_len(d)
}
fn main() -> Int { drain(8388608, false) + drain(8388609, true) }
"#;
    let counted = count_with(body, &["--release"], &[]);
    assert_eq!(
        counted.output.status.code(),
        Some(0),
        "{}",
        counted.stderr()
    );
    assert!(counted.is_balanced());
}

#[test]
fn a_growth_belongs_to_its_place() {
    let counted = count_with(
        "fn add(v: Vec[Int], n: Int) -> Vec[Int] { v.push(n) }
        fn main() -> Int {
            let v = add(add([1, 2, 3, 4], 5), 6);
            let w = v.append([7, 8, 9]);
            w.len() - 9
        }",
        &[],
        &[],
    );
    let places = counted.report["places"].as_array().expect("places");
    let growths = places.iter().filter(|at| at.get("vector_growth").is_some());
    let growths = growths.map(|at| {
        let number = |group: &str| at["vector_growth"][group]["count"].to_string();
        let function = at["place"]["function"].as_str().expect("a function");
        format!("{function} {} {}", number("requests"), number("transfer"))
    });
    assert_eq!(growths.collect::<Vec<_>>(), ["add 1 1", "main 1 1"]);
}

#[test]
fn the_example_shows_a_growth_of_each_kind() {
    let folder = tempdir().expect("a folder");
    let path = folder.path().join("counts.json");
    let output = Command::new(support::liyana())
        .args(["run", "--count-memory", "--count-memory-output"])
        .arg(&path)
        .arg("examples/core/vector_growth.liy")
        .output()
        .expect("run aic");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
    let report = read_report(&path);
    let places = report["places"].as_array().expect("places");
    let growths = places.iter().filter_map(|at| {
        let mut growth = growth_numbers(at.get("vector_growth")?);
        growth.retain(|name, _| !name.starts_with("allocator."));
        let growth = growth
            .iter()
            .map(|(name, number)| format!(" {name}={number}"));
        let function = at["place"]["function"].as_str().expect("a function");
        Some(format!("{function}:{}\n", growth.collect::<String>()))
    });
    assert_eq!(
        growths.collect::<String>(),
        "filled: first_buffer.count=1 requests.bytes=65504 requests.capacity=8188 \
         requests.count=11 resize.count=1 transfer.copied_bytes=16352 transfer.count=9 \
         transfer_reasons.small_buffer=9\n\
         and_one_more: requests.bytes=65536 requests.capacity=8192 requests.count=1 \
         shared_copy.copied_bytes=32768 shared_copy.count=1\n\
         next_turn: requests.bytes=47984 requests.capacity=5998 requests.count=1 \
         transfer.copied_bytes=23992 transfer.count=1 transfer_reasons.skipped_elements=1\n"
    );
}

#[test]
fn a_long_list_ends_with_one_release_for_each_cell() {
    let body = "enum List { Nil, Cons(Int, Box[List]) }
    fn main() -> Int {
        let mut list = Nil();
        for i in 0..1000 { list = Cons(i, box.new_box(list)); };
        match list { Cons(value, _) => value - 999, Nil => 1 }
    }";
    check(
        body,
        "allocate.bytes=16000 allocate.count=1000 free.count=1000 release.last=1000 \
         release.local=1000",
    );
    // More than 128 releases inside each other wait in a list of the runtime.
    let counted = count_with(body, &[], &[]);
    assert!(counted.number("bookkeeping.bytes") > 1000);
}

#[test]
fn threads_count_together_and_atomic_operations_apart() {
    // What a thread did is there after its end.
    let workers = count_with(
        "fn main() -> Int {
            let mut sum = 0;
            for _ in 0..4 {
                let task = concurrent.spawn(|| -> Int {
                    let mut v = vec.new_vec_with_capacity(8);
                    for k in 0..8 { v = v.push(k); };
                    v.len()
                });
                sum = sum + join_value(task).unwrap_or(0);
            };
            sum - 32
        }",
        &[],
        &[],
    );
    assert_eq!(workers.report["complete"], true, "{:#}", workers.report);
    assert_eq!(workers.number("check_unique.unique"), 32);
    assert_eq!(workers.number("release.owner"), 4, "one for each `Task`");
    assert!(workers.is_balanced());

    // An `Arc` marks its value for all threads, so its count needs atomic operations.
    let marked = "fn main() -> Int {
        let Ok(shared) = try_arc_new(vec.vec_of(1)) else { return 1; };
        let Ok(one) = arc_get(shared) else { return 1; };
        let two = one;
        one.len() + two.len() - 2
    }";
    check(
        marked,
        "allocate.bytes=8 allocate.count=1 cross_thread.marked=1 free.count=1 \
         release.atomic=3 release.last=1 release.owner=1 retain.atomic=2",
    );
    // A task gets a copy of a vector that this thread keeps.
    let sent = count_with(
        "fn main() -> Int {
            let v = vec.vec_of(1);
            let task = concurrent.spawn(|| -> Int { v.len() });
            let kept = v.len();
            join_value(task).unwrap_or(0) - kept
        }",
        &[],
        &[],
    );
    assert_eq!(sent.output.status.code(), Some(0), "{}", sent.stderr());
    assert!(sent.number("cross_thread.copied") > 0);
    assert_eq!(sent.number("copy.bytes"), 8);
    assert_eq!(sent.number("retain.atomic"), 0);
    // What the thread does outside of the closure belongs to the start of the task.
    assert_eq!(shown(&sent.report["unattributed"]["counts"]), "");
    assert!(sent.is_balanced());
}

/// The loop makes the list of the entries once. With a list for each entry, the time grew
/// with the square of the size.
#[test]
fn a_loop_over_a_map_or_a_set_makes_one_list() {
    let blocks = |size: usize, loops: &str| {
        let body = format!(
            "import std.deque;
            import std.iterator;
            import std.set;
            fn main() -> Int {{
                let mut ages: Map[Int, Int] = map.new_map();
                let mut ids: Set[Int] = set.new_set();
                let mut queue: Deque[Int] = deque.new_deque();
                for n in 0..{size} {{
                    ages = map.insert(ages, n, 1);
                    ids = set.add(ids, n);
                    queue = deque.push_back(queue, n);
                }}
                let mut turns = 0;
                {loops}
                if turns % {size} == 0 {{ 0 }} else {{ 1 }}
            }}"
        );
        let counted = count_with(&body, &[], &[]);
        let status = counted.output.status.code();
        assert_eq!(status, Some(0), "{}", counted.stderr());
        assert!(counted.is_balanced());
        counted.number("allocate.count")
    };
    for loops in [
        "for entry in ages { turns += entry.value; }",
        "for id in ids { turns += 1; }",
        "for item in queue { turns += 1; }",
        "turns = ages.iter().skip(0).collect().len();",
        "turns = ids.iter().skip(0).collect().len();",
    ] {
        let [small, large] = [10, 1000].map(|size| blocks(size, loops) - blocks(size, ""));
        assert_eq!(small, large, "{loops}");
        assert!(small <= 3, "{loops}: {small}");
    }
}

/// Run one binary for every size. The benchmark checks each item, its order,
/// the checksum and the number of entries left after the loop.
#[test]
fn one_snapshot_drains_maps_and_sets_with_linear_allocation() {
    let folder = tempdir().expect("a folder");
    let binary = folder
        .path()
        .join(format!("drains{}", std::env::consts::EXE_SUFFIX));
    let build = Command::new(support::liyana())
        .args([
            "build",
            "benchmarks/memory/candidates/drains.liy",
            "--release",
            "--count-memory",
            "-o",
        ])
        .arg(&binary)
        .output()
        .expect("build drains");
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = |kind: &str, method: &str, n: u64| {
        let case = format!("{kind}_{method}");
        let path = folder.path().join(format!("{case}-{n}.json"));
        let output = Command::new(&binary)
            .args([&case, &n.to_string()])
            .env("LIYANA_COUNT_MEMORY_OUTPUT", &path)
            .output()
            .expect("run drains");
        assert!(output.status.success(), "{case} {n}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            (n * (n + 1) / 2).to_string(),
            "{case} {n}"
        );
        let report = read_report(&path);
        assert_eq!(report["complete"], true);
        let count = |op: &str| report["counts"][op]["count"].as_u64().expect("count");
        assert_eq!(
            count("allocate") - count("bookkeeping") + count("reallocate"),
            count("free"),
            "{case} {n}"
        );
        report["counts"]["allocate"]["bytes"]
            .as_u64()
            .expect("bytes")
    };
    for kind in ["map", "set"] {
        let mut previous = None;
        for n in [0, 1, 500, 1000, 2000, 4000] {
            let [direct, ordinary, drain] =
                ["next", "iter", "drain"].map(|method| run(kind, method, n));
            if n >= 500 {
                assert!(
                    drain < direct && ordinary < direct,
                    "{kind} {n}: {direct}, {ordinary}, {drain}"
                );
                if let Some((prev_iter, prev_drain)) = previous {
                    // Doubling the number of items must cost less than another full snapshot per step.
                    assert!(
                        ordinary <= 3 * prev_iter && drain <= 3 * prev_drain,
                        "{kind} {n}: {ordinary}, {drain}"
                    );
                }
                previous = Some((ordinary, drain));
            }
        }
    }
}

#[test]
fn a_handle_counts_each_of_its_owners_once() {
    let counted = count_with(
        "fn keep[T](value: T) -> Int { let kept = vec.vec_of(value); kept.len() }
        fn keep_three[T](value: T) -> Int { keep(value) + keep(value) + keep(value) }
        fn main() -> Int {
            let ends: (Sender[Int], Receiver[Int]) = channel();
            keep_three(new_mutex(1)) + keep_three(new_rwlock(1)) +
                keep_three(atomic_int(1)) + keep_three(atomic_bool(true)) +
                keep_three(thread_local(|| -> Int { 1 })) +
                keep_three(concurrent.spawn(|| -> Int { 1 })) +
                keep_three(ends.0) + keep_three(ends.1) - 24
        }",
        &[],
        &[],
    );
    assert_eq!(
        counted.output.status.code(),
        Some(0),
        "{}",
        counted.stderr()
    );
    // Each of the 8 handles gets two more owners. A new handle has one without a `retain`.
    assert_eq!(counted.number("retain.owner"), 16);
    assert_eq!(counted.number("release.owner"), 24);
    assert!(counted.is_balanced());
}

#[test]
fn a_panic_has_counts_of_its_own() {
    let body = "fn main() -> Int {
        let v = vec.vec_of(1);
        let w = vec.vec_of(v);
        w[3].len()
    }";
    let panicked = count_with(body, &[], &[]);
    assert_eq!(panicked.output.status.code(), Some(1));
    assert_eq!(panicked.report["complete"], true);
    assert_eq!(
        shown(&panicked.report["counts"]),
        "allocate.bytes=32 allocate.count=2"
    );
    assert_eq!(
        shown(&panicked.report["counts_while_unwinding"]),
        "free.count=2 release.last=2 release.local=2"
    );

    // `catch` returns the text of the panic and the name of the file: they count, and they
    // belong to `catch`.
    let body = "fn main() -> Int {
        match panic.catch(|| -> Int { let v = vec.vec_of(1); v[3] }) { Ok(_) => 1, Err(_) => 0 }
    }";
    let caught = count_with(body, &[], &[]);
    assert_eq!(caught.output.status.code(), Some(0));
    assert_eq!(caught.blocks(), 3);
    assert_eq!(caught.number("free.count"), 2);
    let mut places = caught.report["places"].as_array().expect("places").iter();
    let catch = places.find(|at| at["place"]["module"] == "std.panic");
    let catch = catch.expect("a place in `std.panic`");
    assert_eq!(catch["place"]["file"], "std/panic.liy");
    assert_eq!(catch["counts"]["allocate"]["count"], 2);
    assert_eq!(
        shown(&caught.report["counts_while_unwinding"]),
        "free.count=1 release.last=1 release.local=1"
    );
}

#[test]
fn each_operation_has_its_place() {
    let body = r#"
struct Named { name: String }
trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
impl Drop[Named] {
    fn drop(self: Named) -> () effects { io } capabilities { io } {
        println_str("end " + self.name);
    }
}
fn last[T](values: Vec[T]) -> Option[T] {
    values.get(values.len() - 1)
}
fn build(n: Int, made: Vec[Int]) -> Vec[Int] {
    if n == 0 { made } else { build(n - 1, made.push(n)) }
}
fn main() -> Int {
    let base = build(3, vec.new_vec_with_capacity(3));
    let mut other = base;
    other = other.set(0, 4);
    other = other.set(1, 4);
    let named = Named { name: "a" + "b" };
    let caught = panic.catch(|| -> Int {
        let short = vec.vec_of(1);
        short[2]
    });
    let failed = match caught { Ok(_) => 1, Err(_) => 0 };
    let text = last(vec.vec_of(named.name + "c")).unwrap_or("");
    println_int(text.len() + base[0] + other[0]);
    failed
}"#;
    let expected = "\
6:9 Named::drop source: free.count=1 release.last=1 release.local=1 | \n\
6:21 Named::drop source: allocate.bytes=7 allocate.count=1 copy.bytes=6 copy.count=2 | \n\
11:1 last scope_end: retain.local=1 | \n\
13:44 build source: check_unique.count=3 check_unique.unique=3 | \n\
16:25 main source: allocate.bytes=24 allocate.count=1 | \n\
17:5 main source: retain.local=1 | \n\
18:13 main source: allocate.bytes=24 allocate.count=1 check_unique.count=2 copy.bytes=24 \
copy.count=1 detach.count=1 release.local=1 | \n\
19:13 main source: check_unique.count=1 check_unique.unique=1 | \n\
20:31 main source: allocate.bytes=3 allocate.count=1 copy.bytes=2 copy.count=2 | \n\
22:21 closure source: allocate.bytes=8 allocate.count=1 | \n\
23:9 closure source:  | free.count=1 release.last=1 release.local=1\n\
26:5 main source: free.count=1 release.last=1 release.local=2 | \n\
26:21 main source: allocate.bytes=24 allocate.count=1 | \n\
26:32 main source: allocate.bytes=4 allocate.count=1 copy.bytes=3 copy.count=2 | \n\
29:1 main scope_end: free.count=6 release.last=6 release.local=6 | \n";
    for options in [&[][..], &["--release"]] {
        let counted = count_with(body, options, &[]);
        assert_eq!(counted.stdout(), "10\nend ab\n", "{}", counted.stderr());
        let places = counted.report["places"].as_array().expect("places");
        let own = places
            .iter()
            .filter(|at| at["place"]["module"] == "program");
        let lines = own.map(|at| {
            let place = &at["place"];
            assert_eq!(place["file"], "program.liy");
            // The lines of the program, without those of the imports.
            let line = place["line"].as_u64().expect("a line") - 11;
            let function = place["function"].as_str().expect("a function");
            let origin = place["origin"].as_str().expect("an origin");
            let counts = shown(&at["counts"]);
            let unwinding = shown(&at["counts_while_unwinding"]);
            format!(
                "{line}:{} {function} {origin}: {counts} | {unwinding}\n",
                place["column"]
            )
        });
        assert_eq!(lines.collect::<String>(), expected, "{options:?}");
    }
}

/// The package `util` is in a folder with another name, as a package from git is.
#[test]
fn a_file_of_another_package_has_the_name_of_the_package() {
    let folder = tempdir().expect("a folder");
    let main = "module app.main;\nimport std.string;\nimport util.main;\n\n\
                fn main() -> Int { twice(\"a\").len() - 2 }\n";
    let files = [
        (
            "app/liyana.toml",
            "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n\n\
             [dependencies]\nutil = { path = \"../cache/files\" }\n",
        ),
        ("app/src/main.liy", main),
        (
            "cache/files/liyana.toml",
            "[package]\nname = \"util\"\nmain = \"src/main.liy\"\n",
        ),
        (
            "cache/files/src/main.liy",
            "module util.main;\nimport std.string;\n\n\
             pub fn twice(text: String) -> String { text + text }\n",
        ),
    ];
    for (path, text) in files {
        let path = folder.path().join(path);
        fs::create_dir_all(path.parent().expect("a parent")).expect("create a folder");
        fs::write(path, text).expect("write a file");
    }
    let path = folder.path().join("counts.json");
    let output = Command::new(support::liyana())
        .args(["run", "--propagate-exit-code", "--count-memory"])
        .arg("--count-memory-output")
        .args([&path, &folder.path().join("app")])
        .output()
        .expect("run aic");
    let texts = [&output.stdout, &output.stderr].map(|text| String::from_utf8_lossy(text));
    assert_eq!(output.status.code(), Some(0), "{texts:?}");
    let report = read_report(&path);
    let places = report["places"].as_array().expect("places");
    let files = places.iter().map(|at| at["place"]["file"].as_str());
    let files = files.collect::<std::collections::BTreeSet<_>>();
    assert!(files.contains(&Some("util/src/main.liy")), "{files:?}");
    let mut names = files.iter().map(|file| file.expect("a file"));
    assert!(names.all(|name| !name.starts_with('/')), "{files:?}");
}

#[test]
fn a_character_loop_reads_the_text_without_a_list() {
    for (body, expected) in [
        ("for _ in char.chars(text) { n += 1; }; n - 1024", 0),
        ("for _ in char.chars(text) { n += 1; break; }; n - 1", 0),
        (
            "let list = char.chars(text); for _ in list { n += 1; }; n - 1024",
            1,
        ),
    ] {
        let source = format!(
            r#"fn main() -> Int {{ let text = "{}"; let mut n = 0; {body} }}"#,
            "aé界🚀".repeat(256)
        );
        let run = count_with(&source, &["--release"], &[]);
        assert_eq!(run.output.status.code(), Some(0), "{}", run.stderr());
        assert_eq!(run.blocks(), expected, "{body}");
        assert!(run.is_balanced());
    }
}

/// A text of changed letters or of characters has a block of its own size, and is one
/// copy.
#[test]
fn a_text_from_characters_has_the_size_of_its_bytes() {
    let body = r#"
fn main() -> Int {
    let word = "Straße";
    let upper = word.to_upper();
    let lower = upper.to_lower();
    let same = char.from_chars(char.chars(word));
    if same == word && lower == "straße" && upper == "STRAßE" { 0 } else { 1 }
}"#;
    // Three texts of 7 bytes and an end, and 6 characters.
    let expected = "allocate.bytes=48 allocate.count=4 copy.bytes=21 copy.count=3 free.count=4 \
                    release.last=4 release.local=4";
    check(body, expected);
}

#[test]
fn a_report_says_when_it_is_not_complete() {
    let vector = "fn main() -> Int { let v = vec.vec_of(1).push(2); println_int(v.len()); 0 }";
    let problem = |counted: &Counted, reason: &str| {
        let path = counted.folder.path().join("counts.json");
        let path = path.display();
        assert_eq!(counted.report["complete"], false);
        assert_eq!(counted.report["incomplete_reasons"], json!([reason]));
        assert!(
            counted.stderr().ends_with(&format!(
                "liyana run: the memory counts in {path} are not complete: {reason}\n"
            )),
            "{}",
            counted.stderr()
        );
    };

    let large = count_with(vector, &[], &[("LIYANA_TEST_COUNT_OVERFLOW", "1")]);
    assert_eq!(large.stdout(), "2\n");
    problem(&large, "overflow");
    assert_eq!(large.number("allocate.bytes"), i64::MAX as u64);
    let names = large.report["overflowed"].to_string();
    assert!(names.contains("\"counts.allocate.bytes\""), "{names}");
    assert!(!names.contains("copy"), "{names}");

    let interrupted = count_with(
        "fn deep(n: Int) -> Int { 1 + deep(n + 1) }
         fn main() -> Int { deep(0) }",
        &[],
        &[],
    );
    problem(&interrupted, "interrupted");
    assert_eq!(interrupted.report["counts"], Value::Null);
    assert_eq!(interrupted.report["vector_growth"], Value::Null);

    let running = count_with(
        "fn main() -> Int { let _task = concurrent.spawn(|| -> Int { sleep_ms(100000); 1 }); 0 }",
        &[],
        &[],
    );
    problem(&running, "threads_running");

    // The program runs also when the report cannot be written.
    let folder = tempdir().expect("a folder");
    let program = write_program(folder.path(), vector);
    let output = Command::new(support::liyana())
        .args(["run", "--count-memory", "--count-memory-output"])
        .arg(folder.path().join("missing/counts.json"))
        .arg(&program)
        .output()
        .expect("run aic");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2\n", "{stderr}");
    assert!(output.status.success());
    assert!(
        stderr.contains("Liyana runtime: cannot write `"),
        "{stderr}"
    );
    assert!(
        stderr.contains("liyana run: there are no memory counts in "),
        "{stderr}"
    );
}

#[test]
fn a_built_program_writes_its_report_and_a_normal_one_has_no_counters() {
    let folder = tempdir().expect("a folder");
    // The programs that it starts do not get the name of the report.
    let body = r#"fn main() -> Int {
        let v = vec.vec_of(1);
        match run_program("/usr/bin/env", vec.new_vec()) {
            Ok(result) => if result.stdout.contains("LIYANA_COUNT_MEMORY_OUTPUT") {
                println_str("inherited");
            } else {
                println_str("removed");
            },
            Err(_) => println_str("not started"),
        };
        v.len() - 1
    }"#;
    let program = write_program(folder.path(), body);
    let build = |name: &str, options: &[&str]| {
        let output = Command::new(support::liyana())
            .args(["build", "--release", "--output"])
            .arg(folder.path().join(name))
            .args(options)
            .arg(&program)
            .output()
            .expect("run liyana build");
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{stdout}{stderr}");
        fs::read(folder.path().join(name)).expect("read the program")
    };
    let has = |program: &[u8], text: &str| {
        let text = text.as_bytes();
        program.windows(text.len()).any(|window| window == text)
    };
    let names = [
        "aicore_memory_counts",
        "aic_rt_count",
        "aic_rt_growth",
        "aic_count_build",
    ];
    let normal = build("normal", &[]);
    let counting = build("counting", &["--count-memory"]);
    for name in names {
        assert!(!has(&normal, name), "{name} is in a normal program");
        assert!(
            has(&counting, name),
            "{name} is not in a program that counts"
        );
    }

    let run = |variable: Option<&str>| {
        let mut command = Command::new(folder.path().join("counting"));
        command.current_dir(folder.path());
        if let Some(path) = variable {
            command.env("LIYANA_COUNT_MEMORY_OUTPUT", path);
        }
        let output = command.output().expect("run the program");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "removed\n");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    };
    run(None);
    run(Some("named.json"));
    let report = read_report(&folder.path().join("memory-counts.json"));
    assert_eq!(report, read_report(&folder.path().join("named.json")));
    assert_eq!(report["complete"], true);
    assert_eq!(report["build"]["opt_level"], "O2");
    assert_eq!(report["build"]["revision"], Value::Null);
    let text = report["build"].to_string();
    assert!(!text.contains("removed"), "{text}");
}

#[test]
fn counting_needs_a_program_with_its_runtime() {
    let folder = tempdir().expect("a folder");
    let program = write_program(folder.path(), "fn main() -> Int { 0 }");
    let refused = [
        (
            ["build", "--artifact", "obj"],
            "--count-memory needs the runtime",
        ),
        (
            ["build", "--target", "wasm32"],
            "is not supported for this target",
        ),
        (
            ["run", "--opt-level", "0"],
            "--count-memory is not supported with --profile",
        ),
    ];
    for (options, message) in refused {
        let mut command = Command::new(support::liyana());
        command.args(options).arg("--count-memory").arg(&program);
        if options[0] == "run" {
            command.arg("--profile");
        }
        let output = command.output().expect("run aic");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{options:?}: {stderr}");
        assert!(stderr.contains(message), "{options:?}: {stderr}");
    }
}

/// A lookup copies only the result. Updating a different field writes the
/// large string once, into the new object. Neither operation copies the input.
#[test]
fn json_plain_keys_and_values_are_borrowed_until_the_result_is_ready() {
    let body = r#"import std.json;
fn main() -> Int {
    let original = JsonValue { raw: "{\"a\":\"FILL\",\"b\":2,\"c\":3,\"x\":4}", kind: ObjectValue };
    let Ok(Some(previous)) = json.object_get(original, "x") else { return 1 };
    let Ok(changed) = json.object_set(original, "x", json.encode_int(42)) else { return 2 };
    if previous.raw != "4" || changed.raw != "{\"a\":\"FILL\",\"b\":2,\"c\":3,\"x\":42}" { return 3 };
    0
}
"#;
    let run = count_with(
        &body.replace("FILL", &"t".repeat(4096)),
        &["--release"],
        &[],
    );
    assert_eq!(run.output.status.code(), Some(0), "{}", run.stderr());
    assert!(run.is_balanced());
    // Two arrays of entries, the old number, the new number and the result.
    assert!(run.blocks() <= 5, "{:#}", run.report);
    assert!(run.number("copy.bytes") <= 4096 + 64, "{:#}", run.report);
}

/// Construct, overwrite, encode, count the keys and read every value by key.
/// A whole-object call inside either loop would exceed the per-field limits.
#[test]
fn json_dynamic_batches_keep_memory_traffic_linear() {
    let body = r#"import std.json;
fn main() -> Int {
    let mut fields: Map[String, JsonValue] = map.new_map();
    for i in 0..FIELDS {
        fields = map.insert(fields, f"field{i}", json.encode_int(i));
    };
    for i in 0..FIELDS {
        fields = map.insert(fields, f"field{i}", json.encode_int(FIELDS + i));
    };
    let Ok(doc) = json.encode(fields) else { return 1 };
    let Ok(names) = json.object_keys(doc) else { return 2 };
    if names.len != FIELDS { return 3 };
    let marker: Option[Map[String, JsonValue]] = None;
    let Ok(index) = json.decode_with(doc, marker) else { return 4 };
    for i in 0..FIELDS {
        let Some(value) = map.get(index, f"field{i}") else { return 5 };
        let Ok(number) = json.decode_int(value) else { return 6 };
        if number != FIELDS + i { return 7 };
    };
    0
}
"#;
    for fields in [100, 200, 400, 800] {
        let program = body.replace("FIELDS", &fields.to_string());
        let run = count_with(&program, &["--release"], &[]);
        assert_eq!(run.output.status.code(), Some(0), "{}", run.stderr());
        assert!(run.is_balanced());
        assert!(run.blocks() <= 10 * fields, "{:#}", run.report);
        assert!(run.number("copy.bytes") <= 96 * fields, "{:#}", run.report);
    }
}

/// An error of `std.json` has a path (#570). A text without an error must not pay for it:
/// 64 allocations and 28 larger blocks for each round are the numbers from before.
#[test]
fn json_without_an_error_makes_no_path() {
    let body = r#"import std.json;
enum Shape { Dot, Circle(Int), Label { text: String } }
struct Item { name: String, shapes: Vec[Shape], counts: Map[String, Int], pair: (Int, Float) }
struct Page { items: Vec[Item], next: Option[String] }

fn turn(text: String) -> Result[Int, JsonError] {
    let marker: Option[Page] = None();
    Ok(string.len(encode(decode_with(parse(text)?, marker)?)?.raw))
}

fn main() -> Int {
    let text = "{\"items\":[{\"name\":\"first\",\"shapes\":[{\"tag\":\"Dot\",\"value\":null},{\"tag\":\"Circle\",\"value\":3},{\"tag\":\"Label\",\"value\":{\"text\":\"x\"}}],\"counts\":{\"a\":1,\"b\":2},\"pair\":{\"0\":1,\"1\":2.5}}],\"next\":{\"tag\":\"Some\",\"value\":\"p\"}}";
    let mut total = 0;
    for _ in 0..ROUNDS { total = total + turn(text).unwrap_or(0); };
    println_int(total);
    0
}"#;
    let runs =
        [1, 11].map(|rounds| count_with(&body.replace("ROUNDS", &rounds.to_string()), &[], &[]));
    let [one, more] = &runs;
    assert_eq!([one.stdout(), more.stdout()], ["210\n", "2310\n"]);
    for (name, limit) in [("allocate.count", 64), ("reallocate.count", 28)] {
        let round = (more.number(name) - one.number(name)) / 10;
        assert!(round <= limit, "{name}: {round} for each round");
    }
    assert!(more.is_balanced(), "{:#}", more.report);
}

/// The place for the advice of the ownership report in the program below.
const PLACE: &str = "/*the place*/";

#[test]
fn the_advice_for_a_loop_that_fills_a_list_saves_every_growth() {
    // The sum also shows that the elements are the same.
    let plain = format!(
        "fn numbers(n: Int) -> Vec[Int] {{
    let mut all: Vec[Int] = [];
    {PLACE}
    for i in 0..n {{ all = vec.push(all, i * 3); }}
    all
}}
fn main() -> Int {{
    let all = numbers(4000000);
    let mut sum = 0;
    for x in all {{ sum += x; }}
    print_int(sum);
    print_int(all.len());
    0
}}"
    );
    let folder = tempdir().expect("a folder");
    let program = write_program(folder.path(), &plain);
    let report = Command::new(support::liyana())
        .args(["check", "--report-ownership", "--json", "--function"])
        .args(["numbers"])
        .arg(&program)
        .output()
        .expect("run aic");
    let report: Value = serde_json::from_slice(&report.stdout).expect("a report in JSON");
    let list = &report["programs"][0]["functions"][0]["lists"][0];
    assert_eq!(list["count"], "exact", "{report:#}");
    let advice = list["suggestion"].as_str().expect("a suggestion");
    let before = count_with(&plain, &[], &[]);
    let by_hand = plain.replace("= [];", "= vec.new_vec_with_capacity(n);");
    let by_hand = count_with(&by_hand, &[], &[]);
    let advised = count_with(&plain.replace(PLACE, advice), &[], &[]);
    let growths = |it: &Counted| (it.blocks(), it.number("reallocate.count"));
    // 4, 8, 16, ... 4,194,304 elements: a block for each size, or another size for one.
    let (blocks, resized) = growths(&before);
    assert_eq!(blocks + resized, 21);
    assert_eq!(growths(&advised), (1, 0));
    assert_eq!(growths(&by_hand), (1, 0));
    for other in [&by_hand, &advised] {
        assert_eq!(other.stdout(), before.stdout());
        assert_eq!(other.number("copy.bytes"), 0);
        assert!(other.is_balanced());
    }
    assert_eq!(before.stdout(), "23999994000000\n4000000\n");
}

/// #658: the text of a number or `Bool` in an f-string has no block of its own.
#[test]
fn a_number_in_an_f_string_asks_for_no_block() {
    let one_block = |bytes: usize, copied: usize, copies: usize| {
        format!(
            "allocate.bytes={bytes} allocate.count=1 copy.bytes={copied} copy.count={copies} \
             free.count=1 release.last=1 release.local=1"
        )
    };
    check(
        r#"fn main() -> Int { let n = 7; let t = f"n {n}"; t.len() - 3 }"#,
        &one_block(4, 1, 1),
    );
    check(
        r#"fn main() -> Int { let t = f"{1}{2u8}{3i128}{true}{1.5}{false}"; t.len() - 15 }"#,
        &one_block(16, 16, 7),
    );
    // The text that is there already grows as before.
    check(
        r#"fn main() -> Int {
             let mut t = "ab";
             for i in 0..4 { t = f"{t}{i}"; };
             t.len() - 6
         }"#,
        "allocate.bytes=20 allocate.count=2 check_unique.count=4 check_unique.unique=3 \
         copy.bytes=9 copy.count=6 free.count=2 release.last=2 release.local=2 \
         static_data.release=1",
    );
}

/// An f-string that is only one number has one block, the same as before #658.
#[test]
fn an_f_string_that_is_one_number_keeps_its_block() {
    check(
        r#"fn main() -> Int {
             let mut n = 0;
             for i in 0..10 { let t = f"{i}"; n += t.len(); };
             n - 10
         }"#,
        "allocate.bytes=20 allocate.count=10 copy.bytes=10 copy.count=10 free.count=10 \
         release.last=10 release.local=10",
    );
    check(
        r#"fn main() -> Int { let t = f"{true}"; let u = f"{1.5}"; t.len() + u.len() - 7 }"#,
        "allocate.bytes=9 allocate.count=2 copy.bytes=8 copy.count=3 free.count=2 \
         release.last=2 release.local=2",
    );
}

/// The text from a `display` method belongs to the f-string, also when it shows a number.
#[test]
fn the_text_of_a_type_of_the_program_keeps_its_block() {
    check(
        r#"import std.traits;
         struct Id { n: Int }
         impl Display[Id] { fn display(self: Id) -> String { f"id {self.n}" } }
         fn main() -> Int { let t = f"{Id { n: 1 }}{2}"; t.len() - 5 }"#,
        "allocate.bytes=21 allocate.count=2 check_unique.count=1 check_unique.unique=1 \
         copy.bytes=6 copy.count=3 free.count=2 release.last=2 release.local=2",
    );
}

#[test]
fn a_consuming_loop_asks_about_its_source_once() {
    let body = r#"
fn move_all(all: Vec[String]) -> Vec[String] {
    let mut out: Vec[String] = vec.new_vec_with_capacity(all.len());
    for item in all { out = vec.push(out, item); };
    out
}
fn main() -> Int {
    let mut all: Vec[String] = vec.new_vec_with_capacity(32);
    for i in 0..32 { all = vec.push(all, f"word {i}"); };
    let copy = move_all(all);
    if copy[31] == "word 31" { 0 } else { 1 }
}
"#;
    for options in [&[][..], &["--release"]] {
        let result = count_with(body, options, &[]);
        assert!(result.output.status.success(), "{}", result.stderr());
        assert!(result.is_balanced());
        // Two times 32 pushes. The source needs one check for the entire loop.
        assert_eq!(result.number("check_unique.count"), 65);
        assert_eq!(result.number("retain.local"), 0);
        assert_eq!(result.number("detach.count"), 0);

        // Keep another owner alive through the same call and read it after.
        let shared = body.replace("if copy[31]", "if all[0] == \"word 0\" && copy[31]");
        let result = count_with(&shared, options, &[]);
        assert!(result.output.status.success(), "{}", result.stderr());
        assert!(result.is_balanced());
        assert_eq!(result.number("check_unique.count"), 65);
        assert_eq!(result.number("check_unique.unique"), 64);
        assert_eq!(result.number("retain.local"), 33);
        assert_eq!(result.number("detach.count"), 0);
    }
    let reference = count_with(body, &["--count-every-copy"], &[]);
    assert!(reference.output.status.success(), "{}", reference.stderr());
    assert!(reference.is_balanced());
    assert!(reference.number("check_unique.count") > 65);
}

#[test]
fn known_size_pairs_request_one_buffer_and_ignore_the_longer_tail() {
    for (expr, len, cap) in [
        ("vec.zip(small, large)", 5, 8),
        ("vec.zip(large, small)", 5, 8),
        ("vec.enumerate(large)", 9, 16),
        ("vec.enumerate(empty)", 0, 0),
        ("vec.zip(empty, large)", 0, 0),
        ("vec.zip(large, empty)", 0, 0),
    ] {
        let source = format!(
            "fn main() -> Int {{
            let small = [1, 2, 3, 4, 5];
            let large = [1, 2, 3, 4, 5, 6, 7, 8, 9];
            let empty: Vec[Int] = [];
            let pairs = {expr};
            pairs.len - {len}
        }}"
        );
        let expected = if cap == 0 {
            String::new()
        } else {
            format!(
                "first_buffer.count=1 requests.bytes={} requests.capacity={cap} requests.count=1",
                cap * 16
            )
        };
        assert_eq!(growth_of(&source), expected, "{expr}");
    }
}

/// What `vec.sort` asks for beside the list of 8 bytes for each element (#707).
#[test]
fn a_sort_asks_for_half_of_a_list_and_copies_only_a_list_in_use() {
    let sorted = |n: usize, key: &str, use_after: &str| {
        let body = format!(
            "fn main() -> Int {{
                let mut list: Vec[Int] = vec.new_vec_with_capacity({n});
                for i in 0..{n} {{ list = list.push({key}); }};
                let sorted = vec.sort(list, |a: Int, b: Int| -> Bool {{ a < b }});
                sorted[1] - sorted[0] - 1{use_after}
            }}"
        );
        let counted = count_with(&body, &[], &[]);
        assert_eq!(counted.output.status.code(), Some(0), "{body}");
        assert!(counted.is_balanced(), "{body}");
        let bytes = counted.number("allocate.bytes") - counted.number("bookkeeping.bytes");
        (counted.blocks(), bytes, counted.number("copy.bytes"))
    };
    let kept = " + list.len() - list.len()";
    // The room for the half is the only new block. A list with another owner is copied too.
    assert_eq!(sorted(1000, "1000 - i", ""), (2, 12_000, 4_000));
    assert_eq!(sorted(1000, "1000 - i", kept), (3, 20_000, 12_000));
    // Two differing bytes, two halves. Each pass needs exactly 256 counters,
    // with no growth and only the initial half-list copy.
    assert_eq!(sorted(4096, "4096 - i", ""), (6, 57_344, 16_384));
    // A long list in order comes back as it is.
    assert_eq!(sorted(1000, "i", ""), (1, 8_000, 0));
    assert_eq!(sorted(1000, "i", kept), (1, 8_000, 0));
    // A short one gets a second list, and the first one takes part when nobody else has it.
    assert_eq!(sorted(100, "100 - i", ""), (2, 1_600, 800));
    assert_eq!(sorted(100, "100 - i", kept), (3, 2_400, 1_600));
}
