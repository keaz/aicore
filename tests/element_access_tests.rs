//! Reads, writes and `push` of the elements of a `Vec`, and reads of the bytes of a
//! text (#565).
//!
//! In most builds generated code does them, and in a build that checks memory the
//! runtime does, see `src/codegen/generator_element_access.rs`. So each program runs in
//! builds of both kinds, and all have to print the same.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::tempdir;

mod support;

const GENERATED: [&[&str]; 2] = [&[], &["--release"]];
const IN_RUNTIME: [&[&str]; 2] = [&["--check-leaks"], &["--asan"]];

const START: &str = r#"
import std.bytes;
import std.concurrent;
import std.io;
import std.panic;
import std.string;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }

struct Noisy { name: String }

impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } capabilities { io } { println_str(f"drop {self.name}"); }
}

fn noisy(name: String) -> Noisy { Noisy { name: name } }

fn names(items: Vec[Noisy]) -> String {
    let mut all = "";
    for i in 0..items.len { all = f"{all} {items[i].name}"; };
    all
}
"#;

fn run(file: &Path, options: &[&str]) -> Output {
    Command::new(support::liyana())
        .arg("run")
        .arg(file)
        .args(options)
        // The system overwrites released memory, so a late read finds something else.
        .env("MallocScribble", "1")
        .env("MALLOC_PERTURB_", "165")
        .output()
        .expect("run aic")
}

/// Runs `START` with `source` in each build.
#[track_caller]
fn assert_prints(source: &str, expected: &[&str]) {
    let dir = tempdir().expect("make a folder");
    let file = dir.path().join("main.aic");
    std::fs::write(&file, format!("{START}{source}")).expect("write the program");
    for options in GENERATED.into_iter().chain(IN_RUNTIME) {
        let output = run(&file, options);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(lines, expected, "{options:?}: {stderr}");
        assert_eq!(output.status.code(), Some(0), "{options:?}: {stderr}");
    }
}

/// The index can be negative, the length, or so large that a multiplication with the size
/// of an element goes around. Reads, writes and compound assignments say where they are.
#[test]
fn an_index_error_has_the_same_text_and_place_in_each_build() {
    let read = "index_out_of_bounds{op:index}: index is out of bounds";
    let write = "index_out_of_bounds{op:assign,type:Vec}: Vec index is out of bounds in assignment";
    let errors = [
        format!("36:36 {read}"),
        format!("37:62 {write}"),
        format!("38:62 {write}"),
        format!("39:77 {write}"),
        format!("40:70 {write}"),
        "-1 10 3 10".to_string(),
    ];
    let last = format!("53:36 {read}");
    let mut expected = vec!["ok 10", "ok 5", "ok 15", "ok 7", "ok 1", "10 9 3 10"];
    for _ in 0..4 {
        expected.extend(errors.iter().map(String::as_str));
    }
    expected.push(&last);
    assert_prints(
        r#"
struct Point { x: Int, y: Int }

fn report(result: Result[Int, PanicInfo]) -> () effects { io } capabilities { io } {
    match result {
        Ok(value) => println_str(f"ok {value}"),
        Err(info) => println_str(f"{info.line}:{info.column} {info.message}"),
    }
}

fn check(index: Int) -> () effects { io, panic } capabilities { io } {
    let numbers = [10, 20, 30];
    report(panic.catch(|| -> Int { numbers[index] }));
    report(panic.catch(|| -> Int { let mut own = numbers; own[index] = 5; own[index] }));
    report(panic.catch(|| -> Int { let mut own = numbers; own[index] += 5; own[index] }));
    report(panic.catch(|| -> Int { let mut own = [Point { x: 1, y: 2 }]; own[index].y = 7; own[index].y }));
    report(panic.catch(|| -> Int { let mut own = ["a", "b", "c"]; own[index] = f"{index}"; own[index].len() }));
    let found = match vec.get(numbers, index) { Some(n) => n, None => -1 };
    let changed = vec.set(numbers, index, 9);
    println_str(f"{found} {changed[0]} {changed.len} {numbers[0]}");
}

fn main() -> Int effects { io, panic } capabilities { io } {
    check(0);
    check(-1);
    check(3);
    check(2305843009213693952);
    check(-9223372036854775807 - 1);
    let empty: Vec[Int] = [];
    report(panic.catch(|| -> Int { empty[0] }));
    0
}
"#,
        &expected,
    );
}

