//! A built program contains only the code that it needs (SPEED-T1).
//!
//! The first tests count the functions in the LLVM text. The others look into the
//! built files, and run programs whose functions only data refers to.
#![cfg(any(target_os = "macos", target_os = "linux"))]

use std::collections::BTreeSet;
use std::fs;
use std::process::{Command, Output};

use liyana::codegen::{emit_llvm_with_resolution_and_options, CodegenOptions};
use liyana::driver::has_errors;
use tempfile::{tempdir, TempDir};

mod support;

use support::library::driver::run_frontend;

struct Project {
    root: TempDir,
}

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let root = tempdir().expect("project");
        for (name, text) in files {
            let file = root.path().join(name);
            fs::create_dir_all(file.parent().expect("parent")).expect("create folder");
            fs::write(file, text).expect("write file");
        }
        Self { root }
    }

    fn aic(&self, args: &[&str]) -> Output {
        let mut command = Command::new(support::liyana());
        let command = command.args(args).current_dir(self.root.path());
        command.output().expect("run aic")
    }

    /// Runs `liyana` and gives what it writes to stdout.
    fn succeeds(&self, args: &[&str]) -> String {
        let output = self.aic(args);
        assert_eq!(output.status.code(), Some(0), "{args:?}: {output:#?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// The functions with code in the LLVM text of the program `file`, without the
    /// routines that the compiler makes for the memory of values.
    fn functions(&self, file: &str) -> BTreeSet<String> {
        let path = self.root.path().join(file);
        let front = run_frontend(&path).expect("read the program");
        assert!(!has_errors(&front.diagnostics), "{:#?}", front.diagnostics);
        let llvm = emit_llvm_with_resolution_and_options(
            &front.lowered(),
            Some(&front.resolution),
            &path.to_string_lossy(),
            CodegenOptions::default(),
        );
        let text = llvm.expect("LLVM text").llvm_ir;
        let lines = text.lines().filter(|line| line.starts_with("define "));
        let names = lines.filter_map(|line| line.split_once('@')?.1.split_once('('));
        let names = names.map(|(name, _)| name.to_string());
        names.filter(|name| !name.starts_with("aic_mem_")).collect()
    }

    /// The names in a built file, as `nm` shows them.
    fn symbols(&self, file: &str) -> String {
        let mut nm = Command::new("nm");
        let nm = nm.arg(file).current_dir(self.root.path());
        String::from_utf8_lossy(&nm.output().expect("run nm").stdout).into_owned()
    }

    fn size(&self, file: &str) -> u64 {
        let file = fs::metadata(self.root.path().join(file));
        file.expect("a built file").len()
    }
}

fn names<const N: usize>(names: [&str; N]) -> BTreeSet<String> {
    names.map(str::to_string).into()
}

#[test]
fn a_program_has_the_functions_that_it_uses_and_no_others() {
    let main = |imports: &str, body: &str| {
        format!(
            "import std.io;\n{imports}\nfn main() -> Int effects {{ io }} capabilities {{ io }} {{\n    {body}\n    0\n}}\n"
        )
    };
    let shapes = "module shapes.area;\n\npub fn area(side: Int) -> Int { square(side) }\nfn square(side: Int) -> Int { side * side }\npub fn volume(side: Int) -> Int { cube(side) }\nfn cube(side: Int) -> Int { side * square(side) }\npub fn first_of[T](first: T, _second: T) -> T { first }\n";
    let project = Project::new(&[
        (
            "liyana.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n\n[dependencies]\nshapes = { path = \"deps/shapes\" }\n",
        ),
        (
            "deps/shapes/liyana.toml",
            "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\nmain = \"src/area.liy\"\n",
        ),
        ("deps/shapes/src/area.liy", shapes),
        ("src/one.liy", &main("", "println_int(7);")),
        (
            "src/import.liy",
            &main("import std.fs;\nimport std.string;\nimport shapes.area;\n", "println_int(7);"),
        ),
        (
            "src/main.liy",
            &main(
                "import std.time;\nimport shapes.area;\n",
                "println_int(time.days_in_year(area.area(3)));",
            ),
        ),
        (
            "src/generic.liy",
            &main(
                "import shapes.area;\n\nfn unused() -> String { area.first_of(\"a\", \"b\") }\n",
                "println_int(area.first_of(3, 4));",
            ),
        ),
    ]);
    project.succeeds(&["lock", "."]);

    let small = project.functions("src/one.liy");
    assert_eq!(small, names(["aic_main", "main"]));
    // An import without a use adds nothing.
    assert_eq!(project.functions("src/import.liy"), small);
    // One function of `std` and one of a package, with the functions that they call.
    assert_eq!(
        project.functions("src/main.liy"),
        names([
            "aic_area",
            "aic_days_in_year",
            "aic_is_leap_year",
            "aic_main",
            "aic_square",
            "main"
        ])
    );
    // A generic function for the one type that the program reaches.
    assert_eq!(
        project.functions("src/generic.liy"),
        names(["aic_fn_first__of_SInt", "aic_main", "main"])
    );
    project.succeeds(&["build", "src/main.liy", "-o", "app"]);
}

/// `Circle`, `Lamp` and `thrice` have no use that `main` reaches.
const ONLY_DATA_REFERS_TO_THEM: &str = r#"import std.box;
import std.io;
import std.vec;

trait Shape {
    fn area(self: Self) -> Int;
}
struct Square { side: Int }
struct Circle { radius: Int }
impl Shape[Square] {
    fn area(self: Square) -> Int { squared(self.side) }
}
impl Shape[Circle] {
    fn area(self: Circle) -> Int { 3 * squared(self.radius) }
}
fn squared(x: Int) -> Int { x * x }

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}
struct Door { id: Int }
impl Drop[Door] {
    fn drop(self: Door) -> () effects { io } capabilities { io } { closed(self.id); }
}
fn closed(id: Int) -> () effects { io } capabilities { io } { println_int(id); }

