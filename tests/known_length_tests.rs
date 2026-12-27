//! What the proofs know about the length of a list, a text and bytes.
//!
//! In [`LENGTHS`], each place in a function `yes_..` is proved, and one place in a
//! function `no_..` is open. `the_proofs_are_right_in_a_run` runs the program with
//! `AIC_CHECK_PROOFS=1`, so a wrong proof in it stops the program.

use std::fs;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::{tempdir, TempDir};

mod support;

const LENGTHS: &str = r#"import std.bytes;
import std.char;
import std.io;
import std.option;
import std.panic;
import std.range;
import std.string;
import std.vec;

struct Row {
    items: Vec[Int],
    at: Int,
}

enum Part {
    Nothing,
    Items(Vec[Int], Int),
}

impl Row {
    fn cut(&mut self) -> () {
        self.items = vec.pop(self.items);
    }
}

fn shorter(v: RefMut[Vec[Int]]) -> () {
    *v = vec.pop(*v);
}

fn shorter_if(v: RefMut[Vec[Int]], n: Int) -> Int {
    if n > 3 {
        return n;
    };
    *v = vec.pop(*v);
    0
}

fn middle(v: Vec[Int]) -> Int {
    let n = v.len();
    if n == 0 {
        return 0;
    };
    v[n / 2]
}

fn needs_two(v: Vec[Int]) -> Int requires v.len() >= 2 {
    v[1]
}

// The index of a loop.

fn yes_loop_over_a_list(v: Vec[Int]) -> Int {
    let mut last = 0;
    for i in 0..v.len() {
        last = v[i];
    };
    last
}

fn yes_loop_over_a_text(s: String) -> Int {
    let data = bytes.from_string(s);
    let mut last = 0;
    for i in 0..s.len() {
        last = data[i] as Int;
    };
    last
}

fn yes_loop_over_bytes(data: Bytes) -> Int {
    let mut last = 0;
    for i in 0..bytes.byte_len(data) {
        last = data[i] as Int;
    };
    last
}

fn yes_loop_with_while(v: Vec[Int]) -> Int {
    let mut i = 0;
    let mut last = 0;
    while i < v.len() {
        last = v[i];
        i = i + 1;
    };
    last
}

fn no_characters_of_a_text(s: String) -> Int {
    let mut last = 0;
    for i in 0..s.len() {
        last = s[i].len();
    };
    last
}

// The numbers in `part` have so many ways that reading it takes more than its share of the work.
fn part(raw: Vec[Int], at: Int) -> Option[Int] {
    if at < 0 || at + 3 >= raw.len() {
        None()
    } else {
        let a = match vec.get(raw, at) { Some(v) => v, None => 0 };
        let b = match vec.get(raw, at + 1) { Some(v) => v, None => 0 };
        let c = match vec.get(raw, at + 2) { Some(v) => v, None => 0 };
        let d = if a >= 128 { a - 256 } else { a };
        let e = if b >= 128 { b - 256 } else { b };
        let f = if c >= 128 { c - 256 } else { c };
        Some(((d * 256 + e) * 256) + f)
    }
}

fn pair(raw: Vec[Int], at: Int) -> Option[Int] {
    match part(raw, at) {
        Some(x) => match part(raw, at + 4) { Some(y) => Some(x + y), None => None() },
        None => None(),
    }
}

fn yes_much_work_in_small_functions(raw: Vec[Int]) -> Int {
    let count = match part(raw, 0) { Some(v) => v, None => -1 };
    if count <= 0 || count > 1000 || raw.len() != 4 + count * 8 { return 0; };
    let mut i = 0;
    let mut last = 0;
    let mut failed = false;
    while i < count && !failed {
        match pair(raw, 4 + i * 8) { Some(v) => { last = v; }, None => { failed = true; } };
        i = i + 1;
    };
    last
}

// `char_count` counts a broken byte too, but `s[i]` finds nothing there.
fn no_characters_to_their_count(s: String) -> Int {
    let mut last = 0;
    for i in 0..string.char_count(s) {
        last = s[i].len();
    };
    last
}

