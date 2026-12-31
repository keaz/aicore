//! A private copy buffer never becomes the storage of a string a caller can keep.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use tempfile::tempdir;

mod support;

const WORKLOAD: &str = include_str!("../benchmarks/memory/streams/copy.liy");

fn build(dir: &Path, name: &str, source: &str, counted: bool) -> PathBuf {
    fs::write(dir.join("main.liy"), source).expect("source");
    let binary = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let mut command = Command::new(support::liyana());
    command
        .current_dir(dir)
        .args(["build", "--release", "main.liy", "-o"])
        .arg(&binary);
    if counted {
        command.arg("--count-memory");
    } else {
        command.env("LIYANA_CHECK_LEAKS", "1");
    }
    let output = command.output().expect("compile");
    assert!(output.status.success(), "{output:?}");
    binary
}

#[test]
fn short_lines_and_large_transfers_need_bounded_copy_storage() {
    let folder = tempdir().expect("a folder");
    let dir = folder.path();
    let binary = build(dir, "copy", WORKLOAD, true);
    let counts = dir.join("counts.json");
    let input = dir.join("input.bin");
    let run = |mode: &str, data: &[u8], total: usize, printed: &[u8]| {
        fs::write(&input, data).expect("input");
        let output = Command::new(&binary)
            .current_dir(dir)
            .arg(mode)
            .env("LIYANA_COUNT_MEMORY_OUTPUT", &counts)
            .stdin(fs::File::open(&input).expect("redirected input"))
            .output()
            .expect("run");
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{mode}: {err}");
        assert_eq!(err, total.to_string(), "{mode}");
        assert!(output.stdout == printed, "{mode}: stdout");
        if mode == "file" {
            assert!(fs::read(dir.join("output.bin")).expect("copy") == data);
        }
        let report: Value =
            serde_json::from_slice(&fs::read(&counts).expect("counts")).expect("JSON");
        fs::remove_file(&counts).expect("each case must produce fresh counts");
        assert_eq!(report["complete"], true);
        let count = |op: &str| report["counts"][op]["count"].as_u64().expect("count");
        assert_eq!(
            count("allocate") - count("bookkeeping") + count("reallocate"),
            count("free"),
            "{mode}"
        );
        (
            count("allocate"),
            report["counts"]["allocate"]["bytes"]
                .as_u64()
                .expect("bytes"),
        )
    };

    let tiny = b"x\n".repeat(8192);
    // Windows stdin uses text mode. The Unix pipe test also covers CRLF.
    let mut blocks = b"0123456789!\0\n".repeat(160000);
    blocks.push(b'z');
    for data in [&b""[..], b"x", &tiny, &blocks] {
        for mode in ["file", "stdin"] {
            let stdout = if mode == "stdin" { data } else { &[] };
            let (allocations, bytes) = run(mode, data, data.len(), stdout);
            // Includes the command line and, for files, two handles and an output buffer.
            assert!(
                allocations <= 20 && bytes < 32768,
                "{mode}: {allocations} allocations, {bytes} bytes"
            );
        }
    }
    let (_, bytes) = run("lines", &tiny, 8192, b"");
    assert!(
        bytes <= tiny.len() as u64 + 512,
        "short owned lines: {bytes}"
    );
    // Keep the first line across reads on either side of the short-line limit.
    for len in [0, 1, 127, 128, 129, 65537] {
        let mut mixed = b"kept\0line\r\n".to_vec();
        mixed.extend(vec![b'x'; len]);
        mixed.extend_from_slice(b"\rshort\nend");
        run("retain", &mixed, len + 5 + 3, b"kept\0line\n");
    }
}

#[cfg(unix)]
const CHECKS: &str = r#"
import std.concurrent;
import std.env;
import std.fs;
import std.io;
import std.net;
import std.string;
import std.time;

fn mock() -> Int effects { io } capabilities { io } {
    let text = string.repeat("tea\0\r\n", 20000);
    let _ = io.install_mock_reader(MockReader { lines: text });
    let Ok(total) = io.stream_copy(io.stdin_reader(), io.stdout_writer()) else { return 1; };
    let Ok(seen) = io.mock_writer_take(io.mock_stdout_writer()) else { return 2; };
    let Ok(empty) = io.stream_copy(io.stdin_reader(), io.stdout_writer()) else { return 3; };
    if total == string.byte_length(text) && seen == text && empty == 0 { 0 } else { 4 }
}

