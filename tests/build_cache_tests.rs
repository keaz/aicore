//! The results of earlier builds: when a build uses them, and what happens to wrong ones.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use sha2::{Digest, Sha256};
use tempfile::{tempdir, TempDir};

mod support;

const PROGRAM: &str = "import std.io;

fn add(x: Int, y: Int) -> Int { x + y }

fn main() -> Int effects { io } capabilities { io } {
    print_int(add(40, 2));
    0
}
";

struct Project {
    root: TempDir,
}

impl Project {
    fn new() -> Self {
        let project = Self {
            root: tempdir().expect("project"),
        };
        project.write("main.aic", PROGRAM);
        project
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).expect("write file");
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(support::liyana());
        command.args(args).current_dir(self.root.path());
        command.env("LIYANA_BUILD_CACHE", self.path("cache"));
        command
    }

    fn build(&self, options: &[&str], environment: &[(&str, &str)]) -> Output {
        let mut command = self.command(&["build", "main.aic", "-o", "program"]);
        command.args(options).envs(environment.iter().copied());
        let output = command.output().expect("run aic");
        assert!(
            output.status.success(),
            "{options:?} {environment:?}: {output:?}"
        );
        output
    }

    fn objects(&self) -> PathBuf {
        self.path("cache").join("objects-1")
    }

    fn entries(&self) -> BTreeSet<String> {
        let files = fs::read_dir(self.objects()).into_iter().flatten().flatten();
        let names = files.map(|file| file.file_name().to_string_lossy().into_owned());
        names.filter(|name| !name.starts_with('.')).collect()
    }

    /// The program with its debug information. On macOS it also has the names and times of
    /// the objects of the build, so tools show the code and the information there.
    fn code_and_lines(&self) -> Vec<u8> {
        let program = self.path("program");
        if !cfg!(target_os = "macos") {
            return fs::read(program).expect("read the program");
        }
        let shown = |tool: &str, options: &[&str], file: PathBuf| {
            let output = Command::new(tool).args(options).arg(file).output();
            let output = output.expect(tool);
            assert!(output.status.success(), "{output:?}");
            output.stdout
        };
        let mut text = shown("otool", &["-t", "-V"], program);
        let all = ["--debug-info", "--debug-line"];
        text.extend(shown("dwarfdump", &all, self.path("program.dSYM")));
        text
    }

    fn program_prints(&self, wanted: &str) {
        let output = Command::new(self.path("program")).output().expect("run");
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), wanted);
    }
}

/// Each row changes one thing, and a build after it makes this number of new objects. The
/// program has two: its own and the one of the C runtime.
#[test]
fn a_build_uses_an_object_only_when_nothing_changed() {
    let project = Project::new();
    project.build(&[], &[]);
    let headers = project.path("headers");
    fs::create_dir(&headers).expect("create folder");
    project.write("headers/time.h", "#include_next <time.h>\n");
    let headers = headers.to_str().expect("a UTF-8 path");
    let with_headers = [("CPATH", headers)];

    let other = match std::env::consts::ARCH {
        "x86_64" => "aarch64-linux",
        _ => "x86_64-linux",
    };
    let other_target = ["--artifact", "obj", "--target", other];

    type Row<'a> = (&'a str, &'a [&'a str], &'a [(&'a str, &'a str)], usize);
    let rows: [Row; 19] = [
        ("nothing", &[], &[], 0),
        ("the level", &["--release"], &[], 2),
        ("nothing in a release build", &["--release"], &[], 0),
        ("another level of a release", &["--release", "-O3"], &[], 2),
        // Without an option it is `-O1` too, but each function stays one of its own.
        ("the level that a small program has", &["-O1"], &[], 1),
        // The level of the builds with a check, below.
        ("no optimization", &["-O0"], &[], 2),
        ("the debug information", &["--debug-info"], &[], 2),
        ("the report about memory", &["--count-memory"], &[], 2),
        ("LIYANA_CHECK_LEAKS", &[], &[("LIYANA_CHECK_LEAKS", "1")], 1),
        ("LIYANA_ASAN", &[], &[("LIYANA_ASAN", "1")], 2),
        ("LIYANA_TSAN", &[], &[("LIYANA_TSAN", "1")], 2),
        (
            "LIYANA_CHECK_PROOFS",
            &[],
            &[("LIYANA_CHECK_PROOFS", "1")],
            2,
        ),
        ("the folders with headers", &[], &with_headers, 2),
        ("the same folders", &[], &with_headers, 0),
        ("a variable of clang", &[], &[("SOURCE_DATE_EPOCH", "1")], 2),
        ("a static library", &["--artifact", "lib"], &[], 1),
        ("the target", &other_target, &[], 1),
        ("the headers of a release", &["--release"], &with_headers, 2),
        ("nothing at the end", &[], &[], 0),
    ];
    for (name, options, environment, new) in rows {
        let before = project.entries();
        project.build(options, environment);
        assert_eq!(project.entries().difference(&before).count(), new, "{name}");
    }

    let before = project.entries();
    project.write(
        "headers/time.h",
        "#include_next <time.h>\n#define OTHER 1\nint other;\n",
    );
    project.build(&[], &with_headers);
    assert_eq!(project.entries().difference(&before).count(), 1, "a header");
    // Here the object of the program has functions of the runtime in it.
    let before = project.entries();
    project.build(&["--release"], &with_headers);
    let new = project.entries().difference(&before).count();
    assert_eq!(new, 2, "a header, in a release build");

    let before = project.entries();
    project.write("main.aic", &PROGRAM.replace("x + y", "x - y"));
    project.build(&[], &[]);
    assert_eq!(
        project.entries().difference(&before).count(),
        1,
        "a function"
    );
    project.program_prints("38");
}