/// `kept` is a second owner of the storage. No change of `items` reaches it, and each
/// value ends once, at the same place in each build.
#[test]
fn a_change_does_not_reach_another_owner() {
    assert_prints(
        r#"
fn main() -> Int effects { io } capabilities { io } {
    let mut numbers = [1, 2, 3];
    let kept_numbers = numbers;
    numbers[1] = 20;
    numbers = vec.push(numbers, 4);
    numbers = vec.set(numbers, 0, 10);
    println_str(f"{numbers[0]} {numbers[1]} {numbers[3]} {numbers.len}; {kept_numbers[0]} {kept_numbers[1]} {kept_numbers.len}");

    let mut words = [f"a{1}", f"b{2}"];
    let kept_words = words;
    words[0] = f"{words[1]}!";
    words[1] += "?";
    words = vec.push(words, f"c{3}");
    println_str(f"{words[0]} {words[1]} {words[2]}; {kept_words[0]} {kept_words[1]} {kept_words.len}");

    let mut nested = [[1, 2], [3]];
    let kept_nested = nested;
    nested[0][1] = 9;
    nested[1] = vec.push(nested[1], 4);
    println_str(f"{nested[0][1]} {nested[1].len}; {kept_nested[0][1]} {kept_nested[1].len}");
    0
}
"#,
        &["10 20 4 4; 1 2 3", "b2! b2? c3; a1 b2 2", "9 2; 2 1"],
    );
}

#[test]
fn a_value_with_drop_ends_when_a_write_replaces_it() {
    assert_prints(
        r#"
fn main() -> Int effects { io } capabilities { io } {
    let mut items: Vec[Noisy] = [];
    for i in 0..5 { items = vec.push(items, noisy(f"n{i}")); };
    println_str(names(items));
    items[1] = noisy("new");
    println_str(names(items));
    items = vec.pop(items);
    items[0] = noisy("first");
    items = vec.push(items, noisy("last"));
    println_str(names(items));
    0
}
"#,
        &[
            " n0 n1 n2 n3 n4",
            "drop n1",
            " n0 new n2 n3 n4",
            "drop n4",
            "drop n0",
            " first new n2 n3 last",
            "drop first",
            "drop new",
            "drop n2",
            "drop n3",
            "drop last",
        ],
    );
}

/// The storage has elements in front of the value or behind it, which other owners left.
#[test]
fn a_part_of_the_storage_changes_in_its_place() {
    assert_prints(
        r#"
fn without_first[T](items: Vec[T]) -> Vec[T] {
    let (_, rest) = vec.take_at(items, 0);
    rest
}

fn shorter(items: Vec[String]) -> Vec[String] {
    // `all` still has the last element when the storage loses it here.
    let all = items;
    let part = vec.pop(items);
    if all.len == 0 { all } else { part }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut numbers = without_first(without_first([1, 2, 3, 4]));
    numbers[0] = 30;
    for i in 0..6 { numbers = vec.push(numbers, i); };
    numbers[7] += 100;
    println_str(f"{numbers[0]} {numbers[1]} {numbers[2]} {numbers[7]} {numbers.len}");

    let mut words = without_first([f"a{1}", f"b{2}", f"c{3}"]);
    words[1] = f"d{4}";
    words = vec.push(words, f"e{5}");
    println_str(f"{words[0]} {words[1]} {words[2]} {words.len}");

    let mut short = shorter([f"x{1}", f"y{2}", f"z{3}"]);
    short[0] = f"w{4}";
    short = vec.push(short, f"v{5}");
    println_str(f"{short[0]} {short[1]} {short[2]} {short.len}");

    let mut room: Vec[Bool] = vec.new_vec_with_capacity(2);
    room = vec.push(room, true);
    room = vec.push(room, false);
    room = vec.push(room, true);
    room[1] = true;
    println_str(f"{room[0]} {room[1]} {room[2]} {room.len}");
    0
}
"#,
        &[
            "30 4 0 105 8",
            "b2 d4 e5 3",
            "w4 y2 v5 3",
            "true true true 3",
        ],
    );
}