struct Lamp { id: Int }
impl Drop[Lamp] {
    fn drop(self: Lamp) -> () effects { io } capabilities { io } { println_int(self.id); }
}
fn no_lamp() -> () effects { io } capabilities { io } { let _lamp = Lamp { id: 0 }; }

enum List { End, More(Door, Box[List]) }

fn twice(x: Int) -> Int { x * 2 }
fn thrice(x: Int) -> Int { x * 3 }
fn above(x: Int) -> Int { x + 100 }
fn apply(change: Fn(Int) -> Int, x: Int) -> Int { change(x) }

fn main() -> Int effects { io } capabilities { io } {
    let shape: dyn Shape = Square { side: 3 };
    println_int(shape.area());
    println_int(apply(twice, 4));
    println_int(apply(|x: Int| -> Int { above(x) }, 5));
    let _list = More(Door { id: 7 }, box.new_box(End()));
    0
}
"#;

#[test]
fn a_function_that_only_data_refers_to_stays() {
    let project = Project::new(&[("data.liy", ONLY_DATA_REFERS_TO_THEM)]);
    for level in ["-O0", "-O2"] {
        let args = ["run", "data.liy", "--check-leaks", level];
        assert_eq!(project.succeeds(&args), "9\n8\n105\n7\n");
    }
    let found = project.functions("data.liy");
    for name in [
        // Through the table of `dyn Shape`, a function value, a closure, and the
        // routine that releases a `Box`.
        "aic_Square__area",
        "aic_squared",
        "aic_twice",
        "aic_above",
        "aic_Door__drop",
        "aic_closed",
    ] {
        assert!(found.contains(name), "{name}: {found:#?}");
    }
    for name in ["Circle", "Lamp", "no_lamp", "thrice"] {
        let unused = found.iter().find(|function| function.contains(name));
        assert_eq!(unused, None);
    }
}

const PRINTS_ONE_NUMBER: &str = "import std.io;

