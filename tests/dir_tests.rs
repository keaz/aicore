//! `Dir`, `ReadDir` and `scratch_dir` of `std.fs` (ADR 0003): no name leads out of a
//! directory, nobody makes one without the capability, and scratch directories go away.
#![cfg(unix)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

const PRELUDE: &str = r#"import std.concurrent;
import std.env;
import std.fs;
import std.io;
import std.json;
import std.option;
import std.panic;
import std.string;
import std.testing;
import std.vec;

fn name_of(e: FsError) -> String {
    match e {
        NotFound => "not found", PermissionDenied => "denied", AlreadyExists => "exists",
        InvalidInput => "invalid", Io => "io", _ => "other",
    }
}
fn text(r: Result[String, FsError]) -> String { match r { Ok(t) => t, Err(e) => name_of(e) } }
fn done(r: Result[Bool, FsError]) -> String { match r { Ok(_) => "ok", Err(e) => name_of(e) } }
fn count(r: Result[Vec[String], FsError]) -> String {
    match r { Ok(names) => int_to_string(vec.vec_len(names)), Err(e) => name_of(e) }
}
fn first_line(r: Result[FileHandle, FsError]) -> String effects { fs } {
    match r {
        Ok(file) => match fs.file_read_line(file) {
            Ok(line) => match line { Some(l) => l, None => "" },
            Err(e) => name_of(e),
        },
        Err(e) => name_of(e),
    }
}
fn say(what: String, result: String) -> String { f"{what}{result}" }
fn same(a: String, b: String) -> String { if a == b { a } else { f"{a} but {b}" } }
"#;

fn aic(args: &[&str], dir: &Path) -> Output {
    Command::new(support::liyana())
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run aic")
}

/// Compiles `source` in `dir`.
fn build(dir: &Path, source: &str) -> PathBuf {
    let file = dir.join("main.aic");
    fs::write(&file, format!("{PRELUDE}{source}")).expect("write the program");
    let out = aic(&["build", "main.aic", "-o", "program"], dir);
    assert!(out.status.success(), "{out:?}");
    dir.join("program")
}

/// Runs a program and returns its lines. `tmp` is the directory for temporary files.
fn lines(program: &Path, args: &[&str], tmp: &Path) -> Vec<String> {
    let out = Command::new(program)
        .args(args)
        .env("TMPDIR", tmp)
        .output()
        .expect("run the program");
    assert!(out.status.success(), "{args:?}: {out:?}");
    let text = String::from_utf8(out.stdout).expect("text");
    text.lines().map(str::to_string).collect()
}

/// Files with their content, links with their target, and directories.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, String> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(dir).expect("read a directory") {
        let path = entry.expect("entry").path();
        let info = path.symlink_metadata().expect("metadata");
        if info.is_dir() {
            found.extend(snapshot(&path));
            found.insert(path, "directory".to_string());
        } else if info.is_symlink() {
            let target = fs::read_link(&path).expect("link");
            found.insert(path, format!("link to {}", target.display()));
        } else {
            let text = fs::read_to_string(&path).expect("file");
            found.insert(path, text);
        }
    }
    found
}

/// The directory `inner` of the program, and things around it that it must not reach.
fn tree() -> (TempDir, PathBuf) {
    let root = tempdir().expect("tempdir");
    let path = root.path().canonicalize().expect("real path");
    let inner = path.join("inner");
    fs::create_dir_all(inner.join("sub/empty")).expect("directories");
    fs::create_dir(path.join("other")).expect("directory");
    fs::write(inner.join("a.txt"), "in a").expect("file");
    fs::write(inner.join("sub/b.txt"), "in b").expect("file");
    fs::write(path.join("secret.txt"), "SECRET").expect("file");
    fs::write(path.join("other/c.txt"), "SECRET").expect("file");
    let absolute = inner.join("a.txt");
    for (name, target) in [
        ("link_in", "a.txt"),
        ("sub_in", "sub"),
        ("link_out", "../secret.txt"),
        ("sub_out", "../other"),
        ("link_absolute", absolute.to_str().expect("path")),
        ("link_root", "/"),
        ("new_in", "sub/new.txt"),
        ("new_out", "../made.txt"),
        ("chain_out", "link_out"),
        ("around", "../inner/a.txt"),
        ("sub/up", "../a.txt"),
        ("sub/up_out", "../../secret.txt"),
    ] {
        symlink(target, inner.join(name)).expect("link");
    }
    (root, path)
}

