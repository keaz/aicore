//! `open_with` of `std.fs` and what it is for: bytes at a position of a file (#756), files that only
//! their owner can open, and locks (#752).
#![cfg(unix)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use tempfile::{tempdir, TempDir};

mod support;

const PROGRAM: &str = r#"
import std.bytes;
import std.concurrent;
import std.env;
import std.fs;
import std.io;
import std.option;
import std.result;
import std.string;
import std.traits;
import std.vec;

fn arg(index: Int) -> String effects { env } capabilities { env } {
    env.arg_at(index).unwrap_or("")
}
fn say(text: String) -> () effects { io } capabilities { io } {
    println_str(text);
    io.flush_stdout();
}
fn done(result: Result[Bool, FsError]) -> String {
    match result { Ok(_) => "ok", Err(e) => e.debug() }
}
fn opened(result: Result[FileHandle, FsError]) -> String {
    match result { Ok(_) => "ok", Err(e) => e.debug() }
}
fn locked(result: Result[Bool, LockError]) -> String {
    match result { Ok(_) => "ok", Err(e) => e.debug() }
}
fn found(result: Result[Bytes, FsError]) -> String {
    match result { Ok(data) => bytes.to_string_lossy(data), Err(e) => e.debug() }
}
fn length(file: FileHandle) -> Int effects { fs } { fs.file_length(file).unwrap_or(-1) }
fn data(text: String) -> Bytes { bytes.from_string(text) }
fn options(create: FileCreate, private: Bool) -> OpenOptions {
    OpenOptions { access: ReadWrite, create: create, private: private }
}

// Each line mixes two kinds of calls on one handle.
fn mixed(path: String) -> () effects { fs, io } capabilities { fs, io } {
    let Ok(file) = fs.open_with(path, options(CreateNew, false)) else { return };
    let _ = fs.file_write_str(file, "one\ntwo\n");
    say(f"read after write: {found(fs.file_read_bytes(file, 4))}");
    let _ = fs.file_write_at(file, 4, data("TWO"));
    say(f"line after write_at: {fs.file_read_line(file).unwrap_or(None).unwrap_or(\"none\")}");
    say(f"end: [{found(fs.file_read_bytes(file, 4))}]");
    let _ = fs.file_write_bytes(file, data("three\nfour\n"));
    say(f"after the end: {fs.file_read_line(file).unwrap_or(None).unwrap_or(\"none\")}");
    say(f"read_at: {found(fs.file_read_at(file, 0, 3))} {found(fs.file_read_at(file, 15, 100))}");
    say(f"place kept: {found(fs.file_read_bytes(file, 4))}");
    say(f"length {length(file)}");
    say(f"shorter {done(fs.file_set_length(file, 3))} {length(file)}");
    say(f"behind the end: [{found(fs.file_read_bytes(file, 9))}] [{found(fs.file_read_at(file, 50, 9))}]");
    let _ = fs.file_write_str(file, "!");
    say(f"at the new end: {found(fs.file_read_at(file, 0, 9))}");
    let _ = fs.file_write_str(file, "?");
    say(f"close {done(fs.file_close(file))}");

    // A handle that only writes goes on at the end too.
    let Ok(file) = fs.open_write(path) else { return };
    let _ = fs.file_write_str(file, "abc");
    let _ = fs.file_write_at(file, 5, data("fg"));
    let _ = fs.file_write_str(file, "h");
    let _ = fs.file_set_length(file, 2);
    let _ = fs.file_write_str(file, "z");
    say(f"write only: {length(file)} {found(fs.file_read_at(file, 0, 1))}");
    let _ = fs.file_close(file);
    say(f"content {fs.read_text(path).unwrap_or(\"\")}");
}