/// The count of storage that several threads can see is never 1, so each change goes to
/// a copy.
#[test]
fn a_thread_does_not_change_the_vector_of_another_one() {
    assert_prints(
        r#"
fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let shared = [1, 2, 3];
    let words = [f"a{1}", f"b{2}"];
    let mut sum = 0;
    for i in 0..8 {
        let task: Task[Int] = spawn_named(f"worker{i}", || -> Int {
            let mut own = shared;
            let mut texts = words;
            for k in 0..200 {
                own[k % 3] += i;
                own = vec.push(own, k);
                texts[k % 2] = f"{i}";
            };
            own[0] + own[1] + own[2] + texts[0].len()
        });
        sum += shared[0] + shared.len + words[1].len();
        sum += match join_value(task) { Ok(n) => n, Err(_) => -1000000 };
    };
    println_str(f"{sum} {shared[0]} {shared[1]} {shared[2]} {words[0]} {words[1]}");
    0
}
"#,
        &["5704 1 2 3 a1 b2"],
    );
}

/// Threads copy a value out of a lock and use the copies at the same time. So each unlock
/// has to share the elements that changed. It looks only at those that the runtime noted,
/// and generated code must not change an element of such a `Vec` without it.
#[test]
fn threads_use_the_elements_that_changed_under_a_lock() {
    assert_prints(
        r#"
struct State { numbers: Vec[Int], texts: Vec[String], rows: Vec[Vec[String]] }

fn change(state: RefMut[State], turn: Int) -> () {
    let at = turn % 8;
    (*state).numbers[at] += 1;
    (*state).texts[at] = f"text {turn % 10}";
    (*state).texts = vec.set((*state).texts, (at + 3) % 8, f"text {turn % 7}");
    (*state).rows[at][turn % 2] = f"text {turn % 9}";
    if turn % 16 == 0 {
        (*state).texts = vec.pop(vec.push((*state).texts, "text +"));
    };
}

// How many of the texts are whole. Each of them gets more owners for a while.
fn whole(state: State) -> Int {
    let mut taken: Vec[String] = [];
    for i in 0..80 {
        taken = vec.push(taken, state.texts[i % 8]);
        taken = vec.push(taken, state.rows[i % 8][i % 2]);
    };
    let mut count = 0;
    for text in taken {
        if text.len() == 6 && text.starts_with("text ") { count += 1; };
    };
    count
}

fn work(shared: Mutex[State], me: Int) -> Int effects { concurrency } capabilities { concurrency } {
    let mut broken = 0;
    for turn in 0..1500 {
        let copy: Option[State] = match lock(shared) {
            Ok(guard) => {
                let mut mine = guard;
                change(&mut mine.value, turn * 5 + me);
                // Without a copy, the next thread changes the elements in their place.
                if turn % 4 == 0 { Some(mine.value) } else { None }
            },
            Err(_) => None,
        };
        broken += match copy { Some(state) => 160 - whole(state), None => 0 };
    };
    broken
}

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    let mut state = State { numbers: [], texts: [], rows: [] };
    for at in 0..8 {
        state.numbers = vec.push(state.numbers, 0);
        state.texts = vec.push(state.texts, f"text {at}");
        state.rows = vec.push(state.rows, [f"text {at}", f"text {at}"]);
    };
    let shared = new_mutex(state);
    let mut tasks: Vec[Task[Int]] = [];
    for me in 0..4 {
        tasks = vec.push(tasks, spawn_named(f"worker{me}", || -> Int { work(shared, me) }));
    };
    let mut broken = 0;
    for task in tasks {
        broken += match join_value(task) { Ok(n) => n, Err(_) => 1000000 };
    };
    let mut changes = 0;
    match lock(shared) {
        Ok(guard) => { for number in guard.value.numbers { changes += number; }; },
        Err(_) => {},
    };
    println_str(f"{changes} changes, {broken} broken texts");
    0
}
"#,
        &["6000 changes, 0 broken texts"],
    );
}

#[test]
fn a_byte_outside_of_the_data_is_an_error() {
    assert_prints(
        r#"
fn at(data: Bytes, index: Int) -> String {
    match bytes.byte_at(data, index) { Ok(byte) => f"{byte}", Err(_) => "none" }
}

fn main() -> Int effects { io } capabilities { io } {
    let data = bytes.from_string("aé");
    println_str(f"{at(data, 0)} {at(data, 1)} {at(data, 2)} {at(data, 3)} {at(data, -1)} {at(bytes.empty(), 0)}");
    println_str(f"{bytes.byte_len(data)} {string.byte_count("aé")} {bytes.byte_len(bytes.empty())} {string.is_empty("")}");
    0
}
"#,
        &["97 195 169 none none none", "3 3 0 true"],
    );
}