#[test]
fn a_program_is_the_same_with_and_without_the_cache() {
    let project = Project::new();
    for options in [&[][..], &["--release"]] {
        let programs = ["off", "cache", "cache"].map(|cache| {
            project.build(options, &[("LIYANA_BUILD_CACHE", cache)]);
            fs::read(project.path("program")).expect("read the program")
        });
        assert!(programs[0] == programs[1], "new objects, {options:?}");
        assert!(programs[0] == programs[2], "old objects, {options:?}");
    }
    assert_eq!(project.entries().len(), 4);
}

/// A cache hit is still a real link. No build may trust the executable it
/// finds at the output path or a signature made by another program.
#[test]
fn a_warm_release_replaces_the_existing_output() {
    let project = Project::new();
    let program = project.path("program");
    project.build(&["--release"], &[("LIYANA_BUILD_CACHE", "off")]);
    let clean = fs::read(&program).expect("the clean program");
    project.build(&["--release"], &[]);
    let entries = project.entries();
    let check = || {
        project.build(&["--release"], &[]);
        assert_eq!(entries, project.entries());
        assert!(fs::read(&program).expect("read the program") == clean);
        #[cfg(target_os = "macos")]
        assert!(Command::new("codesign")
            .args(["--verify", "--strict"])
            .arg(&program)
            .status()
            .expect("verify the signature")
            .success());
        project.program_prints("42");
    };
    fs::remove_file(&program).expect("remove the output");
    check();
    fs::write(&program, "not an executable").expect("damage the output");
    check();
    #[cfg(target_os = "macos")]
    for args in [
        &["--force", "--sign", "-", "--identifier", "another.program"][..],
        &["--remove-signature"][..],
    ] {
        let result = Command::new("codesign")
            .args(args)
            .arg(&program)
            .output()
            .expect("change the signature");
        assert!(result.status.success(), "{result:?}");
        assert!(fs::read(&program).expect("read the program") != clean);
        check();
    }
    // Even with a complete cache and a ready executable, verify the toolchain.
    let mismatch = project
        .command(&["build", "--release", "main.aic", "-o", "program"])
        .env("LIYANA_LLVM_PIN_MAJOR", "999999")
        .output()
        .expect("build with a different pin");
    assert!(!mismatch.status.success());
    assert!(
        String::from_utf8_lossy(&mismatch.stderr).contains("toolchain pin mismatch"),
        "{mismatch:?}"
    );
}

