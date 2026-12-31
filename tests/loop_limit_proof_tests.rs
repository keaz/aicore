//! What the proofs know about the names that a loop changes, about `Bool` results, matches in
//! clauses, invariants of structs, and the results of operators that are no sums.
//!
//! In [`LIMITS`], each place in a function `yes_..` is proved, and one place in a function
//! `no_..` is open. `the_proofs_are_right_in_a_run` runs the program with
//! `LIYANA_CHECK_PROOFS=1`, so a wrong proof in it stops the program.

mod support;

#[path = "support/proofs.rs"]
mod proofs;

use proofs::{aic, assert_answers, assert_right_in_a_run, program, stdout};

const LIMITS: &str = r#"import std.io;
import std.option;
import std.panic;
import std.range;
import std.vec;

struct Reader {
    items: Vec[Int],
    at: Int,
}

struct Window {
    low: Int,
    high: Int,
} invariant 0 <= low && low <= high && high <= 100

impl Window {
    fn become(&mut self, other: Window) -> () {
        self = other;
    }

    fn widen(&mut self) -> () {
        self.high = if self.high < 100 { self.high + 1 } else { 100 };
    }
}

// The names that a loop changes.

fn yes_up_to_a_name(v: Vec[Int]) -> Int {
    let n = v.len();
    let mut i = 0;
    let mut last = 0;
    while i < n {
        last = v[i];
        i = i + 1;
    };
    last
}

fn yes_down(v: Vec[Int]) -> Int {
    let mut i = v.len();
    let mut last = 0;
    while i > 0 {
        i = i - 1;
        last = v[i];
    };
    last
}

fn yes_from_both_ends(v: Vec[Int]) -> Int {
    let mut low = 0;
    let mut high = v.len() - 1;
    let mut last = 0;
    while low < high {
        last = v[low] ^ v[high];
        low = low + 1;
        high = high - 1;
    };
    last
}

fn yes_search(v: Vec[Int], x: Int) -> Int {
    let mut low = 0;
    let mut high = v.len();
    while low < high {
        let middle = low + (high - low) / 2;
        if v[middle] < x {
            low = middle + 1;
        } else {
            high = middle;
        };
    };
    low
}

fn yes_new_elements(v: Vec[Int]) -> Vec[Int] {
    let mut out = v;
    for i in 0..out.len() {
        out[i] = i;
    };
    out
}

fn yes_a_list_that_grows(v: Vec[Int]) -> Int {
    let mut out: Vec[Int] = [];
    let mut last = 0;
    for i in 0..v.len() {
        out = vec.push(out, v[i]);
        last = out[i];
    };
    last
}

fn yes_after_a_list_that_grew(v: Vec[Int]) -> Int {
    let mut out: Vec[Int] = [];
    let mut i = 0;
    while i < v.len() {
        out = vec.push(out, i);
        i = i + 1;
    };
    let mut last = 0;
    for k in 0..i {
        last = out[k];
    };
    last
}

fn yes_a_field(v: Vec[Int]) -> Int {
    let mut reader = Reader { items: v, at: 0 };
    let mut last = 0;
    while reader.at < reader.items.len() {
        last = reader.items[reader.at];
        reader.at = reader.at + 1;
    };
    last
}

fn yes_place_of_the_largest(v: Vec[Int]) -> Int {
    if v.len() == 0 {
        return -1;
    };
    let mut best = 0;
    for i in 1..v.len() {
        if v[i] > v[best] {
            best = i;
        };
    };
    v[best] ^ best
}

fn yes_some_rounds_do_nothing(v: Vec[Int]) -> Int {
    let mut found = 0;
    for i in 0..v.len() {
        if v[i] > 2 {
            found = i;
        };
    };
    if found < v.len() { v[found] } else { 0 }
}

fn no_step_of_two(v: Vec[Int]) -> Int {
    let mut i = 0;
    let mut last = 0;
    while i < v.len() {
        last = v[i + 1];
        i = i + 2;
    };
    last
}

fn no_second_round(v: Vec[Int], n: Int) -> Int {
    if v.len() == 0 {
        return 0;
    };
    let mut at = 0;
    let mut last = 0;
    for _ in 0..2 {
        last = v[at];
        at = n;
    };
    last
}

fn no_third_round(v: Vec[Int], n: Int) -> Int {
    if v.len() == 0 {
        return 0;
    };
    let mut at = 0;
    let mut next = 0;
    let mut last = 0;
    for _ in 0..3 {
        last = v[at];
        at = next;
        next = n;
    };
    last
}

