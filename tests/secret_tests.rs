//! `std.secret` (#760): the end of a secret erases its bytes. A function in C looks for them in
//! the whole memory of the program, while the secret lives and after its end.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Stdio};

use tempfile::tempdir;

mod support;

/// The bytes of the secret `which`. The function in C makes them with the same rule, so the
/// program has no other copy.
fn secret(which: usize, len: usize) -> Vec<u8> {
    let byte = |at: usize| 33 + ((which * 31 + at * at * 7 + at * 13) % 89) as u8;
    (0..len).map(byte).collect()
}

/// Counts the places with 8 bytes of a secret that follow each other. A hash function also has the
/// key with each byte changed by 0x36 or 0x5c, and with the bytes of each word in reverse order.
const SCAN: &str = r#"
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#ifdef __APPLE__
#include <mach/mach.h>
#include <mach/mach_vm.h>
typedef char InCore;
#else
typedef unsigned char InCore;
#endif

#define PARTS 12
#define FORMS 5
#define HIDE UINT64_C(0xa5c396e17b2d4f88)

/* The parts of the secret, never as they are. */
static uint64_t wanted[PARTS * FORMS];
static int64_t found;

static void look(const unsigned char* start, size_t len) {
    static unsigned char first[256];
    memset(first, 0, sizeof(first));
    for (int i = 0; i < PARTS * FORMS; ++i) {
        first[(unsigned char)(wanted[i] ^ HIDE)] = 1;
    }
    for (size_t at = 0; at + 8 <= len; ++at) {
        if (!first[start[at]]) {
            continue;
        }
        uint64_t word;
        memcpy(&word, start + at, 8);
        word ^= HIDE;
        for (int i = 0; i < PARTS * FORMS; ++i) {
            found += word == wanted[i];
        }
        word = 0;
    }
}

/* Looks only at pages that the program used. */
static void look_at_pages(uintptr_t start, uintptr_t end) {
    size_t page = (size_t)getpagesize();
    uintptr_t from = 0;
    for (uintptr_t at = start; at < end; at += page) {
        InCore used = 0;
        int is_used = mincore((void*)at, page, &used) == 0 && (used & 1);
        if (is_used && from == 0) {
            from = at;
        } else if (!is_used && from != 0) {
            look((const unsigned char*)from, at - from);
            from = 0;
        }
    }
    if (from != 0) {
        look((const unsigned char*)from, end - from);
    }
}

int64_t count_copies(int64_t which) {
    static const unsigned char change[FORMS] = {0, 0x36, 0x5c, 0x36, 0x5c};
    for (int form = 0; form < FORMS; ++form) {
        for (int part = 0; part < PARTS; ++part) {
            uint64_t word = HIDE;
            for (int i = 0; i < 8; ++i) {
                int64_t at = part * 8 + (form > 2 ? i ^ 3 : i);
                uint64_t byte = (uint64_t)(33 + (which * 31 + at * at * 7 + at * 13) % 89);
                word ^= (byte ^ change[form]) << (8 * i);
            }
            wanted[form * PARTS + part] = word;
        }
    }
    found = 0;
#ifdef __APPLE__
    mach_vm_address_t at = 0;
    for (;;) {
        mach_vm_size_t size = 0;
        vm_region_basic_info_data_64_t info;
        mach_msg_type_number_t count = VM_REGION_BASIC_INFO_COUNT_64;
        mach_port_t object = MACH_PORT_NULL;
        if (mach_vm_region(mach_task_self(), &at, &size, VM_REGION_BASIC_INFO_64,
                           (vm_region_info_t)&info, &count, &object) != KERN_SUCCESS) {
            break;
        }
        const vm_prot_t both = VM_PROT_READ | VM_PROT_WRITE;
        if ((info.protection & both) == both) {
            look_at_pages((uintptr_t)at, (uintptr_t)(at + size));
        }
        at += size;
    }
#else
    static struct { uintptr_t start, end; } areas[4096];
    size_t count = 0;
    char line[512];
    FILE* maps = fopen("/proc/self/maps", "r");
    while (maps != NULL && count < 4096 && fgets(line, sizeof(line), maps) != NULL) {
        unsigned long start = 0, end = 0;
        char rights[8] = "";
        if (sscanf(line, "%lx-%lx %7s", &start, &end, rights) == 3 && rights[0] == 'r' &&
            rights[1] == 'w' && strstr(line, "[v") == NULL) {
            areas[count].start = start;
            areas[count++].end = end;
        }
    }
    if (maps != NULL) {
        fclose(maps);
    }
    for (size_t i = 0; i < count; ++i) {
        look_at_pages(areas[i].start, areas[i].end);
    }
#endif
    return found;
}
"#;

