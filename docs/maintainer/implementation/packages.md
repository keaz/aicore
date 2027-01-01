# Implementation Notes: Packages

*For the maintainer of Liyana.*

Manifests, lock files, git, workspaces and native libraries. The [index](../ai-agent-implementation.md) has the other parts.

## E6 Summary (Std + Package Ecosystem)

## Loading several entries

`package_loader::LoadRequest` belongs to one command and one snapshot of open buffers. Each project root and offline setting resolves its own dependency roots, exclusions and lock diagnostics once. `request::index` reads module headers in path order. It builds the project index only if conventional lookup fails. The normal parser confirms each candidate, so a malformed declaration cannot hide a valid one. Only a requested name can cause a duplicate diagnostic. Trust checks for `std` also consult the index.

A folder check keeps the full syntax of the files it reaches, keyed by canonical path. A single-file check moves the items into the merged program. `check_package_entries` lets the last entry release the shared trees before merging, including a folder with just one entry. An entry that still shares a tree copies it before deciding `impl` heads or filtering `std.iterator`. Module order, IDs, visibility, diagnostics and analysis all belong to the individual program. `package_check::check_package` still visits every file of the package that the earlier programs missed. Start a new request after changing any input. The scaling test in `src/package_loader/request/tests.rs` varies unrelated files, import depth and entry count separately.

## Manifest + lockfile workflow (E6-T2)

`src/package_workflow.rs`:

- `src/package_workflow/manifest.rs` parses `liyana.toml` and `liyana.workspace.toml`. `lines` is the only reader of their text; it knows strings and comments, and gives the position of each part. Add a new key to `SECTIONS` there: a key that is not in it gets the warning `E2129`.
- An error that the user has to fix in one of these files or in the lockfile is a `DiagnosticError` in the `anyhow::Error`. `LoadRequest::load_entry` makes a load result of it, so `--json` and the language server have it. `main` prints it for the other commands and ends with exit code 1. Every other error is an `internal error` with exit code 3.
- Generates deterministic `liyana.lock` via `liyana lock`.
- `src/package_workflow/walk.rs` goes from the project to all of its packages. It finds two versions of one package (`E2132`), for folders too, and keeps the way to each package. `Purpose::Lock` may ask repositories for tags; `Purpose::Use` takes the commits from `liyana.lock`.
- `src/package_git.rs` has the cache of the packages from git (`<LIYANA_HOME>/packages/git/<commit>`). It writes into a scratch folder and renames it at the end, so an entry is always complete. `checksum` in the entry finds a damaged one, which is fetched again.
- `src/package_git/repository.rs` is the only place that runs `git`. Every call goes through `Repository::git`, which allows only the transports `https`, `ssh` and `file`, and turns off hooks and questions. Put `--` before an address. There is no checkout: `liyana` reads the objects and writes the files itself. `src/package_git/address.rs` checks addresses, tags and commits before `git` gets them, also those of `liyana.lock`.
- `display_lock_path` in `src/package_workflow.rs` writes each path of a lockfile: from its own folder, also to a package outside of it. `resolve_locked_path` is the way back and gives the real folder without `..`, because the loader, the daemon and the caches compare these paths. Versions before #808 wrote full paths; `Lockfile::with_paths_from` changes them when it reads the file, and sorts again, because the order depends on the paths.
- Lockfile entries include dependency name, path, checksum, resolved version (when available), and source provenance (when available).
- Build/check/run consume lockfile through package loader when present.
- `liyana pkg install` changes the manifest with `with_dependencies` in `src/package_registry.rs`: only the values of the installed packages, at their positions. Do not write a path of this computer into `liyana.toml` or `liyana.lock`; `source_provenance` has the name of the registry (`ResolvedRegistry::portable_name`).

Diagnostics:

- `E2132`-`E2134`: two versions of a package, a tag that moved, a repository that gives no package.
- `E2106`: lockfile drift (`liyana.toml` vs `liyana.lock`).
- `E2128`: a line of `liyana.toml` that cannot be used; `E2129`: a warning for an unknown key or section; `E2130`: `liyana = "..."` in `[package]` does not have this version of `liyana`.
- `E2135`-`E2137`: `language = 1` and `unstable = [..]` in `[package]`. `src/language.rs` has the newest number, and `is_promised` says if the rules of version 1.0 hold. It takes the version of `liyana`, so tests check both sides (`parse_manifest_for`). No part of the compiler asks for the number: add this with the second one ([ADR 0005](../../adr/0005-language-versions.md)).
- `E2138`: `liyana.toml` next to `aic.toml`, and the same for the other files. `ProjectFile` in `src/project_files.rs` has the names of all files and folders of a project; ask it, and write no name in another place. `check_names` runs where a command reads the file.
- `E2107`: a dependency without its folder. `Walk` in `src/package_workflow/walk.rs` collects these errors in `LockedPackages::problems`; `liyana lock` stops at the first one, and the other commands go on with the packages that are there.
- `E2131`: the input of a command is not there. `load` in `src/package_loader.rs` reports it for a program; `input_of` in `src/main.rs` names the commands that check their path with `check_input` first. The daemon has `file_not_found` for it.

