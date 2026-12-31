//! Arguments that functions of `std` cannot use: a `requires` clause names each one, and
//! every other argument has a result or an error value.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use liyana::ast::Item;
use tempfile::tempdir;

mod support;

use support::library::driver::run_frontend;

const MOST: &str = "9223372036854775807";
const LEAST: &str = "-9223372036854775808";

/// The function, a call that breaks its clause, and what `liyana check` says after
/// "'<function>' requires". `$MOST` and `$LEAST` are the limits of `Int`. The compiler
/// does not know what `hidden(n)` is, so such a call fails when the program runs.
const WRONG_CALLS: &[(&str, &str, &str)] = &[
    (
        "repeat",
        "string.repeat(\"a\", hidden(0 - 1))",
        "`count >= 0`, but `count` is `-1` here",
    ),
    (
        "float_to_fixed",
        "string.float_to_fixed(1.5, hidden(-1))",
        "`decimals >= 0`, but `decimals` is `-1` here",
    ),
    (
        "float_to_precision",
        "string.float_to_precision(1.5, hidden(0))",
        "`digits >= 1`, but `digits` is `0` here",
    ),
    (
        "float_to_exponent",
        "string.float_to_exponent(1.5, hidden(-1))",
        "`decimals >= 0`, but `decimals` is `-1` here",
    ),
    (
        "abs_int",
        "time.abs_int(hidden($LEAST))",
        "`value > $LEAST`, but `value` is `$LEAST` here",
    ),
    (
        "floor_div",
        "time.floor_div(7, hidden(0))",
        "`divisor != 0`, but `divisor` is `0` here",
    ),
    (
        "floor_div",
        "time.floor_div(hidden($LEAST), hidden(-1))",
        "`(divisor != -1) || (value > $LEAST)`, but `divisor` is `-1` and `value` is `$LEAST` here",
    ),
    (
        "floor_mod",
        "time.floor_mod(7, hidden(0))",
        "`divisor != 0`, but `divisor` is `0` here",
    ),
    (
        "to_epoch_days",
        "time.to_epoch_days(hidden($MOST), 1, 1)",
        "`year <= 25000000000000000`, but `year` is `$MOST` here",
    ),
    (
        "to_epoch_days",
        "time.to_epoch_days(2026, 1, hidden($LEAST))",
        "`day >= -90000000000000000`, but `day` is `$LEAST` here",
    ),
    (
        "to_utc_millis",
        "time.to_utc_millis(far)",
        "`value.year <= 300000000`, but `value.year` is `$MOST` here",
    ),
    (
        "add_days",
        "time.add_days(far, 1)",
        "`value.year <= 300000000`, but `value.year` is `$MOST` here",
    ),
    (
        "add_hours",
        "time.add_hours(far, 1)",
        "`value.year <= 300000000`, but `value.year` is `$MOST` here",
    ),
    (
        "diff_seconds",
        "time.diff_seconds(far, epoch)",
        "`a.year <= 300000000`, but `a.year` is `$MOST` here",
    ),
    (
        "diff_days",
        "time.diff_days(epoch, far)",
        "`b.year <= 300000000`, but `b.year` is `$MOST` here",
    ),
    (
        "Gen::int_in",
        "gen.int_in(hidden(5), 1)",
        "`low <= high`, but `low` is `5` and `high` is `1` here",
    ),
    (
        "Gen::pick",
        "gen.pick(hidden(0))",
        "`count > 0`, but `count` is `0` here",
    ),
];

/// Functions whose clause is about a private field, so no program can write the wrong value.
/// `tests/handle_cleanup_tests.rs` breaks the one of `tl_get` with a `thread_local` that failed.
const WRONG_PRIVATE_VALUES: [&str; 1] = ["tl_get"];

const IMPORTS: &str = "import std.concurrent;
import std.io;
import std.iterator;
import std.net;
import std.panic;
import std.range;
import std.string;
import std.testing;
import std.time;
import std.vec;
import std.buffer;
import std.bytes;
";

fn with_limits(text: &str) -> String {
    text.replace("$MOST", MOST).replace("$LEAST", LEAST)
}