fn no_other_end(v: Vec[Int], n: Int) -> Int {
    let mut high = v.len();
    let mut i = 0;
    let mut last = 0;
    while i < high {
        last = v[i];
        i = i + 1;
        if last == 1 {
            high = n;
        };
    };
    last
}

fn no_a_list_that_grows_sometimes(v: Vec[Int]) -> Int {
    let mut out: Vec[Int] = [];
    let mut last = 0;
    for i in 0..v.len() {
        if v[i] > 1 {
            out = vec.push(out, v[i]);
        };
        last = out[i];
    };
    last
}

fn no_a_list_that_gets_shorter(v: Vec[Int]) -> Int {
    let mut out = v;
    let mut last = 0;
    for i in 0..v.len() {
        last = out[i];
        out = vec.pop(out);
    };
    last
}

fn yes_after_a_break(v: Vec[Int], n: Int) -> Int {
    if v.len() == 0 {
        return 0;
    };
    let mut at = 0;
    for i in 0..v.len() {
        at = i;
        if v[i] == n {
            break;
        };
    };
    v[at]
}

fn no_after_a_break(v: Vec[Int], n: Int) -> Int {
    if v.len() == 0 {
        return 0;
    };
    let mut at = 0;
    for i in 0..v.len() {
        at = i;
        if v[i] == n {
            at = n;
            break;
        };
    };
    v[at]
}

fn no_after_a_continue(v: Vec[Int], n: Int) -> Int {
    let mut at = 0;
    let mut last = 0;
    for i in 0..v.len() {
        last = v[at];
        if n > 2 {
            at = n;
            continue;
        };
        at = i;
    };
    last
}

fn no_change_in_an_inner_loop(v: Vec[Int], n: Int) -> Int {
    let mut at = 0;
    let mut last = 0;
    while at < v.len() {
        for k in 0..n {
            at = at + k;
        };
        last = v[at];
        at = at + 1;
    };
    last
}

fn no_change_of_a_field_in_a_loop(v: Vec[Int], n: Int) -> Int {
    let mut reader = Reader { items: v, at: 0 };
    let mut last = 0;
    while reader.at < reader.items.len() {
        last = reader.items[reader.at];
        reader = Reader { items: vec.pop(reader.items), at: reader.at };
        last = reader.items[reader.at];
        reader.at = reader.at + n;
    };
    last
}

fn no_a_list_in_a_field(v: Vec[Int]) -> Int {
    let mut reader = Reader { items: v, at: 0 };
    let mut last = 0;
    for i in 0..v.len() {
        last = reader.items[i];
        reader.items = vec.pop(reader.items);
    };
    last
}

// Where many ways meet. Different values of `k` keep the ways apart, until there are too many.

fn yes_sums_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    if v.len() < 32 {
        return 0;
    };
    let mut at = 0;
    let mut k = 0;
    if a > 0 {
        k = k + 1;
    };
    if b > 0 {
        k = k + 2;
    };
    if c > 0 {
        k = k + 4;
    };
    if d > 0 {
        k = k + 8;
    };
    if e > 0 {
        k = k + 16;
    };
    v[k] ^ at
}

fn no_sums_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    if v.len() < 31 {
        return 0;
    };
    let mut at = 0;
    let mut k = 0;
    if a > 0 {
        k = k + 1;
    };
    if b > 0 {
        k = k + 2;
    };
    if c > 0 {
        k = k + 4;
    };
    if d > 0 {
        k = k + 8;
    };
    if e > 0 {
        k = k + 16;
    };
    v[k] ^ at
}

fn no_sum_of_0_in_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    let mut at = 0;
    let mut k = 0;
    if a > 0 {
        k = k + 1;
    };
    if b > 0 {
        k = k + 2;
    };
    if c > 0 {
        k = k + 4;
    };
    if d > 0 {
        k = k + 8;
    };
    if e > 0 {
        k = k + 16;
    };
    100 / k + v.len() / (at + 1)
}

fn no_low_limit_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    if v.len() < 4 {
        return 0;
    };
    let mut at = 0;
    let mut k = 0;
    if a > 0 {
        k = k + 1;
        if a < 4 { at = a; };
    };
    if b > 0 {
        k = k + 2;
        if b < 4 { at = b; };
    };
    if c > 0 {
        k = k + 4;
        if c < 4 { at = c; };
    };
    if d > 0 {
        k = k + 8;
        if d < 4 { at = d; };
    };
    if e > 0 {
        k = k + 16;
        if e < 5 { at = e; };
    };
    100 / at + k
}