fn wrong(path: String) -> () effects { fs, io } capabilities { fs, io } {
    let _ = fs.write_text(path, "text");
    let Ok(reads) = fs.open_read(path) else { return };
    let Ok(adds) = fs.open_append(path) else { return };
    say(f"negative {found(fs.file_read_at(reads, -1, 1))} {found(fs.file_read_at(reads, 0, -1))} {found(fs.file_read_bytes(reads, -1))}");
    say(f"too far {found(fs.file_read_at(reads, 9223372036854775807, 1))}");
    say(f"write to a reader {done(fs.file_write_at(reads, 0, data(\"x\")))} {done(fs.file_set_length(reads, 0))}");
    say(f"write_at of an appender {done(fs.file_write_at(adds, 0, data(\"x\")))} {done(fs.file_write_at(adds, -1, data(\"x\")))}");
    say(f"read an appender {found(fs.file_read_at(adds, 0, 1))} {found(fs.file_read_bytes(adds, 1))}");
    say(f"nothing {found(fs.file_read_at(reads, 0, 0))}{found(fs.file_read_bytes(reads, 0))}");
    let start = OpenOptions { access: ReadOnly, create: CreateEmpty, private: false };
    say(f"empty for reading {opened(fs.open_with(path, start))}");
    say(f"old {opened(fs.open_with(path, options(CreateNew, false)))}");
    say(f"missing {opened(fs.open_with(path + \".no\", options(ExistingOnly, true)))}");
    say(f"no path {opened(fs.open_with(\"\", options(CreateNew, false)))}");
    say(f"content {fs.read_text(path).unwrap_or(\"\")}");
}

// Changes 4 KiB in the middle of a file that is larger than the memory.
fn large(path: String) -> () effects { fs, io } capabilities { fs, io } {
    let Ok(file) = fs.open_with(path, options(CreateNew, false)) else { return };
    let middle = 34359738368;
    say(f"longer {done(fs.file_set_length(file, middle * 2))}");
    let Ok(page) = bytes.from_byte_values(vec.map_vec(vec.range(0, 4096), |_index: Int| -> UInt8 { 255u8 })) else { return };
    say(f"write {done(fs.file_write_at(file, middle, page))}");
    say(f"same {fs.file_read_at(file, middle, 4096) == Ok(page)} {length(file)}");
}

// Each task reads its own record many times, and one more task changes the last record.
fn together(path: String) -> () effects { concurrency, fs, io } capabilities { concurrency, fs, io } {
    let Ok(file) = fs.open_with(path, options(CreateNew, false)) else { return };
    for record in 0..8 {
        let _ = fs.file_write_str(file, string.repeat(f"{record}", 10000));
    };
    let Ok(shared) = concurrent.try_arc_new(file) else { return };
    let mut tasks: Vec[Task[Int]] = [];
    for record in 0..8 {
        let Ok(own) = concurrent.try_arc_clone(shared) else { return };
        let Ok(task) = concurrent.try_spawn(|| -> Int {
            let Ok(file) = concurrent.arc_get(own) else { return -1 };
            let expected = data(string.repeat(f"{record}", 10000));
            let mut right = 0;
            for _ in 0..200 {
                if record == 7 {
                    if fs.file_write_at(file, 70000, expected).is_ok() { right += 1; };
                } else {
                    if fs.file_read_at(file, record * 10000, 10000) == Ok(expected) { right += 1; };
                };
            }
            right
        }) else { return };
        tasks = tasks.push(task);
    };
    let mut right = 0;
    for task in tasks { right += concurrent.join_value(task).unwrap_or(0); };
    say(f"right {right}");
}

fn full_disk(path: String) -> () effects { fs, io } capabilities { fs, io } {
    let Ok(file) = fs.open_with(path, options(CreateNew, false)) else { return };
    let _ = fs.file_write_str(file, "kept");
    say(f"write_at {done(fs.file_write_at(file, 4, data(string.repeat(\"x\", 100000))))}");
    say(f"start {found(fs.file_read_at(file, 0, 6))}");
    say(f"set_length {done(fs.file_set_length(file, 100000))}");
    say(f"shorter {done(fs.file_set_length(file, 4))}");
    say(f"room again {done(fs.file_write_at(file, 4, data(\"!\")))} {found(fs.file_read_at(file, 0, 9))}");
}

