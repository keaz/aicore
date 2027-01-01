# Old Names That Are Still There

*For the maintainer of Liyana.*

AICore is called Liyana now ([#768](https://github.com/keaz/aicore/issues/768)). This page says where the old names are on purpose, and what somebody still has to do outside of this repository. [The policy](../compatibility-migration-policy.md#the-rename-to-liyana) has the rules for users, and [the baseline](liyana-baseline.md) has the state before.

## Look again

```bash
git grep -lI 'AICore'
git grep -nIwE 'aic|AIC_[A-Z_]+'
git ls-files | grep -E '\.aic(\.|$)'
```

Each hit has to be in one of the next two tables.

## Records of the past

Nobody changes these, because they say what was true at their time.

| Where | What |
|---|---|
| `CHANGELOG.md`, and the files in `changes/` about work from before the rename | Version 0.1.0 and 0.2.0 have the command `aic`. Only links to pages of today were changed |
| `docs/archive/`, `docs/adr/` | Old pages and decisions. Code blocks in `docs/adr/` have the name `liyana`, because CI compiles them |
| `docs/maintainer/liyana-baseline.md`, `scripts/release/rename_baseline.py` | The state before the rename |
| `benchmarks/applications/`, `benchmarks/comparison/`, `benchmarks/memory/`, `benchmarks/agent-tasks/example/` | Measurements with the sources and the commands that they were made with. 11 programs in `benchmarks/comparison/original-2efa4857/` still end in `.aic`: their SHA-256 is a part of the record |
| `docs/prod-readiness/`, `docs/selfhost/`, `docs/maintainer/implementation/` | Names of commands, settings and folders that were gone before the rename, such as `aic web-gen` and `compiler/aic/`, and texts of old issues |
| `scripts/release/expected-breaks.txt`, `last_release.py` | The examples of the last release, which end in `.aic` |

## Names that still work, or that programs read

| Where | What |
|---|---|
| `src/bin/aic.rs`, `src/source_files.rs`, `src/project_files.rs`, `src/language.rs`, `src/migration/` and their partners in `compiler/liyanac/` | The old command, endings, files and settings, until version 1.0 |
| `tests/upgrade/`, `examples/ops/migration_v1_to_v2/`, and tests such as `source_endings_tests`, `project_names_tests`, `migrate_names_tests`, `protocol_rename_tests`, `command_name_tests` | Projects with the old names, which have to go on working |
| `tools/vscode-aic/` | The identifier `keaz.aic-language-tools`, the folder, and the old settings, commands and debugger type |
| `scripts/` | The option `--aic` next to `--liyana`. `aic` is also the key of this language in the reports of `rust-comparison.py` and `agent-pairs.py`, and a folder in `benchmarks/agent-tasks/pairs/`, so that old and new reports can be compared |
| `src/codegen/runtime/` | `aic_rt_*`, `AIC_RT_*`, `AicString`. No source of a user names them |
| SARIF, diagnostics, schemas, signatures | The names in [the policy](../compatibility-migration-policy.md#the-names) |
| Tests and scripts | Names of functions and variables, such as `fn aic(..)`, and the database user `aic` in `tests/integration/`. They are not visible outside |
| `keaz/aicore` and `keaz/aicore-*` | Addresses |

## Decisions

- **Repositories keep their path.** The attestation of each release names `keaz/aicore` and `release.yml` in it, `liyana.lock` has the addresses of packages, and links lead to issues. GitHub would forward the address of a renamed repository, but not for the check of an attestation with `--repo`. When somebody renames it later, `docs/release/verify-download.md` needs both names.
- **The extension keeps its identifier.** A new one would be a new extension, and nobody who has the old one would get an update.
- **No `.gitattributes` entry for the language.** GitHub does not know `.liy`, as it did not know `.aic`. `linguist-language=Rust` would give colors, and a wrong number for Rust. Linguist takes a new ending with at least 2,000 files in public repositories, without forks. Until then, the files have no colors on GitHub.
- **Licenses:** the copyright line has the name of the project, now "Liyana contributors". The holders and the terms are the same. The published packages keep their line.

## Still to do outside of this repository

Each of these needs the owner of the accounts.

| What | When |
|---|---|
| Release 0.3.0 with the new names, and the check of its attestation with `liyana-*` names | After the merge, when 0.2.0 is out |
| Publish version 0.2.0 of the extension `keaz.aic-language-tools` with the title "Liyana Language Tools" | With release 0.3.0 |
| Description of the repository `keaz/aicore` on GitHub: it begins with "AICore is ..", and it has no topics | With release 0.3.0 |
| Descriptions of `keaz/aicore-args`, `-config`, `-http`, `-log`, `-pool`, `-retry`, `-routing`, `-web` and `-postgres-client`: they say "for the AICore programming language" | With the new version of each package |
| New versions of these packages with the new names, and of `scripts/ci/packages.txt` | After release 0.3.0, because an older version cannot read `liyana.toml` |
| `CONTRIBUTING.md` starts the check of a package with `AIC=<path> ./ci.sh`; the new versions use `LIYANA=<path>` | With the new version of each package |
| A page for `https://aicore.dev/schemas/`: the schemas name it as their identifier. No program loads it | Open, and not a part of the rename |