fn yes_limits_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    if v.len() < 4 {
        return 0;
    };
    let mut at = 0;
    let mut k = 0;
    if a > 0 {
        k = k + 1;
        if a < 4 { at = a; };
    };
    if b > 0 {
        k = k + 2;
        if b < 4 { at = b; };
    };
    if c > 0 {
        k = k + 4;
        if c < 4 { at = c; };
    };
    if d > 0 {
        k = k + 8;
        if d < 4 { at = d; };
    };
    if e > 0 {
        k = k + 16;
        if e < 4 { at = e; };
    };
    v[at] ^ k
}

fn no_first_limit_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    if v.len() < 4 {
        return 0;
    };
    let mut at = 0;
    let mut k = 0;
    if a > 0 {
        k = k + 1;
        if a < 5 { at = a; };
    };
    if b > 0 {
        k = k + 2;
        if b < 4 { at = b; };
    };
    if c > 0 {
        k = k + 4;
        if c < 4 { at = c; };
    };
    if d > 0 {
        k = k + 8;
        if d < 4 { at = d; };
    };
    if e > 0 {
        k = k + 16;
        if e < 4 { at = e; };
    };
    v[at] ^ k
}

fn no_last_limit_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    if v.len() < 4 {
        return 0;
    };
    let mut at = 0;
    let mut k = 0;
    if a > 0 {
        k = k + 1;
        if a < 4 { at = a; };
    };
    if b > 0 {
        k = k + 2;
        if b < 4 { at = b; };
    };
    if c > 0 {
        k = k + 4;
        if c < 4 { at = c; };
    };
    if d > 0 {
        k = k + 8;
        if d < 4 { at = d; };
    };
    if e > 0 {
        k = k + 16;
        if e < 5 { at = e; };
    };
    v[at] ^ k
}

fn yes_lengths_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    if v.len() == 0 {
        return 0;
    };
    let mut at = 0;
    let mut k = 0;
    if a > 0 {
        k = k + 1;
        if a < v.len() { at = a; };
    };
    if b > 0 {
        k = k + 2;
        if b < v.len() { at = b; };
    };
    if c > 0 {
        k = k + 4;
        if c < v.len() { at = c; };
    };
    if d > 0 {
        k = k + 8;
        if d < v.len() { at = d; };
    };
    if e > 0 {
        k = k + 16;
        if e < v.len() { at = e; };
    };
    v[at] ^ k
}

fn no_first_length_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    if v.len() == 0 {
        return 0;
    };
    let mut at = 0;
    let mut k = 0;
    if a > 0 {
        k = k + 1;
        if a <= v.len() { at = a; };
    };
    if b > 0 {
        k = k + 2;
        if b < v.len() { at = b; };
    };
    if c > 0 {
        k = k + 4;
        if c < v.len() { at = c; };
    };
    if d > 0 {
        k = k + 8;
        if d < v.len() { at = d; };
    };
    if e > 0 {
        k = k + 16;
        if e < v.len() { at = e; };
    };
    v[at] ^ k
}

fn no_last_length_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    if v.len() == 0 {
        return 0;
    };
    let mut at = 0;
    let mut k = 0;
    if a > 0 {
        k = k + 1;
        if a < v.len() { at = a; };
    };
    if b > 0 {
        k = k + 2;
        if b < v.len() { at = b; };
    };
    if c > 0 {
        k = k + 4;
        if c < v.len() { at = c; };
    };
    if d > 0 {
        k = k + 8;
        if d < v.len() { at = d; };
    };
    if e > 0 {
        k = k + 16;
        if e <= v.len() { at = e; };
    };
    v[at] ^ k
}

fn no_test_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    let mut k = 0;
    if a > 0 && v.len() < 4 {
        return 0;
    };
    if a > 1 { k = k + 1; };
    if b > 1 { k = k + 2; };
    if c > 1 { k = k + 4; };
    if d > 1 { k = k + 8; };
    if e > 1 { k = k + 16; };
    v[3] ^ k
}