fn tcp(large: Bool) -> Result[Int, NetError] effects { concurrency, io, net } capabilities { concurrency, io, net } {
    let listener = net.tcp_listen("127.0.0.1:0")?;
    let client = net.tcp_connect(net.tcp_local_addr(listener)?, 5000)?;
    let server = net.tcp_accept(listener, 5000)?;
    net.tcp_close(listener)?;
    let text = if large { string.repeat("x", 8192) } else { "abc" };
    let Ok(_) = io.write_tcp_stream(client, text) else { return Ok(7); };
    net.tcp_close(client)?;
    let reader = io.tcp_reader(server, 1024, 5000);
    match io.stream_copy(reader, io.stdout_writer()) {
        Err(err) => {
            io.eprint_str(io.io_error_name(err));
            Ok(1)
        },
        Ok(_) => Ok(0),
    }
}

fn main() -> Int effects { concurrency, env, fs, io, net, time } capabilities { concurrency, env, fs, io, net, time } {
    let mode = env.arg_at(1).unwrap_or("");
    if mode == "mock" { return mock(); };
    if mode == "tcp" { return tcp(env.arg_at(2).unwrap_or("") == "large").unwrap_or(8); };
    let Ok(task) = concurrent.try_spawn(|| -> Int {
        io.stream_copy(io.stdin_reader(), io.stdout_writer()).unwrap_or(-1)
    }) else { return 5; };
    let second = task;
    while !fs.exists("cancel") { time.sleep_ms(5); };
    let signalled = concurrent.cancel_task(task).is_ok();
    io.eprint_str("cancelled");
    io.flush_stderr();
    if signalled && concurrent.join(second).is_err() { 0 } else { 6 }
}
"#;

#[cfg(unix)]
#[test]
fn a_copy_respects_mocks_first_line_cancellation_and_write_errors() {
    let folder = tempdir().expect("a folder");
    let dir = folder.path();
    let binary = build(dir, "copy", WORKLOAD, false);
    let checks = build(dir, "checks", CHECKS, false);
    let mock = Command::new(&checks)
        .current_dir(dir)
        .arg("mock")
        .env("LIYANA_TEST_NO_REAL_IO", "1")
        .env("LIYANA_TEST_IO_CAPTURE", "1")
        .output()
        .expect("mock copy");
    assert!(mock.status.success(), "{mock:?}");
    // A real pipe feeds stdin. A terminal keeps stdout line buffered. The
    // writer stays open until a complete line arrives or the timeout expires.
    let script = r#"
import os, pathlib, pty, resource, select, signal, subprocess, sys, tty
copy, checks = sys.argv[1:]
def expect(fd, text):
    seen = b''
    while len(seen) < len(text):
        assert select.select([fd], [], [], 15)[0], (text, seen)
        part = os.read(fd, len(text) - len(seen))
        assert part
        seen += part
    assert seen == text, (text, seen)
for command in [[copy, 'stdin'], [copy, 'echo'], [checks, 'cancel']]:
    master, terminal = pty.openpty()
    tty.setraw(terminal)
    child = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=terminal, stderr=subprocess.PIPE)
    os.close(terminal)
    try:
        child.stdin.write(b'x\n')
        child.stdin.flush()
        expect(master, b'x\n')
        if command[1] == 'cancel':
            pathlib.Path('cancel').touch()
            expect(child.stderr.fileno(), b'cancelled')
        child.stdin.close()
        status = child.wait(timeout=15)
        err = child.stderr.read()
        assert status == 0 and err == {'stdin': b'2', 'echo': b'1', 'cancel': b''}[command[1]], (command, status, err)
    finally:
        os.close(master)
        if child.poll() is None:
            child.kill()
        child.wait()
payload = b'hello\r\nworld\0' * 9000
out = subprocess.run([copy, 'stderr'], input=payload, capture_output=True, timeout=15)
assert out.returncode == 0 and out.stdout.strip() == str(len(payload)).encode() and out.stderr == payload
# An oversized write stops partway. A short buffered write fails only on flush.
for length, limit in [(65536, 13), (3, 0)]:
    def restrict():
        signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
        resource.setrlimit(resource.RLIMIT_FSIZE, (limit, resource.getrlimit(resource.RLIMIT_FSIZE)[1]))
    for mode in ['file', 'stdin', 'tcp']:
        command = [checks, 'tcp', 'large' if length > 3 else 'tiny'] if mode == 'tcp' else [copy, mode]
        pathlib.Path('input.bin').write_bytes(b'a' * length)
        with open('input.bin', 'rb') as source, open('out', 'wb') as destination:
            p = subprocess.run(command, stdin=source, stdout=destination, stderr=subprocess.PIPE,
                               preexec_fn=restrict, timeout=15)
        assert p.returncode == 1 and p.stderr == b'io.Io', (mode, length, p)
        path = pathlib.Path('output.bin' if mode == 'file' else 'out')
        assert len(path.read_bytes()) <= limit
"#;
    let result = Command::new("python3")
        .current_dir(dir)
        .arg("-c")
        .arg(script)
        .arg(&binary)
        .arg(&checks)
        .output()
        .expect("run the pipe and file checks");
    assert!(result.status.success(), "{result:?}");
}
