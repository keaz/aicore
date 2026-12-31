//! Unix domain sockets of `std.net` (#757): the exchange of data, who is at the other end, the
//! rights of the file, and the files that a program leaves behind.
#![cfg(unix)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Output, Stdio};
use std::sync::OnceLock;

use tempfile::{tempdir, TempDir};

mod support;

const PROGRAM: &str = r#"
import std.bytes;
import std.concurrent;
import std.env;
import std.io;
import std.net;
import std.option;
import std.result;
import std.string;
import std.time;
import std.traits;

fn say(text: String) -> () effects { io } capabilities { io } {
    println_str(text);
    io.flush_stdout();
}
fn text(result: Result[Bytes, NetError]) -> String {
    match result { Ok(data) => bytes.to_string_lossy(data), Err(e) => e.debug() }
}
fn listened(result: Result[TcpListener, NetError]) -> String {
    match result { Ok(_) => "ok", Err(e) => e.debug() }
}
fn connected(result: Result[TcpStream, NetError]) -> String {
    match result { Ok(_) => "ok", Err(e) => e.debug() }
}
fn data(text: String) -> Bytes { bytes.from_string(text) }

// Both ends in one program, with the times, the closes and the cancel of TCP.
fn both(path: String) -> () effects { concurrency, fs, io, net, time } capabilities { concurrency, fs, io, net, time } {
    let Ok(listener) = net.unix_listen(path, OnlyUser()) else { return };
    say(f"no client: {connected(net.tcp_accept(listener, 20))}");
    let Ok(client) = net.unix_connect(path, 5000) else { return };
    let Ok(server) = net.tcp_accept(listener, 5000) else { return };
    say(f"address: {net.tcp_local_addr(listener).unwrap_or(\"none\")}");
    say(f"nothing yet: {text(net.tcp_recv(server, 10, 20))}");
    let _ = net.tcp_send(client, data("question"));
    say(f"server: {text(net.tcp_recv(server, 100, 5000))}");
    let _ = net.tcp_send(server, data("answer"));
    say(f"client: {text(net.tcp_stream_recv_exact(client, 6, 5000))}");
    say(f"option of TCP: {net.tcp_set_nodelay(client, true).is_err()}");

    let Ok(waits) = net.async_tcp_recv_submit(server, 10, 60000) else { return };
    say(f"cancel: {net.async_cancel_string(waits).unwrap_or(false)}");
    say(f"cancelled: {text(net.async_wait_string(waits, 5000))}");
    let Ok(waits) = net.async_tcp_recv_submit(server, 10, 60000) else { return };
    let _ = net.tcp_send(client, data("later"));
    say(f"async: {text(net.async_wait_string(waits, 5000))}");

    let _ = net.tcp_close(client);
    say(f"closed by the client: {text(net.tcp_recv(server, 10, 5000))}");

    let Ok(waits) = net.async_accept_submit(listener, 60000) else { return };
    time.sleep_ms(50);
    let _ = net.tcp_close(listener);
    say(f"closed while it waits: {connected(net.async_wait_accept(waits, 5000))}");
}

fn access_of(name: String) -> UnixAccess {
    match name { "user" => OnlyUser(), "group" => UserAndGroup(), _ => Everyone() }
}

// Tells each client who it is, until one says `stop`.
fn serve(path: String, access: String) -> () effects { fs, io, net } capabilities { fs, io, net } {
    let listener = match net.unix_listen(path, access_of(access)) {
        Ok(listener) => listener,
        Err(e) => {
            say(f"no listener: {e.debug()}");
            return
        },
    };
    say("ready");
    let mut goes_on = true;
    while goes_on {
        let Ok(stream) = net.tcp_accept(listener, 60000) else { return };
        let who = match net.unix_peer(stream) {
            Ok(peer) => f"{peer.user} {peer.group}",
            Err(e) => e.debug(),
        };
        let _ = net.tcp_send(stream, data(who));
        goes_on = text(net.tcp_recv(stream, 10, 60000)) != "stop";
    };
}

fn ask(path: String, word: String) -> () effects { fs, io, net } capabilities { fs, io, net } {
    match net.unix_connect(path, 5000) {
        Ok(stream) => {
            say(text(net.tcp_recv(stream, 100, 60000)));
            let _ = net.tcp_send(stream, data(word));
        },
        Err(e) => say(e.debug()),
    }
}

