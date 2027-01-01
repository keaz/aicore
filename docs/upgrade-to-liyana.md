# From AICore To Liyana

*For users of Liyana.*

The language AICore is called **Liyana** from version 0.3.0 on. The command `aic` is `liyana`, and a source ends in `.liy` and not in `.aic`. The language itself is the same: a program means what it meant before.

**You do not have to change anything now.** The old command, `.aic` files, `aic.toml` and the `AIC_*` settings work until version 1.0. This page is for the day when you want to move, and for the few things that are different at once.

- [What is different at once](#what-is-different-at-once)
- [1. Install the new version](#1-install-the-new-version)
- [2. See what a migration would do](#2-see-what-a-migration-would-do)
- [3. Migrate](#3-migrate)
- [4. Do the rest by hand](#4-do-the-rest-by-hand)
- [5. Your editor](#5-your-editor)
- [Packages](#packages)
- [The way back](#the-way-back)
- [What keeps its name](#what-keeps-its-name)

## What is different at once

These five can surprise a script, also in a project that you do not migrate:

| What | What to do |
|---|---|
| An archive of a release is called `liyana-<version>-<system>.tar.gz`, and so is the folder in it | Change the name in the script that downloads it, and copy `liyana` and `aic` ([commands](release/verify-download.md)) |
| `aic` writes one line on standard error: ``note: `aic` is now `liyana`; the old name works until version 1.0``. `aic --version` prints `liyana` and the version | Call `liyana`. Standard output and the exit code are the same |
| The folder of the user is `~/.liyana` | Run `liyana setup` once. Packages that are only in `~/.aic` are still read, and nothing there is changed |
| The folder for copies of dependencies in a project is `.liyana-cache` | Write `.liyana-cache/` into `.gitignore`, next to `.aic-cache/`. `liyana migrate` does it for you |
| A program that you build again writes `Liyana panic at ..` and not `AICore panic at ..` | Change a tool that looks for these words. The rest of the line is the same |

The [change log](../CHANGELOG.md) has the other changes of each version. If you come from 0.1.0, read the ones of 0.2.0 too: they are not about names.

## 1. Install the new version

[Download and check it](release/verify-download.md), or build it from the source. Put `liyana` and `aic` into one folder: `aic` starts the `liyana` that is next to it. Take an old `aic` away that comes earlier in your `PATH`:

```bash
which -a liyana aic
liyana --version
liyana setup
```

Then look if your project works as it is:

```bash
liyana check .
liyana test .
```

When there are errors, they come from other changes between the versions. Correct them first, and migrate the names afterwards.

## 2. See what a migration would do

Commit your work, so that you can go back. Then:

```bash
liyana migrate . --dry-run
```

This writes nothing. For a small project it prints:

```text
migration: scanned=3 changed=2 edits=5 high-risk=0 moves=3 dry-run=true
  .gitignore [ignore] edits=4 highest-risk=low
    MIG005 2:1 git ignores the present name of the file or folder
    ..
  aic.toml [manifest] edits=1 highest-risk=low
    MIG005 3:9 `main` names the file with its present name
  aic.lock -> liyana.lock
  aic.toml -> liyana.toml
  src/main.aic -> src/main.liy
to do by hand:
  - .github/workflows/ci.yml: line 6 has the old name of a file
```

**When it finds conflicts**, the exit code is 1, and a run without `--dry-run` changes nothing either:

```text
conflicts, so nothing is changed:
  - src/main.aic: `src/main.liy` is there already. Delete the one that is out of date, or give one of them another name
```

The list has all conflicts. Settle them, and look again.

`--json` gives the same answer to a program. [The page of `liyana migrate`](security-ops/migration.md#the-new-names-mig005) has each file that moves and all rules.

## 3. Migrate

```bash
liyana migrate .
liyana check .
liyana test .
```

A run changes everything, or nothing: when one step fails, the steps before it are taken back. A second run finds nothing to do.

A build does not need the folders `.aic` and `.aic-cache` any more. You can delete them.

**Do not migrate yet** when somebody has to read the project with a version before 0.3.0. That version finds no `liyana.toml`. `liyana migrate --keep-names` does everything else and leaves the names as they are.

## 4. Do the rest by hand

`liyana migrate` does not change a text that `liyana` does not read. It lists the files and lines. Usually these are:

- **Scripts and workflows:** `aic check src/main.aic` becomes `liyana check src/main.liy`.
- **Settings of the environment:** `AIC_STD_ROOT` becomes `LIYANA_STD_ROOT`, and so on for each `AIC_*`. When both are set, the new one counts. A program of yours that reads its own `AIC_*` variables is not a part of this: nobody renames them for you.
- **Text for people:** code blocks in Markdown can have the name `liyana` and not `aic`. Both work.
- **Paths in stored files:** a patch or a list of tests that names `src/main.aic` does not find it any more. `liyana` says so and does not guess.

This finds what is left:

```bash
git grep -nwE 'aic|AIC_[A-Z_]+'
```

## 5. Your editor

**VS Code:** the extension has the same identifier as before, `keaz.aic-language-tools`, so it updates itself. Settings under `aic.*`, key bindings and `"type": "aic"` in `launch.json` still work. `[aic]` in the settings is only for `.aic` files, so copy it to `[liyana]` after the migration. [All names](../tools/vscode-aic/README.md#from-aicore-to-liyana).

**Other editors:** start `liyana lsp`, and use it for the endings `.liy` and `.aic` ([examples](ide-integration.md)). The settings of the server are under `liyana`, and under `aic` as before.

## Packages

- **Packages that you use** can have old or new names, in any mixture. Each package has its own. You do not have to wait for them, and they do not have to wait for you.
- **A package that you publish:** a version with the new names needs Liyana 0.3.0 or newer. Say so in its `liyana.toml`, with `liyana = ">=0.3.0"` in `[package]`, and give it a new version. A tag that people use already must not change.
- **The addresses** of the packages of this project stay `https://github.com/keaz/aicore-*`. Your `[dependencies]` need no change.

## The way back

As long as you did not commit the migration, take the commit from before:

```bash
git stash push --include-untracked --message "names of Liyana"
```

The changes are then in the stash. `git stash drop` deletes them, and `git stash pop` brings them back.

After the commit, `git revert <commit>` does the same. Without git, make a checkpoint before the migration:

```bash
liyana checkpoint create
liyana migrate .
liyana checkpoint restore ckpt-0001
```

`liyana checkpoint list` has the names. A checkpoint has the sources, the manifests and the lock file. It does not have `.gitignore` and `liyana.registry.json`.

With the old names back, an older version of the tool can read the project again. Its folder `~/.aic` is still there.

## What keeps its name

Programs read these names, or links lead to them. They have the old name on purpose:

- the repository `https://github.com/keaz/aicore`, and `keaz/aicore-*` for the packages. Clone, issue and release addresses stay, and the attestation of a release names this repository
- the extension `keaz.aic-language-tools`
- `aic` as the name of the tool in SARIF, and all codes such as `E1214`
- the releases before 0.3.0, with their files `aicore-<version>-<system>.tar.gz` and the way to check them

[The policy](compatibility-migration-policy.md#the-names) has the whole list, and says [when the old names go away](compatibility-migration-policy.md#when-the-old-names-go-away).

GitHub does not know the ending `.liy`, so it shows these files without colors and does not count them as a language. It did not know `.aic` either. A setting in `.gitattributes` could call them Rust, for example. We do not do this, because the number for Rust would be wrong. GitHub takes a new language when [enough public repositories use it](https://github.com/github-linguist/linguist/blob/main/CONTRIBUTING.md).