/// The contents of a header can change while every argument of clang stays
/// the same. In a release build even the program object can contain this code.
#[test]
fn a_changed_header_reaches_the_release_program() {
    let project = Project::new();
    let headers = project.path("headers");
    fs::create_dir(&headers).expect("the folder with a header");
    let folder = ("CPATH", headers.to_str().expect("a UTF-8 path"));
    for marker in ['A', 'Z'] {
        // print_int writes to stdout through fwrite.
        let header = format!(
            "#pragma once
#include_next <stdio.h>
#undef fwrite
#define fwrite(p,s,n,f) (fputc('{marker}',f),fwrite(p,s,n,f))
"
        );
        project.write("headers/stdio.h", &header);
        project.build(&["--release"], &[folder]);
        project.program_prints(&format!("{marker}42"));
        let read = || fs::read(project.path("program")).expect("read program");
        let cached = read();
        project.build(&["--release"], &[folder, ("LIYANA_BUILD_CACHE", "off")]);
        assert!(cached == read());
    }
}

#[test]
fn a_broken_entry_gives_a_clean_build() {
    let project = Project::new();
    project.build(&[], &[]);
    let right = fs::read(project.path("program")).expect("read the program");
    let entries = project.entries();
    let read_all = || {
        let read = |name| fs::read(project.objects().join(name)).expect("read an entry");
        entries.iter().map(read).collect::<Vec<_>>()
    };
    let contents = read_all();
    type Change = fn(&mut Vec<u8>);
    let changes: [(&str, Change); 3] = [
        ("another byte", |bytes| {
            *bytes.last_mut().expect("a byte") ^= 1
        }),
        ("the half", |bytes| bytes.truncate(bytes.len() / 2)),
        ("empty", Vec::clear),
    ];
    for (name, change) in changes {
        for (entry, content) in entries.iter().zip(&contents) {
            let mut content = content.clone();
            change(&mut content);
            fs::write(project.objects().join(entry), content).expect("break the entry");
        }
        let output = project.build(&[], &[]);
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{name}");
        assert!(
            fs::read(project.path("program")).expect("read") == right,
            "{name}"
        );
        assert!(read_all() == contents, "{name}");
    }
}

/// An entry with a right checksum and a wrong object can only come from a defect of the
/// cache, so a build says that it met one.
#[test]
fn a_failed_link_makes_all_objects_again_and_says_so() {
    let project = Project::new();
    project.build(&[], &[]);
    let right = fs::read(project.path("program")).expect("read the program");
    let write = |entry: &str, object: &[u8]| {
        let checksum = Sha256::new().chain_update(entry).chain_update(object);
        let mut content = checksum.finalize().to_vec();
        content.extend_from_slice(object);
        fs::write(project.objects().join(entry), content).expect("write an entry");
    };
    for entry in project.entries() {
        write(&entry, b"no object");
    }
    let output = project.build(&[], &[]);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(errors.lines().count(), 1, "{errors}");
    assert!(errors.contains("build cache"), "{errors}");
    assert!(fs::read(project.path("program")).expect("read") == right);
    let output = project.build(&[], &[]);
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");

    // The error of a program that cannot be linked is the one of the linker.
    project.write(
        "main.aic",
        "extern \"C\" fn no_such_function() -> Int effects { };
fn main() -> Int { unsafe { no_such_function() } }
",
    );
    for _ in 0..2 {
        let mut build = project.command(&["build", "main.aic", "-o", "program"]);
        let output = build.output().expect("run aic");
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(errors.contains("no_such_function"), "{errors}");
    }
}

#[test]
fn a_cache_that_cannot_be_used_does_not_stop_a_build() {
    let project = Project::new();
    project.write("a-file", "");
    let places = ["a-file", "a-file/inside", "off", "/dev/null/cache"];
    for place in places {
        let output = project.build(&[], &[("LIYANA_BUILD_CACHE", place)]);
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{place}");
        project.program_prints("42");
    }
    assert!(project.entries().is_empty());
}

#[cfg(unix)]
#[test]
fn a_folder_that_others_can_use_is_not_used() {
    use std::os::unix::fs::PermissionsExt;
    let project = Project::new();
    fs::create_dir_all(project.objects()).expect("create folder");
    let open = fs::Permissions::from_mode(0o777);
    fs::set_permissions(project.objects(), open).expect("permissions");
    project.build(&[], &[]);
    project.program_prints("42");
    assert!(project.entries().is_empty());
}