fn no_test_of_equal_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    let mut k = 0;
    if a > 0 && v.len() < 4 {
        return 0;
    };
    if a > 1 { k = 0; };
    if b > 1 { k = 0; };
    if c > 1 { k = 0; };
    if d > 1 { k = 0; };
    if e > 1 { k = 0; };
    v[3] ^ k
}

fn no_other_test_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    let mut k = 0;
    if v.len() < 4 && a > 0 {
        return 0;
    };
    if a > 1 { k = k + 1; };
    if b > 1 { k = k + 2; };
    if c > 1 { k = k + 4; };
    if d > 1 { k = k + 8; };
    if e > 1 { k = k + 16; };
    v[3] ^ k
}

fn no_other_test_of_equal_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    let mut k = 0;
    if v.len() < 4 && a > 0 {
        return 0;
    };
    if a > 1 { k = 0; };
    if b > 1 { k = 0; };
    if c > 1 { k = 0; };
    if d > 1 { k = 0; };
    if e > 1 { k = 0; };
    v[3] ^ k
}

fn yes_many_ways(v: Vec[Int], n: Int) -> Int {
    let mut at = 0;
    if n > 0 { at = at + 1; };
    if n > 1 { at = at + 1; };
    if n > 2 { at = at + 1; };
    if n > 3 { at = at + 1; };
    if n > 4 { at = at + 1; };
    if n > 5 { at = at + 1; };
    if at < v.len() { v[at] } else { 0 }
}

fn yes_many_ways_with_the_length(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    let mut at = v.len();
    if a > 0 && a < v.len() { at = a; };
    if b > 0 && b < v.len() { at = b; };
    if c > 0 && c < v.len() { at = c; };
    if d > 0 && d < v.len() { at = d; };
    if e > 0 && e < v.len() { at = e; };
    let mut last = 0;
    for i in 0..at {
        last = v[i];
    };
    last
}

