//! `liyana check --warn-unused` for the imports and the items of all modules of a package.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

mod support;

const MANIFEST: &str = "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n";

fn folder(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().expect("folder");
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    dir
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    fs::write(path, text).expect("file");
}

fn aic(dir: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(support::liyana());
    command.args(args).current_dir(dir);
    command.output().expect("run aic")
}

/// The unused imports and items that `liyana check` names for `input`, as `file: kind name`, in
/// the order of the output.
fn unused(dir: &Path, input: &str) -> Vec<String> {
    let output = aic(dir, &["check", input, "--warn-unused", "--json"]);
    let text = String::from_utf8_lossy(&output.stdout);
    let found: Vec<serde_json::Value> = serde_json::from_str(&text).expect("diagnostics");
    let errors = found.iter().filter(|it| it["severity"] == "error");
    assert_eq!(errors.count(), 0, "{text}");
    let items = found
        .iter()
        .filter(|it| it["code"] == "E6004" || it["code"] == "E6005");
    let items = items.map(|it| {
        let file = Path::new(it["spans"][0]["file"].as_str().expect("file"));
        let file = file.file_name().expect("name").to_string_lossy();
        let message = it["message"].as_str().expect("message");
        let mut words = message.split_whitespace().filter(|it| *it != "unused");
        let kind = words.next().expect("kind");
        let name = words.next().expect("name").replace('\'', "");
        format!("{file}: {kind} {name}")
    });
    items.collect()
}

/// The result for the folder and for the entry file, which are the same.
fn unused_in_program(files: &[(&str, &str)]) -> Vec<String> {
    let dir = folder(files);
    let found = unused(dir.path(), ".");
    assert_eq!(unused(dir.path(), "src/main.liy"), found);
    found
}