## Native dependency bridge (PKG-T3)

`src/package_workflow.rs`, `src/typecheck.rs`, `src/codegen/`, `src/main.rs`, and `src/driver.rs` now form the FFI bridge pipeline.

- Frontend syntax:
  - `extern "C" fn ... -> Ret effects { ... };` (the effects clause is mandatory; `effects { }` declares a pure C function)
  - `unsafe fn ...`
  - expression `unsafe { ... }`
- Typechecker/diagnostic contract:
  - `E2120`: missing/unsupported extern ABI
  - `E2010`: extern declaration has no `effects { ... }` clause (VERIFY-T7, #488)
  - `E2121`: extern signature must be plain (no async/generics/capabilities)
  - extern effects join normal effect analysis: callers get `E2001`/`E2005` for undeclared effects and `E2009` for missing capabilities, and an effectful extern call inside a contract reports `E2002`
  - `E2122`: calling `extern` or `unsafe fn` requires an explicit unsafe boundary
  - `E2123`: unsupported C-ABI signature type (MVP support: `Int`, `Int8`, `Int16`, `Int32`, `Int64`, `UInt8`, `UInt16`, `UInt32`, `UInt64`, `Bool`, `Float`, `Char`, `()`)
- Backend contract:
  - clauses of extern functions (#614): `contracts/foreign.rs` makes the `extern` function a normal function with the checks, which calls the raw declaration `__aic_c_<symbol>_<name>`. So calls by name, from other modules and through function values all reach the checks. No proof removes them: `prove_ensures` answers `Unknown` for an extern function. `rounds.rs` and the solver use `ensures` as a fact after the call. `panic_place.rs` gives a failed check the place of the caller
  - extern declarations lower to wrapper functions + raw native symbol declarations
  - backend emits `E5024` for unsupported extern ABI/lowering mismatches
- Manifest native linkage:
  - `liyana.toml` `[native]` fields: `libs`, `search_paths` (or `search`), `objects`
  - CLI build/run resolves relative paths from project root and passes `-L`, `-l`, and object paths to the linker

Implementation and test references:

- `tests/unit_tests.rs` (ABI/unsafe diagnostics)
- `tests/e7_cli_tests.rs` (`build_links_native_c_library_from_manifest_native_section`)
- `examples/pkg/ffi_zlib.liy`


## Registry provenance and trust policy (PKG-T4)

`src/package_registry.rs` extends package install security with signature metadata and trust-policy gating.

- Registry release metadata now supports optional:
  - `signature`
  - `signature_alg`
  - `signature_key_id`
- Publish signing:
  - if `LIYANA_PKG_SIGNING_KEY` is set, publish emits deterministic HMAC-SHA256 signatures over `package/version/checksum`.
  - key id uses `LIYANA_PKG_SIGNING_KEY_ID` (default `default`).
- Install trust policy:
  - policy config is per registry entry (`liyana.registry.json -> registries.<alias>.trust`).
  - supports:
    - `default`: `allow` or `deny`
    - `allow`: package patterns (`prefix*` or exact)
    - `deny`: package patterns (`prefix*` or exact)
    - `require_signed`: global signature requirement
    - `require_signed_for`: package-pattern signature requirement
    - `trusted_keys`: `key_id -> env var name` mapping for verification keys
- Security diagnostics:
  - `E2119`: trust policy denied install.
  - `E2124`: signature verification or trusted-key configuration failure.
- Auditability:
  - `InstallResult` JSON now includes `audit` records (`decision`, reason, checksum/signature verification, key id).

Implementation and test references:

- `src/package_registry.rs`
- `tests/e7_cli_tests.rs` (`pkg_trust_policy_enforces_signatures_and_emits_audit_records`)
- `examples/pkg/policy_enforced_project/`

## Monorepo workspace support (PKG-T5)

`src/package_workflow.rs` now models workspace package graphs, shared lockfiles, and deterministic build ordering.

- Workspace root manifest:
  - `liyana.workspace.toml` with `[workspace].members = [ ... ]`
- Deterministic graph/order:
  - workspace package dependencies are inferred from member manifests
  - build order is topological with lexical tie-breaks for determinism
- Shared lockfile:
  - `liyana lock` on a workspace root (or a member package) writes one shared `liyana.lock` at workspace root
  - lockfile includes per-member dependency path metadata for scoped resolution
- Workspace diagnostics:
  - `E2125`: invalid workspace manifest/member metadata
  - `E2126`: workspace package dependency cycle
  - `E2127`: a loaded module comes from a `std` that is not the one of the compiler. It is an error for the shared `std` and a warning for the other places (`OtherStd::is_error`). `src/build.rs` puts the files of `std/` into the binary (`STD_FILES` in `src/toolchain.rs`). It takes each source ending, and `src/std_inventory.rs` ends the build when a file has another module than its name says, or when two files are one module. It also adds the path of the build folder (`LIYANA_BUILD_FOLDER`). `Places` in `src/toolchain.rs` has the folders in their order, and none of them belongs to a project. The rest of the compiler tells `std` by the name of a module, so `is_under_std_root` in the loader is the only guard: every other file with `module std.*;` is `E1314`. `check_std` also warns about a file of the project or of a package with the name of a module of `std`. The order of the folders is this: a compiler outside of its build folder is an installed one, which uses the shared `std` and writes it when it is missing. A compiler in a build folder of `cargo` never uses the shared one: when its source folder is gone (`Places::lost`), an import of `std` fails with the reason. `liyana setup` replaces it, and `check_std` in `src/package_loader.rs` compares the files. A copy of the compiler outside of the build folder counts as installed, so a gate that runs one sets `LIYANA_STD_ROOT`; a test for the installed compiler sets `LIYANA_HOME` to a temporary folder
- CLI integration:
  - `liyana check <workspace-root>` runs all members in deterministic order
  - `liyana build <workspace-root>` emits artifacts to `target/workspace/<package>/`
  - the workspace build makes each library anew and prints `up-to-date` when the file is already the same. It has no key of its own: the build cache makes this fast, and `ZERO_AR_DATE` keeps the time out of the library

Implementation and test references:

- `src/package_workflow.rs`
- `src/main.rs`
- `tests/e7_cli_tests.rs` (`workspace_check_and_build_execute_in_deterministic_order`, `workspace_cycle_is_reported_as_diagnostic`, `workspace_build_is_incremental_for_unchanged_members`)
- `examples/pkg/workspace_demo/`

## Agent-grade package ecosystem documentation (PKG-T6)

`docs/package-ecosystem/` now provides end-to-end machine-first runbooks for PKG-T1..PKG-T5.

- `README.md`:
  - capability map and deterministic contract summary
  - canonical runnable examples list
- `publish-consume.md`:
  - public publish/search/install flow
  - private registry scopes/auth/mirror flow
  - expected deterministic failure codes (`E2114`, `E2117`, `E2118`)
- `workspaces-and-locks.md`:
  - workspace manifest model
  - shared lockfile semantics and offline behavior
  - workspace diagnostics (`E2126`, `E2108`, `E2109`)
- `ffi-and-supply-chain.md`:
  - extern/native linking safety rules and diagnostics
  - trust/signature verification workflow (`E2119`, `E2124`)
- `failure-playbooks.md`:
  - resolver conflict, auth/config, provenance, lock/cache incident response steps

Validation hooks:

- `Makefile` `docs-check` now requires the package ecosystem doc set files.
- `tests/e7_cli_tests.rs` + `scripts/ci/examples.sh` exercise the documented package examples and flows.

## Checksum verification + offline cache (E6-T3)

`src/package_workflow.rs`:

- Computes deterministic package checksum from `liyana.toml` + the source files.
- Verifies dependency checksums before compilation.
- Maintains `.liyana-cache/` copies for offline builds.
- `is_part_of_package` says which entries of a package folder count. The checksum, `liyana pkg publish`, `liyana pkg install` and the cache all ask it, because the checksum of a copy has to be the checksum of the source. `liyana coverage`, `liyana checkpoint` and `liyana migrate` ask it too. A command that reads all sources of a project calls `collect_project_sources`, which asks it for each entry: `liyana test`, `liyana symbols`, `liyana context`, `liyana synthesize` and the language server do. Add a new folder of `liyana` there, and do not write a second list. A file that `liyana build` wrote does not count either: `is_build_output` finds its copy in `.liyana/artifacts/` by the hash of the content.
- Supports offline mode via CLI flag `--offline` on check/build/run/ir/diag.

Diagnostics:

- `E2107`: dependency checksum/source mismatch.
- `E2108`: missing offline lock/cache prerequisites.
- `E2109`: corrupted offline cache entry.
