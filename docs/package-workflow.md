# Package Workflow (E6)

AICore package workflow is manifest-driven with deterministic lock/checksum behavior.

## Files

- Manifest: `aic.toml`
- Lockfile: `aic.lock`
- Offline cache root: `.aic-cache/`

## Manifest

Minimal shape:

```toml
[package]
name = "my_app"
main = "src/main.aic"

[dependencies]
util = { path = "deps/util" }
```

A value is on one line; only a list, such as `libs = ["foo", "bar"]`, can have several lines. These are all sections and keys:

| Section | Key | Value |
|---|---|---|
| `[package]` | `name` | The name of the package. Without it, the name of the folder. |
| | `main` | The first file of the program. Without it, `src/main.aic`. |
| | `version` | The version of the package, `MAJOR.MINOR.PATCH`. `aic pkg publish` needs it. |
| | `aic` | The versions of `aic` that the package works with, such as `">=0.1.0"`. |
| `[dependencies]` | the name of a package | `{ path = "deps/util" }`, or only `"deps/util"`. |
| `[native]` | `libs`, `search_paths`, `objects` | See [Manifest linkage](#manifest-linkage). |
| `[metrics]` | `max_cyclomatic`, `max_cognitive`, `max_lines`, `max_params`, `max_nesting_depth` | The limits of `aic metrics --check`. |

`aic pkg install` adds `resolved_version` and `source_provenance` to a dependency.

- A key or a section that is not in this table does nothing. It gets the warning `E2129`, with the name that you probably mean.
- A dependency whose folder does not exist is an error (`E2107`), also when no `import` needs it. For a package from a registry the help has the `aic pkg install` command that gets it again.
- A line that `aic` cannot use is an error (`E2128`). A dependency is always a folder: `aic` gets no package from a git repository or from another address. Get the repository into a folder, for example as a git submodule, and give its `path`.
- When `aic` does not have a version that `aic = "..."` names, the package gets the error `E2130`. This also holds for each package that it uses. The value has the forms of a [version requirement](#registry-cli-pkg-t1), with all three numbers: `">=0.1.0"`, `"^0.1.0"` or `">=0.1.0,<0.3.0"`.

Examples: `examples/pkg/policy_enforced_project/aic.toml`, and `examples/pkg/invalid_manifest/aic.toml` for the errors.

A package without a program, a library, needs no `main` and no `src/main.aic`. `aic check <project-dir>` checks each file under `src`, also the ones that no other file imports. Example: `examples/pkg/library_package/`.

## Lockfile

Generated with:

```bash
aic lock <project-dir>
```

`<project-dir>` defaults to the working directory. In a subdirectory of a project (`src/`), `aic lock` and `aic pkg` use the project's `aic.toml`; see the project root rules in [Modules](reference/modules.md#semantics-and-rules).

`aic.lock` stores deterministic dependency entries:

- schema version (`2`)
- name
- resolved path
- package checksum (`sha256:...`)
- resolved version (when available from install resolution metadata)
- source provenance (when available: the name of the registry)

## Registry CLI (PKG-T1)

Package lifecycle commands:

```bash
aic pkg publish <project-dir> [--registry <alias-or-path>] [--registry-config aic.registry.json] [--token ...]
aic pkg search <query> [--registry <alias-or-path>] [--registry-config aic.registry.json] [--token ...]
aic pkg install <name@requirement>... [--path <project-dir>] [--registry <alias-or-path>] [--registry-config aic.registry.json] [--token ...]
```

A registry is a folder. `aic` does not read one from the network: an address such as `https://...` is an error (`E2116`) in `--registry`, in `AIC_PKG_REGISTRY` and in `aic.registry.json`. Use the path of a shared drive, or of a copy that another tool brings to the computer.

Version requirement forms:

- wildcard: `*`
- exact: `1.2.3` or `=1.2.3`
- caret: `^1.2.0`
- tilde: `~1.2.3`
- comparator sets: `>=1.0.0,<2.0.0`

Install writes dependencies to `aic.toml` (`[dependencies]`) and regenerates `aic.lock`.
Resolver behavior is deterministic: matching versions are sorted by semantic version and the highest compatible version is selected.
Install writes `resolved_version` and `source_provenance` into the line of each package, and `aic lock` copies them into `aic.lock`:

```toml
util = { path = "deps/util", resolved_version = "1.2.0", source_provenance = "registry=default" }
```

`source_provenance` has the name of the registry: its alias in `aic.registry.json`, `default` for the registry without a name, or the name of the folder that `--registry` gives. It does not say where the folder is, because `aic.toml` and `aic.lock` belong to the project and the place is another one on each computer. Earlier versions wrote the full path of the folder (`registry_root=/...`). Install the package again to replace it.

Install changes only the lines of the packages that it installs. The other lines of `aic.toml` and the comments stay as they are.

Lockfile migration behavior:

- schema version `1` lockfiles are read and migrated in-memory.
- regenerated lockfiles are emitted as schema version `2`.

Example consumer source: `examples/pkg/consume_http_client.aic`

The example package demonstrates `std.http` request/response construction and header validation without pretending to perform network I/O.

## Private Registries, Scopes, and Mirrors (PKG-T2)

`aic pkg` can load registry settings from `aic.registry.json` in the project root (or `--registry-config` / `AIC_PKG_REGISTRY_CONFIG`).

Example config:

```json
{
  "default": "public",
  "registries": {
    "public": { "path": "/ci/cache/aic/public" },
    "private": {
      "path": "/ci/cache/aic/private",
      "private": true,
      "token_env": "AIC_PRIVATE_TOKEN",
      "token_file": "/ci/secrets/aic-private.token",
      "mirrors": ["/ci/cache/aic/private-mirror"]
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

AICore supports MVP C-ABI interop through explicit `extern` declarations and manifest-native linkage settings.

### Source declaration rules

```aic
extern "C" fn zlibCompileFlags() -> Int effects { };

fn zlib_flags() -> Int {
    unsafe { zlibCompileFlags() }
}
```

Rules enforced by diagnostics:

- only `extern "C"` is supported (`E2120`, backend guard `E5024`)
- every extern declares its effects with `effects { ... }` (`E2010`); `effects { }` declares a pure C function, and callers inherit declared effects through normal effect analysis (`E2001`, `E2005`, `E2009`)
- extern signatures must otherwise be plain declarations (no async/generics/capabilities/contracts) (`E1066`, `E2121`)
- currently supported raw C ABI value types are `Int`, `Int8`, `Int16`, `Int32`, `Int64`, `UInt8`, `UInt16`, `UInt32`, `UInt64`, `Bool`, `Float`, `Char`, and `()` (`E2123`)
- calls to `extern` (and `unsafe fn`) require an explicit unsafe boundary (`unsafe { ... }` or `unsafe fn`) (`E2122`)
- extern parameters additionally accept `String`, using the current target's `ptr-len-cap` value layout at the C boundary; see `docs/llvm-backend.md` for the exact LLVM shape.

### Manifest linkage

Add a `[native]` table in `aic.toml`:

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

Example source files: `examples/pkg/ffi_zlib.aic`, `examples/io/ffi_string_view_demo/`

## Registry Provenance And Trust Policy (PKG-T4)

Package index entries now carry checksum plus optional signature metadata.

Publish signing behavior:

- if `AIC_PKG_SIGNING_KEY` is set during `aic pkg publish`, release metadata includes:
  - `signature` (HMAC-SHA256 over package/version/checksum payload)
  - `signature_alg` (`hmac-sha256`)
  - `signature_key_id` (from `AIC_PKG_SIGNING_KEY_ID`, default `default`)
- if no signing key is set, release is published unsigned.

Install verification behavior:

- checksums are always verified against index metadata.
- signatures are verified when present.
- trust policy can require signatures and enforce allow/deny rules.

Trust policy configuration lives inside each registry entry in `aic.registry.json`:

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
          "corp": "AIC_TRUSTED_CORP_KEY"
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

- `aic pkg install ... --json` includes an `audit` array with per-package policy decisions and signature/checksum verification status.

Example project:

- `examples/pkg/policy_enforced_project/`

## Monorepo Workspace Support (PKG-T5)

AICore supports deterministic multi-package workspaces via a root manifest:

```toml
[workspace]
members = ["packages/app", "packages/util", "packages/tool"]
```

Workspace behavior:

- Build/check walks workspace members in deterministic topological order.
- Package cycles are rejected with a clear cycle diagnostic (`E2126`).
- A single shared lockfile is generated at the workspace root: `aic.lock`.
- Member package dependency contexts resolve through the shared lockfile metadata.

Workspace commands:

```bash
aic check examples/pkg/workspace_demo
aic lock examples/pkg/workspace_demo
aic build examples/pkg/workspace_demo
```

Build output:

- Workspace builds write artifacts to `target/workspace/<package-name>/` (default workspace build emits library artifacts).
- Repeated builds use deterministic fingerprints and print `up-to-date` for unchanged members.

Example workspace:

- `examples/pkg/workspace_demo/`

## Build/Check Integration

When `aic.lock` exists, frontend package loading verifies dependency checksums before typechecking/codegen.

Drift diagnostic:

- `E2106`: lockfile drift between `aic.toml` and `aic.lock`

Checksum diagnostic:

- `E2107`: the folder of a dependency is missing, or its checksum is another one

## Offline Mode

Use `--offline` with `aic check`, `aic build`, `aic run`, `aic ir`, or `aic diag`.

Offline behavior:

- resolves dependencies from `.aic-cache/`
- validates cached checksum against lock entry
- package install remains deterministic when configured mirrors are available (no network dependency)

Offline diagnostics:

- `E2108`: missing lockfile or cache entry
- `E2109`: corrupted cache entry checksum

## Recommended Flow

1. Update dependencies in `aic.toml`.
2. Run `aic lock` online.
3. Commit both `aic.toml` and `aic.lock`.
4. Use `--offline` for reproducible no-network builds.
