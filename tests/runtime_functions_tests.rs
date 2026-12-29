//! The C runtime without a compiler around it. `tests/runtime/` has the programs.

use std::path::Path;
use std::process::Command;

use tempfile::tempdir;

/// Builds `tests/runtime/<program>.c` together with the runtime, runs it once for each
/// expected line, with the arguments in front of it, and compares what it prints.
fn assert_prints(program: &str, options: &[&str], runs: &[(&[&str], &str)]) {
    assert_prints_with(program, options, &[], runs);
}

/// The same with more libraries.
fn assert_prints_with(
    program: &str,
    options: &[&str],
    libraries: &[&str],
    runs: &[(&[&str], &str)],
) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = tempdir().expect("tempdir");
    // `small_blocks.c` is the last part of the runtime, see `src/codegen/runtime.rs`.
    let parts = ["part01", "part02", "part03", "part04", "part05"];
    let runtime: String = [&parts[..], &["json_path", "json_read", "small_blocks"]]
        .concat()
        .iter()
        .map(|part| root.join(format!("src/codegen/runtime/{part}.c")))
        .map(|file| std::fs::read_to_string(file).expect("read the runtime"))
        .collect();
    std::fs::write(dir.path().join("runtime.c"), runtime).expect("write the runtime");

    let binary = dir.path().join(program);
    let build = Command::new("clang")
        .args(["-std=c11", "-O1", "-g", "-w", "-fexceptions"])
        .args(options)
        .arg("-I")
        .arg(dir.path())
        .arg(root.join(format!("tests/runtime/{program}.c")))
        .args(libraries)
        .args(["-lm", "-lpthread", "-o"])
        .arg(&binary)
        .output()
        .expect("run clang");
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    for (args, text) in runs {
        let run = Command::new(&binary)
            .args(*args)
            .output()
            .expect("run the program");
        // For `--nocapture`: what a program measured.
        print!("{}", String::from_utf8_lossy(&run.stderr));
        assert_eq!(
            (
                String::from_utf8_lossy(&run.stdout).as_ref(),
                run.status.code()
            ),
            (*text, Some(0)),
            "{options:?} {args:?}: {}",
            String::from_utf8_lossy(&run.stderr)
        );
    }
}

/// A change of width when growing and shrinking, and all four threads crossing it.
#[cfg(unix)]
#[test]
fn map_index_numbers_survive_rebuilds() {
    let runs: &[(&[&str], &str)] = &[(&[], "map released\n")];
    assert_prints(
        "map_index",
        &[
            "-DAIC_RT_CHECK_LEAKS",
            "-fno-sanitize-recover=all",
            "-fsanitize=address,undefined",
        ],
        runs,
    );
    assert_prints("map_index", &["-fsanitize=thread"], runs);
}

/// `file_sync` and `sync_dir` call the system, and an error of it stays (#747).
#[cfg(unix)]
#[test]
fn a_sync_reaches_the_system_and_keeps_its_error() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().to_str().expect("a UTF-8 path");
    assert_prints(
        "file_sync",
        &["-fno-sanitize-recover=all", "-fsanitize=address,undefined"],
        &[(&[path], "on disk\n")],
    );
}

/// The functions that #571 replaced are in `compare_old.c`.
#[test]
fn faster_functions_give_the_old_results() {
    assert_prints(
        "compare_old",
        &["-fno-sanitize-recover=all", "-fsanitize=address,undefined"],
        &[(&[], "the same\n")],
    );
}

#[test]
fn string_search_limits_the_work_on_repeated_prefixes() {
    assert_prints(
        "search_work",
        &["-fno-sanitize-recover=all", "-fsanitize=address,undefined"],
        &[(&[], "bounded\n")],
    );
}

/// Threads that make, give away and end blocks (#618). A build with a sanitizer uses the
/// allocator of the system otherwise, so the option asks for the one of the runtime.
#[test]
fn small_blocks_have_one_owner_and_go_back() {
    let runs: &[(&[&str], &str)] = &[
        (&[], "fine\n"),
        (&["without pages"], "fine without pages\n"),
    ];
    assert_prints("small_blocks", &["-DAIC_RT_SMALL_BLOCKS=1"], runs);
    assert_prints(
        "small_blocks",
        &["-fsanitize=thread", "-DAIC_RT_HAS_SMALL_BLOCKS=1"],
        runs,
    );
}