/// Nobody knows what a script does with its arguments.
#[cfg(unix)]
#[test]
fn a_script_as_clang_gets_no_cache() {
    use std::os::unix::fs::PermissionsExt;
    let project = Project::new();
    project.write("clang.sh", "#!/bin/sh\nexec clang \"$@\"\n");
    let executable = fs::Permissions::from_mode(0o755);
    fs::set_permissions(project.path("clang.sh"), executable).expect("permissions");
    project.build(&[], &[("LIYANA_CLANG", "./clang.sh")]);
    project.program_prints("42");
    assert!(project.entries().is_empty());
}

#[test]
fn builds_at_the_same_time_share_the_cache() {
    let project = Project::new();
    let builds = ["a", "b", "c", "d", "e", "f"].map(|name| {
        let mut build = project.command(&["build", "main.aic", "-o", name]);
        build.args((name > "c").then_some("--release"));
        build.spawn().expect("run aic")
    });
    for mut build in builds {
        assert!(build.wait().expect("wait for aic").success());
    }
    assert_eq!(project.entries().len(), 4);
    for (options, names) in [
        (&[][..], ["a", "b", "c"]),
        (&["--release"], ["d", "e", "f"]),
    ] {
        project.build(options, &[]);
        project.program_prints("42");
        for name in names {
            let mut program = Command::new(project.path(name));
            let run = program.output().expect("run the program");
            assert_eq!(run.stdout, b"42\n", "{name}");
        }
    }
    assert_eq!(project.entries().len(), 4);
}