/// Runs a program and returns its output.
fn run(source: &str) -> String {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    fs::write(&file, source).expect("write program");
    let output = Command::new(support::liyana())
        .arg("run")
        .arg(&file)
        .env("LIYANA_BACKTRACE", "0")
        .output()
        .expect("run aic");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}\n{stderr}\n{source}");
    stdout.into_owned()
}

/// A program with the function `case_<n>` for each call. `year` is the year of `far`.
fn program(calls: &[String], year: &str, main: &str) -> String {
    let mut source = format!("{IMPORTS}fn hidden(n: Int) -> Int {{ string.len(\"\") + n }}\n");
    for (at, call) in calls.iter().enumerate() {
        source += &format!(
            "fn case_{at}() -> Int {{
    let mut gen = testing.seeded_gen(7u64);
    let epoch = time.from_utc_millis(0, 0);
    let far = DateTime {{ year: {year}, month: 1, day: 1, hour: 0, minute: 0, second: 0, millisecond: 0, offset_minutes: 0 }};
    let _ = {call};
    0
}}
"
        );
    }
    source +=
        &format!("fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n{main}    0\n}}\n");
    with_limits(&source)
}

#[test]
fn check_finds_a_call_that_a_function_of_std_cannot_do() {
    // `hidden(n)` without the function.
    let plain = |call: &str| -> String {
        let mut parts = call.split("hidden(");
        let mut text = parts.next().unwrap_or_default().to_string();
        for part in parts {
            text += &part.replacen(')', "", 1);
        }
        text
    };
    let calls: Vec<_> = WRONG_CALLS.iter().map(|it| plain(it.1)).collect();
    let source = program(&calls, "$MOST", "");
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    fs::write(&file, &source).expect("write program");
    let front = run_frontend(&file).expect("frontend");
    let found = front.diagnostics.iter().filter(|it| it.is_error());
    let found: Vec<_> = found
        .map(|it| format!("{} {}", it.code, it.message))
        .collect();
    let want: Vec<_> = WRONG_CALLS
        .iter()
        .map(|(name, _, clause)| with_limits(&format!("E4006 '{name}' requires {clause}")))
        .collect();
    assert_eq!(found, want, "{source}");
}

#[test]
fn a_wrong_argument_that_only_the_run_knows_breaks_the_clause() {
    let calls: Vec<_> = WRONG_CALLS.iter().map(|it| it.1.to_string()).collect();
    let main: String = (0..calls.len())
        .map(|at| {
            format!(
                "    println_str(match panic.catch(case_{at}) {{ Ok(_) => \"no panic\", Err(info) => info.message }});\n"
            )
        })
        .collect();
    let output = run(&program(&calls, "hidden($MOST)", &main));
    let want = WRONG_CALLS.iter().map(|(name, _, _)| {
        format!("contract_violation{{kind:requires,owner:{name}}}: requires failed in {name}")
    });
    assert_eq!(output.lines().collect::<Vec<_>>(), want.collect::<Vec<_>>());
}

/// A new clause in `std` needs a call in `WRONG_CALLS`, or a test of its own.
#[test]
fn each_function_of_std_with_a_clause_has_a_wrong_call() {
    let std = Path::new(env!("CARGO_MANIFEST_DIR")).join("std");
    let mut with_clause = BTreeSet::new();
    for entry in fs::read_dir(std).expect("read std") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|it| it != "aic") {
            continue;
        }
        let source = fs::read_to_string(&path).expect("read module");
        let (program, _) = support::library::parser::parse(&source, &path.to_string_lossy());
        for item in program.expect("module").items {
            let (functions, owner) = match item {
                Item::Function(function) => (vec![function], String::new()),
                Item::Impl(block) => (block.methods, format!("{}::", block.trait_name)),
                _ => continue,
            };
            let checked = functions.iter().filter(|it| it.requires.is_some());
            with_clause.extend(checked.map(|it| format!("{owner}{}", it.name)));
        }
    }
    let tried = WRONG_CALLS
        .iter()
        .map(|it| it.0)
        .chain(WRONG_PRIVATE_VALUES);
    let tried: BTreeSet<_> = tried.map(str::to_string).collect();
    assert_eq!(with_clause, tried);
}

