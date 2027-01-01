# `liyana init` Agent Guide

*For AI agents that write Liyana programs.*

Related docs:
- [Agent-First Liyana Command Playbook](../liyana-command-playbook.md)
- [`docs/cli-contract.md`](../../cli-contract.md)
- [`src/project.rs`](../../../src/project.rs)

## What it does

`liyana init [path]` scaffolds a project with:

- `liyana.toml`, with the name of the folder as the name of the package
- `src/main.liy`
- `.gitignore`, for the files that `liyana` writes and can write again
- `examples/`
- `docs/`
- `tests/`

Implementation source: [`src/project.rs`](../../../src/project.rs).

Starter program intent in `src/main.liy`:
- module declaration (`module my_service.main;` in a folder `my_service`)
- std import (`import std.io;`)
- `Option[Int]` + exhaustive `match`
- explicit effect/capability declaration on `main`

## Name of the package

The name of the folder must be a valid name for a module: ASCII letters, digits and `_`, with no digit at the start, and not a word of the language or `std`. Another name is changed, and the output says so:

| Folder | Package |
|---|---|
| `my_calc` | `my_calc` |
| `my-calc`, `my calc` | `my_calc` |
| `2048`, `match` | `app_2048`, `app_match` |
| no letter or digit of ASCII | `app` |

## When to use

Use `liyana init` when an agent needs a clean Liyana project root and no existing package/workspace structure exists.

## When not to use

- Do not run it in a folder that has a `liyana.toml` or a `src/main.liy`: it refuses such a folder. The same holds for `aic.toml` and `src/main.aic`, the names from before. Such a project works as it is, and `liyana migrate` gives it the new names.
- Do not use it for adding a new package to an existing workspace; scaffold manually to preserve workspace wiring.

## Folders that have files already

- `liyana init` never replaces a file.
- When `liyana.toml` or `src/main.liy` exists, it changes nothing, names the files that exist on stderr, and ends with the exit code `1`:

  ```text
  init: my_service already has `liyana.toml` and `src/main.liy`; nothing is changed
  help: use another folder, or delete what is there for a new project
  ```

- There is no option to replace them. For a new project in the same folder, delete these files first.
- Other files, such as `README.md` or `.git`, are no problem. An existing `.gitignore` stays as it is, so add the lines for the files of `liyana` to it: `.liyana/`, `.liyana-cache/`, `.liyana-checkpoints/` and `.liyana-sessions/`.

## Common failure modes

- Exit code `1`: the folder has a `liyana.toml` or a `src/main.liy` already.
- Filesystem permission/path errors when creating directories or writing starter files.
- Immediate std import failures on fresh machines when global std toolchain has not been installed.

## Deterministic follow-up commands

```bash
liyana init my_service
cd my_service

liyana setup                # optional if std is not installed yet
liyana check src/main.liy
liyana run src/main.liy
liyana lock .
```

## Agent checklist

1. Choose a folder without a `liyana.toml` and a `src/main.liy`.
2. Run `liyana init <path>`, and stop when the exit code is not `0`.
3. Run `liyana check src/main.liy --json`.
4. If std imports fail, run `liyana setup` and retry check.
5. Capture deterministic baseline by running `liyana lock .`.
