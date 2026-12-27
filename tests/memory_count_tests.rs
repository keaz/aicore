//! `aic run --count-memory` and `aic build --count-memory` (#581): the exact numbers of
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
    let file = folder.join("program.aic");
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
    for part in ["counts", "counts_while_unwinding"] {
        let places = report["places"].as_array().expect("places");
        let counts = places.iter().chain([&report["unattributed"]]);
        let mut sums = BTreeMap::new();
        for (name, number) in counts.flat_map(|place| numbers(&place[part])) {
            *sums.entry(name).or_default() += number;
        }
        assert_eq!(sums, numbers(&report[part]), "{part}\n{report:#}");
    }
}

fn count_with(body: &str, options: &[&str], variables: &[(&str, &str)]) -> Counted {
    let folder = tempdir().expect("a folder");
    let program = write_program(folder.path(), body);
    let path = folder.path().join("counts.json");
    let output = Command::new(support::aic())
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
        "allocate.bytes=24000 allocate.count=1000 free.count=1000 release.last=1000 \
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
    assert_eq!(catch["place"]["file"], "std/panic.aic");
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
            assert_eq!(place["file"], "program.aic");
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
            "app/aic.toml",
            "[package]\nname = \"app\"\nmain = \"src/main.aic\"\n\n\
             [dependencies]\nutil = { path = \"../cache/files\" }\n",
        ),
        ("app/src/main.aic", main),
        (
            "cache/files/aic.toml",
            "[package]\nname = \"util\"\nmain = \"src/main.aic\"\n",
        ),
        (
            "cache/files/src/main.aic",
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
    let output = Command::new(support::aic())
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
    assert!(files.contains(&Some("util/src/main.aic")), "{files:?}");
    let mut names = files.iter().map(|file| file.expect("a file"));
    assert!(names.all(|name| !name.starts_with('/')), "{files:?}");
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
                "aic run: the memory counts in {path} are not complete: {reason}\n"
            )),
            "{}",
            counted.stderr()
        );
    };

    let large = count_with(vector, &[], &[("AIC_TEST_COUNT_OVERFLOW", "1")]);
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

    let running = count_with(
        "fn main() -> Int { let _task = concurrent.spawn(|| -> Int { sleep_ms(100000); 1 }); 0 }",
        &[],
        &[],
    );
    problem(&running, "threads_running");

    // The program runs also when the report cannot be written.
    let folder = tempdir().expect("a folder");
    let program = write_program(folder.path(), vector);
    let output = Command::new(support::aic())
        .args(["run", "--count-memory", "--count-memory-output"])
        .arg(folder.path().join("missing/counts.json"))
        .arg(&program)
        .output()
        .expect("run aic");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2\n", "{stderr}");
    assert!(output.status.success());
    assert!(
        stderr.contains("AICore runtime: cannot write `"),
        "{stderr}"
    );
    assert!(
        stderr.contains("aic run: there are no memory counts in "),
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
            Ok(result) => if result.stdout.contains("AIC_COUNT_MEMORY_OUTPUT") {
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
        let output = Command::new(support::aic())
            .args(["build", "--release", "--output"])
            .arg(folder.path().join(name))
            .args(options)
            .arg(&program)
            .output()
            .expect("run aic build");
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{stdout}{stderr}");
        fs::read(folder.path().join(name)).expect("read the program")
    };
    let has = |program: &[u8], text: &str| {
        let text = text.as_bytes();
        program.windows(text.len()).any(|window| window == text)
    };
    let names = ["aicore_memory_counts", "aic_rt_count", "aic_count_build"];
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
            command.env("AIC_COUNT_MEMORY_OUTPUT", path);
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
        let mut command = Command::new(support::aic());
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
    let report = Command::new(support::aic())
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