/// The calendar went through the years one by one, so these calls ran for days or panicked.
#[test]
fn the_calendar_has_a_result_for_every_number() {
    let calls = [
        (
            "time.date_from_epoch_days($MOST)",
            "25252734927768524-7-27 0:0:0.0",
        ),
        (
            "time.date_from_epoch_days($LEAST)",
            "-25252734927764585-6-7 0:0:0.0",
        ),
        (
            "time.add_days(base, $MOST)",
            "25252734927768578-9-24 23:30:1.2",
        ),
        (
            "time.add_days(base, $LEAST)",
            "-25252734927764531-8-4 23:30:1.2",
        ),
        ("time.add_days(base, -1)", "2024-2-28 23:30:1.2"),
        ("time.add_days(base, 146097)", "2424-2-29 23:30:1.2"),
        (
            "time.add_hours(base, $MOST)",
            "1052197288658963-12-9 6:30:1.2",
        ),
        (
            "time.add_hours(base, $LEAST)",
            "-1052197288654916-5-22 15:30:1.2",
        ),
        ("time.add_hours(base, 1)", "2024-3-1 0:30:1.2"),
        (
            "time.from_utc_millis($MOST, 0)",
            "292278994-8-17 7:12:55.807",
        ),
        (
            "time.from_utc_millis($LEAST, 0)",
            "-292275055-5-16 16:47:4.192",
        ),
        (
            "time.from_utc_millis($MOST, $MOST)",
            "17536913756610-4-17 1:19:55.807",
        ),
    ];
    let mut source = format!(
        "{IMPORTS}fn text(v: DateTime) -> String {{ f\"{{v.year}}-{{v.month}}-{{v.day}} {{v.hour}}:{{v.minute}}:{{v.second}}.{{v.millisecond}}\" }}
fn main() -> Int effects {{ io }} capabilities {{ io }} {{
    let base = DateTime {{ year: 2024, month: 2, day: 29, hour: 23, minute: 30, second: 1, millisecond: 2, offset_minutes: 90 }};
"
    );
    for (call, _) in calls {
        source += &format!("    println_str(text({call}));\n");
    }
    source += r#"
    let last = time.from_utc_millis($MOST, 0);
    let first = time.from_utc_millis($LEAST, 0);
    println_bool(time.to_utc_millis(last) == $MOST && time.to_utc_millis(first) == $LEAST);
    println_str(f"{time.diff_seconds(last, first)} {time.diff_days(first, last)}");
    println_bool(time.checked_utc_millis(DateTime { year: 292_278_995, month: 1, day: 1, hour: 0, minute: 0, second: 0, millisecond: 0, offset_minutes: 0 }).is_none());
    println_bool(time.checked_utc_millis(DateTime { year: 2026, month: 1, day: 1, hour: $MOST, minute: 0, second: 0, millisecond: 0, offset_minutes: 0 }).is_none());
    println_str(f"{time.floor_mod($LEAST, -1)} {time.floor_mod($LEAST, 7)} {time.floor_mod($MOST, $LEAST)}");
    println_str(f"{time.pad_year($LEAST)} {time.pad_unsigned($MOST, 2)} {time.format_offset($LEAST)}");
    0
}
"#;
    let output = run(&with_limits(&source));
    let mut want: Vec<_> = calls.iter().map(|it| it.1).collect();
    want.extend([
        "true",
        "18446744073709551 -213503982335",
        "true",
        "true",
        "0 6 -1",
        "-9223372036854775808 9223372036854775807 -153722867280912930:08",
    ]);
    assert_eq!(output.lines().collect::<Vec<_>>(), want);
}

/// Counts 800 years day by day, and compares each date with the formula.
#[test]
fn the_calendar_agrees_with_counting_the_days() {
    let source = format!(
        "{IMPORTS}{}",
        r#"
fn main() -> Int effects { io } capabilities { io } {
    let mut year = 1599;
    let mut month = 12;
    let mut day = 31;
    let mut week_day = time.day_of_week(time.date_from_epoch_days(-135141));
    let mut wrong = 0;
    for number in -135141..157054 {
        let date = time.date_from_epoch_days(number);
        let is_same = date.year == year && date.month == month && date.day == day;
        if !is_same || time.to_epoch_days(year, month, day) != number || time.day_of_week(date) != week_day {
            wrong += 1;
        };
        week_day = (week_day + 1) % 7;
        day += 1;
        if day > time.days_in_month(year, month) {
            day = 1;
            month += 1;
            if month > 12 {
                month = 1;
                year += 1;
            };
        };
    };
    println_str(f"{wrong} {year}-{month}-{day}");
    0
}
"#
    );
    assert_eq!(run(&source), "0 2400-1-1\n");
}

/// Large limits and timeouts mean "all that there is" and "as long as it takes".
#[test]
fn a_very_large_limit_is_no_fault() {
    let source = format!(
        "{IMPORTS}{}",
        r#"
fn size(got: Result[Bytes, NetError]) -> Int { match got { Ok(data) => bytes.byte_len(data), Err(_) => -1 } }
fn main() -> Int effects { io, net, time, concurrency, env } capabilities { io, net, time, concurrency, env } {
    let most = $MOST;
    let Ok(listener) = net.tcp_listen("127.0.0.1:0") else { return 1; };
    let Ok(address) = net.tcp_local_addr(listener) else { return 2; };
    let Ok(out) = net.tcp_connect(address, most) else { return 3; };
    let Ok(peer) = net.tcp_accept(listener, most) else { return 4; };
    let _ = net.tcp_send(out, string.string_to_bytes("12345678"));
    println_int(size(net.tcp_stream_recv_exact(peer, 5, most)));
    println_int(size(net.tcp_recv(peer, most, most)));
    let _ = net.tcp_send(out, string.string_to_bytes("1234"));
    println_int(size(net.async_tcp_recv(peer, most, most)));
    let Ok(first) = net.udp_bind("127.0.0.1:0") else { return 5; };
    let Ok(second) = net.udp_bind("127.0.0.1:0") else { return 6; };
    let Ok(to) = net.udp_local_addr(second) else { return 7; };
    let _ = net.udp_send_to(first, to, string.string_to_bytes("123"));
    println_int(match net.udp_recv_from(second, most, most) { Ok(packet) => bytes.byte_len(packet.payload), Err(_) => -1 });
    println_bool(time.deadline_after_ms(most) == most);

    println_int([1, 2, 3].iter().skip(most).collect().len());
    println_int([1, 2, 3].iter().skip(1).skip(1).collect().len());
    println_int([1, 2, 3].iter().take(most).collect().len());
    println_bool(range.slice_bounds(3, 0, Some(most), true).is_none());
    println_bool(range.slice_bounds(3, 1, Some(2), true).is_some());
    let data = buffer.new_buffer(4);
    println_bool(buffer.buf_slice(data, most, most).is_err());
    0
}
"#
    );
    let output = run(&with_limits(&source));
    let want = [
        "5", "3", "4", "3", "true", "0", "1", "3", "true", "true", "true",
    ];
    assert_eq!(output.lines().collect::<Vec<_>>(), want);
}

/// Before, the data was on its way when the function looked at the time.
#[test]
fn a_send_with_a_wrong_timeout_sends_nothing() {
    let source = format!(
        "{IMPORTS}{}",
        r#"
fn main() -> Int effects { io, net, concurrency } capabilities { io, net, concurrency } {
    let Ok(listener) = net.tcp_listen("127.0.0.1:0") else { return 1; };
    let Ok(address) = net.tcp_local_addr(listener) else { return 2; };
    let Ok(out) = net.tcp_connect(address, 1000) else { return 3; };
    let Ok(peer) = net.tcp_accept(listener, 1000) else { return 4; };
    let data = string.string_to_bytes("wrong");
    println_bool(match net.async_tcp_send(out, data, -1) { Err(InvalidInput) => true, _ => false });
    let _ = net.async_tcp_send(out, string.string_to_bytes("right"), 1000);
    println_str(match net.tcp_recv(peer, 100, 1000) { Ok(got) => string.bytes_to_string_lossy(got), Err(_) => "" });
    0
}
"#
    );
    assert_eq!(run(&source), "true\nright\n");
}