/// A function that only passes its parameters on to `vec.get` reads the element in the
/// place of its call. A clause of the function, also one of its trait, still holds.
#[test]
fn a_function_with_a_clause_checks_it_and_then_reads_the_element() {
    assert_prints(
        r#"
trait Table { fn cell(self: Self, i: Int) -> Option[String] requires i > 3; }
impl Table[Vec[String]] { fn cell(self: Vec[String], i: Int) -> Option[String] { vec.get(self, i) } }

fn plain(v: Vec[String], i: Int) -> Option[String] { vec.get(v, i) }
fn late(v: Vec[String], i: Int) -> Option[String] requires i > 3 { vec.get(v, i) }
fn found(v: Vec[String], i: Int) -> Option[String] ensures i > 3 { vec.get(v, i) }
fn size(text: Option[String]) -> Int { match text { Some(t) => t.len(), None => 0 } }

fn say(result: Result[Int, PanicInfo]) -> () effects { io } capabilities { io } {
    println_str(match result {
        Ok(size) => f"{size}",
        Err(info) => if string.contains(info.message, "requires") { "requires" } else { "ensures" },
    });
}

fn main() -> Int effects { io } capabilities { io } {
    let v = ["a", "bb", "ccc", "d", "eeeee"];
    for i in [v.len() - 4, v.len() - 1, v.len()] {
        say(panic.catch(|| -> Int { match plain(v, i) { Some(t) => t.len(), None => 0 } }));
        say(panic.catch(|| -> Int { match late(v, i) { Some(t) => t.len(), None => 0 } }));
        say(panic.catch(|| -> Int { match found(v, i) { Some(t) => t.len(), None => 0 } }));
        say(panic.catch(|| -> Int { match v.cell(i) { Some(t) => t.len(), None => 0 } }));
        say(panic.catch(|| -> Int { let text = late(v, i); size(text) }));
    };
    0
}
"#,
        &[
            "2", "requires", "ensures", "requires", "requires", "5", "5", "5", "5", "5", "0", "0",
            "0", "0", "0",
        ],
    );
}

#[test]
fn a_consuming_loop_keeps_items_across_nested_loops_and_early_exits() {
    assert_prints(
        r#"
fn words(n: Int) -> Vec[String] {
    let mut out: Vec[String] = [];
    for i in 0..n { out = out.push(f"w{i}"); };
    out
}

fn keep(all: Vec[String], how: Int) -> Result[Vec[String], Int] {
    let mut out: Vec[String] = [];
    for item in all {
        if item == "w2" {
            if how == 1 { continue; };
            if how == 2 { break; };
            if how == 3 { return Ok([item]); };
            if how == 4 { let _ = test(how)?; };
            if how == 5 { let _ = out[how]; };
        };
        out = out.push(item);
    };
    Ok(out)
}

fn test(how: Int) -> Result[Int, Int] { if how == 4 { Err(4) } else { Ok(0) } }

fn later(groups: Vec[Vec[String]]) -> Vec[Fn() -> String] {
    let mut all: Vec[Fn() -> String] = [];
    for group in groups {
        for s in group {
            let read = || -> String { s };
            all = all.push(read);
        };
    };
    all
}

fn line(r: Result[Vec[String], Int]) -> String {
    match r {
        Ok(v) => {
            let mut answer = "";
            for s in v { answer = f"{answer}{s}"; };
            f"[{answer}]"
        },
        Err(n) => f"error {n}",
    }
}

fn main() -> Int effects { io } capabilities { io } {
    println_str(line(keep(words(0), 0)));
    for i in 0..5 { println_str(line(keep(words(5), i))); };
    let saved = words(5);
    println_str(line(keep(vec.remove_at(saved, 0), 1)));
    println_str(line(keep(vec.pop(saved), 0)));
    println_str(line(keep(saved, 0)));
    println_str(line(keep(vec.remove_at(words(5), 0), 0)));
    let reads = later([words(2), words(0), words(3)]);
    let mut joined = "";
    for read in reads {
        let s = read();
        joined = f"{joined}{s}";
    };
    println_str(joined);
    match panic.catch(|| -> Int { line(keep(words(5), 5)).len() }) {
        Ok(_) => println_str("missing panic"),
        Err(_) => println_str("panic"),
    };
    0
}
"#,
        &[
            "[]",
            "[w0w1w2w3w4]",
            "[w0w1w3w4]",
            "[w0w1]",
            "[w2]",
            "error 4",
            "[w1w3w4]",
            "[w0w1w2w3]",
            "[w0w1w2w3w4]",
            "[w1w2w3w4]",
            "w0w1w0w1w2",
            "panic",
        ],
    );
}

