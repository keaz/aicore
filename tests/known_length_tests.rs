//! What the proofs know about the length of a list, a text and bytes.
//!
//! In [`LENGTHS`], each place in a function `yes_..` is proved, and one place in a
//! function `no_..` is open. `the_proofs_are_right_in_a_run` runs the program with
//! `LIYANA_CHECK_PROOFS=1`, so a wrong proof in it stops the program.

mod support;

#[path = "support/proofs.rs"]
mod proofs;

use proofs::{aic, assert_answers, assert_right_in_a_run, functions, program, stdout};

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

fn yes_characters_to_their_count(s: String) -> Int {
    let mut last = 0;
    for i in 0..string.char_count(s) {
        last = s[i].len();
        last = char.char_to_int(char.chars(s)[i]);
        let found = match string.char_at(s, i) { Some(_) => 1, None => 0 };
        last = last / found;
    };
    last
}

fn yes_last_character(s: String) -> String {
    let count = string.char_count(s);
    if count == 0 { "" } else { s[0] + s[count - 1] }
}

fn no_character_at_the_count(s: String) -> String {
    let count = string.char_count(s);
    if count == 0 { "" } else { s[count] }
}

fn no_characters_of_a_changed_text(text: String) -> Int {
    let mut s = text;
    let mut last = 0;
    for i in 0..string.char_count(s) {
        last = s[i].len();
        s = string.trim(s);
    };
    last
}