const ONE_NAME: &str = r#"
fn look(dir: Dir, name: String) -> Result[Int, FsError] effects { fs, io } capabilities { io } {
    let reader = dir.read_only()?;
    let read = same(text(dir.read_text(name)), text(reader.read_text(name)));
    let opened = same(first_line(dir.open_read(name)), first_line(reader.open_read(name)));
    let listed = same(count(dir.list(name)), count(reader.list(name)));
    let below = match dir.subdir(name) { Ok(d) => count(d.list(".")), Err(e) => name_of(e) };
    let below_reader = match reader.subdir(name) { Ok(d) => count(d.list(".")), Err(e) => name_of(e) };
    let there = if dir.exists(name) { "yes" } else { "no" };
    let there_reader = if reader.exists(name) { "yes" } else { "no" };
    println_str(same(read, opened));
    println_str(same(listed, same(below, below_reader)));
    println_str(same(there, there_reader));
    Ok(0)
}
fn write_line(file: Result[FileHandle, FsError]) -> String effects { fs } {
    match file { Ok(f) => done(fs.file_write_str(f, "new")), Err(e) => name_of(e) }
}
fn run(base: String, act: String, given: String) -> Result[Int, FsError]
    effects { fs, io } capabilities { fs, io } {
    let name = if given == "ZERO" { "a.txt\0/../../secret.txt" } else { given };
    let dir = fs.open_dir(base)?;
    if act == "look" { look(dir, name)?; }
    else if act == "write" { println_str(done(dir.write_text(name, "new"))); }
    else if act == "append" { println_str(done(dir.append_text(name, "new"))); }
    else if act == "open" { println_str(write_line(dir.open_write(name))); }
    else if act == "create" { println_str(done(dir.create_dir(name))); }
    else { println_str(done(dir.delete(name))); };
    Ok(0)
}
fn arg(at: Int) -> String effects { env } capabilities { env } {
    match env.arg_at(at) { Some(a) => a, None => "" }
}
fn main() -> Int effects { fs, io, env } capabilities { fs, io, env } {
    match run(arg(1), arg(2), arg(3)) { Ok(_) => 0, Err(e) => { println_str(name_of(e)); 1 } }
}
"#;