#[test]
fn the_command_shows_and_removes_the_cache() {
    let project = Project::new();
    let run = |args: &[&str], cache: &Path| {
        let mut command = project.command(args);
        let output = command.env("LIYANA_BUILD_CACHE", cache).output();
        let output = output.expect("run aic");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let cache = project.path("cache");
    assert!(run(&["cache"], &cache).contains("0 objects, 0.0 MB, limit 1024.0 MB"));
    project.build(&[], &[]);
    assert!(run(&["cache"], &cache).contains("2 objects"));
    assert!(run(&["cache", "clear"], &cache).contains("2 objects"));
    assert!(!project.objects().exists());
    assert!(run(&["cache", "clear"], &cache).contains("0 objects"));
    assert_eq!(
        run(&["cache"], Path::new("off")),
        "the build cache is off\n"
    );
}

#[test]
fn a_full_cache_loses_its_oldest_entries() {
    let project = Project::new();
    for number in 0..6 {
        project.write("main.aic", &PROGRAM.replace("40", &number.to_string()));
        project.build(&["--release"], &[("LIYANA_BUILD_CACHE_MB", "1")]);
        // Otherwise a build looks at the size once in a minute.
        let _ = fs::remove_file(project.objects().join(".size"));
    }
    let size = |name: &String| fs::metadata(project.objects().join(name)).map(|it| it.len());
    let bytes: u64 = project.entries().iter().flat_map(size).sum();
    assert!(bytes <= 1024 * 1024, "{bytes}");
}

const LARGE_PROGRAM: &str = r#"import std.io;
import std.vec;

struct Shape {
    name: String,
    width: Int,
    height: Int,
}

fn area(shape: Shape) -> Int { shape.width * shape.height }

fn last[T](items: Vec[T], other: T) -> T {
    let found = vec.get(items, vec.vec_len(items) - 1);
    match found { Some(item) => item, None => other }
}

fn half(n: Int) -> Int requires n >= 0 { n / 2 }

fn sum(shapes: Vec[Shape], add: Fn(Shape) -> Int) -> Int {
    let mut total = 0;
    for shape in shapes { total += add(shape); };
    total
}

fn stop(total: Int) -> () effects { io, panic } capabilities { io } {
    if total > 0 { panic(f"stopped at {total}") } else { () }
}

fn main() -> Int effects { io, panic } capabilities { io } {
    let small = Shape { name: "small", width: 2, height: 3 };
    let large = Shape { name: "large", width: 6, height: 6 };
    let shapes = [small, large];
    print_int(sum(shapes, |shape: Shape| -> Int { area(shape) + half(shape.width) - 2 }));
    println_str(last(shapes, small).name);
    println_str(last(["a", "b"], "c"));
    stop(half(20));
    0
}
"#;

/// A program in many parts. Each row changes one thing: the program is the one of a build
/// without the cache, it does the right thing, and only some parts are new.
#[test]
fn a_changed_program_in_parts_is_the_one_of_a_clean_build() {
    let project = Project::new();
    type Row<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str, usize);
    let rows: [Row; 9] = [
        ("the first build", &[], "42\nlarge\nb\n", 100),
        ("nothing", &[], "42\nlarge\nb\n", 0),
        (
            "a comment",
            &[("struct", "// A comment.\nstruct")],
            "42\nlarge\nb\n",
            1,
        ),
        (
            "a function",
            &[("shape.width * shape.height", "shape.width * 2")],
            "16\nlarge\nb\n",
            1,
        ),
        ("a text", &[("\"b\"", "\"d\"")], "42\nlarge\nd\n", 1),
        // It cannot stop the program any more, so the code of its caller changes too.
        (
            "a generic function",
            &[("vec.vec_len(items) - 1", "0")],
            "42\nsmall\na\n",
            6,
        ),
        (
            "a contract",
            &[("requires n >= 0", "requires n >= 3")],
            "",
            2,
        ),
        // The closure that calls it has a new name, and so another part.
        (
            "a new function",
            &[
                ("fn half(", "fn third(n: Int) -> Int { n / 3 }\n\nfn half("),
                ("half(shape.width)", "third(shape.width)"),
            ],
            "40\nlarge\nb\n",
            5,
        ),
        // 41 functions are new, changed or gone. The name of a helper is a checksum of its
        // text, and on macOS each function has one attribute more. So the helpers are in other
        // parts there: 20 parts are new on macOS, and 23 on Linux. Chance gives 21 to 28.
        (
            "a new field",
            &[
                ("    width: Int,", "    depth: Int,\n    width: Int,"),
                ("\", width", "\", depth: 7, width"),
                ("shape.width * shape.height", "shape.width * shape.depth"),
            ],
            "56\nlarge\nb\n",
            30,
        ),
    ];
    for (name, changes, wanted, most) in rows {
        let mut text = LARGE_PROGRAM.to_string();
        for (old, new) in changes {
            assert!(text.contains(old), "{name}: {old}");
            text = text.replace(old, new);
        }
        project.write("main.aic", &text);
        let before = project.entries();
        project.build(&[], &[("LIYANA_BUILD_PARTS", "64")]);
        let new = project.entries().difference(&before).count();
        assert!(new <= most, "{name}: {new} new objects");
        let program = fs::read(project.path("program")).expect("read the program");
        let run = || {
            let mut command = Command::new(project.path("program"));
            // A stack trace has addresses, and `RUST_BACKTRACE` turns it on too.
            let output = command.env("LIYANA_BACKTRACE", "0").output().expect("run");
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
            (
                text(&output.stdout),
                text(&output.stderr),
                output.status.code(),
            )
        };
        let result = run();
        assert_eq!(result.0, wanted, "{name}: {result:?}");

        project.build(
            &[],
            &[("LIYANA_BUILD_PARTS", "64"), ("LIYANA_BUILD_CACHE", "off")],
        );
        let clean = fs::read(project.path("program")).expect("read the program");
        assert!(program == clean, "{name}");
        // The panic names the right line, although no part has it.
        project.build(&[], &[("LIYANA_BUILD_PARTS", "1")]);
        assert_eq!(run(), result, "{name}");
    }
}