/// Each function prints whether the memory has the secret, and `main` whether it still has it after
/// the end.
const PROGRAM: &str = r#"module app.main;
import std.bytes;
import std.crypto;
import std.env;
import std.fs;
import std.io;
import std.net;
import std.option;
import std.result;
import std.secret;
import std.string;
import std.tls;

extern "C" fn count_copies(which: Int) -> Int effects { };

fn is_there(which: Int) -> Bool {
    unsafe { count_copies(which) > 0 }
}

/// Uses the secret in each way that keeps it protected.
fn use_it(value: Secret, which: Int, name: String) -> () effects { io, panic } capabilities { io } {
    let message = bytes.from_string("message");
    let signature = crypto.hmac_sha256_raw_secret(value, message);
    let Ok(key) = crypto.pbkdf2_sha256_secret(value, message, 3, 40) else { panic("no key") };
    let Some(half) = secret.part(value, 0, secret.len(value) / 2) else { panic("no part") };
    let differ = !secret.equals(half, value);
    let sizes = bytes.byte_len(signature) + bytes.byte_len(key);
    println_str(f"{name}: {secret.len(value)} bytes, {sizes}, {differ}, there: {is_there(which)}");
}

fn from_file(name: String, which: Int) -> () effects { fs, io, panic } capabilities { fs, io } {
    let Ok(value) = fs.read_secret(name, 5000) else { panic("no file") };
    use_it(value, which, name);
}

fn from_environment() -> () effects { env, io, panic } capabilities { env, io } {
    let Ok(value) = env.take_secret("APP_PASSWORD") else { panic("no variable") };
    use_it(value, 3, "environment");
    println_str(f"set: {env.get("APP_PASSWORD").is_ok()}");
}

fn retry_prefix(stream: TcpStream) -> () effects { io, net, panic, time } capabilities { io, net, time } {
    let Ok(prefix) = net.tcp_recv_secret(stream, 40, 60000) else { panic("no prefix") };
    use_it(prefix, 5, "retry");
}

fn from_net(listener: TcpListener) -> () effects { io, net, panic, time } capabilities { io, net, time } {
    let Ok(stream) = net.tcp_accept(listener, 60000) else { panic("no client") };
    let Ok(value) = net.tcp_recv_secret(stream, 40, 60000) else { panic("no data") };
    use_it(value, 4, "net");
    // The last 40 bytes never come. Retry only the first half of the 80 saved bytes.
    println_str(f"error: {net.tcp_recv_secret(stream, 120, 300).is_err()}, there: {is_there(5)}");
    retry_prefix(stream);
    println_str(f"saved: {is_there(5)}, {is_there(8)}");
}

fn from_tls(listener: TcpListener) -> () effects { fs, io, net, panic, time } capabilities { fs, io, net, time } {
    let certificate = fs.read_text("own.pem").unwrap_or("");
    let own_key = fs.read_text("own.key").unwrap_or("");
    let Ok(server) = tls.tls_server(tls.tls_server_config(certificate, own_key)) else { panic("no server") };
    let Ok(stream) = net.tcp_accept(listener, 60000) else { panic("no client") };
    let Ok(client) = tls.tls_server_accept(server, stream, 60000) else { panic("no handshake") };
    let Ok(value) = tls.tls_recv_secret(client, 40, 60000) else { panic("no data") };
    use_it(value, 6, "tls");
    println_str(f"error: {tls.tls_recv_secret(client, 80, 300).is_err()}");
}

fn main() -> Int effects { env, fs, io, net, panic, time } capabilities { env, fs, io, net, time } {
    let Ok(listener) = net.tcp_listen("127.0.0.1:0") else { panic("no listener") };
    println_str(net.tcp_local_addr(listener).unwrap_or(""));
    io.flush_stdout();
    from_file("short", 0);
    println_str(f"after: {is_there(0)}");
    from_file("long", 1);
    println_str(f"after: {is_there(1)}");
    println_str(f"too long: {fs.read_secret("long", 95).is_err()}, there: {is_there(1)}");
    from_environment();
    println_str(f"after: {is_there(3)}");
    from_net(listener);
    println_str(f"after: {is_there(4)}, {is_there(5)}");
    println_str(f"saved after close: {is_there(8)}");
    from_tls(listener);
    println_str(f"after: {is_there(6)}, {is_there(7)}");
    0
}
"#;

const WANTED: &str = "\
short: 24 bytes, 72, true, there: true
after: false
long: 96 bytes, 72, true, there: true
after: false
too long: true, there: false
environment: 32 bytes, 72, true, there: true
set: false
after: false
net: 40 bytes, 72, true, there: true
error: true, there: true
retry: 40 bytes, 72, true, there: true
saved: false, true
after: false, false
saved after close: false
tls: 40 bytes, 72, true, there: true
error: true
after: false, false
";