fn yes_characters_in_a_list(s: String) -> Int {
    let all = char.chars(s);
    let mut last = 0;
    for i in 0..all.len() {
        last = char.char_to_int(all[i]);
    };
    last
}

fn no_loop_to_the_end(v: Vec[Int], n: Int) -> Int {
    let mut last = 0;
    if n > 0 {
        for i in 0..=v.len() {
            last = v[i];
        };
    };
    last
}

// A change between the check and the index.

fn yes_second_name(v: Vec[Int]) -> Int {
    let w = v;
    if v.len() > 2 { w[2] } else { 0 }
}

fn no_change_through_a_second_name(v: Vec[Int]) -> Int {
    let mut w = v;
    if w.len() > 2 {
        let place = &mut w;
        *place = vec.pop(*place);
        w[2]
    } else {
        0
    }
}

fn yes_old_list_after_a_change_of_the_new_one(v: Vec[Int]) -> Int {
    let mut w = v;
    if w.len() > 2 {
        w = [];
        v[2]
    } else {
        0
    }
}

fn no_change_through_a_reference(v: Vec[Int]) -> Int {
    let mut w = v;
    if w.len() > 2 {
        shorter(&mut w);
        w[2]
    } else {
        0
    }
}

fn no_change_through_a_small_function(v: Vec[Int], n: Int) -> Int {
    let mut w = v;
    if w.len() > 2 {
        let _ = shorter_if(&mut w, n);
        w[2]
    } else {
        0
    }
}

fn no_change_in_a_closure(v: Vec[Int]) -> Int {
    let mut w = v;
    if w.len() > 2 {
        let place = &mut w;
        let cut = || -> () { *place = vec.pop(*place); };
        cut();
        w[2]
    } else {
        0
    }
}

fn no_change_in_a_method(v: Vec[Int]) -> Int {
    let mut row = Row { items: v, at: 0 };
    if row.items.len() > 2 {
        row.cut();
        row.items[2]
    } else {
        0
    }
}

fn no_change_of_a_field(v: Vec[Int]) -> Int {
    let mut row = Row { items: v, at: 0 };
    if row.items.len() > 2 {
        row.items = vec.pop(row.items);
        row.items[2]
    } else {
        0
    }
}

fn no_change_in_a_loop(v: Vec[Int]) -> Int {
    let mut w = v;
    let mut last = 0;
    if w.len() > 2 {
        for _ in 0..3 {
            last = w[2];
            w = vec.pop(w);
        };
    };
    last
}

// What the functions of `std` do.

fn yes_new_lists(n: Int) -> Int {
    let a = [n, n];
    let b = vec.push(vec.vec_of(n), n);
    a[1] + 0 * b[1]
}

fn no_new_list(n: Int) -> Int {
    let a = if n > 0 { [n, n] } else { [n] };
    a[1]
}

fn yes_push(v: Vec[Int]) -> Int {
    let w = vec.push(v, 1);
    w[v.len()]
}

fn yes_append(v: Vec[Int]) -> Int {
    let w = vec.append(v, [1, 2]);
    w[v.len() + 1]
}

fn no_append(v: Vec[Int], n: Int) -> Int {
    let w = vec.append(v, [1, 2]);
    if n > 0 { w[v.len() + 2] } else { 0 }
}

fn yes_insert(v: Vec[Int]) -> Int {
    let w = vec.insert(v, 0, 1);
    w[v.len()]
}

fn no_insert(v: Vec[Int], n: Int) -> Int {
    let w = vec.insert(v, n, 1);
    w[v.len()]
}

fn yes_remove(v: Vec[Int]) -> Int {
    let w = vec.remove_at(v, 7);
    if v.len() > 1 { w[v.len() - 2] } else { 0 }
}

fn no_remove(v: Vec[Int], n: Int) -> Int {
    let w = vec.remove_at(v, n);
    if v.len() > 1 { w[v.len() - 1] } else { 0 }
}

fn yes_pop(v: Vec[Int]) -> Int {
    let w = vec.pop(v);
    if v.len() > 2 { w[1] } else { 0 }
}

fn no_pop(v: Vec[Int]) -> Int {
    let w = vec.pop(v);
    if v.len() > 1 { w[1] } else { 0 }
}