/// The same with the information for a debugger. It has the lines of the source, so a new
/// line changes each function behind it.
#[test]
fn a_changed_program_with_debug_info_in_parts_is_the_one_of_a_clean_build() {
    let project = Project::new();
    // The panic shows the lines of all calls.
    let run = || {
        let mut command = Command::new(project.path("program"));
        let output = command.env("LIYANA_BACKTRACE", "1").output().expect("run");
        let text = String::from_utf8_lossy(&output.stderr).into_owned();
        let places = text.lines().map(str::trim_start);
        let places =
            places.filter(|line| line.starts_with("at ") || line.starts_with("Liyana panic"));
        let places: Vec<String> = places.map(str::to_string).collect();
        (output.stdout, output.status.code(), places)
    };
    type Row<'a> = (
        &'a str,
        &'a [(&'a str, &'a str)],
        std::ops::RangeInclusive<usize>,
    );
    let rows: [Row; 6] = [
        ("the first build", &[], 10..=100),
        ("nothing", &[], 0..=0),
        (
            "a function",
            &[("shape.width * shape.height", "shape.width * 2")],
            1..=1,
        ),
        // Only `main` is behind it, and what the compiler makes for `main`.
        (
            "a line at the end",
            &[("    stop(half(20));", "\n    stop(half(20));")],
            1..=2,
        ),
        (
            "a line at the start",
            &[("struct", "// A comment.\nstruct")],
            1..=12,
        ),
        (
            "a new field",
            &[
                ("    height: Int,\n", "    height: Int, depth: Int,\n"),
                ("\", width", "\", depth: 7, width"),
            ],
            2..=40,
        ),
    ];
    for (name, changes, wanted) in rows {
        let mut text = LARGE_PROGRAM.to_string();
        for (old, new) in changes {
            assert!(text.contains(old), "{name}: {old}");
            text = text.replace(old, new);
        }
        project.write("main.aic", &text);
        let before = project.entries();
        let in_parts = ("LIYANA_BUILD_PARTS", "64");
        project.build(&["--debug-info"], &[in_parts]);
        let new = project.entries().difference(&before).count();
        assert!(wanted.contains(&new), "{name}: {new} new objects");
        let program = project.code_and_lines();
        let result = run();
        assert_eq!(result.1, Some(1), "{name}: {result:?}");
        // The message, and the calls of `stop` and `main`.
        assert!(result.2.len() >= 3, "{name}: {result:?}");

        project.build(
            &["--debug-info"],
            &[in_parts, ("LIYANA_BUILD_CACHE", "off")],
        );
        assert!(program == project.code_and_lines(), "{name}");
        project.build(&["--debug-info"], &[("LIYANA_BUILD_PARTS", "1")]);
        assert_eq!(run(), result, "{name}");
    }
}

#[test]
fn a_build_says_how_long_each_step_takes() {
    let project = Project::new();
    let telemetry = project.path("telemetry.jsonl");
    let path = telemetry.to_str().expect("a UTF-8 path");
    project.build(&["--debug-info"], &[("LIYANA_TELEMETRY_PATH", path)]);
    let events = liyana::telemetry::read_events(&telemetry).expect("telemetry");
    let time = |step: &str| {
        let mut of_step = events
            .iter()
            .filter(|event| event.command == "codegen" && event.phase.as_deref() == Some(step));
        let event = of_step.next().unwrap_or_else(|| panic!("no {step}"));
        assert!(of_step.next().is_none(), "{step}");
        event.duration_ms.expect("a time")
    };
    let mut steps = vec!["prepare", "objects", "link"];
    if cfg!(target_os = "macos") {
        steps.extend(["debug_symbols", "sign"]);
    }
    let sum: f64 = steps.into_iter().map(time).sum();
    let whole = time("clang_compile");
    assert!(sum > 0.0 && sum <= whole, "{sum} of {whole}");
}