/// Both POSIX search variants and the fallback for a host without POSIX regex.
#[test]
#[cfg(unix)]
fn regex_scans_release_every_match_and_the_engine() {
    for (option, expected) in [
        ("-DTEST_WITHOUT_STARTEND", "one scan\n"),
        ("-DAIC_RT_REGEX_NO_POSIX", "unsupported\n"),
    ] {
        assert_prints(
            "regex_scan",
            &[
                "-fno-sanitize-recover=all",
                "-fsanitize=address,undefined",
                option,
            ],
            &[(&[], expected)],
        );
    }
    assert_prints("regex_scan", &[], &[(&[], "one scan\n")]);
}

/// #731. Exercise both the POSIX cancellation path and normal teardown.
#[cfg(unix)]
#[test]
fn selections_unregister_after_send_close_timeout_and_cancellation() {
    let runs: &[(&[&str], &str)] = &[(&[], "all registrations removed\n")];
    assert_prints(
        "select_channels",
        &["-fno-sanitize-recover=all", "-fsanitize=address,undefined"],
        runs,
    );
    assert_prints("select_channels", &["-fsanitize=thread"], runs);
    assert_prints("select_channels", &["-DAIC_RT_CHECK_LEAKS=1"], runs);
}

/// Both native pollers and their poll fallback must tolerate descriptor reuse.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn async_network_readiness_stays_with_its_socket() {
    let runs: &[(&[&str], &str)] = &[(&[], "ordered reads and no stale events\n")];
    assert_prints(
        "async_reactor",
        &["-fno-sanitize-recover=all", "-fsanitize=address,undefined"],
        runs,
    );
    assert_prints("async_reactor", &["-fsanitize=thread"], runs);
    assert_prints("async_reactor", &["-DAIC_RT_CHECK_LEAKS"], runs);
}

/// 10,000 receives wait over TCP and 10,000 over TLS, without a thread for each (#753).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn one_thread_waits_for_twenty_thousand_connections() {
    assert_tls_prints("async_many", &[], "one thread for 20000 connections\n");
}

/// A handoff and a returned TLS byte both happen without incoming packets (#748).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_handoff_and_a_returned_byte_wake_blocking_readers() {
    let message = "readers woke without another byte\n";
    assert_tls_prints("tls_waits", &["-fsanitize=thread"], message);
    assert_tls_prints(
        "tls_waits",
        &["-fno-sanitize-recover=all", "-fsanitize=address,undefined"],
        message,
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn assert_tls_prints(program: &str, extra: &[&str], message: &str) {
    let flags = |kind| {
        let openssl = Command::new("pkg-config").args([kind, "openssl"]).output();
        let openssl = openssl.expect("run pkg-config");
        assert!(openssl.status.success(), "install the OpenSSL headers");
        String::from_utf8(openssl.stdout).expect("flags as text")
    };
    let (headers, libraries) = (flags("--cflags"), flags("--libs"));
    let mut options = vec!["-DAIC_RT_TLS_OPENSSL=1"];
    options.extend(headers.split_whitespace());
    options.extend_from_slice(extra);
    assert_prints_with(
        program,
        &options,
        &libraries.split_whitespace().collect::<Vec<_>>(),
        &[(&[], message)],
    );
}

/// Counts the calls of `poll`, and wakes threads in each kind of call (#748).
#[cfg(unix)]
#[test]
fn a_thread_that_waits_for_a_socket_sleeps_until_something_happens() {
    let runs: &[(&[&str], &str)] = &[(&[], "every thread woke\n")];
    assert_prints(
        "socket_waits",
        &["-fno-sanitize-recover=all", "-fsanitize=address,undefined"],
        runs,
    );
    assert_prints("socket_waits", &["-fsanitize=thread"], runs);
}

/// Count actual thread launches, force failures and race service completion against
/// close, cancellation and shutdown. No live TLS server is needed for these paths.
#[cfg(unix)]
#[test]
fn async_workers_reuse_threads_and_release_slots() {
    let runs: &[(&[&str], &str)] = &[(&[], "workers released\n")];
    assert_prints(
        "async_workers",
        &[
            "-DAIC_RT_CHECK_LEAKS",
            "-fno-sanitize-recover=all",
            "-fsanitize=address,undefined",
        ],
        runs,
    );
    assert_prints("async_workers", &["-fsanitize=thread"], runs);
}