fn write_project(dir: &Path) {
    let write = |name: &str, content: &[u8]| std::fs::write(dir.join(name), content);
    std::fs::create_dir_all(dir.join("src")).expect("make a folder");
    let package = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n";
    let native = "[native]\nobjects = [\"scan.o\"]\n";
    write("liyana.toml", format!("{package}\n{native}").as_bytes()).expect("write the manifest");
    write("src/main.liy", PROGRAM.as_bytes()).expect("write the program");
    write("scan.c", SCAN.as_bytes()).expect("write the function in C");
    write("short", &secret(0, 24)).expect("write a secret");
    write("long", &secret(1, 96)).expect("write a secret");
    let tools: [(&str, &[&str]); 2] = [
        ("clang", &["-O2", "-c", "scan.c", "-o", "scan.o"]),
        (
            "openssl",
            &[
                "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "8", "-subj", "/CN=own",
                "-keyout", "own.key", "-out", "own.pem",
            ],
        ),
    ];
    for (tool, args) in tools {
        let made = Command::new(tool).current_dir(dir).args(args).output();
        let made = made.expect("run the tool");
        assert!(made.status.success(), "{tool}: {made:?}");
    }
}

/// Runs the program and sends it the secrets that it gets from the network.
fn run(dir: &Path, program: &str) -> String {
    let password = String::from_utf8(secret(3, 32)).expect("ASCII");
    let mut server = Command::new(dir.join(program))
        .current_dir(dir)
        .env("APP_PASSWORD", password)
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the program");
    let mut lines = BufReader::new(server.stdout.take().expect("the output"));
    let mut address = String::new();
    lines.read_line(&mut address).expect("read the address");
    let address = address.trim();
    let mut client = TcpStream::connect(address).expect("connect");
    let parts = [secret(4, 40), secret(5, 40), secret(8, 40)].concat();
    client.write_all(&parts).expect("send the secrets");
    let mut tls_client = Command::new("openssl")
        .args(["s_client", "-quiet", "-connect", address])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the client");
    let mut input = tls_client.stdin.take().expect("the input");
    let parts = [secret(6, 40), secret(7, 40)].concat();
    input.write_all(&parts).expect("send the secrets");
    let mut output = String::new();
    std::io::Read::read_to_string(&mut lines, &mut output).expect("read the output");
    assert!(server.wait().expect("wait for the program").success());
    drop(input);
    let _ = tls_client.kill();
    let _ = tls_client.wait();
    output
}

#[test]
fn no_byte_of_a_secret_stays_in_the_memory() {
    let dir = tempdir().expect("make a folder");
    write_project(dir.path());
    std::thread::scope(|scope| {
        for level in ["-O0", "-O1", "-O2", "-O3"] {
            let dir = dir.path();
            scope.spawn(support::corpus::in_new_thread(move || {
                let program = format!("app{level}");
                let built = Command::new(support::liyana())
                    .args(["build", "src/main.liy", level, "-o", &program])
                    .env("LIYANA_CHECK_LEAKS", "1")
                    .current_dir(dir)
                    .output()
                    .expect("run aic");
                assert!(built.status.success(), "{level}: {built:?}");
                // Each fresh process can have a different stack alignment.
                for attempt in 1..=5 {
                    assert_eq!(run(dir, &program), WANTED, "{level}, run {attempt}");
                }
            }));
        }
    });
}

/// A program can neither print a secret nor compare it with `==`, nor write it as JSON.
#[test]
fn a_secret_cannot_get_into_a_text() {
    let dir = tempdir().expect("make a folder");
    let uses = [
        ("println_str(f\"{key}\");", "Display"),
        ("println_str(key.debug());", "debug"),
        ("println_str(f\"{key == key}\");", "Eq"),
        ("let _text = json.encode(key);", "Secret"),
        ("print_int(key.handle);", "handle"),
    ];
    for (line, reason) in uses {
        let source = format!(
            "import std.bytes;\nimport std.io;\nimport std.json;\nimport std.secret;\n\
             import std.traits;\n\
             fn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    \
             let key = secret.from_bytes(bytes.from_string(\"tea\"));\n    {line}\n    0\n}}\n"
        );
        let file = dir.path().join("main.liy");
        std::fs::write(&file, source).expect("write the program");
        let output = Command::new(support::liyana())
            .arg("check")
            .arg(&file)
            .output()
            .expect("run aic");
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(!output.status.success(), "{line}: {output:?}");
        assert!(text.contains(reason), "{line}: {output:?}");
    }
}