#[test]
fn a_consuming_loop_with_observable_drops_keeps_the_iterator_order() {
    assert_prints(
        r#"
fn consume(all: Vec[Noisy], how: Int) -> Result[Int, Int] effects { io } capabilities { io } {
    let mut kept: Vec[Noisy] = [];
    for item in all {
        println_str(f"saw {item.name}");
        if item.name == "b" {
            if how == 1 { continue; };
            if how == 2 { break; };
            if how == 3 { return Ok(3); };
            if how == 4 { let _ = test(how)?; };
        };
        kept = kept.push(item);
    };
    Ok(kept.len())
}

fn test(n: Int) -> Result[Int, Int] { Err(n) }

fn main() -> Int effects { io } capabilities { io } {
    for i in 0..5 {
        let all = [noisy("a"), noisy("b"), noisy("c"), noisy("d")];
        match consume(all, i) {
            Ok(n) => println_str(f"kept {n}"),
            Err(n) => println_str(f"error {n}"),
        };
    };
    0
}
"#,
        &[
            "saw a", "saw b", "saw c", "saw d", "drop a", "drop b", "drop c", "drop d", "kept 4",
            "saw a", "saw b", "drop b", "saw c", "saw d", "drop a", "drop c", "drop d", "kept 3",
            "saw a", "saw b", "drop b", "drop c", "drop d", "drop a", "kept 1", "saw a", "saw b",
            "drop b", "drop c", "drop d", "drop a", "kept 3", "saw a", "saw b", "drop b", "drop c",
            "drop d", "drop a", "error 4",
        ],
    );
}

#[test]
fn known_size_outputs_preserve_capacity_and_input_aliases_and_map_panic_order() {
    assert_prints(
        r#"
fn traced(number: Int) -> String effects { io } capabilities { io } {
    print_int(number);
    let one = [number];
    if number == 3 { let _ = one[number]; };
    f"item {number}"
}

fn main() -> Int effects { io } capabilities { io } {
    let empty: Vec[String] = [];
    let labels = ["a", "b", "c", "d", "e"];
    let ids = [10, 20, 30];
    let left = vec.zip(labels, ids);
    let right = vec.zip(ids, labels);
    let entries = vec.enumerate(labels);
    print_int(vec.vec_cap(vec.zip(empty, ids)));
    print_int(vec.vec_cap(vec.zip(ids, empty)));
    print_int(vec.vec_cap(vec.enumerate(empty)));
    print_int(vec.vec_cap(left));
    print_int(vec.vec_cap(right));
    print_int(vec.vec_cap(entries));
    println_str(f"{left[2].left} {right[2].right} {entries[4].value}");
    let changed = labels.push("f");
    println_str(f"{entries[4].index} {labels.len} {changed.len}");
    let sparse = vec.filter_vec(labels, |s: String| -> Bool { s == "b" });
    print_int(vec.vec_cap(sparse));
    match panic.catch(|| -> Int { vec.map_vec([1, 2, 3, 4, 5], traced).len }) {
        Ok(n) => print_int(n),
        Err(_) => println_str("caught"),
    };
    0
}
"#,
        &[
            "0", "0", "0", "4", "4", "8", "c c e", "4 5 6", "4", "1", "2", "3", "caught",
        ],
    );
}