#[test]
fn compiler_work_separates_nested_phases_and_only_counts_real_compiles() {
    let project = Project::new();
    let path = project.path("compiler-work.jsonl");
    let work = || {
        project.build(
            &["--debug-info"],
            &[
                ("LIYANA_COMPILER_WORK_PATH", path.to_str().unwrap()),
                ("LIYANA_BUILD_JOBS", "2"),
            ],
        );
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let events: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        for event in &events {
            assert_eq!(event["version"], 1);
            if cfg!(any(target_os = "macos", target_os = "linux")) {
                let cpu = event["thread_cpu_ns"].as_u64().expect("thread clock");
                let own = event["self_cpu_ns"].as_u64().expect("local CPU time");
                let children = events
                    .iter()
                    .filter(|child| child["parent"] == event["id"] && child["parallel"] == false)
                    .map(|child| child["thread_cpu_ns"].as_u64().unwrap())
                    .sum::<u64>();
                assert_eq!(cpu, own + children);
            } else {
                assert!(event["thread_cpu_ns"].is_null());
                assert!(event["self_cpu_ns"].is_null());
            }
            let nested = events
                .iter()
                .filter(|child| child["parent"] == event["id"] && child["parallel"] == false)
                .map(|child| child["elapsed_ns"].as_u64().unwrap())
                .sum::<u64>();
            assert_eq!(
                event["elapsed_ns"],
                event["self_ns"].as_u64().unwrap() + nested
            );
        }
        events
    };
    let cold = work();
    let warm = work();
    let has = |events: &[serde_json::Value], name: &str| {
        events.iter().any(|event| event["phase"] == name)
    };
    for events in [&cold, &warm] {
        for phase in [
            "load",
            "parse",
            "ir",
            "resolve",
            "effects",
            "typecheck",
            "ownership",
            "verify",
            "lowering",
            "contracts",
            "call_plan",
            "proved_steps",
            "templates",
            "llvm",
            "object_key",
            "link",
        ] {
            assert!(has(events, phase), "{phase}");
        }
        if cfg!(target_os = "macos") {
            assert!(has(events, "sign") && has(events, "debug"));
        }
        for count in ["files_parsed", "checker_passes", "bodies_checked"] {
            assert!(
                events
                    .iter()
                    .any(|e| e["work"][count].as_u64().unwrap_or(0) > 0),
                "{count}"
            );
        }
        assert!(events.iter().any(|event| event["parallel"] == true));
    }
    assert!(has(&cold, "compile"));
    assert!(!has(&warm, "compile"));
}

/// A program that could not be divided works, so only this says that its builds are slow.
#[test]
fn a_build_says_how_many_parts_the_program_has() {
    let project = Project::new();
    project.write("main.aic", LARGE_PROGRAM);
    let telemetry = project.path("telemetry.jsonl");
    let path = telemetry.to_str().expect("a UTF-8 path");
    let rows: [(&[&str], &str, bool); 5] = [
        (&[], "16", true),
        (&["--debug-info"], "16", true),
        (&["--release"], "16", true),
        (&["--release"], "1", false),
        (&["--release", "--debug-info"], "16", false),
    ];
    for (options, number, is_divided) in rows {
        // The second build takes all objects from the cache.
        for _ in 0..2 {
            let _ = fs::remove_file(&telemetry);
            let environment = [
                ("LIYANA_TELEMETRY_PATH", path),
                ("LIYANA_BUILD_PARTS", number),
            ];
            project.build(options, &environment);
            let events = liyana::telemetry::read_events(&telemetry).expect("telemetry");
            let mut objects = events.iter().filter(|event| {
                event.command == "codegen" && event.phase.as_deref() == Some("objects")
            });
            let attrs = &objects.next().expect("the objects").attrs;
            let (parts, wanted) = (attrs["parts"].as_u64(), attrs["parts_wanted"].as_u64());
            let name = format!("{options:?}: {parts:?} of {wanted:?}");
            assert_eq!(parts > Some(1), is_divided, "{name}");
            assert_eq!(wanted, Some(if is_divided { 16 } else { 1 }), "{name}");
        }
    }
}