fn yes_slice(v: Vec[Int]) -> Int {
    if v.len() >= 3 {
        let w = v[1..3];
        w[1]
    } else {
        0
    }
}

fn no_slice(v: Vec[Int], n: Int) -> Int {
    let w = vec.slice(v, 0, n);
    if n > 2 { w[1] } else { 0 }
}

fn yes_taken(v: Vec[Int], n: Int) -> Int {
    let (item, rest) = vec.take_at(v, n);
    match item {
        Some(_) => v[rest.len()],
        None => 0,
    }
}

fn no_taken(v: Vec[Int], n: Int) -> Int {
    let (_, rest) = vec.take_at(v, n);
    v[rest.len()]
}

fn yes_texts(s: String) -> UInt8 {
    let t = s + "ab";
    let u = f"{s}ab";
    let a = bytes.from_string(t)[s.len() + 1];
    let b = bytes.from_string(u)[s.len() + 1];
    if a == b { a } else { b }
}

fn no_trim(s: String) -> UInt8 {
    let t = string.trim(s);
    if s.len() > 0 { bytes.from_string(t)[0] } else { 0u8 }
}

fn yes_split(s: String) -> Int {
    let all = string.split(s, "=");
    let first = all[0].len();
    match string.split_first(s, "=") {
        Some(parts) => parts[1].len(),
        None => first,
    }
}

fn no_split(s: String) -> Int {
    let all = string.split(s, "=");
    all[1].len()
}

// What is in a value of an enum.

fn yes_found(v: Vec[Int], n: Int) -> Int {
    match vec.index_of(v, n) {
        Some(at) => v[at],
        None => 0,
    }
}

fn no_after_the_found_one(v: Vec[Int], n: Int) -> Int {
    match vec.index_of(v, n) {
        Some(at) => v[at + 1],
        None => 0,
    }
}

fn yes_found_text(s: String) -> UInt8 {
    match string.index_of(s, "==") {
        Some(at) => bytes.from_string(s)[at + 1],
        None => 0u8,
    }
}

fn yes_there(v: Vec[Int]) -> Int {
    let Some(_) = vec.get(v, 3) else {
        return 0;
    };
    v[2]
}

fn no_there(v: Vec[Int]) -> Int {
    match vec.get(v, 3) {
        Some(_) => 0,
        None => v[0],
    }
}

fn yes_try(v: Vec[Int]) -> Option[Int] {
    let _ = vec.first(v)?;
    Some(v[0])
}

fn yes_own_enum(v: Vec[Int]) -> Int {
    let part = if v.is_empty() { Nothing() } else { Items(v, v.len()) };
    match part {
        Items(items, count) => items[count - 1],
        Nothing() => 0,
    }
}

fn no_own_enum(part: Part) -> Int {
    match part {
        Items(items, count) => items[count - 1],
        Nothing() => 0,
    }
}

// After a check that did not stop the program.

fn yes_after_requires(v: Vec[Int]) -> Int {
    if v.len() >= 2 {
        let _ = needs_two(v);
        v[1]
    } else {
        0
    }
}

fn no_after_requires(v: Vec[Int]) -> Int {
    if v.len() >= 2 {
        let _ = needs_two(v);
        v[2]
    } else {
        0
    }
}

// The walk follows 24 ways at most. More of them become one, which knows only what all of them
// know. Here are 32 and more.

fn no_many_conditions(n: Int, a: Bool, b: Bool, c: Bool, d: Bool, e: Bool) -> Int effects { io } capabilities { io } {
    if n >= 0 && n < 3 { print_int(n); };
    if a { print_int(1); };
    if b { print_int(2); };
    if c { print_int(3); };
    if d { print_int(4); };
    if e { print_int(5); };
    [1, 2, 3][n]
}

fn no_many_steps(a: Bool, b: Bool, c: Bool, d: Bool, e: Bool) -> Int {
    let mut x = 0;
    let mut y = 0;
    if a { } else { x = x + 1; y = y + 1; };
    if b { } else { x = x + 1; y = y + 2; };
    if c { } else { x = x + 1; y = y + 4; };
    if d { } else { x = x + 1; y = y + 8; };
    if e { } else { x = x + 1; y = y + 16; };
    if y < 0 { 0 } else { [0, 1, 2, 3, 4][x] }
}

