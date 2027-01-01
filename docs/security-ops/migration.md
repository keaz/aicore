# Migration Tooling (`liyana migrate`)

*For users of Liyana.*

`liyana migrate` provides deterministic upgrade assistance across source and IR artifacts. For the whole way from AICore to Liyana, with the installation, the editor and the packages, see [From AICore To Liyana](../upgrade-to-liyana.md).

## Command modes

Dry-run JSON report:

```bash
liyana migrate <path> --dry-run --json
```

The same list for people, one line for each file that gets another name:

```bash
liyana migrate <path> --dry-run
```

Apply changes and write an artifact report:

```bash
liyana migrate <path> --report target/ops/migration-report.json
```

## Current automated rules

- `MIG001` (low risk): replace deprecated `std.time.now(...)` calls with `std.time.now_ms(...)`.
- `MIG002` (high risk): replace legacy `null` with `None`.
- `MIG003` (medium risk): migrate legacy IR JSON to current `schema_version`.
- `MIG004` (medium risk): show the change of a `Map` or `Set` of the caller in the signature.
- `MIG005` (low risk): give the files of a project their present names.

### The new names (`MIG005`)

A project from before the rename has `aic.toml` and sources that end in `.aic`. Both still work ([how long](../compatibility-migration-policy.md#when-the-old-names-go-away)). This rule moves the project:

| Before | After |
|---|---|
| `src/main.aic` | `src/main.liy` |
| `tests/golden/list.aic.golden` | `tests/golden/list.liy.golden` |
| `aic.toml`, `aic.workspace.toml`, `aic.lock`, `aic.registry.json` | `liyana.toml`, `liyana.workspace.toml`, `liyana.lock`, `liyana.registry.json` |
| `.aic-checkpoints/`, `.aic-sessions/` | `.liyana-checkpoints/`, `.liyana-sessions/` |
| `aic = ">=0.1.0"` in `[package]` | `liyana = ">=0.1.0"` |
| `main = "src/main.aic"` in a manifest or a lock file | `main = "src/main.liy"` |
| the checksum of a package in a folder, in the lock file | the checksum with the new names, if it was right before |
| `.aic-cache/` in `.gitignore` | `.liyana-cache/` |

Comments and the order of a manifest stay. For a path of one file or a folder in a project, only the files there move, and `main` in the manifest above follows.

**Conflicts.** Nothing is written, and the exit code is 1, when

- the present name is there already, such as `src/main.liy` next to `src/main.aic`
- `[package]` has both keys, `aic` and `liyana`
- a link points to a file that moves

The report lists all of them, so that one look is enough.

**To do by hand.** The rule does not change a text that `liyana` does not read: a script, a workflow in `.github/`, a `Makefile`, a document, a string in a program. The report lists each file with such an old name and the lines. It also lists an entry of the lock file that was out of date before.

**Left alone.** The report also lists what has old names and belongs to somebody else: a package that `liyana pkg install` got from a registry, a repository inside of the project, such as a submodule, and a linked folder outside of the project. A program can use packages with old and new names together.

**If something fails.** The list of all steps is in `.liyana-migration` in the project before the first one starts. When a step fails, the command takes back the ones before it. After a crash, the next `liyana migrate` takes back that run first. It does not touch a file that somebody changed since then, and says which one it is.

**The way back.** `liyana checkpoint create` before the migration, and `liyana checkpoint restore <id>` after it, bring the sources and the project files back to their old names, but not `liyana.registry.json`, which is not in a checkpoint. A commit is a way back for all files.

`--keep-names` leaves this rule out. Use it for a package that an older version of the tool still has to read.

### Hidden changes of a `Map` or `Set` (`MIG004`)

A function that changes a `Map` or `Set` of its caller has to say so, otherwise it is `E1378` (see [Memory](../reference/memory.md#changes-of-a-map-or-set-of-the-caller)). The rule changes older programs so that they compile and do what they did before:

- the parameter becomes a `RefMut`, or `&mut self` in a method, also in the trait and in all of its `impl` blocks
- the body reads the parameter with `*` where it needs the whole value: `map.insert(*stock, name, 1)`
- each call lends the value: `deliver(&mut shop.stock, "pear")`
- the name at the call becomes a `let mut`; a parameter of the caller becomes a `RefMut` too, or gets a `let mut stock = stock;` when the caller returns it

The rule works on whole programs: every `main.aic` of the path, and each file that belongs to none. It checks each program with its edits before it writes them. It leaves a function as it is, with a warning that names the file, the line and the reason, when

- the argument at a call has no name, as in `drain(make_stock())`, or is a name of a pattern
- the function is used as a value, or gets the parameter from a closure
- the program has other errors

Read the edits before you commit them. A change that nobody meant is then in the signature, where a review can find it: a function such as `has_stock(&mut stock, name)` should not change anything.

Closures that change what they captured are not a part of this rule. `E2016` names the parameter that has to allow the effect `change`.

## Attributes of a web framework

The compiler knew the attributes `get`, `post`, `put`, `patch`, `delete`, `filter`, `body`, `header`, `path`, `query` and `validate` of a web framework, and wrote a function `build_annotated_app` from them. It does not know them now: each is `E1376`, an unknown attribute, and the command `aic web-gen`, which showed that function, is gone. No rule of `liyana migrate` changes such a program, because the calls depend on the framework.

Write what the function did, in the program:

- register each route with a call. `aic web-gen` of an older compiler printed these calls; copy them from there.
- read the body, a header, or a part of the path or the query at the start of the handler
- check the fields of a value in a function that returns a `Result`

A route is then a value that holds the function:

```liyana
import std.vec;

struct Route {
    path: String,
    handle: Fn(String) -> Result[String, String],
}

// Before: #[get("/users")]
fn show_user(name: String) -> Result[String, String] {
    // Before: #[validate(required)]
    if name == "" {
        return Err("the name is empty");
    }
    Ok(f"user {name}")
}

fn routes() -> Vec[Route] {
    [Route { path: "/users", handle: show_user }]
}
```

## Concurrency Migration (AGX3)

For the `std.concurrent` functions of `IntMutex` (`mutex_int`, `lock_int`, `unlock_int`)
and for the constructors that return a zero handle on failure (`channel`, `spawn`, `arc_new`, etc.),
use deterministic deprecation diagnostics as the migration driver:

```bash
liyana check <path> --json
```

Every deprecated call emits `E6001` with a machine-readable replacement hint, which can be scripted by agents to stage incremental rewrites to `Mutex[T]` and to the `try_` constructors.

`IntChannel` and its functions, `spawn_task`, `spawn_group` and `select_first` are not in `std` any more. Each use is an error whose help names the replacement, for example `E1218` for a call of `channel_int`.

## Compatibility strategy

- apply source and IR migrations before release branch cut
- keep migration operations deterministic (`--dry-run --json` reports are stable)
- combine migration checks with:
  - `python3 scripts/release/release_ops.py policy`
- treat high-risk edits as mandatory human review items

## Report schema

Reports contain:

- `schema_version`: migration report schema version
- `files_scanned`, `files_changed`, `edits_planned`
- `high_risk_edits` summary
- per-file edits with rule id, risk level, line/column, and before/after snippets
- `moves`: the old and the new path of each file and folder, `from` and `to`. The paths in `files` are the old ones.
- `conflicts`, `manual_steps`, `left_alone`: a `path` and a `message` each

All paths start at the folder of the migration; a manifest above it begins with `../`. A second run has no edits and no moves.

`high_risk_edits > 0` means manual review is required before release.

## Rollback plan

1. keep pre-migration commit/tag for rollback.
2. run dry-run report and store it as release evidence.
3. if post-migration checks fail, restore baseline commit.
4. re-apply only reviewed edits manually, then re-run `make ci`.
5. attach migration report and rollback notes to incident log.

## Example workflow

```bash
liyana migrate examples/ops/migration_v1_to_v2 --dry-run --json
liyana migrate examples/ops/migration_v1_to_v2 --report target/ops/migration-report.json
liyana check examples/ops/migration_v1_to_v2/src/main.liy
```