/// A large release program is optimized as a whole, and then its machine code comes from
/// parts. It is the one of a clean build, and does the same as the one in one part.
#[test]
fn a_changed_release_program_in_parts_is_the_one_of_a_clean_build() {
    let project = Project::new();
    let in_parts = ("LIYANA_BUILD_PARTS", "32");
    let run = || {
        let mut command = Command::new(project.path("program"));
        let output = command.env("LIYANA_BACKTRACE", "0").output().expect("run");
        (output.stdout, output.stderr, output.status.code())
    };
    let program = || fs::read(project.path("program")).expect("read the program");
    type Row<'a> = (
        &'a str,
        &'a [(&'a str, &'a str)],
        std::ops::RangeInclusive<usize>,
    );
    // The C runtime and the list of the parts are entries too.
    let rows: [Row; 4] = [
        ("the first build", &[], 12..=34),
        ("nothing", &[], 0..=0),
        ("a text", &[("\"b\"", "\"d\"")], 2..=4),
        (
            "a new field",
            &[
                ("    height: Int,\n", "    height: Int, depth: Int,\n"),
                ("\", width", "\", depth: 7, width"),
                ("shape.width * shape.height", "shape.width * shape.depth"),
            ],
            2..=20,
        ),
    ];
    for (name, changes, wanted) in rows {
        let mut text = LARGE_PROGRAM.to_string();
        for (old, new) in changes {
            assert!(text.contains(old), "{name}: {old}");
            text = text.replace(old, new);
        }
        project.write("main.aic", &text);
        let before = project.entries();
        project.build(&["--release"], &[in_parts]);
        let new = project.entries().difference(&before).count();
        assert!(wanted.contains(&new), "{name}: {new} new entries");
        let (built, result) = (program(), run());
        assert_eq!(result.2, Some(1), "{name}: {result:?}");

        project.build(&["--release"], &[in_parts, ("LIYANA_BUILD_CACHE", "off")]);
        assert!(built == program(), "{name}");
        project.build(&["--release"], &[("LIYANA_BUILD_PARTS", "1")]);
        assert_eq!(run(), result, "{name}");
    }

    // The list names the parts, and some of them are gone or broken.
    let right = {
        project.build(&["--release"], &[in_parts]);
        program()
    };
    for (index, entry) in project.entries().iter().enumerate() {
        let entry = project.objects().join(entry);
        match index % 3 {
            0 => fs::remove_file(entry).expect("remove an entry"),
            1 => fs::write(entry, "broken").expect("break an entry"),
            _ => {}
        }
    }
    let output = project.build(&["--release"], &[in_parts]);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(!errors.contains("link failed"), "{errors}");
    assert!(program() == right);
}

#[test]
fn builds_in_parts_at_the_same_time_share_the_cache() {
    let project = Project::new();
    project.write("main.aic", LARGE_PROGRAM);
    for option in ["--release", "--debug-info"] {
        let folders = ["a", "b", "c"].map(|name| format!("{name}{option}"));
        let builds = folders.clone().map(|folder| {
            fs::create_dir(project.path(&folder)).expect("create a folder");
            let mut build = project.command(&["build", "main.aic", option, "-o"]);
            build.arg(format!("{folder}/program"));
            build
                .env("LIYANA_BUILD_PARTS", "16")
                .spawn()
                .expect("run aic")
        });
        for mut build in builds {
            assert!(build.wait().expect("wait for aic").success());
        }
        for folder in folders {
            let mut program = Command::new(project.path(&folder).join("program"));
            let run = program.output().expect("run the program");
            assert_eq!(run.stdout, b"42\nlarge\nb\n", "{folder}");
        }
    }
}

/// Reports may reuse the summary of a checked promise. Each actual plan
/// and contract lowering belongs to a single lowering event.
#[test]
fn each_report_plan_has_a_single_parent_lowering() {
    for promise in ["", "#[no_alloc]"] {
        let project = Project::new();
        let source = format!(
            "{promise}\nfn price(n: Int) -> Int {{ n }}\nfn main() -> Int {{ price(42) }}\n"
        );
        project.write("main.aic", &source);
        for profile in ["program", "library"] {
            let path = project.path(profile);
            let output = project
                .command(&[
                    "check",
                    "main.aic",
                    "--report-ownership=full",
                    "--profile",
                    profile,
                    "--json",
                ])
                .env("LIYANA_COMPILER_WORK_PATH", &path)
                .output()
                .expect("run aic");
            assert!(output.status.success(), "{output:?}");
            let log = fs::read_to_string(path).expect("compiler work");
            let events: Vec<serde_json::Value> = log
                .lines()
                .map(|line| serde_json::from_str(line).expect("a work event"))
                .collect();
            let phase = |name: &str| {
                events
                    .iter()
                    .filter(|e| e["phase"] == name)
                    .collect::<Vec<_>>()
            };
            let lowerings = phase("lowering");
            // A program promise already has program costs. A library report
            // needs a second lowering with different exported roots.
            let expected = if !promise.is_empty() && profile == "library" {
                2
            } else {
                1
            };
            assert_eq!(lowerings.len(), expected, "{profile} {promise}: {log}");
            for name in ["call_plan", "contracts"] {
                let parts = phase(name);
                assert_eq!(parts.len(), expected, "{profile} {promise}: {log}");
                for parent in &lowerings {
                    assert_eq!(
                        parts.iter().filter(|p| p["parent"] == parent["id"]).count(),
                        1,
                        "{log}"
                    );
                }
            }
        }
    }
}