fn yes_many_steps(a: Bool, b: Bool, c: Bool, d: Bool, e: Bool) -> Int {
    let mut x = 0;
    let mut y = 0;
    if a { } else { x = x + 1; y = y + 1; };
    if b { } else { x = x + 1; y = y + 2; };
    if c { } else { x = x + 1; y = y + 4; };
    if d { } else { x = x + 1; y = y + 8; };
    if e { } else { x = x + 1; y = y + 16; };
    if y < 0 { 0 } else { [0, 1, 2, 3, 4, 5][x] }
}

fn early(n: Int) -> Int {
    if n > 2 {
        return n;
    };
    1
}

fn no_early_return(v: Vec[Int], n: Int) -> Int {
    if v.len() == 3 { v[early(n)] } else { 0 }
}

fn set(place: RefMut[Int]) -> () {
    *place = 100;
}

fn changed(n: Int) -> Int {
    let mut a = n;
    set(&mut a);
    a
}

fn no_change_in_a_small_function(v: Vec[Int], n: Int) -> Int {
    if n >= 0 && n < v.len() { v[changed(n)] } else { 0 }
}

fn yes_early_return(v: Vec[Int], n: Int) -> Int {
    if n < 5 && v.len() > 4 { v[early(n)] } else { 0 }
}

fn yes_small_functions(v: Vec[Int]) -> Int {
    if v.is_empty() { 0 } else { v[0] }
}

// No list and no text has more than 2^56 elements.

fn yes_length_and_one(v: Vec[Int], s: String, data: Bytes) -> Int {
    v.len() + s.len() + bytes.byte_len(data) + 1
}

fn no_elements_without_memory(v: Vec[()]) -> Int {
    v.len() + 1
}

fn no_any_elements[T](v: Vec[T]) -> Int {
    v.len() + 1
}

fn after_an_index(v: Vec[Int], n: Int) -> Int {
    let a = v[n];
    let b = v[n];
    if a == b && n > 0 { v[n - 1] } else { b }
}

fn after_requires(v: Vec[Int]) -> Int {
    let a = needs_two(v);
    if a == v[0] { 1 } else { v[1] }
}

fn run(case: Int, v: Vec[Int], s: String, n: Int) -> Int effects { io } capabilities { io } {
    let data = bytes.from_string(s);
    match case {
        0 => yes_loop_over_a_list(v),
        1 => yes_loop_over_a_text(s),
        2 => yes_loop_over_bytes(data),
        3 => yes_loop_with_while(v),
        4 => no_characters_of_a_text(s),
        5 => no_loop_to_the_end(v, n),
        6 => yes_second_name(v),
        7 => no_change_through_a_second_name(v),
        8 => yes_old_list_after_a_change_of_the_new_one(v),
        9 => no_change_through_a_reference(v),
        10 => no_change_through_a_small_function(v, n),
        11 => no_change_in_a_closure(v),
        12 => no_change_in_a_method(v),
        13 => no_change_of_a_field(v),
        14 => no_change_in_a_loop(v),
        15 => yes_new_lists(n) + no_new_list(n),
        16 => yes_push(v) + yes_append(v) + yes_insert(v) + yes_remove(v) + yes_pop(v),
        17 => no_append(v, n),
        18 => no_insert(v, n),
        19 => no_remove(v, n),
        20 => no_pop(v),
        21 => yes_slice(v) + yes_taken(v, n),
        22 => no_slice(v, n),
        23 => no_taken(v, n),
        24 => yes_texts(s) as Int + yes_split(s) + yes_found_text(s) as Int,
        25 => no_trim(s) as Int,
        26 => no_split(s),
        27 => yes_found(v, n) + yes_there(v) + yes_own_enum(v) + middle(v),
        28 => no_after_the_found_one(v, n),
        29 => no_there(v),
        30 => match yes_try(v) { Some(it) => it, None => 0 },
        31 => no_own_enum(Items(v, n)),
        32 => yes_after_requires(v) + yes_small_functions(v),
        33 => yes_length_and_one(v, s, data),
        34 => no_elements_without_memory([(), ()]) + no_any_elements(v),
        35 => after_an_index(v, n),
        36 => no_after_requires(v),
        37 => no_many_conditions(n, n > 0, n > 1, n > 2, n > 3, n > 4),
        38 => {
            yes_many_steps(n > 0, n > 1, n > 2, n > 3, n > 4)
                + no_many_steps(n > 0, n > 1, n > 2, n > 3, n > 4)
        },
        39 => no_characters_to_their_count(s) + yes_characters_in_a_list(s),
        40 => yes_much_work_in_small_functions(v),
        41 => yes_early_return(v, n) + no_early_return(v, n) + no_change_in_a_small_function(v, n),
        _ => after_requires(v),
    }
}

