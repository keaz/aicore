# Compatibility and Migration Policy

*For users of Liyana.*

This policy defines what Liyana treats as compatibility guarantees and how migrations are handled.

## Stability Domains

1. CLI contract (`liyana contract --json`)
2. Canonical IR schema version (`schema_version`)
3. Diagnostic code namespace and semantics
4. Standard library API baseline (`docs/std-api-baseline.json`)
5. Release metadata formats (repro manifest, SBOM, provenance)
6. Support policy ([lts-policy.md](release/lts-policy.md), `docs/release/compatibility-matrix.json`)

## Versions Before 1.0

- A patch version (`0.1.0` to `0.1.1`) breaks no program. The exceptions are a wrong result and a security problem.
- A minor version (`0.1` to `0.2`) can break programs. Each such change has a line in `CHANGELOG.md` (before the release, in a file in `changes/`), and an error that says what to write now. `liyana migrate` has a rule for it when a program can do the change safely.
- A function of `std` that goes away gives the warning `E6001`, with its replacement, in at least one minor version before.
- The same source never gets another meaning without a message. When a meaning has to change, the old form is an error for one minor version.

A package can write [`language = 1`](package-workflow.md#the-version-of-the-language) already. The rules from version 1.0, and the reasons, are in the [decision record](adr/0005-language-versions.md).

### How the promise is tested

`scripts/release/last_release.py` compares the checkout with the newest release. Before the first release it says that there is nothing to compare.

- `last_release.py removals` (in `make docs-check`): a function that is not in `docs/std-api-baseline.json` any more was in `DEPRECATED_APIS` of the last release. Each name that went away has its help in `REMOVED_ITEMS` or `REMOVED_MODULES` (`src/std_policy.rs`) and a line in a file in `changes/`. A patch version takes nothing away.
- `last_release.py examples` (`make last-release-check`, each night and before a release): this compiler checks and builds the examples of the last release. One that fails is in `scripts/release/expected-breaks.txt`, with the codes and with its line of `changes/`.
- `last_release.py packages` (in `make packages-check`, each night and before a release): the same for the packages, with their versions from the time of the last release.

The check of the newest package tags also verifies migrations during a planned break.
For example, [`config` v0.1.0](io-migration.md#16-configurations-and-logs-are-packages)
uses the old `JsonError`. Its entry in `scripts/ci/packages.txt` pins the tag's commit,
`E1242` and the package author's corrected commit. In a temporary checkout,
`liyana diag apply-fixes` must report exactly that error and apply one fix. The resulting
sources must match the author's sources byte for byte, allowing the change from `.aic`
to `.liy`. Both trees must pass checks, tests, example builds and proof comparison.
The next tag must pass unmodified. Remove the migration entry then. The comparison with
the last compiler release always uses the original package sources.

## Compatibility Rules

### CLI

- Command removals/renames are breaking.
- Flag behavior changes are breaking if existing automation can change outcome.
- Breaking CLI changes require:
  - contract version bump
  - migration notes
  - compatibility tests updated

### IR

- `schema_version` increments on incompatible structural changes.
- `liyana ir-migrate` must support migrating from previous public schema.
- `liyana migrate` must provide deterministic dry-run/apply reports for known source + IR breakages.

### Diagnostics

- Diagnostic codes are stable machine identifiers.
- Existing codes cannot be repurposed.
- New codes must be registered in `diagnostic registry` and documented.

### Std API

- Removals and signature changes are breaking.
- Deprecate first; remove only in a planned window.
- `liyana std-compat --check --baseline docs/std-api-baseline.json` is required in CI.

#### Unstable parts of `std`

A new part of `std` can have the mark `#[unstable]`. The guarantees of this document do not cover it: it can change or go away in each version, and nothing has to be deprecated first.

- The mark comes before a function, a method, a struct, an enum, a trait, a type or a constant of `std`. A method of an unstable type or trait is unstable too.
- `liyana doc` and the editor show the mark.
- Each use is the error `E6010` until the package names the part in its `aic.toml`: `unstable = ["std.concurrent.select_any"]` in `[package]`. The error has the whole line. The name of a type or a trait is enough for its methods and variants, and the name of a module for all of its parts.
- The error is for packages with [`language = 1`](package-workflow.md#the-version-of-the-language), and from version 1.0 of `liyana` for all programs. Each package has its own list: a package that uses an unstable part does not need a line in the packages of its users.
- A name in the list that is no unstable part of `std` is the warning `E2137`. So you see when a part gets stable.
- `docs/std-api-baseline.json` has `"unstable": true` for such a part. `liyana std-compat --check` accepts each change of it.
- A part that loses the mark is stable from then on. A stable part cannot get the mark: this is a breaking change.
- No other package can use the mark. A package says with its version what can change.

## The Rename To Liyana

AICore gets the name **Liyana** ([#768](https://github.com/keaz/aicore/issues/768)). The reasons are in the [decision record](adr/0007-liyana-name.md). The meaning of a program does not change.

[From AICore To Liyana](upgrade-to-liyana.md) shows the way for a project, step by step. This section has the rules.

Version 0.3.0 has the new names. No patch version has a part of the rename. Before 0.3.0, nothing changes for users.

### The names

"Both" means that the tools read the old and the new name from 0.3.0 until 1.0, and write the new one.

| What | Old | New | Old name |
|---|---|---|---|
| Language | AICore | Liyana | Only in old releases, old pages and the names below that stay |
| Command | `aic` | `liyana` | Both. `aic` does the same, with one line about the new name on standard error |
| Source file | `.aic` | `.liy` | Both |
| Main file without `main` in the manifest | `src/main.aic` | `src/main.liy` | Both |
| Manifest | `aic.toml` | `liyana.toml` | Both |
| Version of the tool, in `[package]` | `aic = ">=0.1.0"` | `liyana = ">=0.3.0"` | Both |
| Workspace | `aic.workspace.toml` | `liyana.workspace.toml` | Both |
| Lock file | `aic.lock` | `liyana.lock` | Both |
| Registry settings | `aic.registry.json` | `liyana.registry.json` | Both |
| Settings in the environment that a page names, also for programs that run | `AIC_*` | `LIYANA_*` | Both |
| Folder of the user | `~/.aic` | `~/.liyana` | See [below](#folders) |
| Folders in a project | `.aic`, `.aic-cache`, `.aic-checkpoints`, `.aic-sessions`, `.aic-replay` | `.liyana`, `.liyana-cache` and so on | See [below](#folders) |
| Downloads | `aicore-<tag>-<system>.tar.gz` with `aic` | `liyana-<tag>-<system>.tar.gz` with `liyana` and `aic` | Old releases keep their files and their way to check them |
| Code block in Markdown | `aic` | `liyana` | Both |
| Editor: language and settings | `aic`, `aic.*` | `liyana`, `liyana.*` | Both |
| Compiler in its own language | `aicc`, `compiler/aicc/` | `liyanac`, `compiler/liyanac/` | None: it is not released |
| Rust crate | `aicore` | `liyana` | None: it is not published |

These names stay, because programs read them and people do not:

| Name | Where |
|---|---|
| `aic-compiler-json` and its versions | `liyana contract --json` |
| `https://aicore.dev/schemas/` | `$id` of the JSON schemas |
| `aicore_memory_counts` | `kind` of a report about memory |
| `aic-test-replay-v2` | `schema` of a replay file of `liyana test` |
| `aicore-sbom-v1` | `format` of the list of packages in a release |
| `aicore-pkg-v1` | First line of the text that the signature of a package in a registry is for |
| `[aic][tls-policy][unsafe] AIC_TLS_POLICY_UNSAFE` | Line that a program writes when it does not check certificates. Tools that watch logs look for it |
| `AIC_RT_STRING_ERROR` | Message of a panic in `std.string` |
| `aic` as the name of the tool | SARIF, and the source of a diagnostic in an editor |
| Diagnostic codes such as `E1214` | All messages |
| `aic_rt_*`, `AicString` and other names of the C runtime | Generated programs. No source of a user names them |
| `keaz/aicore`, `keaz/aicore-*` | Repositories, addresses of packages, and the signature of a release |
| `keaz.aic-language-tools` | Identifier of the editor extension. Its title is new |

A message for people has the new name, also in a program that runs: `Liyana panic at src/main.liy:4:11: ..`, `Liyana runtime: out of memory: ..`. It is in the program from its build, so a program from an older version still writes `AICore panic`. The codes, the exit codes and the rest of the line are the same.

The answers of the commands have the same fields, codes, places and versions for a project with the old names and for one with the new names. Only the paths differ, and the digests that are made from them. [`tests/protocol_rename_tests.rs`](../tests/protocol_rename_tests.rs) checks this against the schemas.

### Paths from before

A patch, a checkpoint or a replay can have a path from before a file got its new name. No command uses the new file for such a path without a word about it, and no project gets a file two times:

- A patch for a file that is not there any more is a conflict that names the file with the other ending. So is `create_file` next to it. A receipt from before is out of date.
- `liyana checkpoint restore` is the way back: a file of the checkpoint takes the place of the same file with its new name, and the answer lists it in `replaced_paths`.
- `liyana test --replay` fails when it finds no test. A property test keeps the values that it gets for a seed.
- A lock of a session still holds after the file of its symbol got the ending `.liy`.

### When both are there

- **One source with both endings**, such as `app/math.aic` and `app/math.liy`: an error that names both files, when the program uses one of them. This includes `src/main.aic` next to `src/main.liy`, and two files that declare different modules. Delete the old one, or give one of them another name.
- **A generated file next to one with the other ending**: `liyana testgen` and `liyana synthesize` write a file with the ending of the file that it is for. They refuse to write it when the same name is there with the other ending, because each test would run twice.
- **One module in two files with different endings**, `app/math.aic` and `src/app/math.liy`: the same error.
- **Two manifests, workspace files, lock files or registry settings in one folder**: an error that names both files. The search for a project stops at the nearest folder with one of the two names.
- **`aic` and `liyana` in one `[package]`**: an error.
- **A variable with both names**: the new name counts, without a message.
- **Old and new packages in one program**: this works. Each package has its own names. Both endings can also be in one package, for files with different names.
- **`main = "src/main.aic"` when only `src/main.liy` is there**: an error that shows the line to write. The tools do not guess.

A project with `aic.toml` keeps `aic.lock`, so older versions of the tool can still work in it. `liyana migrate` moves the sources, the manifest and the lock file together, or changes nothing ([rules](security-ops/migration.md#the-new-names-mig005)).

### Folders

- `LIYANA_HOME` names the folder of the user, and `AIC_HOME` when only that one is set. Without both it is `~/.liyana`. The standard library is installed there again.
- Nothing in `~/.aic` is changed or removed. A package from git or a registry that is only there is read from there.
- In a project, the folders for sessions and checkpoints are used under their old name as long as the new one is not there. Results of builds and caches are made again. `liyana migrate` moves what belongs to the user.

### When the old names go away

Version 1.0 is the first one that can remove them. All of this has to be true before:

1. A release with a line in "Changes that break older programs" says which version removes them.
2. In at least one minor version, each use of an old command, source file or project file gives a warning that names `liyana migrate`.
3. The packages in `scripts/ci/packages.txt`, `aicore-web` and `aicore-postgres-client` have a release with the new names.
4. The command line contract gets version 2.0, because a command goes away.

Afterwards an old name is an error that names `liyana migrate`, and never a file that is left out without a message. `liyana migrate` still reads the old names.

### Entries in `changes/`

Each part comes with its line for the change log, in the same commit:

| Issue | What the line says | Breaks something |
|---|---|---|
| [#770](https://github.com/keaz/aicore/issues/770) | The command is `liyana`, and `aic` still works | A script that expects nothing on standard error of `aic` |
| [#771](https://github.com/keaz/aicore/issues/771) | Source files end in `.liy` | Two files for one module with both endings |
| [#772](https://github.com/keaz/aicore/issues/772) | A folder in `LIYANA_STD_ROOT` can have both endings | No |
| [#773](https://github.com/keaz/aicore/issues/773) | New names for project files, settings and folders | A script that reads `~/.aic` or `.aic-cache` |
| [#776](https://github.com/keaz/aicore/issues/776) | `liyana migrate` moves a project | No |
| [#778](https://github.com/keaz/aicore/issues/778) | `liyana init` makes the new files | A script that expects `aic.toml` after `init` |
| [#781](https://github.com/keaz/aicore/issues/781) | The editor knows `.liy` | No |
| [#782](https://github.com/keaz/aicore/issues/782) | New names of the downloads | A script that downloads a release |

### How the upgrade is tested

- `tests/upgrade_tests.rs` works with a workspace of version 0.1.0 (`tests/upgrade/workspace-0.1`) and compares the command line contract with the one from before the rename.
- `tests/migrate_names_tests.rs` moves that workspace with `liyana migrate`: the programs print the same, the lock file is right, and a second run has nothing to do.
- `last_release.py` checks the examples and packages of the last release with their old names.
- `python3 scripts/release/rename_baseline.py compare` finds a source that got lost in a move, or that has both endings.
- The numbers from before the rename, and the failures that were there already, are in the [baseline](maintainer/liyana-baseline.md).

## Migration Workflow

1. Propose breaking change with migration impact section.
2. Add/adjust migration tooling (`liyana migrate`, `liyana ir-migrate`, std compatibility checks, docs).
3. Add tests for old-to-new behavior.
4. Update docs and examples, and add a file to [changes](../changes/README.md) with a line that says what breaks and what to do.
5. Pass `python3 scripts/release/release_ops.py policy` in CI.

## Policy Validation

Run:

```bash
python3 scripts/release/release_ops.py policy
liyana migrate examples/ops/migration_v1_to_v2 --dry-run --json
```

The first command checks that the required documents and workflows are there, and that they agree about the supported versions.