/// `list[i].f op= e` finds the item once, and a write keeps the length of the list (#705).
/// `short` changes a list with `op=` and `long` without it. They agree after each step, for
/// each length, with another owner of the list and without one.
#[test]
fn a_change_with_an_operator_agrees_with_the_long_form() {
    assert_prints(
        r#"
struct Part { place: Float, speed: Float, turns: Int, small: UInt8, name: String }
struct Group { parts: Vec[Part], sums: Vec[Vec[Int]] }

fn part(i: Int) -> Part {
    Part { place: i.to_f64() * 1.5, speed: 1.0 / (i + 1).to_f64(), turns: i, small: 3, name: f"p{i}" }
}

fn short(from: Vec[Part], by: Float) -> Vec[Part] {
    let mut list = from;
    for i in 0..list.len {
        for j in i + 1..list.len {
            let far = list[i].place - list[j].place;
            list[i].speed -= far * by;
            list[i].place += list[i].speed * by;
            list[j].speed += far * by;
            list[j].turns *= 3;
            list[j].turns %= 1009;
        };
        list[i].small <<= 1;
        list[i].small ^= 5;
        list[i].name += "+";
    };
    list
}

fn long(from: Vec[Part], by: Float) -> Vec[Part] {
    let mut list = from;
    for i in 0..list.len {
        for j in i + 1..list.len {
            let far = list[i].place - list[j].place;
            list[i].speed = list[i].speed - far * by;
            list[i].place = list[i].place + list[i].speed * by;
            list[j].speed = list[j].speed + far * by;
            list[j].turns = list[j].turns * 3;
            list[j].turns = list[j].turns % 1009;
        };
        list[i].small = list[i].small << 1;
        list[i].small = list[i].small ^ 5;
        list[i].name = f"{list[i].name}+";
    };
    list
}

fn shown(list: Vec[Part]) -> String {
    let mut all = f"{list.len}:";
    for it in list { all += f" {it.place} {it.speed} {it.turns} {it.small} {it.name}"; };
    all
}

fn differs(len: Int) -> Int {
    let mut start: Vec[Part] = [];
    for i in 0..len { start = start.push(part(i)); };
    let before = shown(start);
    let mut one = start;
    let mut other = start;
    let mut wrong = 0;
    for turn in 0..12 {
        // Another owner in each third turn, more room and another item in others.
        let none: Vec[Part] = [];
        let kept = if turn % 3 == 0 { one } else { none };
        let seen = shown(kept);
        one = short(one, 0.01);
        other = long(other, 0.01);
        if shown(one) != shown(other) { wrong += 1; };
        if shown(kept) != seen { wrong += 1; };
        if turn % 4 == 1 { one = one.push(part(turn)); other = other.push(part(turn)); };
        if turn % 4 == 2 { one[0] = part(turn + 1); other[0] = part(turn + 1); };
        if turn % 4 == 3 { one = vec.pop(one); other = vec.pop(other); };
    };
    if shown(start) != before { wrong += 1; };
    wrong
}

fn deep(from: Group, i: Int) -> Group {
    let mut group = from;
    group.sums[i][i] += 5;
    group.sums[i][i] -= group.sums[0][0];
    group.parts[i].turns += group.sums[i].len;
    group
}

fn change(from: Vec[Int], at: Int, by: Int) -> Vec[Int] {
    let mut list = from;
    list[at] += by;
    list
}

fn check(list: Vec[Int], at: Int, by: Int) -> () effects { io, panic } capabilities { io } {
    match panic.catch(|| -> Int { let changed = change(list, at, by); changed[at] + changed.len * 100 }) {
        Ok(value) => println_str(f"ok {value}"),
        Err(info) => println_str(f"{info.line}:{info.column} {info.message}"),
    }
}

fn main() -> Int effects { io, panic } capabilities { io } {
    for len in 0..8 { print_str(f"{differs(len)} "); };
    println_str("wrong");

    let group = Group { parts: [part(0), part(1)], sums: [[1, 2], [3, 4]] };
    let changed = deep(deep(group, 1), 0);
    println_str(f"{changed.sums[0][0]} {changed.sums[1][1]} {changed.parts[1].turns}; {group.sums[0][0]} {group.sums[1][1]} {group.parts[1].turns}");

    let numbers = [1, 9223372036854775807];
    check(numbers, 0, 4);
    check(numbers, 1, 1);
    check(numbers, 2, 1);
    check(numbers, -1, 1);
    check([], 0, 1);
    println_str(f"{numbers[0]} {numbers[1]} {numbers.len}");
    0
}
"#,
        &[
            "0 0 0 0 0 0 0 0 wrong",
            "0 8 3; 1 4 1",
            "ok 205",
            "108:5 integer_overflow{op:add,type:Int}: Int addition overflows",
            "108:9 index_out_of_bounds{op:assign,type:Vec}: Vec index is out of bounds in assignment",
            "108:9 index_out_of_bounds{op:assign,type:Vec}: Vec index is out of bounds in assignment",
            "108:9 index_out_of_bounds{op:assign,type:Vec}: Vec index is out of bounds in assignment",
            "1 9223372036854775807 2",
        ],
    );
}