fn no_characters_of_another_text(s: String) -> Int {
    let short = string.trim(s);
    let mut last = 0;
    for i in 0..string.char_count(s) {
        last = short[i].len();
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

fn yes_asks_after_a_cut(s: String, from: Int, to: Int) -> Int {
    let part = bytes.byte_substring(s, from, to);
    if from < 0 || to <= from || to > s.len() {
        return 0;
    };
    bytes.from_string(part)[to - from - 1] as Int
}

fn no_end_after_a_cut(s: String, from: Int, to: Int) -> Int {
    let part = bytes.byte_substring(s, from, to);
    if from < 0 || to <= from {
        return 0;
    };
    bytes.from_string(part)[to - from - 1] as Int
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

// What a clause says about one variant.

fn checked_part(n: Int) -> Result[Int, Int]
    ensures match result { Ok(d) => d != 0, Err(i) => i == 0 || i == 2 }
{
    if n > 1 { Ok(n) } else { Err(if n == 1 { 2 } else { 0 }) }
}

fn yes_not_zero_in_a_variant(n: Int) -> Int {
    match checked_part(n) { Ok(d) => 100 % d, Err(_) => 0 }
}

fn yes_one_of_two_in_a_variant(v: Vec[Int], n: Int) -> Int {
    if v.len() < 3 {
        return 0;
    };
    match checked_part(n) { Ok(_) => 0, Err(i) => v[i] }
}

fn no_zero_in_the_other_variant(n: Int) -> Int {
    match checked_part(n) { Ok(_) => 0, Err(i) => 100 % i }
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
        39 => yes_characters_to_their_count(s) + yes_characters_in_a_list(s),
        40 => yes_much_work_in_small_functions(v),
        41 => yes_early_return(v, n) + no_early_return(v, n) + no_change_in_a_small_function(v, n),
        42 => yes_last_character(s).len() + no_character_at_the_count(s).len(),
        43 => no_characters_of_a_changed_text(s),
        44 => no_characters_of_another_text(s),
        45 => yes_asks_after_a_cut(s, n, v.len()) + no_end_after_a_cut(s, n, v.len()),
        46 => {
            yes_not_zero_in_a_variant(n)
                + yes_one_of_two_in_a_variant(v, n)
                + no_zero_in_the_other_variant(n)
        },
        _ => after_requires(v),
    }
}

fn main() -> Int effects { io, panic } capabilities { io } {
    let lists: Vec[Vec[Int]] = [[], [4], [1, 4], [3, 2, 1], [5, 4, 3, 2, 1, 0]];
    let cut = bytes.byte_substring("a\u{e9}", 0, 2);
    let texts = ["", " ", "a", "a==", "\u{e9}=\u{fc}", cut];
    let mut results = 0;
    let mut panics = 0;
    for case in 0..47 {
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

#[test]
fn the_length_of_a_list_is_known_as_long_as_it_does_not_change() {
    assert_answers(LENGTHS);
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
    assert_right_in_a_run(LENGTHS);
}

/// The first loop has many ways out, and the clauses of a cut say one thing for `from < 0` and
/// another thing for all other numbers. The second loop makes more ways of each.
const CUT_BETWEEN_LOOPS: &str = r#"import std.bytes;
import std.io;
import std.panic;
import std.string;
import std.vec;

fn is_token(byte: UInt8) -> Bool {
    let code = byte as Int;
    if code >= 94 {
        code <= 122 || code == 124 || code == 126
    } else if code >= 65 {
        code <= 90
    } else if code >= 48 {
        code <= 57
    } else {
        code == 45
            || code == 33
            || code >= 35 && code <= 39
            || code == 42
            || code == 43
            || code == 46
    }
}

fn no_cut(data: Bytes, from: Int, to: Int) -> Int {
    let mut i = from;
    while i < to && is_token(data[i]) {
        i = i + 1;
    };
    if i == from || i == to || data[i] != 32u8 {
        return -1;
    };
    let start = i + 1;
    i = start;
    while i < to && data[i] > 32u8 && data[i] < 127u8 && data[i] != 35u8 {
        i = i + 1;
    };
    if i == start || i == to || data[i] != 32u8 {
        return -2;
    };
    i
}

fn one_cut(data: Bytes, from: Int, to: Int) -> Int {
    let mut i = from;
    while i < to && is_token(data[i]) {
        i = i + 1;
    };
    if i == from || i == to || data[i] != 32u8 {
        return -1;
    };
    let method = bytes.byte_substring(data.data, from, i);
    let start = i + 1;
    i = start;
    while i < to && data[i] > 32u8 && data[i] < 127u8 && data[i] != 35u8 {
        i = i + 1;
    };
    if i == start || i == to || data[i] != 32u8 {
        return -2;
    };
    i + method.len()
}

fn two_cuts(data: Bytes, from: Int, to: Int) -> Int {
    let mut i = from;
    while i < to && is_token(data[i]) {
        i = i + 1;
    };
    if i == from || i == to || data[i] != 32u8 {
        return -1;
    };
    let method = bytes.byte_substring(data.data, from, i);
    let rest = bytes.byte_substring(data.data, from + 1, i);
    let start = i + 1;
    i = start;
    while i < to && data[i] > 32u8 && data[i] < 127u8 && data[i] != 35u8 {
        i = i + 1;
    };
    if i == start || i == to || data[i] != 32u8 {
        return -2;
    };
    i + method.len() + rest.len()
}

fn main() -> Int effects { io, panic } capabilities { io } {
    let mut results = 0;
    let mut panics = 0;
    for text in ["", "GET", "GET /a HTTP", "GET  HTTP", "GET /a", "a b c", " a b"] {
        let data = bytes.from_string(text);
        for from in -1..4 {
            for to in -1..13 {
                match panic.catch(
                    || no_cut(data, from, to) + one_cut(data, from, to) + two_cuts(data, from, to),
                ) {
                    Ok(_) => { results += 1; },
                    Err(_) => { panics += 1; },
                };
            };
        };
    };
    println_str(f"{results} results, {panics} panics");
    0
}
"#;

/// With the cut, the last index has the same proof as without it.
#[test]
fn a_cut_between_two_loops_takes_no_proof_away() {
    let functions = functions(&program(CUT_BETWEEN_LOOPS));
    let last_index = |name: &str| {
        let found = functions.iter().find(|(it, _)| it.starts_with(name));
        let places = &found.expect("the function").1;
        let mut places = places.iter().filter(|it| it["kind"] == "index");
        places.next_back().expect("an index")["answer"].clone()
    };
    for name in ["no_cut", "one_cut", "two_cuts"] {
        assert_eq!(last_index(name), "proved", "{name}");
    }
    assert_right_in_a_run(CUT_BETWEEN_LOOPS);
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
/// so, a program with `LIYANA_CHECK_PROOFS=1` finds a wrong proof.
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
    let out = aic(&folder, &["run", "main.liy"], Some("1"));
    let errors = String::from_utf8_lossy(&out.stderr);
    let errors = errors.lines().rev().take(20).collect::<Vec<_>>();
    assert!(out.status.success(), "{errors:#?}\n{}", stdout(&out));
    assert!(
        stdout(&out).ends_with(" questions with the answer yes\n"),
        "{}",
        stdout(&out)
    );
}

/// Nine ways go through each call, so its clause `a || b` waits until a place needs it.
const WAITING_CLAUSES: &str = r#"import std.bytes;
import std.io;
import std.panic;
import std.string;
import std.vec;

fn is_odd(a: Int) -> Bool {
    a == 1 || a == 3 || a == 5 || a == 7 || a == 9 || a == 11 || a == 13 || a == 15
}

fn yes_index_after_a_cut(s: String, from: Int, to: Int, a: Int) -> Int {
    let bonus = if is_odd(a) { 1 } else { 2 };
    let part = bytes.byte_substring(s, from, to);
    if from < 0 || to <= from || to > s.len() {
        return bonus;
    };
    bytes.from_string(part)[to - from - 1] as Int
}

fn no_end_after_a_cut(s: String, from: Int, to: Int, a: Int) -> Int {
    let bonus = if is_odd(a) { 1 } else { 2 };
    let part = bytes.byte_substring(s, from, to);
    if from < 0 || to <= from {
        return bonus;
    };
    bytes.from_string(part)[to - from - 1] as Int
}

fn yes_division_after_a_cut(s: String, from: Int, to: Int, a: Int) -> Int {
    let bonus = if is_odd(a) { 1 } else { 2 };
    let part = bytes.byte_substring(s, from, to);
    if from < 0 || to <= from || to > s.len() {
        return bonus;
    };
    100 / part.len()
}

fn no_division_after_a_cut(s: String, from: Int, to: Int, a: Int) -> Int {
    let bonus = if is_odd(a) { 1 } else { 2 };
    let part = bytes.byte_substring(s, from, to);
    if from < 0 || to < from || to > s.len() {
        return bonus;
    };
    100 / part.len()
}

fn fits(v: Vec[Int], at: Int, n: Int) -> Bool ensures n < 0 || !result || at < v.len() {
    n < 0 || at < v.len()
}

// The clause says something about `at` only where the result is `true`.
fn no_other_result(v: Vec[Int], at: Int, n: Int, a: Int) -> Int {
    let bonus = if is_odd(a) { 1 } else { 2 };
    if fits(v, at, n) {
        return bonus;
    };
    if n < 0 || at < 0 {
        return bonus;
    };
    v[at]
}

// It does not come back when `at` is after the end.
fn must_fit(v: Vec[Int], at: Int) -> Int ensures at < 0 || at < v.len() && result == at {
    if at < 0 {
        0
    } else if at < v.len() {
        at
    } else {
        v[v.len()]
    }
}

fn yes_way_with_the_call(v: Vec[Int], at: Int, a: Int) -> Int {
    let bonus = if is_odd(a) { 1 } else { 2 };
    if must_fit(v, at) < bonus || at < 0 {
        return bonus;
    };
    v[at]
}

// Each round keeps `i` inside only because `at` is.
fn yes_loop_after_the_call(v: Vec[Int], at: Int, a: Int) -> Int {
    let bonus = if is_odd(a) { 1 } else { 2 };
    if must_fit(v, at) < bonus || v.len() == 0 {
        return bonus;
    };
    let mut i = 0;
    while i < at && i < v.len() && v[i] != 2 {
        i = i + 1;
    };
    v[i]
}

fn no_loop_without_the_call(v: Vec[Int], at: Int, a: Int) -> Int {
    let bonus = if is_odd(a) { 1 } else { 2 };
    let more = if a > 2 { must_fit(v, at) } else { bonus };
    if v.len() == 0 {
        return more;
    };
    let mut i = 0;
    while i < at && i < v.len() && v[i] != 2 {
        i = i + 1;
    };
    v[i]
}

fn no_way_without_the_call(v: Vec[Int], at: Int, a: Int) -> Int {
    let bonus = if is_odd(a) { 1 } else { 2 };
    let more = if a > 2 { must_fit(v, at) } else { bonus };
    if at < 0 {
        return more;
    };
    v[at]
}

fn run(case: Int, v: Vec[Int], s: String, n: Int, a: Int) -> Int {
    match case {
        0 => yes_index_after_a_cut(s, n, v.len(), a),
        1 => no_end_after_a_cut(s, n, v.len(), a),
        2 => yes_division_after_a_cut(s, n, v.len(), a),
        3 => no_division_after_a_cut(s, n, v.len(), a),
        4 => no_other_result(v, n, 1, a) + no_other_result(v, 1, n, a),
        5 => yes_way_with_the_call(v, n, a),
        6 => yes_loop_after_the_call(v, n, a),
        7 => no_loop_without_the_call(v, n, a),
        _ => no_way_without_the_call(v, n, a),
    }
}

fn main() -> Int effects { io, panic } capabilities { io } {
    let lists: Vec[Vec[Int]] = [[], [4], [3, 2, 1]];
    let mut results = 0;
    let mut panics = 0;
    for case in 0..9 {
        for v in lists {
            for s in ["", "a", "abcd"] {
                for n in -1..5 {
                    for a in 0..4 {
                        match panic.catch(|| run(case, v, s, n, a)) {
                            Ok(_) => { results += 1; },
                            Err(_) => { panics += 1; },
                        };
                    };
                };
            };
        };
    };
    println_str(f"{results} results, {panics} panics");
    0
}
"#;

#[test]
fn a_waiting_clause_is_true_only_on_the_ways_from_its_call() {
    assert_answers(WAITING_CLAUSES);
    assert_right_in_a_run(WAITING_CLAUSES);
}
