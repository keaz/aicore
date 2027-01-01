# Workspaces And Lockfiles

*For AI agents that write Liyana programs.*

## Workspace manifest

```toml
# liyana.workspace.toml
[workspace]
members = ["packages/app", "packages/tool", "packages/util"]
```

Reference workspace: `examples/pkg/workspace_demo/`.

## Deterministic workspace commands

```bash
liyana check examples/pkg/workspace_demo
liyana lock examples/pkg/workspace_demo
liyana build examples/pkg/workspace_demo
```

Behavior guarantees:

- deterministic topological package ordering
- cycle rejection with explicit path (`E2126`)
- shared lockfile at workspace root (`liyana.lock`)
- member dependency resolution scoped by workspace lock metadata
- repeated builds without changes print `up-to-date`

## Lockfile semantics

`liyana.lock` entries include:

- dependency package name
- path from the folder of the lockfile, with `/` and also for a package outside of it (`../lib`)
- dependency checksum (`sha256:...`)
- resolved version (when dependency metadata is available)
- source provenance (when dependency metadata is available)
- workspace metadata (when generated from workspace)

Schema compatibility:

- schema version `1` lockfiles remain readable.
- new writes use schema version `2` with traceability metadata fields.
- a lockfile with the full path of a package, from a version before, works in its place. `liyana lock` writes relative paths, so the file can be committed.

Offline mode:

```bash
liyana check examples/pkg/workspace_demo --offline
```

Offline lock/cache diagnostics:

- `E2108`: lockfile or cache entry missing
- `E2109`: cache checksum mismatch