/// Each row: the name, then what a read, a list, `exists`, a write, `create_dir` and
/// `delete` give. Each action has a new tree.
fn assert_names(rows: &str) {
    let work = tempdir().expect("tempdir");
    let program = build(work.path(), ONE_NAME);
    let mut wrong = Vec::new();
    for row in rows.lines().map(str::trim).filter(|row| !row.is_empty()) {
        let expected: Vec<&str> = row.split('|').map(str::trim).collect();
        let mut found = Vec::new();
        let mut changes = Vec::new();
        for act in ["look", "write", "append", "open", "create", "delete"] {
            let (_root, path) = tree();
            let inner = path.join("inner");
            let name = expected[0].replace("ROOT", path.to_str().expect("path"));
            let before = snapshot(&path);
            let args = [inner.to_str().expect("path"), act, name.as_str()];
            let result = lines(&program, &args, work.path());
            let after = snapshot(&path);
            let changed: BTreeSet<_> = before
                .iter()
                .filter(|(at, text)| after.get(*at) != Some(text))
                .chain(after.iter().filter(|(at, _)| !before.contains_key(*at)))
                .map(|(at, _)| at.clone())
                .collect();
            if changed.iter().any(|at| !at.starts_with(&inner)) {
                changes.push(format!("{act} changed {changed:?}"));
            }
            if changed.is_empty() != (act == "look" || result != ["ok"]) {
                changes.push(format!("{act} gave {result:?} and changed {changed:?}"));
            }
            found.extend(result);
        }
        // The three ways to write agree.
        let writes: BTreeSet<_> = found.drain(3..6).collect();
        found.insert(3, writes.into_iter().collect::<Vec<_>>().join(" but "));
        if found != expected[1..] || !changes.is_empty() {
            wrong.push(format!(
                "{} | {} {changes:?}",
                expected[0],
                found.join(" | ")
            ));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn names_inside_of_the_directory_work() {
    assert_names(
        "a.txt | in a | io | yes | ok | exists | ok
        ./a.txt | in a | io | yes | ok | exists | ok
        sub//b.txt | in b | io | yes | ok | exists | ok
        sub/../a.txt | in a | io | yes | ok | exists | ok
        sub/../sub/b.txt | in b | io | yes | ok | exists | ok
        link_in | in a | io | yes | ok | exists | ok
        sub_in/b.txt | in b | io | yes | ok | exists | ok
        sub_in/../a.txt | in a | io | yes | ok | exists | ok
        sub/up | in a | io | yes | ok | exists | ok
        sub | io | 4 | yes | io | exists | io
        sub/empty | io | 0 | yes | io | exists | ok
        new.txt | not found | not found | no | ok | ok | not found
        new_in | not found | not found | no | ok | exists | ok
        missing/new.txt | not found | not found | no | not found | not found | not found",
    );
}

#[test]
fn no_name_leads_out_of_the_directory() {
    assert_names(
        "../secret.txt | denied | denied | no | denied | denied | denied
        ../made.txt | denied | denied | no | denied | denied | denied
        ../other | denied | denied | no | denied | denied | denied
        ../inner/a.txt | denied | denied | no | denied | denied | denied
        sub/../../secret.txt | denied | denied | no | denied | denied | denied
        sub/../../inner/a.txt | denied | denied | no | denied | denied | denied
        sub_in/../../secret.txt | denied | denied | no | denied | denied | denied
        ./../secret.txt | denied | denied | no | denied | denied | denied
        ROOT/secret.txt | denied | denied | no | denied | denied | denied
        ROOT/inner/a.txt | denied | denied | no | denied | denied | denied
        //etc/hosts | denied | denied | no | denied | denied | denied
        sub_out/c.txt | denied | denied | no | denied | denied | denied
        sub_out/new.txt | denied | denied | no | denied | denied | denied
        link_root/etc/hosts | denied | denied | no | denied | denied | denied
        sub/up_out | denied | denied | no | denied | exists | ok
        link_out | denied | denied | no | denied | exists | ok
        chain_out | denied | denied | no | denied | exists | ok
        link_absolute | denied | denied | no | denied | exists | ok
        around | denied | denied | no | denied | exists | ok
        new_out | denied | denied | no | denied | exists | ok
        sub_out | denied | denied | no | denied | exists | ok
        .. | denied | denied | no | denied | invalid | invalid
        / | denied | denied | no | denied | invalid | invalid
         | invalid | invalid | no | invalid | invalid | invalid
        ZERO | invalid | invalid | no | invalid | invalid | invalid",
    );
}

/// The file system of macOS often does not look at the case of letters.
#[test]
fn other_letter_cases_do_not_lead_out() {
    let (_root, path) = tree();
    if path.join("INNER/A.TXT").exists() {
        assert_names(
            "A.TXT | in a | io | yes | ok | exists | ok
            SUB/../A.txt | in a | io | yes | ok | exists | ok
            SUB_OUT/c.txt | denied | denied | no | denied | denied | denied
            LINK_OUT | denied | denied | no | denied | exists | ok",
        );
    } else {
        assert_names("A.TXT | not found | not found | no | ok | ok | not found");
    }
    assert_names(
        "../INNER/a.txt | denied | denied | no | denied | denied | denied
        ../SECRET.TXT | denied | denied | no | denied | denied | denied",
    );
}

/// Runs the program while `change` goes on in this process, and counts its lines.
fn lines_during(program: &Path, args: &[&str], change: impl Fn()) -> BTreeMap<String, usize> {
    let out = program.with_extension("out");
    let mut child = Command::new(program)
        .args(args)
        .stdout(fs::File::create(&out).expect("output"))
        .spawn()
        .expect("start the program");
    let status = loop {
        for _ in 0..50 {
            change();
        }
        if let Some(status) = child.try_wait().expect("wait") {
            break status;
        }
    };
    assert!(status.success(), "{status:?}");
    let mut counts = BTreeMap::new();
    for line in fs::read_to_string(&out).expect("output").lines() {
        *counts.entry(line.to_string()).or_default() += 1;
    }
    counts
}

const RACE_MAIN: &str = r#"
fn main() -> Int effects { fs, io, env } capabilities { fs, io, env } {
    let base = match env.arg_at(1) { Some(a) => a, None => "" };
    match race(base) { Ok(_) => 0, Err(e) => { println_str(name_of(e)); 1 } }
}
"#;

/// Another program replaces a directory by a link, again and again. Every use of the name
/// gets the one inside or an error, and never the one outside.
#[test]
fn a_link_that_changes_during_the_use_does_not_lead_out() {
    let (root, path) = tree();
    let inner = path.join("inner");
    let outside = path.join("other");
    for (at, text) in [(&inner.join("sub"), "inside"), (&outside, "OUTSIDE")] {
        fs::write(at.join("x.txt"), text).expect("file");
    }
    fs::write(outside.join("victim"), "alive").expect("file");
    let work = tempdir().expect("tempdir");
    let source = format!(
        r#"
fn race(base: String) -> Result[Int, FsError] effects {{ fs, io }} capabilities {{ fs, io }} {{
    let dir = fs.open_dir(base)?;
    let mut i = 0;
    while i < 6000 {{
        println_str(text(dir.read_text("now/x.txt")));
        println_str(text(dir.read_only()?.read_text("now/x.txt")));
        println_str(say("write ", done(dir.write_text("now/w.txt", "w"))));
        println_str(say("append ", done(dir.append_text("now/w.txt", "w"))));
        println_str(say("list ", count(dir.list("now/empty"))));
        println_str(say("create ", done(dir.create_dir("now/made"))));
        println_str(say("delete ", done(dir.delete("now/made"))));
        println_str(say("victim ", done(dir.delete("now/victim"))));
        i = i + 1;
    }}
    Ok(0)
}}
{RACE_MAIN}"#
    );
    let program = build(work.path(), &source);
    let before = snapshot(&outside);
    symlink("sub", inner.join("in_link")).expect("link");
    symlink("../other", inner.join("out_link")).expect("link");
    symlink("sub", inner.join("now")).expect("link");
    let put = |target: &str| {
        let next = inner.join("next");
        symlink(target, &next).expect("link");
        fs::rename(&next, inner.join("now")).expect("replace the link");
    };
    let args = [inner.to_str().expect("path")];
    let counts = lines_during(&program, &args, || {
        put("../other");
        put("sub");
    });
    assert_eq!(snapshot(&outside), before, "{counts:?}");
    // Both states were there while the program ran.
    for line in [
        "inside",
        "denied",
        "write ok",
        "write denied",
        "victim denied",
    ] {
        assert!(counts.contains_key(line), "{line}: {counts:?}");
    }
    for line in ["OUTSIDE", "victim ok"] {
        assert!(!counts.contains_key(line), "{counts:?}");
    }
    drop(root);
}

/// `..` goes to the parent of the moment. Somebody moves the directory out while the
/// system walks through it.
#[test]
fn a_directory_that_moves_out_during_the_use_does_not_lead_out() {
    let (_root, path) = tree();
    let inner = path.join("inner");
    fs::create_dir_all(inner.join("deep/down/z")).expect("directories");
    fs::write(inner.join("top.txt"), "inside").expect("file");
    fs::write(path.join("top.txt"), "OUTSIDE").expect("file");
    let work = tempdir().expect("tempdir");
    // Most of the walk is in the directory that moves.
    let name = format!("deep/down/{}../../top.txt", "z/../".repeat(180));
    let source = format!(
        r#"
fn race(base: String) -> Result[Int, FsError] effects {{ fs, io }} capabilities {{ fs, io }} {{
    let dir = fs.open_dir(base)?;
    let mut i = 0;
    while i < 20000 {{
        println_str(text(dir.read_text("{name}")));
        i = i + 1;
    }}
    Ok(0)
}}
{RACE_MAIN}"#
    );
    let program = build(work.path(), &source);
    let (here, there) = (inner.join("deep/down"), path.join("other/down"));
    let args = [inner.to_str().expect("path")];
    let counts = lines_during(&program, &args, || {
        fs::rename(&here, &there).expect("move out");
        fs::rename(&there, &here).expect("move in");
    });
    assert!(counts.contains_key("inside"), "{counts:?}");
    assert!(!counts.contains_key("OUTSIDE"), "{counts:?}");
}

/// Runs `body` as `run(base)` in a program that sees the whole tree.
fn assert_steps(body: &str, expected: &str) {
    let (_root, path) = tree();
    let work = tempdir().expect("tempdir");
    let source = format!(
        r#"
fn run(base: String) -> Result[Int, FsError]
    effects {{ fs, io, env }} capabilities {{ fs, io, env }} {{
    {body}
    Ok(0)
}}
fn main() -> Int effects {{ fs, io, env }} capabilities {{ fs, io, env }} {{
    match run(match env.arg_at(1) {{ Some(a) => a, None => "" }}) {{
        Ok(_) => 0,
        Err(e) => {{ println_str(name_of(e)); 1 }},
    }}
}}"#
    );
    let program = build(work.path(), &source);
    let found = lines(&program, &[path.to_str().expect("path")], work.path());
    let expected: Vec<_> = expected.split(';').map(str::trim).collect();
    assert_eq!(found, expected);
}

#[test]
fn a_directory_stays_the_same_when_paths_change() {
    assert_steps(
        r#"let _ = env.set_cwd(base);
    let dir = fs.open_dir("inner")?;
    let sub = dir.subdir("sub")?;
    println_str(text(dir.read_text("a.txt")));
    let _ = env.set_cwd("/");
    println_str(text(dir.read_text("a.txt")));
    fs.move(f"{base}/inner", f"{base}/renamed")?;
    println_str(text(dir.read_text("a.txt")));
    println_str(text(sub.read_text("b.txt")));
    println_str(text(sub.read_text("../a.txt")));
    fs.mkdir(f"{base}/inner")?;
    fs.write_text(f"{base}/inner/a.txt", "another")?;
    println_str(text(dir.read_text("a.txt")));
    println_str(done(dir.write_text("a.txt", "changed")));
    println_str(text(fs.read_text(f"{base}/renamed/a.txt")));
    println_str(text(fs.read_text(f"{base}/inner/a.txt")));
    fs.move(f"{base}/renamed", f"{base}/other/renamed")?;
    println_str(text(dir.read_text("sub/../a.txt")));
    println_str(text(dir.read_text("../c.txt")));"#,
        "in a; in a; in a; in b; denied; in a; ok; changed; another; changed; denied",
    );
}

#[test]
fn a_directory_that_is_gone_or_a_file_gives_an_error() {
    assert_steps(
        r#"println_str(count(match fs.open_dir(f"{base}/missing") { Ok(d) => d.list("."), Err(e) => Err(e) }));
    println_str(count(match fs.open_dir(f"{base}/secret.txt") { Ok(d) => d.list("."), Err(e) => Err(e) }));
    println_str(count(match fs.open_dir("") { Ok(d) => d.list("."), Err(e) => Err(e) }));
    println_str(count(match fs.open_dir("/\0a") { Ok(d) => d.list("."), Err(e) => Err(e) }));
    let dir = fs.open_dir(f"{base}/inner/sub/empty")?;
    println_str(done(fs.rmdir(f"{base}/inner/sub/empty")));
    println_str(done(dir.write_text("a", "a")));
    println_str(text(dir.read_text("../b.txt")));"#,
        "not found; io; invalid; invalid; ok; not found; denied",
    );
}

/// The codes of the errors that the checker finds.
fn codes(source: &str) -> String {
    let dir = tempdir().expect("tempdir");
    let file = dir.path().join("main.aic");
    fs::write(&file, format!("{PRELUDE}{source}\n")).expect("write the program");
    let front = run_on_compiler_stack("dir", move || run_frontend(&file));
    let front = front.expect("start the checker").expect("run the checker");
    let errors = front.diagnostics.iter().filter(|it| it.is_error());
    let codes: BTreeSet<_> = errors.map(|it| it.code.as_str()).collect();
    codes.into_iter().collect::<Vec<_>>().join(" ")
}

/// Each line is `codes: program`, where `ok` stands for no error.
fn assert_codes(programs: &str) {
    let mut wrong = Vec::new();
    for line in programs.lines().map(str::trim) {
        let (expected, program) = line.split_once(": ").expect("codes");
        let found = codes(&format!("{program} fn main() -> Int {{ 0 }}"));
        if found != expected.replace("ok", "") {
            wrong.push(format!("{found}: {program}"));
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

#[test]
fn nobody_makes_a_directory_from_nothing() {
    assert_codes(
        "E2102: fn f(h: FileHandle) -> Dir { Dir { handle: h } }
        E2102: fn f(h: FileHandle) -> ReadDir { ReadDir { handle: h } }
        E2102: fn f(d: Dir) -> FileHandle { d.handle }
        E2102: fn f(d: ReadDir) -> Dir { Dir { handle: d.handle } }
        E2102: fn f(d: ReadDir, h: FileHandle) -> ReadDir { let mut e = d; e.handle = h; e }
        E2102: fn f(d: ReadDir) -> Int { let ReadDir { handle } = d; 1 }
        E1202: fn f(d: ReadDir) -> Dir { d }
        E1228: fn f(d: Dir) -> Dir { d.clone() }
        E1218: fn f() -> Dir { Dir::default() }
        E1258: #[property] fn p(d: Dir) -> () { () }
        E1359: #[derive(Clone)] struct W { d: Dir }
        E2123: extern \"C\" fn forge() -> Dir effects { };
        E1319: fn f(v: JsonValue) -> Result[Dir, JsonError] { json.decode_with(v, None()) }
        E1319: fn f(d: Dir) -> Result[JsonValue, JsonError] { json.encode(d) }
        E2102: impl ReadDir { fn forge(self) -> Dir { Dir { handle: self.handle } } }
        E2102: fn f() -> Bool effects { fs } { aic_fs_dir_open_intrinsic(\"/\").is_ok() }
        E2102: fn f(h: FileHandle) -> Bool effects { fs } { aic_fs_dir_delete_intrinsic(h, \"a\").is_ok() }
        E2102: intrinsic fn aic_fs_dir_scratch_intrinsic() -> Dir effects { }; fn f() -> Dir { aic_fs_dir_scratch_intrinsic() }",
    );
}

#[test]
fn a_function_with_a_directory_needs_no_clause() {
    assert_codes(
        "ok: fn f(d: Dir) -> Bool effects { fs } { d.write_text(\"a\", \"b\").is_ok() }
        ok: fn f(d: ReadDir) -> Bool effects { fs } { d.read_text(\"a\").is_ok() }
        E2001: fn f(d: ReadDir) -> Bool { d.read_text(\"a\").is_ok() }
        E2009: fn f() -> Bool effects { fs } { fs.open_dir(\"/\").is_ok() }
        ok: fn f() -> Bool effects { fs } capabilities { fs } { fs.open_dir(\"/\").is_ok() }
        ok: fn f() -> Bool effects { fs } { fs.scratch_dir().is_ok() }
        E1228: fn f(d: ReadDir) -> Bool effects { fs } { d.write_text(\"a\", \"b\").is_ok() }",
    );
}

const SCRATCH: &str = r#"
fn temporary() -> Vec[String] effects { fs, env } capabilities { fs, env } {
    let tmp = env.temp_dir().unwrap_or("");
    let mut paths = [""];
    paths = vec.pop(paths);
    for name in fs.list_dir(tmp).unwrap_or(paths) { paths = vec.push(paths, f"{tmp}/{name}"); };
    paths
}
fn left() -> () effects { fs, env, io } capabilities { fs, env, io } {
    println_str(f"left {vec.vec_len(temporary())}");
}
fn fill(dir: Dir) -> Result[Bool, FsError] effects { fs } {
    dir.create_dir("in")?;
    dir.create_dir("in/deep")?;
    dir.create_dir("empty")?;
    dir.write_text("in/deep/a.txt", "a")?;
    dir.write_text("b.txt", "b")
}
"#;

/// Runs the program with an own directory for temporary files, next to a directory `keep`
/// with one file. Both are as before at the end.
fn assert_scratch(source: &str, status: i32, expected: &str) {
    let work = tempdir().expect("tempdir");
    let program = build(work.path(), &format!("{SCRATCH}{source}"));
    let (tmp, keep) = (work.path().join("tmp"), work.path().join("keep"));
    fs::create_dir(&tmp).expect("directory");
    fs::create_dir(&keep).expect("directory");
    fs::write(keep.join("k.txt"), "keep").expect("file");
    let before = snapshot(&keep);
    let out = Command::new(&program)
        .env("TMPDIR", &tmp)
        .output()
        .expect("run the program");
    let found = String::from_utf8_lossy(&out.stdout);
    let found = found.lines().collect::<Vec<_>>().join("; ");
    assert_eq!((out.status.code(), &*found), (Some(status), expected));
    assert_eq!(snapshot(&tmp), BTreeMap::new());
    assert_eq!(snapshot(&keep), before);
}

#[test]
fn a_scratch_directory_goes_away_with_its_value() {
    assert_scratch(
        r#"
fn run() -> Result[Dir, FsError] effects { fs, env, io } capabilities { fs, env, io } {
    let first = fs.scratch_dir()?;
    let second = fs.scratch_dir()?;
    println_str(done(fill(first)));
    println_str(count(first.list(".")));
    println_str(count(second.list(".")));
    // A handle, a part and a view of the directory do not keep it.
    let part = first.subdir("in")?;
    let view = first.read_only()?;
    let file = first.open_read("b.txt")?;
    let _ = env.set_cwd("/");
    left();
    if true { let gone = first; } else { };
    left();
    println_str(done(part.write_text("new", "new")));
    println_str(text(view.read_text("b.txt")));
    println_str(first_line(Ok(file)));
    Ok(second)
}
fn main() -> Int effects { fs, env, io } capabilities { fs, env, io } {
    match run() { Ok(second) => { left(); println_str(done(fill(second))); }, Err(e) => println_str(name_of(e)) };
    left();
    0
}"#,
        0,
        "ok; 3; 0; left 2; left 1; not found; not found; b; left 1; ok; left 0",
    );
}

#[test]
fn the_end_of_a_scratch_directory_does_not_follow_links() {
    assert_scratch(
        r#"
fn run() -> Result[Int, FsError] effects { fs, env, io } capabilities { fs, env, io } {
    let dir = fs.scratch_dir()?;
    fill(dir)?;
    for path in temporary() {
        fs.create_symlink("../../keep", f"{path}/keep")?;
        fs.create_symlink("../../../keep", f"{path}/in/keep")?;
        fs.create_symlink("../../../../keep/k.txt", f"{path}/in/deep/file")?;
        println_str(text(fs.read_text(f"{path}/in/keep/k.txt")));
    };
    println_str(text(dir.read_text("in/keep/k.txt")));
    Ok(0)
}
fn main() -> Int effects { fs, env, io } capabilities { fs, env, io } {
    match run() { Ok(_) => 0, Err(e) => { println_str(name_of(e)); 1 } }
}"#,
        0,
        "keep; denied",
    );
}

/// The way to the deepest directory is longer than a path of the system can be.
#[test]
fn a_deep_and_a_wide_scratch_directory_go_away() {
    assert_scratch(
        r#"
fn run() -> Result[Int, FsError] effects { fs, env, io } capabilities { fs, env, io } {
    let dir = fs.scratch_dir()?;
    let mut at = dir.subdir(".")?;
    let mut i = 0;
    while i < 1500 {
        at.write_text("file", "x")?;
        at.create_dir("down")?;
        at.create_dir("side")?;
        at = at.subdir("down")?;
        dir.write_text(f"file{i}", "x")?;
        i = i + 1;
    }
    println_str(count(dir.list(".")));
    Ok(0)
}
fn main() -> Int effects { fs, env, io } capabilities { fs, env, io } {
    match run() { Ok(_) => 0, Err(e) => { println_str(name_of(e)); 1 } }
}"#,
        0,
        "1503",
    );
}

#[test]
fn a_panic_does_not_leave_a_scratch_directory() {
    let program = |body: &str| {
        format!(
            r#"
fn use_it() -> Int effects {{ fs, env, io, panic }} capabilities {{ fs, env, io }} {{
    let Ok(dir) = fs.scratch_dir() else {{ panic("no directory") }};
    println_str(done(fill(dir)));
    left();
    panic("stop")
}}
fn main() -> Int effects {{ fs, env, io, panic, concurrency }} capabilities {{ fs, env, io, concurrency }} {{
    {body}
}}"#
        )
    };
    let caught = "match panic.catch(|| use_it()) { Ok(n) => n, Err(_) => { left(); 0 } }";
    assert_scratch(&program(caught), 0, "ok; left 1; left 0");
    let task = "let task = concurrent.spawn(|| use_it());
    println_str(if concurrent.join(task).is_ok() { \"ok\" } else { \"panic\" }); left(); 0";
    assert_scratch(&program(task), 0, "ok; left 1; panic; left 0");
    assert_scratch(&program("use_it()"), 1, "ok; left 1");
}

/// A test may use a scratch directory and the files in it, and no other directory.
#[test]
fn tests_can_use_a_scratch_directory() {
    let work = tempdir().expect("tempdir");
    let (tmp, file) = (work.path().join("tmp"), work.path().join("main.aic"));
    fs::create_dir(&tmp).expect("directory");
    let source = r#"
#[test]
fn a_scratch_directory_works() -> () effects { fs, panic } {
    let Ok(dir) = fs.scratch_dir() else { panic("no directory") };
    assert_eq(done(dir.create_dir("in")), "ok");
    assert_eq(done(dir.append_text("in/a", "one\n")), "ok");
    let Ok(part) = dir.subdir("in") else { panic("no part") };
    let Ok(out) = part.open_write("b") else { panic("no file") };
    assert_eq(done(fs.file_write_str(out, "two")), "ok");
    assert_eq(done(fs.file_close(out)), "ok");
    assert_eq(text(part.read_text("a")), "one\n");
    assert_eq(first_line(dir.open_read("in/b")), "two");
    assert(dir.exists("in/a"));
    assert_eq(count(dir.list("in")), "2");
    let Ok(view) = dir.read_only() else { panic("no view") };
    assert_eq(text(view.read_text("in/b")), "two");
    assert_eq(done(dir.delete("in/a")), "ok");
    assert_eq(text(dir.read_text("../a")), "denied");
}
#[test]
fn another_directory_is_refused() -> () effects { fs, panic } capabilities { fs } {
    assert_eq(count(match fs.open_dir("/") { Ok(d) => d.list("."), Err(e) => Err(e) }), "denied");
}
fn main() -> Int { 0 }
"#;
    fs::write(&file, format!("{PRELUDE}{source}")).expect("write the program");
    let out = Command::new(support::liyana())
        .args(["test", "main.aic"])
        .current_dir(work.path())
        .env("TMPDIR", &tmp)
        .output()
        .expect("run the tests");
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("a_scratch_directory_works"), "{text}");
    let left = snapshot(&tmp);
    let scratch = |path: &PathBuf| path.to_string_lossy().contains("aic_scratch_");
    assert!(!left.keys().any(scratch), "{left:?}");
}

#[test]
fn a_sandbox_without_files_refuses_directories() {
    let work = tempdir().expect("tempdir");
    let source = r#"
fn main() -> Int effects { fs, io } capabilities { fs, io } {
    println_str(count(match fs.scratch_dir() { Ok(d) => d.list("."), Err(e) => Err(e) }));
    println_str(count(match fs.open_dir(".") { Ok(d) => d.list("."), Err(e) => Err(e) }));
    0
}"#;
    fs::write(work.path().join("main.aic"), format!("{PRELUDE}{source}")).expect("program");
    let policy = r#"{ "profile": "dir", "permissions": { "fs": false, "net": true, "proc": true, "time": true } }"#;
    fs::write(work.path().join("policy.json"), policy).expect("policy");
    let out = aic(
        &["run", "main.aic", "--sandbox-config", "policy.json"],
        work.path(),
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "denied\ndenied\n");
    let violations = String::from_utf8_lossy(&out.stderr);
    for operation in ["scratch_dir", "open_dir"] {
        assert!(violations.contains(operation), "{violations}");
    }
}

/// The target was opened with an empty content before the source was read.
#[test]
fn a_copy_keeps_the_source_when_both_names_are_one_file() {
    let source = r#"
fn main() -> Int effects { fs, io, env } capabilities { fs, io, env } {
    for pair in [
        ("a.txt", "a.txt"), ("./a.txt", "a.txt"), ("a.txt", "hard.txt"), ("hard.txt", "a.txt"),
        ("a.txt", "soft.txt"), ("soft.txt", "a.txt"),
    ] {
        println_str(say(f"{done(fs.copy(pair.0, pair.1))} ", text(fs.read_text("a.txt"))));
    };
    println_str(say(f"{done(fs.copy("dir", "a.txt"))} ", text(fs.read_text("a.txt"))));
    println_str(say(f"{done(fs.copy("missing", "a.txt"))} ", text(fs.read_text("a.txt"))));
    println_str(say(f"{done(fs.copy("a.txt", "dir"))} ", text(fs.read_text("a.txt"))));
    println_str(say(f"{done(fs.copy("a.txt", "long.txt"))} ", text(fs.read_text("long.txt"))));
    println_str(say(f"{done(fs.copy("a.txt", "new.txt"))} ", text(fs.read_text("new.txt"))));
    println_str(say(f"{done(fs.copy("a.txt", "/dev/null"))} ", text(fs.read_text("a.txt"))));
    println_str(say(f"{done(fs.copy("big.txt", "a.txt"))} ", text(fs.read_text("a.txt"))));
    0
}"#;
    let work = tempdir().expect("tempdir");
    let program = build(work.path(), source);
    let dir = tempdir().expect("tempdir");
    let file = |name: &str| dir.path().join(name);
    let big = "0123456789".repeat(1000);
    fs::write(file("a.txt"), "content").expect("write");
    fs::write(file("long.txt"), "a longer text than the source").expect("write");
    fs::write(file("big.txt"), &big).expect("write");
    fs::create_dir(file("dir")).expect("create a directory");
    fs::hard_link(file("a.txt"), file("hard.txt")).expect("hard link");
    symlink("a.txt", file("soft.txt")).expect("symbolic link");
    let out = Command::new(program)
        .current_dir(dir.path())
        .output()
        .expect("run the program");
    assert!(out.status.success(), "{out:?}");
    let expected = format!(
        "{}io content\nnot found content\nio content\nok content\nok content\nok content\nok {big}\n",
        "invalid content\n".repeat(6)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
}

/// The system stops at a zero byte, so it would use another file, program or address.
#[test]
fn a_name_with_a_zero_byte_is_refused_everywhere() {
    assert_steps(
        r#"let secret = f"{base}/secret.txt";
    let cut = f"{secret}\0.txt";
    println_str(text(fs.read_text(cut)));
    println_str(done(fs.write_text(cut, "x")));
    println_str(done(fs.append_text(cut, "x")));
    println_str(first_line(fs.open_read(cut)));
    println_str(count(fs.list_dir(f"{base}/other\0/x")));
    println_str(done(fs.copy(cut, f"{base}/copy.txt")));
    println_str(done(fs.move(cut, f"{base}/moved.txt")));
    println_str(done(fs.create_symlink(cut, f"{base}/link")));
    println_str(done(fs.delete(cut)));
    println_str(if fs.exists(cut) { "yes" } else { "no" });
    println_str(if fs.metadata(cut).is_ok() { "yes" } else { "no" });
    println_str(match env.set_cwd(f"{base}\0/x") { Ok(_) => "ok", Err(e) => match e { InvalidInput => "invalid", _ => "other" } });
    println_str(match env.set("LIYANA_A", "a\0b") { Ok(_) => "ok", Err(e) => match e { InvalidInput => "invalid", _ => "other" } });
    println_str(text(fs.read_text(secret)));"#,
        "invalid; invalid; invalid; invalid; invalid; invalid; invalid; invalid; invalid; no; no; \
         invalid; invalid; SECRET",
    );
}