fn main() -> Int effects { io } capabilities { io } {
    println_int(7);
    0
}
";

#[test]
fn a_program_that_prints_a_number_is_small() {
    let project = Project::new(&[("one.liy", PRINTS_ONE_NUMBER)]);
    for level in ["-O0", "-O2"] {
        project.succeeds(&["build", "one.liy", level, "-o", "one"]);
        let run = Command::new(project.root.path().join("one")).output();
        assert_eq!(run.expect("run the program").stdout, b"7\n");
        let size = project.size("one");
        assert!(size < 100_000, "{level}: {size} bytes");
        let symbols = project.symbols("one");
        assert!(symbols.contains("main"), "{symbols}");
        for part in ["_fs_", "_net_", "_proc_", "_tls_", "_http_", "_json_"] {
            let part = format!("aic_rt{part}");
            assert!(!symbols.contains(&part), "{level} {part}: {symbols}");
        }
        // On Linux constants can stay when the function that uses them goes away.
        for line in symbols.lines() {
            let Some((_, name)) = line.split_once(" r aic_rt_") else {
                continue;
            };
            let used = ["setting.present", "stack_overflow_message", "two_digits"];
            assert!(used.contains(&name), "{level}: aic_rt_{name}");
        }
    }
}

#[test]
fn two_builds_of_a_program_have_equal_bytes() {
    let project = Project::new(&[("data.liy", ONLY_DATA_REFERS_TO_THEM)]);
    for level in ["-O0", "-O2"] {
        // macOS signs a program with its name.
        let build = |folder: &str| {
            let output = project.root.path().join(folder).join("data");
            fs::create_dir_all(output.parent().expect("folder")).expect("create folder");
            let path = output.to_str().expect("path");
            project.succeeds(&["build", "data.liy", level, "-o", path]);
            fs::read(output).expect("read the program")
        };
        assert!(build("first") == build("second"), "{level}");
    }
}

const LIBRARY: &str = "import std.string;

struct Point { x: Int }
impl Point {
    pub fn doubled(self) -> Int { self.x * 2 }
}

fn hidden(x: Int) -> Int { x * 2 }
fn unused(x: Int) -> Int { hidden(x) }
pub(crate) fn inside(x: Int) -> Int { x }
pub fn same[T](x: T) -> T { x }