fn wrong(path: String) -> () effects { fs, io, net } capabilities { fs, io, net } {
    let long = string.repeat("a", 200);
    say(f"too long: {listened(net.unix_listen(long, OnlyUser()))} {connected(net.unix_connect(long, 1000))}");
    say(f"empty: {listened(net.unix_listen(\"\", OnlyUser()))}");
    say(f"zero byte: {listened(net.unix_listen(\"a\0b\", OnlyUser()))}");
    say(f"negative time: {connected(net.unix_connect(path, -1))}");
    say(f"no file: {connected(net.unix_connect(path, 1000))}");
    say(f"no folder: {listened(net.unix_listen(path + \"/none/x\", OnlyUser()))}");
    let Ok(listener) = net.tcp_listen("127.0.0.1:0") else { return };
    let address = net.tcp_local_addr(listener).unwrap_or("");
    let Ok(stream) = net.tcp_connect(address, 5000) else { return };
    say(f"peer of TCP: {match net.unix_peer(stream) { Ok(_) => \"ok\", Err(e) => e.debug() }}");
}

fn main() -> Int effects { concurrency, env, fs, io, net, time } capabilities { concurrency, env, fs, io, net, time } {
    let path = env.arg_at(2).unwrap_or("");
    let word = env.arg_at(3).unwrap_or("");
    match env.arg_at(1).unwrap_or("") {
        "both" => both(path),
        "serve" => serve(path, word),
        "ask" => ask(path, word),
        _ => wrong(path),
    };
    0
}
"#;

/// The program, which one of the tests builds. It looks for leaks at its end.
fn program() -> &'static Path {
    static BUILT: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = BUILT.get_or_init(|| {
        support::corpus::for_all_tests("program", || {
            let folder = tempdir().expect("make a folder");
            let source = folder.path().join("main.liy");
            fs::write(&source, PROGRAM).expect("write the program");
            let binary = folder.path().join("sockets");
            let output = Command::new(support::liyana())
                .args(["build", "-o"])
                .args([&binary, &source])
                .env("LIYANA_CHECK_LEAKS", "1")
                .output()
                .expect("run liyana build");
            assert!(output.status.success(), "{}", text(&output));
            (folder, binary)
        })
    });
    path
}

fn text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

/// Runs the program in `folder`, so the paths are short enough for a socket.
fn run(folder: &Path, args: &[&str]) -> String {
    let output = Command::new(program())
        .args(args)
        .current_dir(folder)
        .output()
        .expect("run the program");
    text(&output)
}

/// A program that serves at `path`, after it said that it is ready.
fn server(folder: &Path, path: &str, access: &str) -> (Child, BufReader<ChildStdout>) {
    let mut child = Command::new(program())
        .args(["serve", path, access])
        .current_dir(folder)
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the server");
    let mut out = BufReader::new(child.stdout.take().expect("the output of the server"));
    let mut line = String::new();
    out.read_line(&mut line).expect("read from the server");
    assert_eq!(line, "ready\n");
    (child, out)
}

/// The numbers of the user and of the group that this test, and so each program of it, has.
fn own_numbers() -> String {
    let number = |flag: &str| {
        let output = Command::new("id").arg(flag).output().expect("run id");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    format!("{} {}\n", number("-u"), number("-g"))
}

#[test]
fn a_stream_over_a_path_works_like_one_of_tcp() {
    let folder = tempdir().expect("make a folder");
    let whole = folder.path().canonicalize().expect("the whole path");
    let expected = format!(
        "no client: Timeout\naddress: {}\nnothing yet: Timeout\nserver: question\n\
         client: answer\noption of TCP: true\ncancel: true\ncancelled: Cancelled\n\
         async: later\nclosed by the client: ConnectionClosed\n\
         closed while it waits: ConnectionClosed\n",
        whole.join("s").display()
    );
    assert_eq!(run(&whole, &["both", "s"]), expected);
    let left = fs::read_dir(&whole).expect("read the folder").count();
    assert_eq!(left, 0, "the listener removes its two files");
}

#[test]
fn each_side_knows_the_user_of_the_other_one() {
    let folder = tempdir().expect("make a folder");
    let (mut child, _out) = server(folder.path(), "s", "user");
    assert_eq!(run(folder.path(), &["ask", "s", "more"]), own_numbers());

    // Programs that are not written in Liyana can connect too, and can be the server.
    let mut stream = UnixStream::connect(folder.path().join("s")).expect("connect");
    let mut bytes = [0; 100];
    let count = stream.read(&mut bytes).expect("read the answer");
    assert_eq!(
        String::from_utf8_lossy(&bytes[..count]) + "\n",
        own_numbers()
    );
    stream.write_all(b"stop").expect("stop the server");
    assert!(child.wait().expect("wait for the server").success());

    let listener = UnixListener::bind(folder.path().join("other")).expect("listen");
    let client = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        stream.write_all(b"hello").expect("greet");
        let mut word = String::new();
        stream.read_to_string(&mut word).expect("read to the end");
        word
    });
    assert_eq!(run(folder.path(), &["ask", "other", "bye"]), "hello\n");
    assert_eq!(client.join().expect("the other server"), "bye");
}