fn private(folder: String) -> () effects { fs, io } capabilities { fs, io } {
    let Ok(dir) = fs.open_dir(folder) else { return };
    say(opened(fs.open_with(folder + "/a", options(CreateMissing, true))));
    say(opened(fs.open_with(folder + "/a", options(CreateMissing, true))));
    say(opened(fs.open_with(folder + "/b", options(CreateNew, true))));
    say(opened(dir.open_with("c", options(CreateEmpty, true))));
    let adds = OpenOptions { access: AppendOnly, create: CreateMissing, private: true };
    say(opened(dir.open_with("d", adds)));
    say(done(fs.mkdir_private(folder + "/e")));
    say(done(dir.create_private_dir("f")));
    say(done(dir.create_private_dir("f")));
    say(opened(dir.open_with("../out", adds)));
    say(done(dir.create_private_dir("../out")));
}

fn refused(folder: String) -> () effects { fs, io } capabilities { fs, io } {
    say(opened(fs.open_with(folder + "/open", options(CreateEmpty, true))));
    say(opened(fs.open_with(folder + "/link", options(CreateMissing, true))));
    say(opened(fs.open_with(folder + "/nowhere", options(CreateMissing, true))));
    say(opened(fs.open_with(folder + "/closed", options(CreateEmpty, true))));
}

fn lock(path: String, way: String) -> () effects { fs, io } capabilities { fs, io } {
    let Ok(file) = fs.open_with(path, options(CreateMissing, false)) else { return };
    if way == "try" { say(locked(fs.file_try_lock(file))); return };
    if way == "wait" { say("waits"); };
    say(locked(fs.file_lock(file)));
    let _ = fs.file_write_str(file, way + "\n");
    let _ = io.read_line();
}

fn lock_dir(path: String, way: String) -> () effects { fs, io } capabilities { fs, io } {
    let Ok(dir) = fs.open_dir(path) else { return };
    say(locked(dir.try_lock()));
    if way == "hold" { let _ = io.read_line(); };
}

fn lock_twice(path: String) -> () effects { fs, io } capabilities { fs, io } {
    let Ok(first) = fs.open_with(path, options(CreateNew, false)) else { return };
    let Ok(second) = fs.open_with(path, options(ExistingOnly, false)) else { return };
    say(f"first {locked(fs.file_try_lock(first))} {locked(fs.file_try_lock(first))}");
    say(f"second {locked(fs.file_try_lock(second))}");
    let _ = fs.file_read_bytes(second, 10);
    let _ = fs.file_write_str(first, "text");
    say(f"unlock {done(fs.file_unlock(first))} {locked(fs.file_try_lock(second))}");
    say(f"new content {found(fs.file_read_bytes(second, 10))}");
    say(f"first again {locked(fs.file_try_lock(first))}");
    let _ = fs.file_close(second);
    say(f"after the close {locked(fs.file_try_lock(first))}");
}

fn main() -> Int effects { concurrency, env, fs, io } capabilities { concurrency, env, fs, io } {
    let path = arg(2);
    match arg(1) {
        "mixed" => mixed(path),
        "wrong" => wrong(path),
        "large" => large(path),
        "together" => together(path),
        "full" => full_disk(path),
        "private" => private(path),
        "refused" => refused(path),
        "lock" => lock(path, arg(3)),
        "lock dir" => lock_dir(path, arg(3)),
        "lock twice" => lock_twice(path),
        _ => say("no such part"),
    };
    0
}
"#;

