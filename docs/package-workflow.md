# Package Workflow (E6)

*For users of Liyana.*

Liyana package workflow is manifest-driven with deterministic lock/checksum behavior.

## Files

- Manifest: `liyana.toml`
- Lockfile: `liyana.lock`
- Offline cache of a project: `.liyana-cache/`
- Cache of packages from git, for all projects: `~/.liyana/packages/git/`

The names from before, such as `aic.toml` and `aic.lock`, work until version 1.0 ([all names](compatibility-migration-policy.md#the-rename-to-liyana)):

- Each command finds the project with both names. A new lockfile gets the name that fits to the manifest or to the file of the workspace, so `aic.toml` has `aic.lock` next to it.
- One file with both names in one folder is the error `E2138`. Delete the one that is out of date.
- A package from git or from a registry that is only in `~/.aic` is read from there. Nothing in that folder is changed.

## Manifest

Minimal shape:

```toml
[package]
name = "my_app"
main = "src/main.liy"

[dependencies]
util = { path = "deps/util" }
http = { git = "https://github.com/example/http", tag = "v0.1.0" }
```

A value is on one line; only a list, such as `libs = ["foo", "bar"]`, can have several lines. These are all sections and keys:

| Section | Key | Value |
|---|---|---|
| `[package]` | `name` | The name of the package. Without it, the name of the folder. |
| | `main` | The first file of the program. Without it, `src/main.liy`, or `src/main.aic` from before. |
| | `version` | The version of the package, `MAJOR.MINOR.PATCH`. `liyana pkg publish` needs it. |
| | `liyana` | The versions of `liyana` that the package works with, such as `">=0.1.0"`. |
| | `language` | The version of the language that the package is written in. Today there is only `1`. See [The version of the language](#the-version-of-the-language). |
| | `unstable` | The [unstable parts of `std`](compatibility-migration-policy.md#unstable-parts-of-std) that the package uses, such as `["std.concurrent.select_any"]`. |
| `[dependencies]` | the name of a package | `{ path = "deps/util" }`, or only `"deps/util"`. For a git repository, see [Packages from git](#packages-from-git). |
| `[checks]` | `panic` | `"deny"`: each place in this package that can stop the program needs a proof. `"warn"`: a warning for each one. See [A package that cannot stop by mistake](reference/contracts.md#a-package-that-cannot-stop-by-mistake). |
| `[native]` | `libs`, `search_paths`, `objects` | See [Manifest linkage](#manifest-linkage). |
| `[metrics]` | `max_cyclomatic`, `max_cognitive`, `max_lines`, `max_params`, `max_nesting_depth` | The limits of `liyana metrics --check`. |

`liyana pkg install` adds `resolved_version` and `source_provenance` to a dependency.

- A key or a section that is not in this table does nothing. It gets the warning `E2129`, with the name that you probably mean.
- A dependency whose folder does not exist is an error (`E2107`), also when no `import` needs it. For a package from a registry the help has the `liyana pkg install` command that gets it again.
- A line that `liyana` cannot use is an error (`E2128`).
- A program can have one version of each package. Two versions are an error (`E2132`) of `liyana lock` and of `liyana check`. It names both and the way to each, such as `app -> http -> json`. Change the versions of the dependencies until all of them need the same one. Two different packages with one `name` in `[package]` are this error too, so give one of them another name. An older `liyana` accepted them when no module had the same name.
- When `liyana` does not have a version that `liyana = "..."` names, the package gets the error `E2130`. This also holds for each package that it uses. The value has the forms of a [version requirement](#registry-cli-pkg-t1), with all three numbers: `">=0.1.0"`, `"^0.1.0"` or `">=0.1.0,<0.3.0"`.

Examples: `examples/pkg/policy_enforced_project/liyana.toml`, `examples/pkg/git_dependency/` for a package from git, and `examples/pkg/invalid_manifest/liyana.toml` and `examples/pkg/newer_language/liyana.toml` for the errors.

### The version of the language

```toml
[package]
name = "my_app"
language = 1
liyana = ">=0.1.0"
```

`language` says which rules the source follows, and `liyana` says which compilers can build it. A new number comes only with a change that breaks programs ([decision record](adr/0005-language-versions.md)). Packages with different numbers work in one program.

- A number that this `liyana` does not know is the error `E2135`, also for each package that the program uses. It names the package and its number. Use a newer `liyana`.
- Before version 1.0 of `liyana`, you do not need the key. A package with it gets one rule of 1.0 already: it names each unstable part of `std` that it uses (`E6010`).
- From version 1.0, a package without the key gets the warning `E2136`, and its language is 1. `liyana diag apply-fixes` adds the line. `liyana init` writes it.

## Packages from git

```toml
[dependencies]
http = { git = "https://github.com/example/http", tag = "v0.1.0" }
json = { git = "git@github.com:example/json.git", rev = "8f4e0f4a1c6f0d3b5f0f7f6f0a6f6f1b2c3d4e5f" }
local = { git = "../local", tag = "v0.2.0" }
```

The package is at the root of its repository, with its `liyana.toml`. After a change of `[dependencies]`, run `liyana lock` and commit `liyana.lock`. Then `liyana build` works on another computer without another command: it gets the packages that its cache does not have.

**The version.** Write a `tag`, or the full commit as `rev`. A branch is an error, because it moves.

**The address** has one of these forms:

| Form | Example |
|---|---|
| `https` | `https://github.com/example/http` |
| `ssh` | `ssh://git@github.com/example/http`, `git@github.com:example/http.git` |
| A folder, from the folder of `liyana.toml` | `../http`, `/srv/git/http` |

- `http://`, `git://` and every other transport are an error (`E2128`), and so is an address that begins with `-`. No address can start a program or give an option to `git`.
- A password or a token in the address is an error too, because it would be in `liyana.toml` and `liyana.lock`. `liyana` runs the installed `git`, which uses its credentials: the credential helper, the `ssh` agent, and `insteadOf` in the settings of `git`.
- When the input of `liyana` is no terminal, for example in CI or in an editor, `git` and `ssh` ask no questions. A fetch that needs an answer ends with an error.

**`liyana.lock` counts.** It has the commit and a checksum of all files, and `liyana` never uses another commit. If the tag points to another commit later, `liyana lock` ends with the error `E2133`, which names both commits. So does every command that has to fetch the package. A tag of a version must not move, so ask the author what has changed. To take the new commit, delete `liyana.lock` and run `liyana lock`.

**When `liyana` uses the network:**

| Command | Network |
|---|---|
| `liyana lock` | Asks each repository for its tags, and gets the packages that are not in the cache. |
| `liyana lock --offline` | Never. It takes the commits from the old `liyana.lock`. |
| `liyana check`, `liyana build`, `liyana run`, `liyana test` and the other commands | Only for a commit of `liyana.lock` that is not in the cache. |
| The same commands with `--offline` | Never. A package that is not in the cache is the error `E2108` with its name. |

**The cache** is `packages/git` in `LIYANA_HOME`, or in `~/.liyana` without this variable. It has one folder for each commit, for all projects of the user. An entry appears when it is complete, so commands can run at the same time, and you can stop one. The files are read-only. `liyana` compares the checksum of an entry before each use and gets a damaged one again. You can delete the cache at any time.

**What a package can have:**

- The files come from the objects of the repository. `liyana` makes no checkout, so no hook, no filter and no `.gitattributes` changes them.
- `liyana` gets no submodules: a repository with one is an error (`E2134`).
- A symbolic link is left out, because it can lead out of the package. If it is `liyana.toml` or a source, it is an error.
- A package can use other packages with `git`, and folders of its own repository with `path`. It cannot use a folder outside of its repository.

Version ranges are only for packages of a [registry](#registry-cli-pkg-t1).

A package without a program, a library, needs no `main` and no `src/main.liy`. `liyana check <project-dir>` checks each file under `src`, also the ones that no other file imports. Example: `examples/pkg/library_package/`.

## Lockfile

Generated with:

```bash
liyana lock <project-dir>
```

`<project-dir>` defaults to the working directory. In a subdirectory of a project (`src/`), `liyana lock` and `liyana pkg` use the project's `liyana.toml`; see the project root rules in [Modules](reference/modules.md#semantics-and-rules).

`liyana.lock` stores deterministic dependency entries:

- schema version (`2`, or `3` when a package comes from git)
- name
- path from the folder of the lockfile, such as `../lib`, or `git` with the address, the tag, the commit, and the folder in the repository if it is not the root
- package checksum (`sha256:...`)
- resolved version (when available from install resolution metadata)
- source provenance (when available: the name of the registry)

Put `liyana.lock` into git, also when a dependency is outside the folder of the project. Each path in it is relative and has `/` on each system, so the file is right in each place where the folders are in the same position to each other. Only a folder on another drive of Windows has a full path, because there is no way from one drive to another.

Versions before wrote the full path of a folder outside the project. Such a file still works in its place, and `liyana lock` writes it with relative paths. In another place it is `E2106`: run `liyana lock` there. A version before that reads a path such as `../lib` says `E2106` too, so everybody who works on such a project needs a new version.

## Registry CLI (PKG-T1)

Package lifecycle commands:

```bash
liyana pkg publish <project-dir> [--registry <alias-or-path>] [--registry-config liyana.registry.json] [--token ...]
liyana pkg search <query> [--registry <alias-or-path>] [--registry-config liyana.registry.json] [--token ...]
liyana pkg install <name@requirement>... [--path <project-dir>] [--registry <alias-or-path>] [--registry-config liyana.registry.json] [--token ...]
```

A registry is a folder. `liyana` does not read one from the network: an address such as `https://...` is an error (`E2116`) in `--registry`, in `LIYANA_PKG_REGISTRY` and in `liyana.registry.json`. Use the path of a shared drive, or of a copy that another tool brings to the computer.

Version requirement forms:

- wildcard: `*`
- exact: `1.2.3` or `=1.2.3`
- caret: `^1.2.0`
- tilde: `~1.2.3`
- comparator sets: `>=1.0.0,<2.0.0`

Install writes dependencies to `liyana.toml` (`[dependencies]`) and regenerates `liyana.lock`.
Resolver behavior is deterministic: matching versions are sorted by semantic version and the highest compatible version is selected.
Install writes `resolved_version` and `source_provenance` into the line of each package, and `liyana lock` copies them into `liyana.lock`:

```toml
util = { path = "deps/util", resolved_version = "1.2.0", source_provenance = "registry=default" }
```

`source_provenance` has the name of the registry: its alias in `liyana.registry.json`, `default` for the registry without a name, or the name of the folder that `--registry` gives. It does not say where the folder is, because `liyana.toml` and `liyana.lock` belong to the project and the place is another one on each computer. Earlier versions wrote the full path of the folder (`registry_root=/...`). Install the package again to replace it.

Install changes only the lines of the packages that it installs. The other lines of `liyana.toml` and the comments stay as they are.

Lockfile migration behavior:

- schema version `1` lockfiles are read and migrated in-memory.
- regenerated lockfiles are emitted as schema version `2`, or `3` with a package from git. An older `liyana` says that it cannot read version `3`.

Example consumer source: `examples/pkg/consume_http_client.liy`

The example package has the types of a request and a response and checks a path. It does not use the network.

## Private Registries, Scopes, and Mirrors (PKG-T2)

`liyana pkg` can load registry settings from `liyana.registry.json` in the project root (or `--registry-config` / `LIYANA_PKG_REGISTRY_CONFIG`).

Example config:

```json
{
  "default": "public",
  "registries": {
    "public": { "path": "/ci/cache/liyana/public" },
    "private": {
      "path": "/ci/cache/liyana/private",
      "private": true,
      "token_env": "LIYANA_PRIVATE_TOKEN",
      "token_file": "/ci/secrets/liyana-private.token",
      "mirrors": ["/ci/cache/liyana/private-mirror"]
    }
  },
  "scopes": {
    "corp/": "private"
  }
}
```

Rules:

- `default` selects the fallback registry alias.
- `scopes` routes package prefixes to a specific registry alias (longest-prefix match).
- `mirrors` are tried in deterministic order when the primary registry is missing data.
- Private registries require credentials from `--token` or `token_env`; mismatch/missing credentials return deterministic auth diagnostics.

Example private-registry runbook: `examples/pkg/private_registry_readme.md`

## Native Dependency Bridge (PKG-T3)

Liyana supports MVP C-ABI interop through explicit `extern` declarations and manifest-native linkage settings.

### Source declaration rules

```liyana
extern "C" fn zlibCompileFlags() -> Int effects { };

fn zlib_flags() -> Int {
    unsafe { zlibCompileFlags() }
}
```

Rules enforced by diagnostics:

- only `extern "C"` is supported (`E2120`, backend guard `E5024`)
- every extern declares its effects with `effects { ... }` (`E2010`); `effects { }` declares a pure C function, and callers inherit declared effects through normal effect analysis (`E2001`, `E2005`, `E2009`)
- `requires` and `ensures` clauses can follow the effects; the program checks them before and after each call of the C function (see [Contracts of C functions](reference/contracts.md#contracts-of-c-functions))
- extern signatures must otherwise be plain declarations (no async/generics/capabilities) (`E1066`, `E2121`)
- currently supported raw C ABI value types are `Int`, `Int8`, `Int16`, `Int32`, `Int64`, `UInt8`, `UInt16`, `UInt32`, `UInt64`, `Bool`, `Float`, `Char`, and `()` (`E2123`)
- calls to `extern` (and `unsafe fn`) require an explicit unsafe boundary (`unsafe { ... }` or `unsafe fn`) (`E2122`)
- extern parameters additionally accept `String`, using the current target's `ptr-len-cap` value layout at the C boundary; see `docs/llvm-backend.md` for the exact LLVM shape.

### Manifest linkage

Add a `[native]` table in `liyana.toml`:

```toml
[native]
libs = ["z"]
search_paths = ["native/lib"]
objects = ["native/startup.o"]
```

Link semantics:

- `libs`: emitted as `-l<name>` during native link.
- `search_paths`: emitted as `-L<path>`; relative paths are resolved from the project root.
- `objects`: extra object files passed directly to the linker; relative paths are resolved from the project root.

C code of the program can call the `pub` functions of the package, without a type parameter, by [the names that a library exports](llvm-backend.md#names-that-a-library-exports): `aic_twice` for `pub fn twice`. `liyana build` finds these calls: it looks for the names in the `objects` and in the libraries `lib<name>.a`, `.so` and `.dylib` in the `search_paths`. The linker reports a call of a function that is not `pub` as an undefined symbol. What C code can call is not left out:

```c
long aic_twice(long x);   /* pub fn twice(x: Int) -> Int { x * 2 } */
```

Example source files: `examples/pkg/ffi_zlib.liy`, `examples/io/ffi_string_view_demo/`

## Registry Provenance And Trust Policy (PKG-T4)

Package index entries now carry checksum plus optional signature metadata.

Publish signing behavior:

- if `LIYANA_PKG_SIGNING_KEY` is set during `liyana pkg publish`, release metadata includes:
  - `signature` (HMAC-SHA256 over package/version/checksum payload)
  - `signature_alg` (`hmac-sha256`)
  - `signature_key_id` (from `LIYANA_PKG_SIGNING_KEY_ID`, default `default`)
- if no signing key is set, release is published unsigned.

Install verification behavior:

- checksums are always verified against index metadata.
- signatures are verified when present.
- trust policy can require signatures and enforce allow/deny rules.

Trust policy configuration lives inside each registry entry in `liyana.registry.json`:

```json
{
  "default": "local",
  "registries": {
    "local": {
      "path": "/path/to/registry",
      "trust": {
        "default": "deny",
        "allow": ["corp/*"],
        "deny": ["corp/legacy-*"],
        "require_signed": true,
        "require_signed_for": ["corp/*"],
        "trusted_keys": {
          "corp": "LIYANA_TRUSTED_CORP_KEY"
        }
      }
    }
  }
}
```

Trust diagnostics:

- `E2119`: trust policy denied package (deny rule/default deny/signature required).
- `E2124`: signature verification or trusted-key configuration failure.

Install auditability:

- `liyana pkg install ... --json` includes an `audit` array with per-package policy decisions and signature/checksum verification status.

Example project:

- `examples/pkg/policy_enforced_project/`

## Monorepo Workspace Support (PKG-T5)

Liyana supports deterministic multi-package workspaces via a root manifest:

```toml
[workspace]
members = ["packages/app", "packages/util", "packages/tool"]
```

Workspace behavior:

- Build/check walks workspace members in deterministic topological order.
- Package cycles are rejected with a clear cycle diagnostic (`E2126`).
- A single shared lockfile is generated at the workspace root: `liyana.lock`.
- Member package dependency contexts resolve through the shared lockfile metadata.

Workspace commands:

```bash
liyana check examples/pkg/workspace_demo
liyana lock examples/pkg/workspace_demo
liyana build examples/pkg/workspace_demo
```

Build output:

- Workspace builds write artifacts to `target/workspace/<package-name>/` (default workspace build emits library artifacts).
- A build makes all libraries, and prints `up-to-date` for one that did not change. The file stays as it is then, also its time. [The build cache](cli-contract.md#the-build-cache) makes this fast.

Example workspace:

- `examples/pkg/workspace_demo/`

## Build/Check Integration

When `liyana.lock` exists, frontend package loading verifies dependency checksums before typechecking/codegen.

Drift diagnostic:

- `E2106`: lockfile drift between `liyana.toml` and `liyana.lock`, or a package from git that is not in `liyana.lock`

Checksum diagnostic:

- `E2107`: the folder of a dependency is missing, or its checksum is another one

## Offline Mode

Use `--offline` with `liyana check`, `liyana build`, `liyana run`, `liyana ir`, or `liyana diag`.

Offline behavior:

- resolves folders from `.liyana-cache/`, and packages from git from the [cache of the user](#packages-from-git)
- validates cached checksum against lock entry
- package install remains deterministic when configured mirrors are available (no network dependency)

Offline diagnostics:

- `E2108`: missing lockfile or cache entry
- `E2109`: corrupted cache entry checksum

## Packages And New Versions Of The Compiler

A change of the language can break a package that lives in another repository. `scripts/ci/packages.py` builds the newest version of each package in `scripts/ci/packages.txt` with the compiler of the checkout: `liyana check`, `liyana test`, and `liyana build` for its examples. The last line names the broken packages.

```bash
make packages-check
```

`make packages-check` also takes the list of the last release, with the versions of the packages from that time (`scripts/release/last_release.py packages`). So a package that did not change since then has to work too, see the [compatibility policy](compatibility-migration-policy.md#how-the-promise-is-tested).

The workflow `Packages` runs it each night, and the release workflow runs it before it builds a release. To add a package, add a line with its name and its address.

`liyana test` refuses real files, sockets and processes. A package whose tests use them sets `LIYANA_TEST_NO_REAL_IO=0` in its own checks, and its line in the list has to say the same:

```text
http https://github.com/example/http LIYANA_TEST_NO_REAL_IO=0
```

The script does not run the script for the checks of a package itself, because that one also checks the format. After a change of `liyana fmt`, no package can pass with the old and the new compiler.

## Recommended Flow

1. Update dependencies in `liyana.toml`.
2. Run `liyana lock` with a connection to the repositories.
3. Commit both `liyana.toml` and `liyana.lock`.
4. Use `--offline` for reproducible no-network builds.