#[test]
fn the_file_has_its_rights_with_each_umask() {
    let folder = tempdir().expect("make a folder");
    for (access, mode) in [("user", 0o600), ("group", 0o660), ("all", 0o666)] {
        for mask in ["000", "077", "777"] {
            let mut child = Command::new("sh")
                .args(["-c", "umask \"$1\"; exec \"$2\" serve s \"$3\"", "sh", mask])
                .arg(program())
                .arg(access)
                .current_dir(folder.path())
                .stdout(Stdio::piped())
                .spawn()
                .expect("start the server");
            let mut line = String::new();
            let mut out = BufReader::new(child.stdout.take().expect("the output"));
            out.read_line(&mut line).expect("read from the server");
            assert_eq!(line, "ready\n", "umask {mask}");
            let found = fs::symlink_metadata(folder.path().join("s")).expect("the socket");
            assert!(found.file_type().is_socket());
            assert_eq!(found.permissions().mode() & 0o777, mode, "umask {mask}");
            assert_eq!(run(folder.path(), &["ask", "s", "stop"]), own_numbers());
            assert!(child.wait().expect("wait for the server").success());
        }
    }
}

#[test]
fn a_wrong_path_is_an_error() {
    let folder = tempdir().expect("make a folder");
    assert_eq!(
        run(folder.path(), &["wrong", "s"]),
        "too long: InvalidInput InvalidInput\nempty: InvalidInput\nzero byte: InvalidInput\n\
         negative time: InvalidInput\nno file: NotFound\nno folder: NotFound\n\
         peer of TCP: InvalidInput\n"
    );
    let left = fs::read_dir(folder.path())
        .expect("read the folder")
        .count();
    assert_eq!(left, 0);
}

#[test]
fn the_next_listener_replaces_what_a_killed_one_left() {
    let folder = tempdir().expect("make a folder");
    let (mut killed, _out) = server(folder.path(), "s", "user");
    killed.kill().expect("kill the server");
    killed.wait().expect("wait for the server");
    assert!(folder.path().join("s").exists() && folder.path().join("s.lock").exists());
    assert_eq!(run(folder.path(), &["ask", "s", "more"]), "Refused\n");

    let (mut child, _out) = server(folder.path(), "s", "user");
    assert_eq!(run(folder.path(), &["ask", "s", "stop"]), own_numbers());
    assert!(child.wait().expect("wait for the server").success());
    assert!(!folder.path().join("s").exists() && !folder.path().join("s.lock").exists());
}

#[test]
fn a_listener_takes_no_file_from_somebody_else() {
    let folder = tempdir().expect("make a folder");
    let in_use = "no listener: AddressInUse\n";
    let path = |name: &str| folder.path().join(name);

    // A listener of Liyana, one of another program, a file, and a file in place of the lock.
    let (mut child, _out) = server(folder.path(), "s", "user");
    assert_eq!(run(folder.path(), &["serve", "s", "user"]), in_use);
    let other = UnixListener::bind(path("other")).expect("listen");
    assert_eq!(run(folder.path(), &["serve", "other", "user"]), in_use);
    assert!(UnixStream::connect(path("other")).is_ok());
    drop(other);
    fs::write(path("file"), "text").expect("write a file");
    assert_eq!(run(folder.path(), &["serve", "file", "user"]), in_use);
    assert_eq!(fs::read_to_string(path("file")).expect("read it"), "text");
    fs::write(path("x.lock"), "text").expect("write a file");
    assert_eq!(run(folder.path(), &["serve", "x", "user"]), in_use);
    assert_eq!(fs::read_to_string(path("x.lock")).expect("read it"), "text");
    assert!(!path("x").exists() && !path("file.lock").exists());

    // The end of a listener leaves the file that somebody put there in the meantime.
    let stream = UnixStream::connect(path("s")).expect("connect");
    fs::remove_file(path("s")).expect("remove the socket");
    fs::write(path("s"), "new").expect("write a file");
    let number = fs::metadata(path("s")).expect("the new file").ino();
    (&stream).write_all(b"stop").expect("stop the server");
    assert!(child.wait().expect("wait for the server").success());
    assert_eq!(fs::metadata(path("s")).expect("the new file").ino(), number);
    assert!(!path("s.lock").exists());
}