fn program() -> &'static Path {
    static BUILT: OnceLock<(TempDir, PathBuf)> = OnceLock::new();
    let (_, path) = BUILT.get_or_init(|| {
        support::corpus::for_all_tests("program", || {
            let dir = tempdir().expect("tempdir");
            fs::write(dir.path().join("main.liy"), PROGRAM).expect("write the program");
            let built = Command::new(support::liyana())
                .args(["build", "main.liy", "-o", "program"])
                .current_dir(dir.path())
                .output()
                .expect("run aic");
            assert!(built.status.success(), "{}", text(&built));
            let path = dir.path().join("program");
            (dir, path)
        })
    });
    path
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn run(part: &str, path: &Path) -> String {
    let output = Command::new(program()).arg(part).arg(path).output();
    let output = output.expect("run the program");
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    text(&output)
}

#[test]
fn a_handle_that_reads_and_writes_sees_its_own_changes() {
    let dir = tempdir().expect("tempdir");
    let expected = "\
read after write: one

line after write_at: TWO
end: []
after the end: three
read_at: one our

place kept: four
length 19
shorter ok 3
behind the end: [] []
at the new end: one!
close ok
write only: 3 Io
content abz
";
    let path = dir.path().join("file");
    assert_eq!(run("mixed", &path), expected);
}

#[test]
fn wrong_arguments_and_wrong_handles_are_errors() {
    let dir = tempdir().expect("tempdir");
    let expected = "\
negative InvalidInput InvalidInput InvalidInput
too far InvalidInput
write to a reader Io InvalidInput
write_at of an appender InvalidInput InvalidInput
read an appender Io Io
nothing 
empty for reading InvalidInput
old AlreadyExists
missing NotFound
no path InvalidInput
content text
";
    assert_eq!(run("wrong", &dir.path().join("file")), expected);
}

#[test]
fn a_page_in_a_file_that_is_larger_than_the_memory_changes_alone() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("file");
    let expected = "longer ok\nwrite ok\nsame true 68719476736\n";
    assert_eq!(run("large", &path), expected);
    let mut file = fs::File::open(&path).expect("open");
    file.seek(SeekFrom::Start((32 << 30) - 1)).expect("seek");
    let mut around = [0; 4098];
    file.read_exact(&mut around).expect("read");
    assert_eq!((around[0], around[4097]), (0, 0));
    assert!(around[1..4097].iter().all(|byte| *byte == 255));
}

#[test]
fn tasks_read_and_write_different_places_at_the_same_time() {
    let dir = tempdir().expect("tempdir");
    assert_eq!(run("together", &dir.path().join("file")), "right 1600\n");
}

/// A limit for the size of a file gives an error as a full disk does.
#[test]
fn a_full_disk_is_an_error_and_the_rest_of_the_file_stays() {
    let dir = tempdir().expect("tempdir");
    let output = Command::new("sh")
        .args([
            "-c",
            r#"trap '' XFSZ; ulimit -S -f 20; exec "$0" full "$1""#,
        ])
        .arg(program())
        .arg(dir.path().join("file"))
        .output()
        .expect("run the program");
    let expected = "write_at Io\nstart keptxx\nset_length Io\nshorter ok\nroom again ok kept!\n";
    assert_eq!(text(&output), expected, "{output:?}");
}