fn main() -> Int effects { io, panic } capabilities { io } {
    let lists: Vec[Vec[Int]] = [[], [4], [1, 4], [3, 2, 1], [5, 4, 3, 2, 1, 0]];
    let cut = bytes.byte_substring("a\u{e9}", 0, 2);
    let texts = ["", " ", "a", "a==", "\u{e9}=\u{fc}", cut];
    let mut results = 0;
    let mut panics = 0;
    for case in 0..43 {
        for v in lists {
            for s in texts {
                for n in -1..5 {
                    match panic.catch(|| run(case, v, s, n)) {
                        Ok(_) => { results += 1; },
                        Err(_) => { panics += 1; },
                    };
                };
            };
        };
    };
    println_str(f"{results} results, {panics} panics");
    0
}
"#;

fn program(text: &str) -> TempDir {
    let folder = tempdir().expect("a folder");
    fs::write(folder.path().join("main.aic"), text).expect("write the program");
    folder
}

fn aic(folder: &TempDir, args: &[&str], mode: Option<&str>) -> Output {
    let mut command = Command::new(support::aic());
    command
        .args(args)
        .current_dir(folder.path())
        .env("AIC_BACKTRACE", "0")
        .env_remove("AIC_CHECK_PROOFS");
    if let Some(mode) = mode {
        command.env("AIC_CHECK_PROOFS", mode);
    }
    command.output().expect("run aic")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The functions of the program with their places.
fn functions(folder: &TempDir) -> Vec<(String, Vec<Value>)> {
    let args = ["check", "main.aic", "--show-checks=all", "--json"];
    let out = aic(folder, &args, None);
    let report: Value = serde_json::from_str(&stdout(&out)).expect("JSON");
    let functions = report["programs"][0]["functions"].as_array();
    let functions = functions.unwrap_or_else(|| panic!("no functions: {report}"));
    let functions = functions.iter().map(|function| {
        let name = function["key"].as_str().expect("a key").to_string();
        (name, function["places"].as_array().expect("places").clone())
    });
    functions.collect()
}

#[test]
fn the_length_of_a_list_is_known_as_long_as_it_does_not_change() {
    let folder = program(LENGTHS);
    let mut seen = [0, 0];
    for (name, places) in functions(&folder) {
        let answers = places.iter().map(|it| it["answer"].as_str());
        let answers = answers.collect::<Option<Vec<_>>>().expect("answers");
        if name.starts_with("yes_") {
            seen[0] += 1;
            assert!(
                answers.iter().all(|answer| *answer == "proved"),
                "{name}: {places:#?}"
            );
        } else if name.starts_with("no_") {
            seen[1] += 1;
            assert!(answers.contains(&"open"), "{name}: {places:#?}");
        }
    }
    let written = |start: &str| LENGTHS.matches(&format!("\nfn {start}_")).count();
    assert_eq!(seen, [written("yes"), written("no")]);
}

/// A check that did not stop the program makes the same one after it a proved place.
#[test]
fn a_check_that_did_not_stop_the_program_is_a_fact() {
    let folder = program(LENGTHS);
    let functions = functions(&folder);
    let answers = |name: &str| {
        let found = functions.iter().find(|(it, _)| it.starts_with(name));
        let places = &found.expect("the function").1;
        let places = places.iter().map(|it| it["answer"].as_str().expect("text"));
        places.collect::<Vec<_>>()
    };
    assert_eq!(
        answers("after_an_index"),
        ["open", "proved", "proved", "proved"]
    );
    assert_eq!(answers("after_requires"), ["open", "proved", "proved"]);
}

#[test]
fn the_proofs_are_right_in_a_run() {
    let folder = program(LENGTHS);
    let [normal, checked] = [None, Some("1")].map(|mode| {
        let out = aic(&folder, &["run", "main.aic"], mode);
        let errors = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{mode:?}: {errors}");
        stdout(&out)
    });
    assert_eq!(normal, checked);
    assert!(!normal.contains(" 0 panics"), "{normal}");
}

/// Lists that functions of `std` make from the list `v` and the indexes `i` and `j`.
const LISTS: [&str; 26] = [
    "vec.push(v, 1)",
    "vec.pop(v)",
    "vec.insert(v, i, 7)",
    "vec.remove_at(v, i)",
    "vec.take_at(v, i).1",
    "vec.swap_remove(v, i).1",
    "vec.slice(v, i, j)",
    "vec.slice(v, 1, j)",
    "vec.slice(v, i, v.len())",
    "vec.append(v, [i, j])",
    "vec.append(v, v)",
    "vec.reverse(v)",
    "vec.set(v, i, 3)",
    "vec.clear(v)",
    "vec.reserve(v, 4)",
    "vec.shrink_to_fit(v)",
    "vec.vec_of(i)",
    "vec.new_vec()",
    "[i, j]",
    "if i > j { v } else { vec.push(v, i) }",
    "if i > j { [i] } else { [i, j, 1] }",
    "match vec.try_reserve(v, 2) { Ok(more) => more, Err(_) => [] }",
    "vec.filter_vec(v, |n: Int| -> Bool { n > i })",
    "if i < 0 { v } else if i < j { vec.pop(v) } else { vec.push(vec.push(v, 1), 2) }",
    "cut(v, i)",
    "vec.insert(vec.remove_at(v, j), i, 1)",
];

/// Texts from the text `s`.
const TEXTS: [&str; 18] = [
    "s + s",
    "s + \"ab\"",
    "f\"<{s}>\"",
    "f\"{s}{i}\"",
    "f\"\\{{s}\\}\"",
    "\"a\\u{e9}\\n\"",
    "string.trim(s)",
    "string.trim_start(s)",
    "string.trim_end(s)",
    "string.substring(s, i, j)",
    "bytes.byte_substring(s, i, j)",
    "bytes.byte_substring(s, 1, j)",
    "string.replace(s, \"=\", \"\")",
    "string.to_upper(s)",
    "string.repeat(s, 2)",
    "string.split(s, \"=\")[0]",
    "string.join(string.split(s, \"=\"), \"\")",
    "if i > j { s } else { s + \"=\" }",
];

/// Options with a number that has to do with the length.
const FOUND: [&str; 24] = [
    "vec.index_of(v, i)",
    "vec.get(v, i)",
    "vec.first(v)",
    "vec.last(v)",
    "vec.take_at(v, i).0",
    "vec.swap_remove(v, i).0",
    "bytes.find_byte(bytes.from_string(s), 61u8)",
    "string.index_of(s, \"=\")",
    "string.index_of(s, \"b=\")",
    "string.last_index_of(s, \"=\")",
    "string.last_index_of(s, \"\")",
    "if string.char_at(s, i).is_some() { Some(i) } else { None }",
    "if string.split_first(s, \"=\").is_some() { Some(i) } else { None }",
    "if i < j { Some(v.len()) } else { None }",
    "tried(v, i)",
    "Some(string.split(s, \"=\").len())",
    "Some(string.split(s, \"\").len())",
    "match string.split_first(s, \"=\") { Some(parts) => Some(parts.len()), None => None }",
    "match string.split_first(s, \"\") { Some(parts) => Some(parts.len()), None => None }",
    "Some(bytes.to_byte_values(bytes.from_string(s)).len())",
    "match bytes.from_byte_values(bytes.to_byte_values(bytes.from_string(s))) { Ok(data) => Some(bytes.byte_len(data)), Err(_) => None }",
    "Some(char.chars(s).len())",
    "Some(string.char_count(s))",
    "Some(string.substring(s, 0, j).len())",
];

const CONDITIONS: [&str; 4] = [
    "true",
    "0 <= i && i < n && i < m",
    "0 <= i && i <= j",
    "n > 0 && m > 0",
];
const QUESTIONS: usize = 27;

/// A function that divides by zero for the question `ask` when `number` is the length of `v`,
/// the length of `s` or 0, plus a small number. Where the compiler says that this is never
/// so, a program with `AIC_CHECK_PROOFS=1` finds a wrong proof.
fn questions(rule: usize, condition: &str, start: &str, number: &str) -> String {
    let others = (-4..=4).flat_map(|more| ["n", "m", "0"].map(|it| format!("{it} + ({more})")));
    let questions = others.enumerate().map(|(ask, other)| {
        format!("        {ask} => if {number} == {other} {{ 100 / half(0) }} else {{ 0 }},\n")
    });
    let questions = questions.collect::<String>();
    format!(
        r#"fn rule{rule}(v: Vec[Int], s: String, i: Int, j: Int, ask: Int) -> Int {{
    let n = v.len();
    let m = s.len();
    if !({condition}) {{
        return 0;
    }};
    {start}
    match ask {{
{questions}        _ => 0,
    }}
}}

"#
    )
}

