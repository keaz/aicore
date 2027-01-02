# Set up one Liyana checkout for a team

Use a disposable project for your first run. An operator controls one local
Git checkout. Its workers edit private files and send proposals over MCP.
The reviewer and integrator have separate grants. A fourth grant permits an
explicitly approved local Git commit. Remote access is off unless the
operator provisions a [relay](managed-checkout.md#let-a-remote-worker-join).

## Build and practise

From the Liyana source tree with its usual build prerequisites, Git, Python
3 and a C compiler, run the commands below. Choose a local filesystem with a
writable parent for the test projects. On Linux install Bubblewrap and use a
host where its namespaces are enabled. For example set `TMPDIR=/var/tmp`
on local ext4 when `/tmp` is a memory filesystem.

```sh
cargo build --locked --bin liyana
export LIYANA="$PWD/target/debug/liyana"
export LIYANA_STD_ROOT="$PWD/std"
export TEAM="$PWD/target/debug/liyana-team"
make -C packages/team all
TEAM_REQUIRE_ISOLATION=1 python3 -B packages/team/tests/test_setup.py --tutorial
```

The tutorial creates two independent shop fixtures. The second has existing
staged, unstaged and untracked work. It starts a supervisor in each, uses
offline Codex and Claude Code adapters and removes only its own fixtures.
No account, model, gateway, SSH access or global configuration is required.
Keep the JSON lines for a comparison of files, modes, participants, tests,
tree IDs and rollback. To exercise failure and upgrade cases too, omit
`--tutorial`.

The package Makefile accepts checkout, compiler and output paths with
spaces. Quote the entire assignment when passing a custom path, for
example `make -C packages/team LIYANA="$LIYANA" BIN="$TEAM" all`.
Use the same paths for later checks. The recovery tests build a separate
executable with spaces in both paths so they also check this setup.

1. Preview setup, install twice and verify the checkout and index stayed
   intact. Contend for `price`. Watch the first lease renew and the old
   generation fail. Inspect a person's new `owner.md` and incorporate it.
2. Pause, resume and drain. Restart and resume explicitly. Give each
   author the same `src/math.liy`. Change `price` and `tax` in separate
   drafts. Query the original delivery to recover a lost response. The
   second author cannot also take `price`.
3. Validate both proposals together against `cart_total`. Read the diff,
   verify both owners and approve that run. Publish once. A replacement
   integrator recovers the outcome by cursor and request ID. At this
   point the new files are ready to use and HEAD is unchanged. **Stop
   here to keep working without committing.**
4. The tutorial also demonstrates an optional separate Git review. It
   compares the approved tree with the new commit and checks the staged
   blob and worktree count. Finally it drains, stops and removes the
   profile twice. It compares the retained files, drafts, private local
   data and Git configuration before discarding the temporary projects.

On macOS with Codex CLI 0.180.0 installed, try
`make -C packages/team codex-local-check` to exercise two real CLI processes
without an API key. The [local controller instructions](managed-checkout.md#direct-access-from-a-local-codex-agent)
cover the three pipes, worker permissions and reconnection.

## Select a project and review the settings

Use a trusted compiler and matching standard library in every operator
shell. Set `project` to an absolute package directory within a normal Git
checkout. For a nested package the profile still applies to the checkout.
Inspect the staged and unstaged work with its owner first.

```sh
project=/absolute/path/to/shop
git --no-optional-locks -C "$project" status --short
"$TEAM" doctor "$project" --json
"$TEAM" setup "$project" --json
```

Check the canonical root, Git directory, package, registries, `check.ready`,
managed mode, isolation, compiler digest, Session 1.2 and daemon probes.
If needed, export `LIYANA_TEAM_SCRATCH` in each shell to select a writable
directory outside the checkout on the same local volume. Keep it private
and available across restarts. Run both checks again after a change.

The setup preview shows `file`, `change`, `before`, `after` and `apply`.
`after` is the project profile. The installed format is `liyana-team/1`
and the mode is `managed`. The operator pins `root`, `scratch`, `compiler`,
`library` and `catalog`. The last three fields are digests. The command creates its
own profile from the checked inputs. Review the preview before applying.
Recheck the report after applying if another operator may be present.

```sh
"$TEAM" setup "$project" --apply
"$TEAM" serve "$project"
```

Leave the server in the foreground. The optional mode 0600 profile lives
in `liyana-team/setup.json` under the Git directory. A second identical
setup with the host stopped reports `unchanged`. While present it prevents
a cooperative startup. It does not install hooks, start a service on login,
edit Git configuration or register global MCP servers. A project without
a profile can still use the existing explicit start commands.

## Join and inspect

In a second operator shell set the same variables. Use these checks with
the pinned CLI binaries on PATH. Each probe checks native startup and MCP
discovery in its own restricted process, then detaches without a prompt.

```sh
"$TEAM" client "$project" codex probe
"$TEAM" client "$project" claude probe
"$TEAM" inspect "$project"
"$TEAM" inspect "$project" --json
```

Use [the client guide](managed-checkout.md#codex-and-claude-code-in-one-project)
for ordinary edits, independent review and the experimental, separately
authorized gateway. To practise simultaneous launches with the installed
macOS binaries and local scripted responses, run
`python3 -B packages/team/tests/installed_clients.py --rounds 3` in the
source tree. This uses disposable shops. It never sends a prompt upstream.

The operator's `inspect` report is private. Check `configured`, `mode`,
`state`, `isolated`, `root`, `protected`, `build`, `library`, `daemon`, `session`,
`protocol` and `catalog`. The `participants` list separates attached roles
and retained drafts. It includes provider and reported CLI version for an
active launcher, base revision, captured draft tree, changed paths, current
locks and expiry in Unix milliseconds. Native edits become visible here
after capture. Use `checks`, `approvals`, `queue`, `pending` and `git` to
compare active validation, unused approvals, queued requests, an interrupted
transaction, HEAD, branch and dirty paths. A displayed approval can still
fail its final freshness check. Share only redacted summaries.
`status managed` alone describes the contract without a host connection.

| Component | Required or tested behavior |
| --- | --- |
| Liyana | Matching compiler and daemon bytes, matching standard library, complete Session 1.2 capabilities and passing host probes. Keep older session and patch clients in a cooperative workflow. |
| MCP | `liyana-team/1` over local stdio. A changed tool catalog requires profile review and new connections. |
| macOS | Local APFS and successful process confinement. Installed offline checks pin `codex-cli 0.180.0` and `2.1.358 (Claude Code)`. Live model qualification is tracked in [#834](https://github.com/keaz/aicore/issues/834). |
| Linux | Local ext4 tested with Bubblewrap. Namespace restrictions can block admission. XFS needs independent qualification. The Linux offline adapters use replay. |
| Other hosts and clients | Stop on missing probes or a version mismatch. Keep unmanaged terminals, IDEs, other versions and writable shared mounts outside the managed workflow. |

## Pause, hand over and stop

Send these operations individually. Check the response before taking the
next step. Use the first two for routine maintenance.

```sh
printf '%s\n' '{"op":"pause"}' | "$TEAM" ctl "$project"
printf '%s\n' '{"op":"resume"}' | "$TEAM" ctl "$project"
```

For a planned manual save, use
[editor.begin and editor.preview](managed-checkout.md#hand-the-checkout-to-an-editor)
instead. A detected outside edit requires a decision. Preserve both
versions on doubt. For replacement clients, use the same provider with
`--resume PARTICIPANT`, inspect handover and reserve again. Previous
grants and reviews cannot authorize the new connection.

Before an upgrade or removal, wait for intended publications to finish
or cancel them and verify their outcomes. Let clients capture and save
their work, release grants and exit. Drain stops admission and renewal.
Queued work that has yet to start is rejected. Inspect results and wait for
running checks to settle. A paused or draining host retains that state
across restarts.

```sh
printf '%s\n' '{"op":"drain"}' | "$TEAM" ctl "$project"
"$TEAM" inspect "$project"
printf '%s\n' '{"op":"stop"}' | "$TEAM" ctl "$project"
```

Wait for `serve` to exit. Never remove a lock to speed up shutdown.

## Upgrade, recover or remove

- **Changed compiler, library or catalog.** Keep the previous binary and standard
  library. Drain and stop. Point the operator variables at the new build,
  rerun `doctor` and preview `setup`. Check all three digests. Apply, restart
  and resume. Revalidate drafts and decisions. To roll back, repeat with
  the previous binaries and verify the old digests.
- **Older CLI or registry.** A failed capability check stops installation.
  Keep an unambiguous legacy registry intact. If two registries or a
  pending Session journal exist, back them up and follow
  [the admission and migration checks](managed-checkout.md#modes-and-status).
  A failed preview makes no profile change. On `verify_profile`, read
  the profile again before retrying. A filesystem error may have occurred
  after the rename.
- **Interrupted publication.** Keep all private state. Restart the original
  host and compiler and use
  [the recovery runbook](managed-checkout.md#restart-inspect-and-hand-over).
  Inspect `recovery.preview` before any explicit decision. Resolve divergence
  with the file owners. Neither upgrade nor removal discards the journal.
- **Unrecognized settings or unavailable editor directory.** Restore the
  original private paths, owner and permissions. Preserve unknown settings.
  Do not edit a different checkout's profile or use a fresh empty registry.

To remove the opt-in profile with the host stopped, run

```sh
"$TEAM" remove "$project"
"$TEAM" remove "$project" --apply --json
git --no-optional-locks -C "$project" status --short
```

Only the profile is removed. Locks, recovery history, private editor
directories, unpublished drafts and receipts stay available. Removal never
reverts a published edit or commit. Inspect retained work before deciding
what to archive. A second removal reports `unchanged`.

Cooperative operation requires an explicit choice. Use one writer there.
An unenrolled editor can race a save and unmanaged readers can see an
intermediate file. Keep separate worktrees for independent writable tools
or unrelated branches. The host cannot isolate unrestricted administrators,
prevent storage loss or prove that an accepted change does what you intended.