/// A `umask` can give others rights, and take rights away from the owner.
#[test]
fn a_private_file_is_private_with_each_umask() {
    for umask in ["000", "022", "077", "777"] {
        let dir = tempdir().expect("tempdir");
        let output = Command::new("sh")
            .args(["-c", r#"umask "$2"; exec "$0" private "$1""#])
            .arg(program())
            .arg(dir.path())
            .arg(umask)
            .output()
            .expect("run the program");
        let expected =
            "ok\nok\nok\nok\nok\nok\nok\nAlreadyExists\nPermissionDenied\nPermissionDenied\n";
        assert_eq!(text(&output), expected, "umask {umask}: {output:?}");
        for (name, mode) in [
            ("a", 0o600),
            ("b", 0o600),
            ("c", 0o600),
            ("d", 0o600),
            ("e", 0o700),
            ("f", 0o700),
        ] {
            let info = fs::metadata(dir.path().join(name)).expect("metadata");
            let found = info.permissions().mode() & 0o777;
            assert_eq!(found, mode, "umask {umask}, {name}");
        }
    }
}

/// Somebody can have such a file open already, so new permissions would not help.
#[test]
fn an_old_file_that_others_can_open_is_refused_and_not_changed() {
    let dir = tempdir().expect("tempdir");
    let path = |name: &str| dir.path().join(name);
    for (name, mode) in [("open", 0o640), ("closed", 0o600)] {
        fs::write(path(name), "old").expect("write");
        fs::set_permissions(path(name), fs::Permissions::from_mode(mode)).expect("chmod");
    }
    std::os::unix::fs::symlink(path("open"), path("link")).expect("link");
    std::os::unix::fs::symlink(path("nothing"), path("nowhere")).expect("link");
    let expected = "PermissionDenied\nPermissionDenied\nNotFound\nok\n";
    assert_eq!(run("refused", dir.path()), expected);
    assert_eq!(fs::read_to_string(path("open")).expect("read"), "old");
    assert_eq!(fs::read_to_string(path("closed")).expect("read"), "");
    assert!(!path("nothing").exists());
}

/// A program that has a lock, or waits for one, until it is killed or gets a line.
struct Holder {
    process: Child,
    lines: BufReader<ChildStdout>,
}

impl Holder {
    fn start(part: &str, path: &Path, way: &str) -> Self {
        let mut process = Command::new(program())
            .arg(part)
            .arg(path)
            .arg(way)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start the program");
        let lines = BufReader::new(process.stdout.take().expect("the output"));
        Self { process, lines }
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        self.lines.read_line(&mut line).expect("read a line");
        line.trim_end().to_string()
    }

    fn kill(mut self) {
        self.process.kill().expect("kill");
        self.process.wait().expect("wait");
    }
}

fn try_lock(part: &str, path: &Path) -> String {
    let output = Command::new(program())
        .arg(part)
        .arg(path)
        .arg("try")
        .output();
    text(&output.expect("run the program"))
        .trim_end()
        .to_string()
}

#[test]
fn a_lock_keeps_other_programs_away_until_its_owner_is_killed() {
    let dir = tempdir().expect("tempdir");
    let path = dir.path().join("lock");
    let mut first = Holder::start("lock", &path, "first");
    assert_eq!(first.line(), "ok");
    assert_eq!(try_lock("lock", &path), "Locked");

    let mut second = Holder::start("lock", &path, "wait");
    assert_eq!(second.line(), "waits");
    std::thread::sleep(Duration::from_millis(300));
    assert!(second.process.try_wait().expect("look").is_none());
    assert_eq!(try_lock("lock", &path), "Locked");
    first.kill();
    assert_eq!(second.line(), "ok");
    assert_eq!(try_lock("lock", &path), "Locked");

    // A normal end gives the lock back too, after the last text.
    let mut input = second.process.stdin.take().expect("the input");
    input.write_all(b"end\n").expect("end the program");
    second.process.wait().expect("wait");
    assert_eq!(try_lock("lock", &path), "ok");
    assert_eq!(fs::read_to_string(&path).expect("read"), "wait\n");
}

#[test]
fn a_directory_can_be_locked_too() {
    let dir = tempdir().expect("tempdir");
    let mut first = Holder::start("lock dir", dir.path(), "hold");
    assert_eq!(first.line(), "ok");
    assert_eq!(try_lock("lock dir", dir.path()), "Locked");
    first.kill();
    assert_eq!(try_lock("lock dir", dir.path()), "ok");
}

#[test]
fn a_lock_belongs_to_one_handle() {
    let dir = tempdir().expect("tempdir");
    let expected = "\
first ok ok
second Locked
unlock ok ok
new content text
first again Locked
after the close ok
";
    assert_eq!(run("lock twice", &dir.path().join("lock")), expected);
}