#[test]
fn each_module_of_a_program_has_its_warnings() {
    let util = "module app.util;
import std.io;
import std.string;
const LIMIT: Int = 4;
const USED: Int = 5;
type Count = Int;
struct Room { n: Int }
impl Room { fn size(self) -> Int { self.n } }
enum Mode { On, Off { since: Int } }
trait Wide[T] { fn wide(self: T) -> Int; }
pub struct Id { pub n: Int }
impl Id {
    pub fn next(self) -> Int { self.n + 1 }
    pub fn last(self) -> Int { self.n - 1 }
    fn hidden(self) -> Int { self.n }
}
fn dead() -> Int { LIMIT }
pub fn open_but_dead() -> Int { 1 }
pub fn make() -> Id { Id { n: string.len(\"ab\") + USED } }
";
    let main = "module app.main;
import app.util;
const LIMIT: Int = 4;
fn dead() -> Int { util.make().last() }
fn main() -> Int { util.make().next() }
";
    let found = unused_in_program(&[
        ("liyana.toml", MANIFEST),
        ("src/main.liy", main),
        ("src/util.liy", util),
    ]);
    assert_eq!(
        found,
        [
            "main.liy: constant app.main.LIMIT",
            "main.liy: function app.main.dead",
            "util.liy: import std.io",
            "util.liy: constant app.util.LIMIT",
            "util.liy: type app.util.Count",
            "util.liy: struct app.util.Room",
            "util.liy: enum app.util.Mode",
            "util.liy: trait app.util.Wide",
            "util.liy: method app.util.Id.last",
            "util.liy: method app.util.Id.hidden",
            "util.liy: function app.util.dead",
            "util.liy: function app.util.open_but_dead",
        ]
    );
}

/// The modules of a library are for other programs, which `liyana check` does not see.
#[test]
fn what_a_library_offers_is_used() {
    let util = "module app.util;
const LIMIT: Int = 4;
type Count = Int;
pub struct Id { pub n: Int }
impl Id { pub fn next(self) -> Int { self.n + 1 } fn hidden(self) -> Int { self.n } }
struct Room { n: Int }
pub(crate) fn inside() -> Int { 1 }
fn dead() -> Int { 1 }
pub fn offered() -> Int { 1 }
";
    let expected = [
        "util.liy: method app.util.Id.hidden",
        "util.liy: struct app.util.Room",
        "util.liy: function app.util.inside",
        "util.liy: function app.util.dead",
    ];
    let library = folder(&[("liyana.toml", MANIFEST), ("src/util.liy", util)]);
    assert_eq!(unused(library.path(), "."), expected);
    assert_eq!(unused(library.path(), "src/util.liy"), expected);

    // Without `liyana.toml`, other files next to these can use what is not private.
    let files = folder(&[
        (
            "main.liy",
            "module app.main;\nimport util;\nfn main() -> Int { util.offered() }\n",
        ),
        ("util.liy", &util.replace("app.util", "util")),
    ]);
    assert_eq!(
        unused(files.path(), "main.liy"),
        [
            "util.liy: method util.Id.hidden",
            "util.liy: struct util.Room",
            "util.liy: function util.dead",
        ]
    );
}

/// A test, another program of the package and another package of the workspace.
#[test]
fn what_something_else_uses_has_no_warning() {
    let util = "module app.util;
const LIMIT: Int = 4;
pub struct Id { pub n: Int }
impl Id { pub fn next(self) -> Int { self.n + LIMIT } }
pub fn make() -> Id { Id { n: helper() } }
fn helper() -> Int { 1 }
fn checked() -> Int { 1 }
#[test] fn checks() -> () { assert(checked() == 1); }
";
    let main = "module app.main;\nimport app.util;\nfn main() -> Int { 0 }\n";
    let user = "import app.util;\nfn uses() -> Int { util.make().next() }\n";
    let by_test =
        format!("module app.uses;\n{user}#[test] fn t() -> () {{ assert(uses() == 5); }}\n");
    let by_program = format!("module app.second;\n{user}fn main() -> Int {{ uses() }}\n");
    let import = "main.liy: import app.util";
    for (name, text) in [
        ("tests/uses.liy", &by_test),
        ("src/second.liy", &by_program),
    ] {
        let dir = folder(&[
            ("liyana.toml", MANIFEST),
            ("src/main.liy", main),
            ("src/util.liy", util),
            (name, text),
        ]);
        assert_eq!(unused(dir.path(), "."), [import], "{name}");
        assert_eq!(unused(dir.path(), "src/main.liy"), [import], "{name}");
        assert_eq!(unused(dir.path(), name), [""; 0], "{name}");

        // A file with an error can use everything that it names.
        write(dir.path(), name, &format!("{text}fn broken( -> {{\n"));
        assert_eq!(unused(dir.path(), "src/main.liy"), [import], "{name}");
        fs::remove_file(dir.path().join(name)).expect("remove");
        let unused_now = [
            import,
            "util.liy: constant app.util.LIMIT",
            "util.liy: struct app.util.Id",
            "util.liy: function app.util.make",
            "util.liy: function app.util.helper",
        ];
        assert_eq!(unused(dir.path(), "."), unused_now, "{name}");
    }

    let workspace = folder(&[
        (
            "liyana.workspace.toml",
            "[workspace]\nmembers = [\"app\", \"user\"]\n",
        ),
        ("app/liyana.toml", MANIFEST),
        ("app/src/main.liy", main),
        ("app/src/util.liy", util),
        (
            "user/liyana.toml",
            "[package]\nname = \"user\"\nmain = \"src/main.liy\"\n\n[dependencies]\napp = { path = \"../app\" }\n",
        ),
        (
            "user/src/main.liy",
            &format!("module user.main;\n{user}fn main() -> Int {{ uses() }}\n"),
        ),
    ]);
    for input in [".", "app", "app/src/main.liy"] {
        assert_eq!(unused(workspace.path(), input), [import], "{input}");
    }
    // A package says nothing about the ones that it depends on.
    assert_eq!(unused(workspace.path(), "user"), [""; 0]);
}

/// Every way to use an item that is no plain call.
#[test]
fn a_use_can_have_many_forms() {
    let kinds = "module app.kinds;
import std.io;
import std.string;
const FIRST: Int = 1;
const SECOND: Int = FIRST + 1;
const LAST: Int = 9;
const START: Int = 3;
const LEAST: Int = 0;
const SIDE: Int = 2;
const SHOWN: Int = 7;
type Count = Int;
type Percent = Int where LEAST <= self && self <= 100;
newtype Meters = Int;
pub struct Rect { pub side: Int = SIDE, pub scale: Percent }
pub enum Shape { Circle { radius: Meters }, Square(Rect), Empty }
trait Area[T] { fn area(self: T) -> Int; fn twice(self: T) -> Int { double(self.area()) } }
impl Area[Rect] { fn area(self: Rect) -> Int { self.side } }
trait Tag[T] { fn tag(self: T) -> Int; }
impl Tag[Int] { fn tag(self: Int) -> Int { tag_of(self) } }
fn tag_of(n: Int) -> Int { n }
fn double(n: Int) -> Int { n * 2 }
fn all[T: Tag](x: T) -> Int { x.tag() }
impl Rect {
    const MOST: Int = 8;
    fn new() -> Rect { Rect { scale: Percent(1) } }
    fn with(side: Int) -> Rect { Rect { side: side, scale: Percent(2) } }
    fn grown(self, by: Count) -> Rect { Rect { side: self.side + by, scale: self.scale } }
}
trait Fee[T] { fn fee(self) -> Int; }
impl Fee[Rect] { fn fee(self) -> Int { fee_of(self.side) } }
fn fee_of(n: Int) -> Int { n }
trait Name[T] { fn name(self) -> Int { name_of(1) } }
impl Name[Rect];
fn measure(f: Fn(Rect) -> Int, rect: Rect) -> Int { f(rect) }
pub struct Guard { n: Int }
trait Drop[T] { fn drop(self: T) -> (); }
impl Drop[Guard] { fn drop(self: Guard) -> () { released(self.n) } }
fn released(n: Int) -> () { let _ = n; }
fn is_small(n: Int) -> Bool { n < 100 }
fn apply(f: Fn(Int) -> Rect, n: Int) -> Rect { f(n) }
fn name_of(n: Int) -> Int {
    match n { SECOND => 1, START..=LAST => 2, _ => 3 }
}
pub fn run(shape: Shape) -> Int requires is_small(1) {
    let guard = Guard { n: 1 };
    let text = f\"{SHOWN}\";
    let side = match shape {
        Circle { radius: Meters(n) } => n,
        Square(rect) => rect.grown(1).twice(),
        Empty => Rect::MOST,
    };
    side + name_of(2) + all(1) + apply(Rect::with, 1).side + Rect::new().side + text.len() + guard.n
        + measure(Rect::fee, Rect::new()) + measure(Rect::name, Rect::new())
}
";
    let main = "module app.main;
import app.kinds;
fn main() -> Int { kinds.run(kinds.Shape::Empty) }
";
    let found = unused_in_program(&[
        ("liyana.toml", MANIFEST),
        ("src/main.liy", main),
        ("src/kinds.liy", kinds),
    ]);
    assert_eq!(found, ["kinds.liy: import std.io"]);
}

/// The fix changes the file of the import, and the package still has no error.
#[test]
fn the_fix_for_an_import_of_another_module_works() {
    let util = "module app.util;
import std.io;
import std.vec;
pub fn count() -> Int { [1, 2][0] }
";
    let main = "module app.main;
import std.vec;
import app.util;
fn main() -> Int { util.count() + [3][0] }
";
    let dir = folder(&[
        ("liyana.toml", MANIFEST),
        ("src/main.liy", main),
        ("src/util.liy", util),
    ]);
    let output = aic(dir.path(), &["diag", "apply-fixes", ".", "--warn-unused"]);
    assert!(output.status.success(), "{output:?}");
    let read = |name: &str| fs::read_to_string(dir.path().join(name)).expect("read");
    assert_eq!(read("src/main.liy"), main);
    assert_eq!(read("src/util.liy"), util.replace("import std.io;\n", ""));
    assert_eq!(unused(dir.path(), "."), [""; 0]);
}