fn no_one_of_many_ways(v: Vec[Int], a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {
    let mut at = v.len();
    if a > 0 && a < v.len() { at = a; };
    if b > 0 && b < v.len() { at = b; };
    if c > 0 && c < v.len() { at = c; };
    if d > 0 && d < v.len() { at = d; };
    if e > 0 && e <= v.len() { at = e; };
    let mut last = 0;
    for i in 0..=at {
        last = v[i];
    };
    last
}

// `Bool` results and matches in clauses.

// The value of `found` says nothing about `at`, so a caller knows only the clause.
fn is_index(v: Vec[Int], at: Int) -> Bool ensures !result || (0 <= at && at < v.len()) {
    let mut found = false;
    for i in 0..v.len() {
        if i == at {
            found = true;
        };
    };
    found
}

fn is_outside(v: Vec[Int], at: Int) -> Bool ensures result || (0 <= at && at < v.len()) {
    at < 0 || at >= v.len()
}

fn yes_place_of(v: Vec[Int], x: Int) -> Option[Int]
    ensures match result { Some(n) => n >= 0 && n < v.len(), None => true }
{
    for i in 0..v.len() {
        if v[i] == x {
            return Some(i);
        };
    };
    None
}

fn no_place_of(v: Vec[Int], x: Int) -> Option[Int]
    ensures match result { Some(n) => n < v.len(), None => true }
{
    // The clause is true, but the walk does not know squares.
    if x >= 0 && x.saturating_mul(x) < v.len() { Some(x) } else { None }
}

fn yes_true_says_something(v: Vec[Int], n: Int) -> Int {
    if is_index(v, n) { v[n] } else { 0 }
}

fn yes_false_says_something(v: Vec[Int], n: Int) -> Int {
    if is_outside(v, n) {
        return 0;
    };
    v[n]
}

fn yes_a_name_for_the_result(v: Vec[Int], n: Int) -> Int {
    let is_there = is_index(v, n);
    if n > 1 && is_there { v[n - 1] } else { 0 }
}

fn no_false_says_nothing(v: Vec[Int], n: Int) -> Int {
    if is_index(v, n) { 0 } else { v[n] }
}

fn no_true_says_nothing(v: Vec[Int], n: Int) -> Int {
    if is_outside(v, n) { v[n] } else { 0 }
}

fn yes_the_number_in_a_result(v: Vec[Int], n: Int) -> Int {
    match yes_place_of(v, n) { Some(at) => v[at], None => 0 }
}

fn no_the_next_number(v: Vec[Int], n: Int) -> Int {
    match yes_place_of(v, n) { Some(at) => v[at + 1], None => 0 }
}

// The invariant of a struct.

fn yes_new_struct(n: Int) -> Int {
    if n < 0 || n > 100 {
        return 0;
    };
    let window = Window { low: 0, high: n };
    window.high - window.low
}

fn yes_after_a_change() -> Int {
    let mut window = Window { low: 0, high: 1 };
    window.widen();
    window.high - window.low + 1
}

fn no_broken_by_a_change(n: Int) -> Int {
    let mut window = Window { low: 0, high: 1 };
    window.high = n;
    window.high - window.low
}

fn yes_after_the_check_of_a_change() -> Int {
    let mut window = Window { low: 0, high: 1 };
    for _ in 0..3 {
        window.widen();
    };
    100 / (window.high - window.low + 1)
}

struct Holder {
    window: Window,
}

struct Frame {
    window: Window,
}

impl Frame {
    fn set_window(&mut self, window: Window) -> () {
        self.window = window;
    }
}

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

// A panic in the change of a `Holder` leaves a window whose invariant is false, and this
// method sees it. So the next two functions do stop then.
impl Drop[Holder] {
    fn drop(self: Holder) -> () effects { io } capabilities { io } {
        if self.window.high != -1 {
            return;
        };
        let window = self.window;
        match panic.catch(|| no_other_window(window)) {
            Ok(_) => (),
            Err(_) => println_str("a broken window"),
        };
        match panic.catch(|| no_window_in_a_method(window)) {
            Ok(_) => (),
            Err(_) => println_str("a broken window"),
        };
        match panic.catch(|| no_window_of_a_method(window)) {
            Ok(_) => (),
            Err(_) => println_str("a broken window"),
        };
    }
}

fn no_other_window(other: Window) -> Int {
    let mut window = Window { low: 0, high: 1 };
    let mut last = 0;
    for _ in 0..2 {
        last = 100 / (window.high - window.low + 1);
        window = other;
    };
    last
}

fn no_window_of_a_method(other: Window) -> Int {
    let mut frame = Frame { window: Window { low: 0, high: 1 } };
    frame.set_window(other);
    100 / (frame.window.high - frame.window.low + 1)
}

fn no_window_in_a_method(other: Window) -> Int {
    let mut window = Window { low: 0, high: 1 };
    window.become(other);
    100 / (window.high - window.low + 1)
}

fn no_window_of_an_argument(other: Window) -> Int {
    other.high - other.low
}

fn break_window(n: Int) -> Int effects { io } capabilities { io } {
    let mut holder = Holder { window: Window { low: 0, high: 5 } };
    holder.window.high = n;
    no_window_of_an_argument(holder.window)
}

// Operators.

fn yes_bits(v: Vec[Int], n: Int) -> Int {
    if v.len() < 4 {
        return 0;
    };
    let low = n & 3;
    let high = (n >>> 62) & 3;
    v[low] ^ v[high] ^ v[(low | high) & 3] ^ v[low % 4]
}

fn yes_bytes(a: UInt8, b: UInt8) -> Int {
    let (a, b) = (a as Int, b as Int);
    a * 256 + (b | 1) + (a << 8) + (a ^ b) + a / 16 * b
}

fn no_a_negative_rest(v: Vec[Int], n: Int) -> Int {
    if v.len() < 4 { 0 } else { v[n % 4] }
}

fn no_more_bits(v: Vec[Int], n: Int) -> Int {
    if v.len() < 4 { 0 } else { v[(n & 3) | 4] }
}

fn no_the_largest_product(a: Int, b: Int) -> Int {
    if a < 0 || a > 7 || b < 0 || b > 7 { 0 } else { 100 / (49 - a * b) }
}

fn no_the_largest_rest(n: Int) -> Int {
    100 / (3 - n % 4)
}

fn no_all_bits_of_a_shift(n: Int) -> Int {
    100 / (3 - (n >>> 62))
}

fn no_lost_bits(n: Int) -> Int {
    if n > 0 { 100 / (n << 2) } else { 0 }
}

fn no_large_product(a: Int, b: Int) -> Int {
    if a < 0 || b < 0 { 0 } else { a * b }
}

fn ones(count: Int) -> Vec[Int] {
    let mut out: Vec[Int] = [];
    for _ in 0..count {
        out = vec.push(out, 1);
    };
    out
}

fn run(case: Int, v: Vec[Int], n: Int, m: Int) -> Int {
    match case {
        0 => yes_up_to_a_name(v) + yes_down(v) + yes_from_both_ends(v) + yes_search(v, n),
        1 => yes_new_elements(v).len() + yes_a_list_that_grows(v) + yes_after_a_list_that_grew(v),
        2 => yes_a_field(v) + yes_place_of_the_largest(v) + yes_some_rounds_do_nothing(v),
        3 => no_step_of_two(v),
        4 => no_second_round(v, n),
        5 => no_third_round(v, n),
        6 => no_other_end(v, n),
        7 => no_a_list_that_grows_sometimes(v),
        8 => no_a_list_that_gets_shorter(v),
        9 => yes_after_a_break(v, n) + no_after_a_break(v, n),
        10 => no_after_a_continue(v, n),
        11 => no_change_in_an_inner_loop(v, n),
        12 => no_change_of_a_field_in_a_loop(v, n),
        13 => yes_many_ways(v, n),
        14 => yes_many_ways_with_the_length(v, n, m, n - 1, m - 1, 2),
        15 => no_one_of_many_ways(v, n, m, n - 1, m - 1, n),
        16 => match no_place_of(v, n) { Some(it) => it, None => 0 },
        17 => yes_true_says_something(v, n) + yes_false_says_something(v, n),
        18 => yes_a_name_for_the_result(v, n) + yes_the_number_in_a_result(v, n),
        19 => no_false_says_nothing(v, n),
        20 => no_true_says_nothing(v, n),
        21 => no_the_next_number(v, n),
        22 => yes_new_struct(n) + yes_after_a_change() + yes_after_the_check_of_a_change(),
        23 => no_broken_by_a_change(n),
        24 => yes_bits(v, n * 7) + yes_bytes(200u8, 255u8) + yes_bytes(255u8, 255u8),
        25 => no_a_negative_rest(v, n),
        26 => no_more_bits(v, n),
        27 => no_a_list_in_a_field(v),
        28 => no_the_largest_product(n, n),
        29 => no_the_largest_rest(n),
        30 => no_all_bits_of_a_shift(n),
        31 => no_sum_of_0_in_many_ways(v, n, m, n, m, n) + no_low_limit_of_many_ways(v, n, m, n, m, n) + no_lost_bits(if n == 1 { 4611686018427387904 } else { n }),
        32 => yes_sums_of_many_ways(ones(28 + n), m, n, m, n, m),
        33 => no_sums_of_many_ways(ones(28 + n), m, n, m, n, m),
        34 => yes_limits_of_many_ways(v, n, 0, 0, 0, m),
        35 => no_first_limit_of_many_ways(v, n, 0, 0, 0, m),
        36 => no_last_limit_of_many_ways(v, n, 0, 0, 0, m),
        37 => yes_lengths_of_many_ways(v, n, 0, 0, 0, m),
        38 => no_first_length_of_many_ways(v, n, 0, 0, 0, m),
        39 => no_last_length_of_many_ways(v, n, 0, 0, 0, m),
        40 => no_test_of_many_ways(v, n, 0, 0, 0, m),
        41 => no_test_of_equal_ways(v, n, 0, 0, 0, m),
        42 => no_other_test_of_many_ways(v, n, 0, 0, 0, m),
        43 => no_other_test_of_equal_ways(v, n, 0, 0, 0, m),
        _ => no_large_product(n * 4000000000, m * 4000000000),
    }
}

fn main() -> Int effects { io, panic } capabilities { io } {
    let lists: Vec[Vec[Int]] = [[], [4], [1, 4], [3, 2, 1], [2, 0, 3, 1], [5, 4, 3, 2, 1, 0]];
    let mut results = 0;
    let mut panics = 0;
    for case in 0..45 {
        for v in lists {
            for n in -2..8 {
                for m in -1..5 {
                    match panic.catch(|| run(case, v, n, m)) {
                        Ok(_) => { results += 1; },
                        Err(_) => { panics += 1; },
                    };
                };
            };
        };
    };
    match panic.catch(|| break_window(-1)) {
        Ok(_) => println_str("no panic"),
        Err(_) => println_str("a panic"),
    };
    println_str(f"{results} results, {panics} panics");
    0
}
"#;

#[test]
fn the_limits_of_loops_results_and_structs_are_known() {
    assert_answers(LIMITS);
}

#[test]
fn the_proofs_are_right_in_a_run() {
    let printed = assert_right_in_a_run(LIMITS);
    assert_eq!(printed.matches("a broken window\n").count(), 3, "{printed}");
}

const OPERATORS: [&str; 9] = ["*", "/", "%", "&", "|", "^", "<<", ">>", ">>>"];
const TYPES: [&str; 4] = ["Int8", "UInt8", "Int", "UInt64"];
/// Conditions about the operands `a` and `b`.
const CONDITIONS: [&str; 8] = [
    "true",
    "a >= zero && b >= zero",
    "a < zero && b < zero",
    "a < zero && b > zero",
    "a >= zero && b < zero",
    "a >= zero && a <= seven && b >= zero && b <= seven",
    "b == two",
    "b == two && a > two",
];

/// For each operator, type and condition, a function with the result `r` that divides by zero
/// when `r` is one of many values. Where the compiler says that it never is, a program with
/// `LIYANA_CHECK_PROOFS=1` finds a wrong proof.
fn all_operators() -> String {
    let mut functions = String::new();
    let mut calls = String::new();
    let mut count = 0;
    for ty in TYPES {
        let mut of_type = String::new();
        for op in OPERATORS {
            for condition in CONDITIONS {
                let others = ["zero", "a", "b", "seven", "two"];
                let questions = others.iter().enumerate().flat_map(|(at, other)| {
                    ["<", ">", "=="].iter().enumerate().map(move |(kind, compared)| {
                        let ask = at * 3 + kind;
                        format!("        {ask} => if r {compared} {other} {{ 100 / half(0) }} else {{ 0 }},\n")
                    })
                });
                let questions = questions.collect::<String>();
                functions.push_str(&format!(
                    "fn rule{count}(a: {ty}, b: {ty}, ask: Int) -> Int {{
    let zero: {ty} = 0;
    let two: {ty} = 2;
    let seven: {ty} = 7;
    if !({condition}) {{
        return 0;
    }};
    let r = a {op} b;
    match ask {{
{questions}        _ => 0,
    }}
}}

"
                ));
                of_type.push_str(&format!("        {count} => rule{count}(a, b, ask),\n"));
                count += 1;
            }
        }
        let first = count - OPERATORS.len() * CONDITIONS.len();
        let values = match ty {
            "Int8" => "[-128, -127, -7, -2, -1, 0, 1, 2, 3, 7, 8, 126, 127]",
            "UInt8" => "[0, 1, 2, 3, 7, 8, 127, 128, 254, 255]",
            "Int" => "[-9223372036854775807 - 1, -8, -1, 0, 1, 2, 5, 7, 63, 9223372036854775807]",
            _ => "[0, 1, 2, 5, 7, 63, 9223372036854775807, 18446744073709551615]",
        };
        functions.push_str(&format!(
            "fn run_{ty}(rule: Int, a: {ty}, b: {ty}, ask: Int) -> Int {{
    match rule {{
{of_type}        _ => 0,
    }}
}}

"
        ));
        calls.push_str(&format!(
            "    let values: Vec[{ty}] = {values};
    for rule in {first}..{count} {{
        for a in values {{
            for b in values {{
                for ask in 0..15 {{
                    match panic.catch(|| run_{ty}(rule, a, b, ask)) {{
                        Ok(_) => (),
                        Err(_) => {{ stopped += 1; }},
                    }};
                }};
            }};
        }};
    }};
"
        ));
    }
    format!(
        "import std.io;
import std.panic;
import std.range;
import std.vec;

fn half(n: Int) -> Int requires n >= 0 ensures 0 <= result && result <= n {{
    n / 2
}}

{functions}fn main() -> Int effects {{ io, panic }} capabilities {{ io }} {{
    let mut stopped = 0;
{calls}    println_str(f\"{{stopped}} questions with the answer yes\");
    0
}}
"
    )
}

/// Each rule about an operator, with the values at the ends of its type.
#[test]
fn each_limit_of_a_result_is_right() {
    let folder = program(&all_operators());
    let out = aic(&folder, &["run", "main.aic"], Some("1"));
    let errors = String::from_utf8_lossy(&out.stderr);
    let errors = errors.lines().rev().take(20).collect::<Vec<_>>();
    assert!(out.status.success(), "{errors:#?}\n{}", stdout(&out));
    let printed = stdout(&out);
    assert!(
        printed.ends_with(" questions with the answer yes\n") && !printed.starts_with("0 "),
        "{printed}"
    );
}
