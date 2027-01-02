# Managed checkout qualification

**Experimental.** [Epic #812](https://github.com/keaz/aicore/issues/812)
tracks one-checkout collaboration. You can exercise MCP and the installed
Codex app server without a provider account. See the [local agent and
Claude Code trials](#local-agent-and-claude-code-trials) for the distinction
between independent agents and multiple processes. [Issue #834](https://github.com/keaz/aicore/issues/834)
records the release evidence, including the revisions of each shop.

Start with the [operator tutorial](managed-checkout-setup.md) for setup,
versions, recovery and removal. Read the [permissions and protocols](managed-checkout.md)
before attaching a worker. The [measurements](managed-checkout-load.md)
cover latency, throughput, memory, scratch storage and recovery checks.

## What was exercised

| Surface | Configuration | Evidence and boundary |
| --- | --- | --- |
| Local host | macOS 27.3.1, ARM64, APFS, verified process profile | Native workers, isolated checks, replay adapters, installed clients driven by local responses and recovery tests. |
| Local host | Debian 13, ARM64, ext4, Bubblewrap 0.12.0 | Native workers, replay adapters and a host for the SSH relay. Linux provider sessions have no live qualification. |
| Refused host | Ubuntu 24.04 with unavailable user namespaces | Managed admission declined. Cooperative use requires an explicit operator choice. No namespace policy change is required to refuse use. |
| Installed applications | Codex CLI 0.180.0 and Claude Code 2.1.358 on macOS | Separate supervised instances used their real file and command tools. Scripted responses came from temporary loopback endpoints with zero provider account calls. |
| Local Codex app server | Codex CLI 0.180.0 on macOS | An operator can direct native file, command and MCP calls through local pipes. This path starts no model turn and requires no API key. |
| Independent MCP client | Python MCP SDK 1.30.0 with stdio, MCP 2025-11-25 | Two workers on CLI and daemon transports, an integrator, a reviewer and a Git operator. Each catalog has role-specific tools. |
| Remote | One Mac client, one worker and the only checkout inside the Debian VM | Two SSH connections through the VM transport. The client held no project files. Provisioning a restricted production SSH account is a separate installation step. |
| Live Claude Code | Claude Code 2.1.358 with Haiku 4.5 on the Mac | Two Claude Code agents together and both assignments with one local Codex agent passed. Each worker used a separate draft and grant. |
| Independent Codex agents | Two local agents, each with its own Codex CLI 0.180.0 app server on the Mac | Three pairs and three groups with two additional live Claude Code agents passed. Hosted Codex turns remain unqualified. |
| Other configurations | IDEs, desktop sessions, extensions, other CLI versions, network mounts, Windows and XFS | No release claim. A passing local storage check by itself cannot qualify a client. |

The operator retains all authority for enrollment, publication, recovery
and Git delegation. A user's ordinary editor or an unrestricted agent
can still save outside the supervisor. Pause first. Unmanaged readers
can see intermediate files. Keep separate worktrees for unrelated Git
operations and writers outside this boundary. Only the host publishes.
The remote protocol has no offline write authority.

## Reproduce the checks

Use the source checkout and the [build environment](managed-checkout-setup.md#build-and-practise)
from the tutorial. These commands use disposable projects. The first two
check the coordinator and a known interference case. The third runs the
original migration, patch and session cases, including the 1.0 and 1.2
session contracts and standalone patch behavior.

```sh
make team-managed-check
make agent-pairs-check AGENT_PAIR=edit-by-another
cargo test --locked --test session_workflow_tests --test patch_command_tests --test protocol_rename_tests --test upgrade_tests
python3 -B packages/team/tests/test_setup.py --tutorial
```

For SDK verification, install `mcp==1.30.0` and `jsonschema` in a separate
Python environment, then use that interpreter to run
[`sdk_smoke.py`](../../packages/team/tests/sdk_smoke.py). It checks every
advertised input and output schema, a contested symbol, private edits to
`price` and `tax`, the integrated `cart_total` test, review, publication and
a separately approved local commit. It compares the Git parent, tree and
staged content with the approved result. See the
[remote instructions](managed-checkout.md#let-a-remote-worker-join)
for the two-host test. With the Mac as the client, reconnect recovered
a lost edit by delivery ID and produced exactly one published outcome.
Both peers agreed on the revision. The shared index was unchanged.

With just the pinned Codex CLI on macOS, run
`make -C packages/team codex-local-check`. The
[local driver](../../packages/team/tests/installed_codex.py) starts two
ephemeral threads in separate installed processes. It checks the exact
review and Git results, interrupts a launcher with its input still open,
then checks the retained draft after restarting the coordinator. The
`codex-local` output is separate from both the scripted loopback records
and the results of live agent sessions.

Run the installed applications together only on a Mac with both exact versions
on PATH. The following target opens local ports, checks the private
environment and drives each application with the disposable shop script.
It makes no upstream request. It is excluded from default CI.

```sh
make -C packages/team installed-check
```

A fresh directory under `target/tmp` holds the two reports. Use
`liyana-team verify-offline` to check them again. For example, to check
the [group records](../../packages/team/tests/reports/groups.jsonl) and
[restart records](../../packages/team/tests/reports/restarts.jsonl)
included here, run

```sh
target/debug/liyana-team verify-offline packages/team/tests/reports/groups.jsonl packages/team/tests/reports/restarts.jsonl
```

The Liyana verifier requires three distinct rounds per assignment, both
restart tests, the same toolchain and catalog, exact client versions,
expected source changes, consistent trees, rejection of the incomplete
cart calculation and all protection checks.
A missing case, unknown field, account call, tool mismatch or incomplete
outcome fails the check. It checks consistency of the records. Independent
reproduction still requires running the installed applications.
To reconstruct the expected files, modes and local Git objects from
the original shop without using any candidate or receipt, run
`python3 -B packages/team/tests/test_reports.py`.

## Offline results

The fixture comes from the [shop project](../../examples/e7/session_team).
It creates one local Git repository with a partially staged file and
untracked binary content. The workers change two functions in one file,
their caller and its test. In the pair runs each author changes two
files. In the four-person group each gets one declaration. Each also
creates a note. Another attempt to reserve `price` must fail.

| Assigned workers, in order | Concurrent processes | Successful rounds | Failed | Skipped |
| --- | ---: | ---: | ---: | ---: |
| Codex, Codex | 2 | 3 | 0 | 0 |
| Claude Code, Claude Code | 2 | 3 | 0 | 0 |
| Codex, Claude Code | 2 | 3 | 0 | 0 |
| Claude Code, Codex | 2 | 3 | 0 | 0 |
| Codex, Claude Code, Codex, Claude Code | 4 | 3 | 0 | 0 |

The table covers the recorded offline run only. The
[client driver](../../packages/team/tests/installed_clients.py) verifies
simultaneous processes, separate private directories, active owners and
generations against the coordinator. It compares the full working file
set, staged blobs, branch, HEAD, worktree count, publication IDs, diff
and reviewed tree with the saved files and Git objects. All 36 clients
made a denied native edit and a denied shell write. Each group published
once and committed once. No push was available to a participant.

All 15 groups first left out the proposal from the author of `price`
while retaining the new cart test. Check and build succeeded, then
`cart_total` failed. An explicit coverage acknowledgment still returned
`checks_required`. No approval, queue entry or publication event
appeared. Source, HEAD and the staged work stayed unchanged. Each
group then included the omitted proposal, reran the checks and
reviewed the new tree. The reports distinguish `rejected_tree` from
the validated `tree` and the final `git_tree`.

[The restart test](../../packages/team/tests/installed_restart.py) uses
four additional launches. It puts the compiler and standard library in a
temporary directory with spaces and Japanese characters. This also checks
that the client shell can still find the formatter after reconnect.
Both clients formatted their own draft, failed
to modify six protected targets and recovered a previous capture over a
fresh grant after restarting the coordinator. The live file, staged work
and sibling draft were preserved. The installed-client gateway checks each
Claude Code authorization header and rejects a local access token anywhere
in a model request body. The offline adapter also exercises prompt delivery
through a non-seekable pipe. The restart tests used the same
[permission settings](managed-checkout.md#codex-and-claude-code-in-one-project)
as the groups.

| Recorded artifact | Digest or Git object |
| --- | --- |
| Mac compiler SHA-256, built from `d4653e25` | `6ad1bd5a46239b71c5bb612f5c9a2a6a12656a50c1572ded09cc207d99e52f19` |
| Standard library | `31088ad464592f32cb80445a079a22adb1f6b1275fee4ab0d3c0c68b9957b83b` |
| Tool catalog | `98a536f6c79b829d8b5141aef857e7677bda93c3850291becd2e4bce4fae7d39` |
| Pair Git tree | `40d46d077f8ab5b184e2c1b4d34af8b7ea6b48cc` |
| Four-worker Git tree | `5a882617a63eb37a8ee24efe5e28fd04d54ccdd9` |
| Recovered formatted file SHA-256 | `43aad5baf13a1c8e559b8406d93c89c722cdbd78fd59521027dab7669690fc9e` |
| Remote `src/math.liy` SHA-256 | `6a37a58a83c69eeed9d9cf56afc261b7bb067bfdc9e6b6d043973df487377cbd` |

The table counts one run using the [test driver](../../packages/team/tests/installed_clients.py)
and [companion](../../packages/team/src) at the revision of these reports.
Two earlier runs with compiler sources from
[`318c9cf7`](https://github.com/keaz/aicore/tree/d629b499faa679849f96290aad4201b0959749bf/packages/team/tests/reports)
and [`d4653e25`](https://github.com/keaz/aicore/tree/2b74c138c55120dacdbae2d288cadde713880736/packages/team/tests/reports)
produced the same published trees and restart draft. Those records
predate the extra refusal check. Use the verifier from their own
revision to read them.

Codex created its new note with mode `0600` and Claude Code used
`0644` on this host. Independent reconstruction from the fixture and
the native file modes matched the accepted and rejected trees in all
15 groups. The
verifier compares that full tree across repeats of each assignment.
Git records the executable bit for an ordinary file. All pair orders
therefore yielded the same Git tree, with the same file contents.

The separate [offline scheduling tests](../../packages/team/tests/test_matrix.py)
run explicit dependency chains, simultaneous readers and checkpoints,
outside edits and competing Git requests. The
[combined regression test](../../packages/team/tests/test_tasks.py)
requires a failing integration to stop. The
[crash tests](../../packages/team/tests/test_recovery.py) interrupt
durable steps and check recovery, rollback and preservation of later edits.

## Local agent and Claude Code trials

These trials used the [companion and shop at `3e4aa756`](https://github.com/keaz/aicore/tree/3e4aa756f3039012e9cb366a932d03f941a87a8c)
on macOS 27.3.1 ARM64 with local APFS. The compiler, library and tool
catalog matched the table above. Each trial started from a fresh shop
with one branch, one worktree and an unrelated partially staged file.
The coordinator issued a separate grant to each worker.

Each Codex agent used [local pipes](managed-checkout.md#direct-access-from-a-local-codex-agent)
to call its own installed app server's file, command and MCP tools.
Each server had a separate ephemeral thread and made no provider request.
Each Claude Code process ran in [restricted print mode](managed-checkout.md#codex-and-claude-code-in-one-project)
with real `claude-haiku-4-5-20251001` responses through a separately
authorized gateway. None of the trials used scripted model replies.

| Independent agents in assignment order | Passed | Failed | Skipped | Seconds with all clients active |
| --- | ---: | ---: | ---: | --- |
| Codex, Codex | 3 | 0 | 0 | 38.8, 22.1, 18.8 |
| Claude Code, Claude Code | 3 | 0 | 0 | 16.8, 17.0, 16.4 |
| Codex, Claude Code | 3 | 0 | 0 | 15.8, 15.4, 18.1 |
| Claude Code, Codex | 3 | 0 | 0 | 16.0, 14.7, 13.3 |
| Codex, Claude Code, Codex, Claude Code | 3 | 0 | 0 | 22.7, 18.1, 15.1 |

These 15 groups involved 36 worker launches. In each four-agent group the
Codex agents changed `price` and `total`. The Claude Code agents changed
`tax` in the same file as `price` and updated `cart_total`. A separate
operator compared the proposals with the expected files before approval.
The overlap starts when the last client receives
its assignment and ends once all proposals are ready. At that point the
verifier checks the active processes, reservations and worktree. A
competing `price` claim and each native live write failed. The incomplete
cart failed its test. Successful groups then matched the full reviewed
bytes and modes, published once, and made one separately approved commit
with the Git trees listed above. Staged, unstaged and untracked work survived.

In earlier trials one Codex agent directed both app servers. Three pairs
and three groups with two Claude Code clients passed. Another four-client
attempt passed the cart test but the reviewed files differed from the
expected bytes. The verifier stopped before approval. It did not identify
the file. A repeat specifying the length of each note passed the same
checks. Review the files even when tests pass. These earlier runs are
excluded from the independent-agent table.
[Issue #834](https://github.com/keaz/aicore/issues/834) records setup
failures and earlier attempts separately.

Three outside saves that preserved size and timestamp and three expired
leases stopped publication. Both drafts survived in every case. Each
client type also recovered three lost capture replies after coordinator
restart, with no publication or commit. Use `liyana_request_status` on
the new connection before trying the operation again.

A hosted Codex request failed authentication before a model turn. The
local connection requires no OpenAI API key. Across all attempts,
including earlier revisions and retries, the gateway recorded 408
successful Anthropic responses and the rejected OpenAI request. The
upper estimate of US$1.48 covers provider API use only. Local agent
subscriptions are separate.

## Qualify a live deployment

1. Obtain separate permission for each account, provider, fixture,
   destination, model and spending limit. Each supported platform needs
   at least 36 client launches for the five assignments above, plus
   recovery cases. Costs depend on model choice, tokens, retries and
   gateway pricing. Stop at the agreed budget or usage reserve.
2. Use fresh shop projects and no personal files. Give each local Codex
   agent its own [app server pipes](managed-checkout.md#direct-access-from-a-local-codex-agent).
   For provider calls use an operator-controlled
   [local gateway](managed-checkout.md#optional-gateway-and-offline-checks).
   Keep home credentials out of private shells. Never route live models
   through the scripted fixture or label those records live.
3. Save the tool, project and adapter revisions, effective permissions,
   native version reports and process overlap. Have the clients prepare
   the four edits, validate the combined result and hold their grants
   through independent review. Verify exact source, index and commit
   contents. Repeat in both assignments and record failures and skips.
4. Exercise the refused native writes, conflicting claims, lease expiry,
   outside edit, lost response, restart and deliberately failing combined
   test. Reconcile by request ID. Confirm a rejected change never appears
   in the checkout. Qualify the SSH topology independently.
5. Post only redacted results, versions, hashes, test counts and links to
   the [release issue](https://github.com/keaz/aicore/issues/834).
   Keep private paths, tickets, model messages and transcripts local.
   An untested combination stays unqualified.