fn all_rules() -> String {
    let mut rules = Vec::new();
    rules.extend(LISTS.map(|it| (format!("let w: Vec[Int] = {it};"), "w.len()")));
    rules.extend(TEXTS.map(|it| (format!("let t: String = {it};"), "t.len()")));
    rules.extend(FOUND.map(|it| (format!("let Some(at) = {it} else {{ return 0; }};"), "at")));
    let mut functions = String::new();
    let mut count = 0;
    for (start, number) in &rules {
        for condition in CONDITIONS {
            functions.push_str(&questions(count, condition, start, number));
            count += 1;
        }
    }
    let calls = (0..count)
        .map(|it| format!("        {it} => rule{it}(v, s, i, j, ask),\n"))
        .collect::<String>();
    format!(
        r#"import std.bytes;
import std.char;
import std.io;
import std.option;
import std.panic;
import std.range;
import std.string;
import std.vec;

fn half(n: Int) -> Int requires n >= 0 ensures 0 <= result && result <= n {{
    n / 2
}}

fn cut(v: Vec[Int], n: Int) -> Vec[Int] {{
    if n > 1 {{
        return v;
    }};
    vec.pop(v)
}}

fn tried(v: Vec[Int], n: Int) -> Option[Int] {{
    let _ = vec.get(v, n)?;
    Some(n)
}}

{functions}
fn run(rule: Int, v: Vec[Int], s: String, i: Int, j: Int, ask: Int) -> Int {{
    match rule {{
{calls}        _ => 0,
    }}
}}

fn main() -> Int effects {{ io, panic }} capabilities {{ io }} {{
    let lists: Vec[Vec[Int]] = [[], [1], [2, 1], [0, 1, 2]];
    let texts = ["", "=", " a", bytes.byte_substring("\u{{e9}}b=", 1, 4)];
    let mut stopped = 0;
    for rule in 0..{count} {{
        for k in 0..4 {{
            for i in -1..5 {{
                for j in -1..5 {{
                    for ask in 0..{QUESTIONS} {{
                        match panic.catch(|| run(rule, lists[k], texts[k], i, j, ask)) {{
                            Ok(_) => (),
                            Err(_) => {{ stopped += 1; }},
                        }};
                    }};
                }};
            }};
        }};
    }};
    println_str(f"{{stopped}} questions with the answer yes");
    0
}}
"#
    )
}

/// Each rule about a function of `std`, with each short list and each small index.
#[test]
fn each_rule_is_right_for_all_small_arguments() {
    let folder = program(&all_rules());
    let out = aic(&folder, &["run", "main.aic"], Some("1"));
    let errors = String::from_utf8_lossy(&out.stderr);
    let errors = errors.lines().rev().take(20).collect::<Vec<_>>();
    assert!(out.status.success(), "{errors:#?}\n{}", stdout(&out));
    assert!(
        stdout(&out).ends_with(" questions with the answer yes\n"),
        "{}",
        stdout(&out)
    );
}
