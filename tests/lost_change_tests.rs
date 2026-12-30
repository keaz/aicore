//! `E6011`: a program changes a map from `arc_get`, `read_lock` or `tl_get`, and nothing
//! reads that map afterwards (`src/ownership/changes/unread.rs`).

mod support;

use support::library::driver::{run_frontend, run_on_compiler_stack};

use aicore::diagnostics::{Diagnostic, Severity};
use tempfile::tempdir;

const DECLARATIONS: &str = r#"
import std.concurrent;
import std.map;
import std.set;
import std.vec;

type Table = Map[String, Int];
struct State { count: Int, table: Table, seen: Set[Int], parts: Vec[Table] }
fn fill(m: RefMut[Table]) -> () { map.insert(*m, "a", 1); }
fn hand_on(m: Table) -> Table { m }
fn tell(e: ConcurrencyError) -> () { let _ = e; }
"#;

/// Checks one function, whose parameter `s` has the type `ty`.
fn warnings(ty: &str, result: &str, body: &str) -> Vec<Diagnostic> {
    let source = format!(
        "{DECLARATIONS}fn f(s: {ty}, n: Int) -> {result} effects {{ concurrency }} capabilities {{ concurrency }} {{ {body} }}\nfn main() -> Int {{ 0 }}\n"
    );
    let dir = tempdir().expect("make a folder");
    let file = dir.path().join("main.aic");
    std::fs::write(&file, source).expect("write the program");
    let found = run_on_compiler_stack("lost-changes", move || run_frontend(&file))
        .expect("start the compiler")
        .expect("check the program")
        .diagnostics;
    let errors: Vec<_> = found
        .iter()
        .filter(|it| matches!(it.severity, Severity::Error))
        .collect();
    assert!(errors.is_empty(), "{body}: {errors:#?}");
    found.into_iter().filter(|it| it.code == "E6011").collect()
}

const ARC: &str = "let Ok(t) = arc_get(s) else { return };";

#[test]
fn a_change_that_nobody_reads_is_a_warning() {
    let table = "Arc[Table]";
    for (ty, body, reader, changer) in [
        (table, format!("{ARC} map.insert(t, \"a\", 1);"), "arc_get", "insert"),
        (table, format!("{ARC} let _ = map.remove(t, \"a\");"), "arc_get", "remove"),
        (table, format!("{ARC} for i in 0..n {{ map.insert(t, f\"{{i}}\", 1); }}"), "arc_get", "insert"),
        (table, "for i in 0..n { let Ok(t) = arc_get(s) else { return }; map.insert(t, f\"{i}\", 1); }".to_string(), "arc_get", "insert"),
        // A look before the change does not see it.
        (table, format!("{ARC} if map.size(t) < n {{ map.clear(t); }}"), "arc_get", "clear"),
        ("RwLock[State]", "let Ok(t) = read_lock(s) else { return }; set.add(t.seen, t.count);".to_string(), "read_lock", "add"),
        ("RwLock[State]", "let Ok(t) = read_lock(s) else { return }; map.insert(t.parts[0], \"a\", 1);".to_string(), "read_lock", "insert"),
        ("ThreadLocal[Table]", "let _ = map.insert(tl_get(s), \"a\", 1);".to_string(), "tl_get", "insert"),
        ("ThreadLocal[Table]", "let mut t = tl_get(s); t = map.insert(t, \"a\", 1); t = map.update(t, \"a\", 0, |n| n + 1);".to_string(), "tl_get", "insert"),
        // An error holds no map, so nobody can see the change through it.
        (table, "let add = || -> Result[Bool, ConcurrencyError] { map.insert(arc_get(s)?, \"a\", n); Ok(true) }; let _ = add();".to_string(), "arc_get", "insert"),
        (table, "match arc_get(s) { Ok(t) => { map.insert(t, \"a\", 1); }, Err(e) => tell(e) }".to_string(), "arc_get", "insert"),
        // The closure of a task gets a map of its own, too.
        (table, "let _task = try_spawn(|| -> Int { let Ok(t) = arc_get(s) else { return 0 }; map.insert(t, \"a\", 1); 1 });".to_string(), "arc_get", "insert"),
    ] {
        let found = warnings(ty, "()", &body);
        let [warning] = found.as_slice() else {
            panic!("{body}: {found:#?}");
        };
        let what = if changer == "add" { "set" } else { "map" };
        assert_eq!(
            warning.message,
            format!("this change is lost: nothing reads the {what} from '{reader}' afterwards")
        );
        let labels: Vec<_> = warning.spans.iter().map(|it| it.label.as_deref()).collect();
        let changes = format!("'{changer}' changes the {what} here");
        let gives = format!("'{reader}' gives the value here");
        assert_eq!(labels, [Some(changes.as_str()), Some(gives.as_str())], "{body}");
        assert!(warning.help[0].starts_with(&format!("`{reader}` gives a value of its own")));
    }
}

#[test]
fn a_change_with_a_reader_is_no_warning() {
    let get = "let Ok(t) = arc_get(s) else { return 0 };";
    for (ty, body) in [
        ("Arc[Table]", format!("{get} map.insert(t, \"a\", 1); map.size(t)")),
        ("Arc[Table]", format!("{get} let next = map.insert(t, \"a\", 1); next[\"a\"]")),
        ("Arc[Table]", format!("{get} let mut sum = 0; for i in 0..n {{ sum += map.size(t); map.insert(t, f\"{{i}}\", 1); }} sum")),
        ("Arc[Table]", format!("{get} map.insert(t, \"a\", 1); if n > 3 {{ return 0; }} map.size(t)")),
        ("Arc[Table]", format!("{get} let look = || -> Int {{ map.size(t) }}; look()")),
        ("Arc[Table]", format!("{get} let shelf = [t]; map.insert(shelf[0], \"a\", 1); map.size(shelf[0])")),
        ("Arc[Table]", format!("{get} map.insert(t, \"a\", 1); map.size(hand_on(t))")),
        // The walk does not follow what a function of the program does with the map.
        ("Arc[Table]", "let Ok(got) = arc_get(s) else { return 0 }; let mut t = got; fill(&mut t); 0".to_string()),
        ("RwLock[State]", "let Ok(t) = read_lock(s) else { return 0 }; map.insert(t.table, \"a\", 1); let u = t; map.size(u.table)".to_string()),
        ("RwLock[Table]", "let Ok(held) = write_lock(s) else { return 0 }; let mut g = held; g.value = map.insert(g.value, \"a\", 1); 0".to_string()),
        ("Arc[Mutex[Table]]", "let Ok(m) = arc_get(s) else { return 0 }; let Ok(held) = lock(m) else { return 0 }; let mut g = held; g.value = map.insert(g.value, \"a\", 1); 0".to_string()),
        ("ThreadLocal[Table]", "tl_set(s, map.insert(tl_get(s), \"a\", 1)); 0".to_string()),
        ("ThreadLocal[Table]", "let t = tl_get(s); map.insert(t, \"a\", 1); tl_set(s, t); 0".to_string()),
        // A map that the function made itself is another matter.
        ("Int", "let t: Table = map.new_map(); map.insert(t, \"a\", 1); s".to_string()),
    ] {
        let found = warnings(ty, "Int", &body);
        assert!(found.is_empty(), "{body}: {found:#?}");
    }
    let result = warnings(
        "Arc[Table]",
        "Table",
        "let Ok(t) = arc_get(s) else { return map.new_map() }; map.insert(t, \"a\", 1)",
    );
    assert!(result.is_empty(), "{result:#?}");
}