pub fn answer(x: Int) -> Int { hidden(x) + Point { x: 1 }.doubled() }
// `std.string` has a function with this name too.
pub fn trim(x: Int) -> Int { string.len(string.trim(f\" {x} \")) }
";

/// The visible names of the program, not of the runtime, with the letter of `nm`.
fn visible_functions(symbols: &str) -> BTreeSet<&str> {
    let lines = symbols.lines().filter_map(|line| {
        let (kind, name) = line.rsplit_once(' ')?;
        let name = name.strip_prefix('_').unwrap_or(name);
        let is_visible = ["T", "W"].iter().any(|letter| kind.ends_with(letter));
        (is_visible && name.starts_with("aic_") && !name.starts_with("aic_rt_")).then_some(name)
    });
    lines.collect()
}

#[test]
fn a_library_exports_the_pub_functions_of_its_package() {
    let caller = "#include <stdio.h>
long aic_answer(long);
long aic_trim(long);
int main(void) { printf(\"%ld %ld\\n\", aic_answer(20), aic_trim(1234)); return 0; }
";
    let project = Project::new(&[("api.liy", LIBRARY), ("caller.c", caller)]);
    for (artifact, file) in [("lib", "libapi.a"), ("obj", "api.o")] {
        project.succeeds(&["build", "api.liy", "--artifact", artifact, "-o", file]);
        let symbols = project.symbols(file);
        let visible = visible_functions(&symbols);
        assert_eq!(visible, ["aic_answer", "aic_trim"].into(), "{file}");
        assert!(!symbols.contains("aic_unused"), "{file}: {symbols}");
    }

    let mut clang = Command::new("clang");
    let clang = clang.args(["caller.c", "libapi.a", "-pthread", "-lm", "-o", "caller"]);
    let built = clang.current_dir(project.root.path()).output();
    let built = built.expect("run clang");
    assert!(built.status.success(), "{built:#?}");
    let run = Command::new(project.root.path().join("caller")).output();
    assert_eq!(run.expect("run the caller").stdout, b"42 4\n");
}

/// The linker sees no caller of `twice` before it reads the C code.
#[test]
fn the_c_code_of_a_program_can_call_its_pub_functions() {
    let main = "module app.main;

import std.io;

extern \"C\" fn sum_of_twice(n: Int) -> Int effects { };

pub fn twice(x: Int) -> Int { x * 2 }
pub fn thrice(x: Int) -> Int { x * 3 }

fn main() -> Int effects { io } capabilities { io } {
    println_int(unsafe { sum_of_twice(4) });
    0
}
";
    let used = "long aic_twice(long);
long sum_of_twice(long n) { long sum = 0; while (n) sum += aic_twice(n--); return sum; }
";
    let unused = "long unused_table[4096] = {1};
long unused_in_c(long n) { return unused_table[n]; }
";
    let manifest = |native: &str| {
        format!("[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n\n[native]\n{native}\n")
    };
    let project = Project::new(&[
        ("liyana.toml", ""),
        ("src/main.liy", main),
        ("used.c", used),
        ("both.c", &format!("{used}{unused}")),
        ("lib/readme.txt", ""),
    ]);
    let runs = |program: &str, args: &[&str]| {
        let mut command = Command::new(program);
        let output = command.args(args).current_dir(project.root.path()).output();
        let output = output.expect(program);
        assert!(output.status.success(), "{program} {args:?}: {output:#?}");
    };
    let folder = project.root.path().join("lib");
    let shared = match cfg!(target_os = "macos") {
        true => folder.join("libshared.dylib"),
        false => folder.join("libshared.so"),
    };
    let shared = shared.to_str().expect("path");
    // On Linux the C code itself decides whether each function can go alone.
    let sections = ["-ffunction-sections", "-fdata-sections"];
    runs(
        "clang",
        &[&["-c", "both.c", "-o", "both.o"], &sections[..]].concat(),
    );
    runs("ar", &["rcs", "lib/libboth.a", "both.o"]);
    match cfg!(target_os = "macos") {
        true => runs(
            "clang",
            &[
                "-shared",
                "used.c",
                "-undefined",
                "dynamic_lookup",
                "-install_name",
                shared,
                "-o",
                shared,
            ],
        ),
        false => runs("clang", &["-shared", "-fPIC", "used.c", "-o", shared]),
    }
    for native in [
        "objects = [\"both.o\"]",
        "libs = [\"both\"]\nsearch_paths = [\"lib\"]",
        "libs = [\"shared\"]\nsearch_paths = [\"lib\"]",
    ] {
        fs::write(project.root.path().join("liyana.toml"), manifest(native))
            .expect("write manifest");
        for level in ["-O0", "-O2"] {
            project.succeeds(&["build", ".", level, "-o", "app"]);
            let mut app = Command::new(project.root.path().join("app"));
            let run = app.env("LD_LIBRARY_PATH", &folder).output();
            let run = run.expect("run the program");
            assert_eq!(run.stdout, b"20\n", "{native} {level}: {run:#?}");
            let symbols = project.symbols("app");
            assert!(symbols.contains("aic_twice"), "{native} {level}: {symbols}");
            for name in ["thrice", "unused_in_c", "unused_table"] {
                assert!(!symbols.contains(name), "{native} {level}: {symbols}");
            }
        }
    }
}

/// A release build gets only the functions of the runtime that the program needs. The
/// compiler has to see that C code of the program needs another one.
#[test]
fn c_code_can_call_the_runtime_in_each_build() {
    let main = "import std.io;

extern \"C\" fn first_byte_of_a_copy() -> Int effects { };

fn main() -> Int effects { io } capabilities { io } {
    println_int(unsafe { first_byte_of_a_copy() });
    0
}
";
    let c_code = "char* aic_rt_string_clone(const char* text, long len);
long first_byte_of_a_copy(void) { return aic_rt_string_clone(\"7\", 1)[0]; }
";
    let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nmain = \"src/main.liy\"\n\n[native]\nobjects = [\"copy.o\"]\n";
    let project = Project::new(&[
        ("liyana.toml", manifest),
        ("src/main.liy", main),
        ("copy.c", c_code),
    ]);
    let mut clang = Command::new("clang");
    let clang = clang.args(["-c", "copy.c", "-o", "copy.o"]);
    let built = clang.current_dir(project.root.path()).output();
    assert!(built.expect("run clang").status.success());
    for level in ["-O0", "--release"] {
        project.succeeds(&["build", ".", level, "-o", "app"]);
        let run = Command::new(project.root.path().join("app")).output();
        assert_eq!(run.expect("run the program").stdout, b"55\n", "{level}");
    }
}

/// The object file has a panic function of its own for a program without the runtime.
/// The one of the runtime has to replace it.
#[test]
fn the_panic_function_of_a_library_stays_weak_and_visible() {
    let project = Project::new(&[("api.liy", LIBRARY)]);
    project.succeeds(&["build", "api.liy", "--artifact", "obj", "-o", "api.o"]);
    let mut nm = Command::new("nm");
    if cfg!(target_os = "macos") {
        nm.arg("-m");
    }
    let output = nm.arg("api.o").current_dir(project.root.path()).output();
    let output = output.expect("run nm");
    let symbols = String::from_utf8_lossy(&output.stdout);
    let panic = symbols.lines().find(|line| line.ends_with("aic_rt_panic"));
    let panic = panic.unwrap_or_else(|| panic!("{symbols}"));
    let weak = match cfg!(target_os = "macos") {
        true => "weak external",
        false => " W ",
    };
    assert!(panic.contains(weak), "{panic}");
}

#[test]
fn a_function_that_nothing_calls_is_still_checked() {
    let wrong = "fn unused() -> Int { \"text\" }\nfn main() -> Int { 0 }\n";
    // Only the code generator finds the endless list of types.
    let endless = "fn far[T](x: T, n: Int) -> Int { if n == 0 { 0 } else { near(Some(x), n - 1) } }
fn near[T](x: T, n: Int) -> Int { far(x, n) }
fn unused() -> Int { far(1, 2) }
fn main() -> Int { 0 }
";
    let project = Project::new(&[("wrong.liy", wrong), ("endless.liy", endless)]);
    for command in ["check", "build"] {
        let output = project.aic(&[command, "wrong.liy"]);
        assert_eq!(output.status.code(), Some(1), "{output:#?}");
        assert!(String::from_utf8_lossy(&output.stdout).contains("error[E1202]"));
    }
    project.succeeds(&["build", "endless.liy", "-o", "endless"]);
    let output = project.aic(&["build", "endless.liy", "--all-functions", "-o", "all"]);
    assert_eq!(output.status.code(), Some(1), "{output:#?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("error[E5037]"));
}

/// `clang` puts a function only into a caller with the same settings for the processor. The
/// two texts that it joins must have the same ones, or no function of the runtime moves.
#[test]
fn a_release_build_puts_small_functions_of_the_runtime_into_their_callers() {
    let main = r#"
import std.env;
import std.io;
import std.math;

fn main() -> Int effects { io, env } capabilities { io, env } {
    print_float(sqrt(env.arg_count().to_f64()));
    0
}
"#;
    let project = Project::new(&[("main.liy", main)]);
    project.succeeds(&["build", "main.liy", "-O1", "-o", "called"]);
    project.succeeds(&["build", "main.liy", "--release", "-o", "joined"]);
    assert!(project.symbols("called").contains("aic_rt_math_sqrt"));
    let symbols = project.symbols("joined");
    assert!(!symbols.contains("aic_rt_math_sqrt"), "{symbols}");
}
