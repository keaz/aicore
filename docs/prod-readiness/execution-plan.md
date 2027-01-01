# Language Production Roadmap: Execution Plan

*For the maintainer of Liyana.*

Tracking epic: [#420]. Scope, phases and the full issue list: [language-production-roadmap.md](language-production-roadmap.md). Memory model: [ADR 0002](../adr/0002-ownership-memory-model.md). The short public page is the [roadmap](../roadmap.md).

This file is the work queue for the roadmap. It records the state the work starts from, the order of the remaining work, and the rules that keep parallel work mergeable.

**Present state on 2026-12-28.** Version 0.1.0 is tagged. Use the [performance and memory queue](#performance-and-memory-queue) for the current priorities and dependencies.

- Fix the stale daemon result in [#716] before expanding reuse across requests. The [compiler and standard library audit](#audit-results-and-parallel-work) gives the measurements and safe starting points.
- Verify the remaining Linux comparison cases in [#702] and continue the seven paired nightly runs in [#591]. These are independent of [#716], the application baseline in [#643] and the advisory checks in [#645].
- The first 22 items of [Wave 6](#wave-6-before-version-10) and all nine issues of [Wave 7](#wave-7-programs-that-cannot-stop) are closed. Use the open queue for follow-up work.
- Contributor work continues on a green `main` each day for two weeks [#604] and on packages [#606].

Windows waits ([#429]). Waves 0 to 5 record earlier work, including the outstanding memory gate in 3.17.

## How to use this plan

- GitHub issues are the source of truth for status. This file sets the order. Update it in the same change when you finish a wave, reorder work, or find work that belongs in a wave.
- Waves set the priority. Take the first unclaimed item in the lowest wave whose dependencies are closed. If every item in that wave is claimed or blocked, take an unblocked item from a later wave.
- Claim an item before you start. The rule is the one of [CONTRIBUTING.md](../../CONTRIBUTING.md#take-an-issue): `help wanted` is free, `in-progress` or an assignee means that somebody works on it, and after 14 days without news an issue is free again. Work of the maintainer has the label `in-progress` too, with a comment that names the branch. Remove the label when the work stops.
- Items marked **needs issue** have no GitHub issue yet. Create one first from the "Language roadmap task" template (`.github/ISSUE_TEMPLATE/roadmap-task.md`) with the labels `lang-prod-readiness` and `story`, and add its link here.
- One issue per branch, created from `origin/main` and named after the issue key (for example `verify-t1-checked-arithmetic`). Do not build on another unmerged branch. If you need its work, wait until it lands on `main` or on the branch for integration, and start from there.

## Rules for every item

1. Follow the workflow and Definition of Done in [AGENTS.md](../../AGENTS.md).
2. Change the Rust compiler, std and runtime. Where the ledger says `equal` for a Rust file that you change, change its partner in `compiler/liyanac/` in the same commit ([the plan of the port](../selfhost/port-plan.md#a-change-that-touches-both-compilers)).
3. Take new diagnostic codes from your issue's block in [Diagnostic code blocks](#diagnostic-code-blocks). For each code, register it in `src/diagnostic_codes.rs`, add a row with a verified trigger and fix to `docs/errors/catalog.md`, and run `cargo test --locked --test diagnostic_catalog_tests`.
4. If your change makes an existing catalog trigger report a different code, fix that row in the same commit.
5. Run execution tests with `make test-exec` or `cargo test --locked --test execution_tests` (the same command since #501). Both run tests in parallel and need no `RUST_MIN_STACK`; the test helpers compile on a thread with the CLI's 64 MiB stack. A test that compiles in-process outside these helpers must use `driver::run_on_compiler_stack`.
6. A new language feature gets an example under `examples/core/`, with a line in `scripts/ci/example-results.txt` when its output is always the same. `make examples-check` finds the file by itself.
7. A new golden case takes the next free `tests/golden/caseNN_*` number when you rebase, not when you start.
8. Before you report a branch as finished, run the targeted tests for your subsystem, the placeholder scan from AGENTS.md on the touched paths, and `graphify update .`.
9. Do not push to `main` from the branch of an issue. Finished branches go [in groups](../contributing.md#how-changes-reach-main) to a branch for integration, `make ci` runs there on the whole group, and `main` gets the group when it is green, about once or twice a day. A pull request from outside goes first. If it conflicts with our work, we do the rebase. Rebase your branch onto the branch for integration before it joins a group. Resolve conflicts in `src/diagnostic_codes.rs` by keeping both sides, sorted by code. In `docs/errors/catalog.md`, `git` does this by itself. Registry and catalog edits in a small last commit keep these conflicts easy.
10. Close the issue only after the commit is on `origin/main`, with this comment:

    ```text
    Implemented in <sha> on origin/main.
    - Acceptance criteria: <one line each, with the test that proves it>
    - Tests: make ci (pass); <targeted commands>
    - Docs: <files>
    - Examples: <files>
    - Diagnostic codes: <codes, or none>
    - Self-host: candidate: <partners changed, or "no Rust file with the state equal">
    ```

## Starting state (2026-11-15)

| Ref | Head | Contents compared with `origin/main` | Pushed |
|---|---|---|---|
| `origin/main` | `8976f47` | Roadmap work up to and including #446 | yes |
| local `main` | `8c812c5` | #447, impl methods as values (#445), release manifest fix, #448, #449, #450, diagnostic catalog rewrite with `tests/diagnostic_catalog_tests.rs` and `docs/maintainer/catalog-remaining-work.md`, `std.pool` lease-leak fix, channel slot docs and brief, per-run temp paths in `scripts/ci/examples.sh` | no |
| `lang-prod-roadmap` | `7056f16`, then the commit that adds this plan | #447, impl methods as values (#445), release manifest fix, #448 to #451, `E1303` coverage, `E1313` (std type used without its module) | yes |
| `corr-t9-codegen-shadowing-roadmap` | `c96d8d1` | `7056f16` plus `6fa2b21` (CORR-T9: calls to user functions that shadow std generics) and `c96d8d1` (roadmap follow-ups) | no |
| `mem-t1-memory-model-adr` | `6adf99d` | Branched at `7cc99b3`: #448 to #451 again (same patches as on `lang-prod-roadmap`), then #452 to #463 and #469 (ADR 0001) | no |
| `chain-std-compat-repo-std` | `92ef59f` | One commit on the #457 commit of the branch above: `make docs-check` checks the std API baseline against the repository's `std/` | no |

Every other local branch (`corr-t*`, `parity-t*`, `syntax-t*`, `rel-t*`, `fmt-fix-merge`, `chain-prep`, `issue-*`, `claude/*`, `codex/*`) holds only commits that are already in the refs above, some as older copies with other hashes. This was checked by patch id and subject on 2026-11-15.

GitHub: every issue from #420 to #498 is open, and only [#429] has a progress comment. CI: the last `main` run failed only in the macOS perf gate (Wave 0, step 6).

## Wave 0: Integrate finished work

One agent. Goal: every finished commit is on `origin/main`, CI is green on Linux, macOS and Windows, and the implemented issues are closed with evidence.

Steps 1 to 4 were tried on 2026-11-15 in a scratch clone. Each step lists what that trial found.

### Wave 0 progress

| Step | State | Result |
|---|---|---|
| 1 | done (2026-11-15) | On `lang-prod-roadmap`: `6fa2b21` -> `26fb336`, `c96d8d1` -> `58e49e2`, then `ded9079` merges the two "Open follow-ups" sections. Not pushed. |
| 2 | done (2026-11-15) | Local `main` merge commit `1f2565c`. Kept `main`'s catalog format, added the `E1313` row, added `import std.map;` to the `E1292` trigger and fix. `diagnostic_catalog_tests` passed after the merge. |
| 3 | done (2026-11-15) | `mem-t1-memory-model-adr` rebased onto `1f2565c` (the four duplicate commits were skipped): #452 to #463 and #469 are `a26825b`..`2152b1a`. Local `main` was fast-forwarded to it, plus `1c54542` (`cargo fmt` of the registry). Registry conflicts took the union of codes. Catalog conflicts kept `main`'s format, and each commit's new rows were ported with mode `check`: `E1110`, `E1302`, `E1304` to `E1312` (catalog has 326 rows). Their triggers and fixes pass `diagnostic_catalog_tests`. `docs/diagnostic-codes.md` and `docs/reference/types.md` kept both sides. `cargo build` and `cargo fmt --check` pass. Not pushed. |
| 4 | done (2026-11-15) | `92ef59f` cherry-picked cleanly onto local `main` as `96d0c52`. `AIC_STD_ROOT=$PWD/std target/debug/liyana std-compat --check --baseline docs/std-api-baseline.json` passes (`ok (1 additions)`). Not pushed. |
| 5 | done (2026-11-15) | `39442f5` restores `E1238`/`E1240`/`E1242` for `V(a, b)` on a non-tuple payload (the parser folds the sub-patterns into one tuple, #454), with a unit test; new catalog triggers for `E0001`, `E1011`, `E1074`; `E0002`/`E0003` are `check` rows; `E5012`/`E5031` are `internal` and left "Known parity gaps"; two typecheck unit tests declare `std.vec`'s `Vec`. `e7c1e74` makes `scripts/ci/cli-smoke.sh` check the std baseline against the repository's `std/`. CI then exposed two TLS runtime bugs on Linux, both fixed: `a4d074e` (the TLS async worker freed an uninitialized pointer, `free(): invalid pointer`) and `c50dc03` (async `SSL_read`/`SSL_write` on one stream ran concurrently on two threads). `32b902b` adds the missing #459 fuzz seeds and a #444 depth-3 payload test found during step 8's review. `make ci` passes locally except `exec_tls_local_server_handshake_and_certificate_paths`, which fails only with OpenSSL 4.1 (Homebrew) and is now [#503] (Wave 1, item 1.9). |
| 6 | done (2026-11-15) | `91a98c0`, `b3c6e0e`: the soak gate builds the test binaries once and times the binary alone (cargo startup was about 90% of the parse pipeline sample), runs interleaved rounds with the median of 7, and times a fixed CPU calibration loop each round. A slower host widens the regression limit by the same factor, capped at 2x; `max_ms` never scales. A 25 ms floor covers sub-100 ms scenarios. Linux and macOS baselines come from CI run 43745071167; Windows values are scaled from Linux (the gate does not run on Windows in CI). Policy validation is tested in `tests/e8_conformance_tests.rs`. Docs: `docs/verification-quality/perf-sla-playbook.md`. |
| 7 | done (2026-11-16) | `main` pushed to `origin/main` (`8976f47..8c1cc94`). CI run 43764628476 (push) is green on Linux, macOS and Windows; run 43775737760 (dispatch) on the same head is green too. `lang-prod-roadmap` is fully merged. |
| 8 | done except [#429] (2026-11-16) | Each issue's acceptance criteria were checked against the code before closing. Closed with evidence: [#430] to [#444], [#446] to [#463], [#469] (34 issues) and the epic [#423]. Gaps found in that review were fixed first: #459 fuzz seeds and #444 depth-3 test (`32b902b`); #447's decision is linked from #419; #469's ADR is linked from #470 to #474 and #484. [#445] stays open with a progress comment (Wave 1, item 1.1). [#429] stays open: its code is done, `main` is protected with the required check `CI Status Summary` (admins can still push directly), and `Nightly Fuzz` is enabled again (dispatched run 43775691986 is green). Close it once three consecutive `ci.yml` runs on `main` are green and a **scheduled** `Nightly Fuzz` run (03:15 UTC) is green. |
| 9 | done (2026-11-16) | All local branches except `main` deleted (each one's commits are on `main` by patch id or subject); stale worktree removed; temporary remote branch `wave0-integration` deleted. The owner chose to keep the untracked files in the checkout root. The roadmap's "Open follow-ups" and the resolved notes in `docs/maintainer/catalog-remaining-work.md` were cleaned up (`18c8f3d`). |

**Wave 0 exit:** met except the last part of [#429] (a green scheduled `Nightly Fuzz` run and three consecutive green `main` runs). Wave 1 can start.

Notes for step 5, found during step 3:

- The "Catalog rows are missing" bullet is done.
- `diagnostic_catalog_tests` on `main` now fails exactly as the trial predicted, and nothing else: `E0001`, `E1011`, `E1074`, `E1238`, `E1240`, `E1242`, `E5012`, `E5031`, plus the `@` case in `run_program_reports_codes_for_each_mode`.
- #459 makes the compiler emit `E0002` (unclosed block comment, trigger `fn main() -> Int { 0 } /* note`) and `E0003` (digit not allowed by the literal's base, trigger `0b102`). The catalog still lists both as `reserved`, which the test does not catch. Rewrite both rows as `check` rows. #459 used `$` as the new `E0001` trigger.
- `cargo test --lib`, the other test suites and `make ci` were not run after the rebase.

1. **Collect the CORR-T9 follow-up.** On `lang-prod-roadmap`, cherry-pick `6fa2b21` and `c96d8d1`. `c96d8d1` adds a second `## Open follow-ups` section to `language-production-roadmap.md`. Merge the two sections into one.
2. **Merge `lang-prod-roadmap` into `main`.** Conflicts: `docs/diagnostic-codes.md` and `docs/errors/catalog.md`. Keep the format of `main`'s rewritten catalog and add the branch's changes. The catalog test then needs:
   - a row for `E1313`;
   - the `E1292` fix program uses `Map` without `import std.map;` and now reports `E1313`, so add the import.
3. **Rebase `mem-t1-memory-model-adr` onto the merged `main`.** Git skips the four duplicate commits (#448 to #451). Expected conflicts:
   - #452: `src/diagnostic_codes.rs`, `docs/diagnostic-codes.md`, `docs/errors/catalog.md`;
   - #455, #456, #457, #458, #459 and #461: `docs/errors/catalog.md`;
   - #462: `docs/reference/types.md`.

   Keep both sides. #452 registers `E1110` again with a new meaning (a refutable pattern in a plain `let`). #449 had removed it, and no release ever shipped it, so it only needs a catalog row.
4. **Cherry-pick `92ef59f`** from `chain-std-compat-repo-std`.
5. **Fix the fallout.** The trial found these failures. Fix them, then run the full `make ci`.
   - Catalog rows are missing for `E1110`, `E1302`, `E1304` to `E1312`, and `E1313` (step 2).
   - Some catalog triggers report another code because of the new syntax:
     - `E0001`: `1 @ 2` now reports `E1030`, because `@` is a token since #458. `run_program_reports_codes_for_each_mode` in `tests/diagnostic_catalog_tests.rs` also uses `@` for `E0001`.
     - `E1011`: `struct P ( x: Int )` now reports `E1014` (tuple structs, #462).
     - `E1074`: `|x: Int| { x }` is valid since #460. The code now covers `-> T` followed by a non-block body.
     - `E1238`, `E1240`, `E1242`: `Some(x, y)`, `Ok(x, y)` and `A(x, y)` now parse as one tuple sub-pattern (#454) and report `E1245`. Prefer restoring the specific code when the payload type is not a tuple. Otherwise find new triggers, or reclassify the rows.
     - `E5012`, `E5031`: the triggers now build, because #460 fixed closure capture. Move both rows to `internal` and delete them from "Known parity gaps" in `docs/diagnostic-codes.md`.
   - `cargo test --lib`: `typecheck::tests::place_assignment_targets_are_type_checked` and `typecheck::tests::compound_assignment_is_type_checked` fail with `E1313`. Their programs use std types without importing the module. Add the imports.
   - Passed in the trial: `unit_tests`, `golden_tests`, `check_build_parity_tests`, `formatter_tests`, `repo_hygiene_tests`, and the execution tests except `exec_tls_local_server_handshake_and_certificate_paths`. That test failed the same way (prints 12, expects 42) on `lang-prod-roadmap` before integration and passes in CI, so it is a local environment problem unless CI also fails it.
   - Not run in the trial: `test-e7`, `test-e8`, `test-e9`, `test-selfhost`, `examples-check`, `examples-run`, `docs-check` and the other `make ci` gates.
6. **Make the perf gate stable.** The last `main` CI run failed in "Execution Matrix (macos-latest)": `parse_pipeline_benchmark` took 290.4 ms against a 290 ms limit (200 ms baseline plus 45 % tolerance, set in `benchmarks/service_baseline/rest-runtime-soak-gate.v1.json`). `scripts/ci/rest-runtime-soak-gate.py` times whole `cargo test` invocations, so runner load decides the result. The CORR-T9 follow-up saw 70 % to 104 % overruns on a loaded host. Time the prebuilt test binary (or the benchmark inside it), take the median of more runs, and keep the budget meaningful. Do not just raise the numbers.
7. **Push and check CI.** Push `main`. CI must be green on all three platforms. `lang-prod-roadmap` is then fully merged.
8. **Close the implemented issues.** Use the evidence template and cite the rebased commits on `origin/main`. Check each issue's acceptance criteria against the code first. If a criterion is not met, keep that issue open, comment what is missing (AGENTS.md), and add the missing work to the right wave.
   - Close [#429] to [#444], [#446] to [#463], and [#469] (35 issues). Close [#429] only once CI is green.
   - Keep [#445] open. Its remaining scope is Wave 1, item 1.1.
   - Close the epic [#423] (SYNTAX), whose children are then all closed. [#421] (CORR) stays open for [#499], [#500] and [#502].
9. **Clean up.**
   - Delete local branches whose work is on `origin/main`. `git cherry -v main <branch>` shows rebased copies.
   - Remove the stale worktree `.claude/worktrees/strange-colden-d6bfc9` (detached at `c96d8d1`, no changes) with `git worktree remove`.
   - Ask the owner before deleting untracked files in the checkout root (`=`, `source_diagnostics_check`, `Cargo.lock_bk`, `skills/`, `AI-Core.png`, `AI-Core-icon.png`, `tools/vscode-aic/pnpm-lock.yaml`).
   - In `language-production-roadmap.md`, drop the "Open follow-ups" entries that this plan or an issue now tracks. The note about code collisions between unmerged branches no longer applies.
   - In `docs/maintainer/catalog-remaining-work.md`, drop the items Wave 0 resolved: the `E5012` and `E5031` parity gaps, and the `v[0]` index read (#455).
   - Run `graphify update .`.

Exit: `origin/main` contains every commit listed in "Starting state", CI is green on all three platforms, and the 35 issues and the epic [#423] are closed with evidence.

## Wave 1: Finish soundness

Goal: no known silent wrong result, and every program that passes `liyana check` builds.

### Wave 1 progress

All nine items are on `origin/main` (pushed 2026-11-17 as `dd243fb..08bcda1`), each rebased onto the previous one and fast-forwarded. `make ci` passes locally on the result. The GitHub Actions workflows (`CI`, `Nightly Fuzz`, `Release`) are disabled on the repository, so no hosted run exists for this head; at the owner's request the nine issues were closed on 2026-11-17 with the rule 10 evidence and a note that it is a local macOS `make ci` pass. The epic [#421] (CORR) was closed too: its last children were [#499], [#500] and [#502].

Integration: 1.1 and 1.9 were already on local `main`. The 1.2, 1.7 and 1.8 branches were finished and only needed a rebase. 1.3 and 1.6 were uncommitted work in their worktrees; 1.6 was complete, 1.3 still had seven failing execution tests (an `UInt128` range bug in the `E1320` check, `-128i8` lowered as a checked negation, `obj`/`lib` artifacts without `aic_rt_panic`, and test programs that relied on wrapping), fixed before landing. 1.4 and 1.5 were implemented in this pass. Every task worktree and branch was deleted after its work landed.

| Item | Issue | Commits on `origin/main` |
|---|---|---|
| 1.1 | [#445] | `0ea30f8`, `c4e6936` |
| 1.2 | [#499] | `e91556e`, `a815dda` |
| 1.3 | [#486] | `8216263`, `2189ed2`, `2ca35c6` |
| 1.4 | [#488] | `05663a6`..`ecd8966` |
| 1.5 | [#468] | `1d0ae30` |
| 1.6 | [#500] | `66e00c1` |
| 1.7 | [#501] | `fba03e7`, `f56c66a` |
| 1.8 | [#502] | `0175857` |
| 1.9 | [#503] | `79904ac` |

Verification: targeted suites per item, then `make ci` on the integrated `main`. The first run failed only in `test-selfhost`: 1.3 had rewritten `examples/core/opt_levels_demo.aic`, which is in the self-host parity manifest, with `wrapping_mul`, which the frozen self-host compiler cannot check. `2ca35c6` reduces the hash state with `%` instead; the remaining gates then passed. The REST soak gate passes with checked arithmetic, but `json_runtime_hardening` (+27 %) and `async_net_lifecycle_sustained_churn` (+24 %) have the least headroom left.

Watch when CI is enabled again: the 1.3 panic fallback for `obj`/`lib` artifacts has a Windows `_write` path that only a unit test on the generated IR covers; it was never built or run on Windows. Linux and Windows have not run any Wave 1 change. [#429] also still needs its three green `main` runs and a scheduled `Nightly Fuzz` run.

**Wave 1 exit:** met (local `make ci`). The parity table has no gaps (`E5037` is the only `build` row), overflow traps, `extern` calls carry effects, and `make examples-check` covers every example file.

| # | Item | Issue | Size | Needs |
|---|---|---|---|---|
| 1.1 | Close the remaining check/build parity gaps | [#445] | M | Wave 0 |
| 1.2 | Injective generic name mangling | [#499] (CORR-T11) | S | Wave 0 |
| 1.3 | Checked integer arithmetic | [#486] | M | Wave 0 |
| 1.4 | Effects for `extern` calls | [#488] | S | Wave 0 |
| 1.5 | Every example passes `check` and `build` | [#468] | S | Wave 0 (1.1 helps) |
| 1.6 | Channel slot reclamation | [#500] (CORR-T12) | M | Wave 0 |
| 1.7 | Execution tests run outside `make` | [#501] (REL-T8) | S | Wave 0 |
| 1.8 | Codegen signature lookups by symbol | [#502] (CORR-T13), low priority | S | Wave 0 |
| 1.9 | TLS handshake test fails with OpenSSL 4.x | [#503] (REL-T9) | S | Wave 0 |

Notes:

- **1.1** After Wave 0 the gaps are `E5002`, `E5004`, `E5006`, `E5007`, `E5010`, `E5011`, `E5019`, `E5020`, `E5023` and `E5036` (table "Known parity gaps" in `docs/diagnostic-codes.md`, details in `docs/maintainer/catalog-remaining-work.md` section 1). Two gaps need a decision first, recorded in `docs/diagnostic-codes.md`:
  - May a user file declare `module std.*;`? This decides `E5010` and `E5011`.
  - May user code declare `intrinsic fn`? This decides `E5020`.

  For each gap, add the checker rule or make code generation handle the program, move the catalog row, and delete the table line.

  Done on branch `parity-t4-check-build-parity` (2026-11-16). Decisions (recorded in `docs/diagnostic-codes.md`, "Decisions behind the parity rules"): `std.*` module names are reserved for files under a std root (`E1314`); user code may declare `intrinsic fn` only for intrinsics the backend lowers, with the expected signature (`E1315`). The checker now evaluates consts and field defaults with the backend's evaluator (`src/const_eval.rs`: `E1316` cycles, `E1317` overflow, division by zero, shift range), rejects cyclic aliases (`E1318`) and non-serializable `std.json` type arguments (`E1319`); `-x` on `UInt` reports `E1222`. Found and fixed on the way: `type A = Option[A]` overflowed the checker's stack, a generic call fixed only by the expected type (`let r: Option[Int8] = keep(None)`) failed in codegen, and an intrinsic declaration with effects could never pass `E2009`. All ten former gaps are `internal` catalog rows; `E5037` is the only `build` row left.
- **1.2** `f[B, Int]` and `f_B[Int]` both mangle to `fn_f_B_Int`, so a valid program is rejected with `E1255` (catalog-remaining-work section 2). Make mangling injective and keep `E1255` as an `internal` backstop. Done on branch `corr-t11-injective-mangling` (2026-11-17): `src/mangle.rs` escapes `_` inside components (`__`), brackets and commas (`_L`, `_R`, `_C`), other characters (`_x<hex>_`), and joins type arguments with `_S`; the checker and code generation share it (instantiations, the cross-module symbol suffix as `#<symbol>`, dyn wrappers and vtables). `E1255` is an `internal` row.
- **1.3** Moved up from Phase 5 because overflow is a silent wrong result: `Int` max + 1 prints `-9223372036854775808` today. Done on branch `verify-t1-checked-arithmetic` (2026-11-17): integer `+`, `-`, `*`, unary `-` and `+=`/`-=`/`*=` trap with `integer_overflow{op:<op>,type:<T>}` on every width (`llvm.*.with.overflow`, `src/codegen/generator_arith.rs`); `wrapping_*`, `checked_*` and `saturating_*` methods choose another policy (`E1321` for misuse); literal-only arithmetic that always overflows is `E1320`, evaluated exactly on every width (`UInt128` up to 2^128-1); `src/codegen/overflow_facts.rs` drops checks that literals, local types, `requires` bounds and immutable `let` initializers prove safe. A negated literal (`-128i8`) is a constant, not a checked negation. `obj`/`lib` artifacts get a weak fallback `aic_rt_panic`, so a C harness links them without the runtime. Code that relied on wrapping (the O2 benchmark workload, the `e7` build-opt fixture) uses `wrapping_*`; `examples/core/opt_levels_demo.aic` reduces its state with `%` instead, because it is in the self-host parity manifest (`2ca35c6`). Rules: `docs/reference/integer-arithmetic.md`. The REST soak gate passes within budget with checked arithmetic (parse 21.9 ms, router 1449 ms, JSON 1856 ms, async churn 2750 ms, multi-worker 1305 ms; all below their regression limits).
- **1.4** Moved up from Phase 5: a pure function can call `extern "C" fn puts` inside `unsafe { }` and print.
  Done on branch `verify-t7-extern-effects` (2026-11-17): every `extern` declaration must carry `effects { ... }` (`E2010`; `effects { }` declares a pure C function), and callers inherit extern effects through the normal `E2001`/`E2005`/`E2009`/`E2002` rules. Example `examples/core/extern_effects.aic`; design in `docs/reference/effects.md`. `E2011` is unused.
- **1.5** Before Wave 0, 60 of 315 example files failed `liyana check` (some on purpose). 20 failed only with `E2009`, because they declare `effects` without `capabilities`. `scripts/ci/examples.sh` only checks fixed lists, so other files go stale unnoticed. Make every file pass, or list it as an expected failure with its code. `examples/core/std_name_shadowing.aic` also fails `liyana fmt --check`. Recount with:

  ```bash
  cargo build --release
  for f in $(find examples -name '*.aic' -not -path '*/pkg/*'); do
    AIC_STD_ROOT="$PWD/std" target/release/liyana check "$f" >/dev/null 2>&1 || echo "$f"
  done
  ```

  Done on branch `rel-t3-examples-gate` (2026-11-17): `make examples-check` runs `liyana check` on every `*.aic` file under `examples/` (`scripts/ci/examples-check-all.py`). A file must pass or be listed with the exact codes it reports in `scripts/ci/example-check-failures.txt` (diagnostic demonstrations, `liyana test` files, tool inputs, each with a reason); a listed file that passes, reports other codes or no longer exists fails the gate. 19 examples got the `capabilities` their `effects` need, `examples/io/binary_file_copy.aic` was rewritten for the `Bytes` API of `std.fs` (and now uses temp files), and `examples/core/std_name_shadowing.aic` is formatted. At landing: 339 files, 296 pass, 43 fail as expected; on `origin/main` after Wave 1: 343 files, 300 pass, 43 fail as expected.
- **1.6** Closed channels never free their runtime slot, so the 129th channel in a process gets a zero handle, and `std.pool` hits this after about 125 calls. Long-running services fail. The brief with evidence and acceptance criteria is `docs/maintainer/channel-slot-reclamation.md`.

  Done on branch `corr-t12-channel-slot-reclamation` (2026-11-17). A channel slot is released once the channel is closed, its buffer is empty and no `send`/`recv` waits on it; slot mutexes are created once and never destroyed, and allocation reuses free slots round-robin under a table lock. Handles are `generation * 128 + slot + 1` (first 128 unchanged, at most `2^30`), so an old copy of a handle behaves like a closed channel (`Closed`, close returns `Ok`) and never reaches the channel that reuses the slot. `close_receiver` now drops buffered payloads so its slot is released; `close_sender`/`close_channel` keep buffered values receivable. New `try_buffered_channel` reports exhaustion as `Err(Io)`; `std.pool` widened its handle encoding for the larger handles and `acquire` no longer sends a request with a zero reply handle. No diagnostic codes. Design and evidence: `docs/maintainer/channel-slot-reclamation.md`; example `examples/io/channel_slot_reuse.aic`.
- **1.7** `cargo test --test execution_tests` overflows the 2 MiB test-thread stack (`exec_string_ops_full_surface_and_edge_cases`), and `exec_pool_discarded_connection_is_replaced` fails under parallel load. Make the test binary set its own stack size and isolate the pool test, or document that only `make test-exec` is supported.

  Done on branch `rel-t8-exec-tests-outside-make` (2026-11-17). Cause of the overflow: an unoptimized `Checker::check_expr_with_expected` frame is about 64 KiB, so the 40-term `+` chain in that test needs 34 nested frames, more than 2 MiB. `src/driver.rs` now exports `COMPILER_THREAD_STACK_BYTES` (64 MiB) and `run_on_compiler_stack`; the CLI and the `run_frontend`/`emit_llvm_*` wrappers in `tests/execution_tests.rs` use it. Cause of the pool flake: the test gave `acquire` 30 one-millisecond waits, and a manager thread delayed by 30 ms on a loaded machine made the second acquire time out. A replacement connection that takes 50 ms to create reproduces it every time with the old timeout. The test now creates its replacement slowly on purpose and uses a 5000 ms timeout; `exec_pool_idle_connections_are_recycled_after_timeout` (failed 1 of 320 runs under load: it slept 20 ms instead of waiting for the reap) and `exec_runtime_pool_churn_sustained_cycles_are_leak_free` got the same treatment. It is not the #500 channel-slot bug. The idle test caps its `pool_stats` polls at 100 so a pool that never reaps fails instead of hanging (since 1.6 the polls no longer use up channel slots). `make test-exec` drops `RUST_MIN_STACK` and `--test-threads=1` (`EXEC_TEST_THREADS=N` still sets a thread count).
- **1.8** CORR-T9 follow-up: `gen_named_function_call_with_receiver` and `resolve_call_sig_for_types` look up `fn_sigs` and `generic_fn_instances` by bare name, so the last same-named signature wins. No failing program is known. Key the lookups by symbol.

  Done on branch `corr-t13-symbol-keyed-lookups` (2026-11-17). Two failing programs found, both now execution tests. (1) Two modules that each declare a `Meter` type with `Meter::read`/`Meter::bump` and call them inside the module passed `liyana check` but failed `liyana build` with `E5014`/`E5012`: method calls looked up `Meter::read` by bare name, got the other module's signature, and emitted a call to the first function's LLVM name. (2) A user module `codec` with generic `encode[T]` called as `codec.encode(p)` was lowered as the std.json builtin (a qualified call skipped the user-function check), then `resolve_call_sig_for_types` found both `encode` instances at `Point` (`E5014`); with only one instance it silently ran `json.encode`. Method calls, `Type::method` calls and the json builtins now pass the checker's symbol; `callee_symbol` keeps it only when it names a function declared under the called name, and signature, generic instance, `&mut self` flag and LLVM name come from that symbol. Bare-name lookups remain only where no symbol exists, each with a comment (`for` desugaring, invariant helpers, std intrinsics, trait-bound calls in generic bodies). No diagnostic codes. Docs: `docs/llvm-backend.md`, `docs/maintainer/ai-agent-implementation.md`.
- **1.9** Found in Wave 0: with Homebrew OpenSSL 4.1 the three `verify_server: true` connects in `exec_tls_local_server_handshake_and_certificate_paths` fail (the test prints 12, expects 42); CI uses OpenSSL 3.5 and passes. Fix the runtime or the test certificate, and document the supported OpenSSL versions.
  Done on branch `rel-t9-tls-openssl4`: OpenSSL 4.1 no longer matches the host name against the subject CN when a certificate has no DNS subjectAltName, and the test certificate was CN-only. The runtime now sets `X509_CHECK_FLAG_NEVER_CHECK_SUBJECT`, so host name checks use the SAN only on 3.x and 4.x alike; the test certificates carry `subjectAltName=DNS:localhost` (also the Postgres TLS fixture). New tests `exec_tls_hostname_verification_ignores_subject_cn_without_san` and `exec_tls_hostname_verification_matches_subject_alt_name`; all TLS execution tests pass against Homebrew OpenSSL 4.1.0 and 3.5.9. Supported versions are in `docs/std-api/tls.md`.

All items can run in parallel. 1.1, 1.3 and 1.4 all touch `src/typecheck.rs` and code generation, so rebase often.

Exit: the parity table is empty or each remaining row is documented as intended, overflow traps, `extern` calls carry effects, and `make examples-check` covers every example.

## Wave 2: Agent fix loop and first release

Goal: agents fix most errors in one iteration, and a tagged release exists.

| # | Item | Issue | Size | Needs |
|---|---|---|---|---|
| 2.1 | Did-you-mean suggestions | [#464] | S | – |
| 2.2 | Misleading parse errors | [#466] | S | – |
| 2.3 | `panic` and `diverge` effects | [#487] | M | – |
| 2.4 | Fixes for missing imports and non-exhaustive matches; `unreachable(msg)` | [#465] | S | 2.3 |
| 2.5 | Per-code `liyana explain` text | [#467] | S | – |
| 2.6 | Std essentials: CSPRNG, CLI arguments, assertions | [#498] | M | – |
| 2.7 | Docs match the implementation | [#475] | M | 2.1 to 2.6 |
| 2.8 | First tagged release | [#476] | M | Wave 1, 2.7, 2.9 to 2.34 |
| 2.9 | A function says what it changes | [#549] | M | 5.8, 5.9 |
| 2.10 | An ignored result is an error | [#550] | S | – |
| 2.11 | Contracts and tests that say nothing are reported | [#551] | S | – |
| 2.12 | The right answer for a wrong name or a foreign form | [#552] | S | [#535], [#544], [#545] |
| 2.13 | No web framework in the compiler | [#553] | S | – |
| 2.14 | HTTP and routing are packages | [#554] | L | 2.13, 2.17 |
| 2.15 | Pools and retry policies are packages | [#555] | M | 2.13, 2.17 |
| 2.16 | Configuration and logs are packages | [#556] | S | 2.13, 2.17 |
| 2.17 | Dependencies from a git repository | [#557] | L | – |
| 2.18 | Start a program without a shell | [#558] | M | – |
| 2.19 | The last library parts leave the core | [#559] | M | 2.14, 2.15, 2.17 |
| 2.20 | License, security contact, change log, support promise | [#560] | S | – |
| 2.21 | A user can verify a download | [#561] | M | – |
| 2.22 | Compile only the functions that a program can reach | [#562] | M | – |
| 2.23 | The way to a self-hosted compiler, and true documents about it | [#563] | S | – |
| 2.24 | Cost model, and reports that agree with the generated code | [#576] | M | – |
| 2.25 | The cost of a function with the functions that it calls | [#577] | L | 2.24 |
| 2.26 | Ownership report for agents, with a version | [#578] | M | 2.25 |
| 2.27 | `#[no_alloc]`, then `#[no_copy]` and `#[no_rc]` | [#579] | L | 2.25 |
| 2.28 | Compare the ownership of two versions. Part (a): `liyana diff --semantic` shows new takes and shares | [#580] | S + L | (a): –; rest: 2.26 |
| 2.29 | Count allocations, copies and references in special builds | [#581] | L | 2.24 |
| 2.30 | CI reports a program that got more expensive | [#582] | M | 2.28, 2.29 |
| 2.32 | Ownership evidence in `context`, `query` and hover, and weakened attributes | [#584] | M | 2.26 to 2.28 |
| 2.33 | Measure the remaining memory optimizations, decide MEM-T12 | [#585] | M | 2.29, 2.30 |
| 2.34 | Text that grows in a loop has a linear cost (first part of #571) | [#571] | S | – |
| 2.35 | One page that says how a person can contribute | [#597] | S | – |
| 2.36 | A green `main` that stays green | [#598] | M | – |
| 2.37 | A correct contributor guide, with the time and memory of each check | [#599] | S | 2.35 |
| 2.38 | Templates for bugs and pull requests, and a place for questions | [#600] | S | 2.35 |
| 2.39 | The state of the project at the top of the front page | [#601] | S | – |
| 2.40 | Measure programs against Rust, find the causes, plan the rest | no issue, [the plan](rust-speed-plan.md) | M | 2.30, 2.32, 2.33, 6.1, 6.2 |

Notes:

- **2.1** Cases seen on 2026-11-15 with no useful help: `Vec::new()` and `println(..)` (`E1218`), `n.to_string()` on an `Int` and `opt.unwrap()` (`E1228`, whose help says "define an inherent method"). A failed inference also cascades: one `Vec::new()` produced five errors.
- **2.2** After Wave 0, indexing, `as` and `+=` exist, and #450 lets statements that end in a block omit `;`. A missing `;` after an assignment already reports `E1062` on `lang-prod-roadmap`. Re-test the issue's cases first, then cover these mistakes seen on 2026-11-15: `println!(..)` and `format!(..)` (`E1030` at the `!`), `let o: Option<Int>` (`E1032`), `impl Show for Point` (`E1058`). Add the smaller findings in catalog-remaining-work section 7.
- **2.3** Moved up from Phase 5. `panic` currently needs `effects { io }`, so code that can fail cannot stay pure. `unwrap` and `expect` were left out on purpose until this lands (`docs/std-api/option-result.md`). Land the effects first. Termination checking for `total` functions needs `decreases` from [#490] and may move to a follow-up issue.
- **2.4** `unreachable(msg)` uses the `panic` effect from 2.3.
- **2.5** Generate the text from the rows of `docs/errors/catalog.md`. Also settle catalog-remaining-work sections 3 to 5:
  - self-host codes that reuse Rust codes with other meanings;
  - package rows without a covering test;
  - rows whose claims were never run.
- **2.7** Includes a doc test that compiles every `aic` code block, a grammar that is generated from or tested against the parser, and an accurate README status matrix. For example, `docs/reference/effects.md` still names the frozen self-host type checker as the implementation.
- **2.8** The text of a release is the section of its version in `CHANGELOG.md`, with the known limits. Before the release, each change is a file in [`changes/`](../../changes/README.md). `release_files.py` refuses a version without a date there. [Release Files And Systems](../release/matrix.md#make-a-release) has the steps. A release does not wait for Windows (decision of 2026-12-24).

- **2.9 to 2.12** Added on 2026-12-25 by a decision of the user. The reasons, the measurements and the examples are in [the proposal](agent-features-proposal.md). 2.9 and 2.10 make programs invalid that are valid today, so they come before the first release.
- **2.9** [Proposal 1](agent-features-proposal.md#1-a-function-says-what-it-changes). A function that changes a `Map` or `Set` of its caller takes a `RefMut`, or it takes the map and returns it. This includes a field of a parameter and `&self`. Done when:
  - a function that changes the map of its caller without a `RefMut` is an error, and the message names the parameter;
  - a contract clause that calls a function which changes something is `E2002`, as `docs/reference/contracts.md` promises;
  - `liyana context` and `liyana symbols` show the mode `changes`;
  - the functions of `std.map` and `std.set` have their marks, and all examples pass.
  - Open question, to settle before the code: how the type of a closure shows that the closure changes a captured map. The proposal recommends a control effect, like `panic`.
- **2.10** [Proposal 2](agent-features-proposal.md#2-no-value-is-lost-in-silence). `E6008` becomes an error with an automatic fix (`found = found.push(n);`). A `Result` that nobody uses is an error too, also from a call with effects. `let _ = ..` is the only way to ignore a value on purpose. An unused variable is a warning by default. Done, the issue is still open:
  - *Rule:* the type decides, not the effects. `E6009` is each ignored `Result`, also of a method, a function value, a `dyn` value, a variable, the last expression of a loop body or a branch, and an `async` call without `await`. A call that does nothing else stays `E6008`, and a value that must be ended stays `E2025`.
  - *Fix:* `liyana diag apply-fixes` writes `v = v.push(x);` for a variable that can change and for its fields, and `*out = ..` for a `RefMut`. For a parameter, a loop variable and a captured variable, the help says what to declare. `E6009` has no fix, because only the author knows whether the error matters.
  - *Unused variables:* `E6006` needs no flag in `liyana check`, `liyana diag`, the daemon and the editor. It says nothing about the parameters of a trait method, because the trait decides them.
  - *Limits:* an ignored `Option` of a call with effects is valid, and so is a `Task` whose `Result` nobody joins. A program with an error has no `E6006`.
  - Example `examples/core/unused_result.aic` (prints `6 numbers, 2 lines`); `unused_result_invalid.aic` shows both errors.
- **2.11** Part (a) of [proposal 3](agent-features-proposal.md#3-contracts-are-tried-without-a-test-and-weak-ones-show-it). A clause that is true for each result, a test without a check, a check of constants and a check of a value with itself are reported. Today such a clause gets the note "discharged at compile time". Part (b), the made-up values, comes after the release.
- **2.12** [Proposal 6](agent-features-proposal.md#6-a-wrong-name-or-a-foreign-form-gets-the-right-answer). The compiler looks into all of `std` before it compares letters. Each fix has a confidence, and `liyana diag apply-fixes` applies only certain ones: today it writes `insert(..)` for `assert(..)` and `n ==0= 1` for `n === 1`. Foreign forms stay errors, with the Liyana form as the hint.
- **2.13 to 2.16** Added on 2026-12-26 by a decision of the user: the language contains only language features. The rule is in `AGENTS.md`, and [the capability boundary](service-and-p2p-capability-boundary.md#the-rule) says what may be in `std`. They remove attributes, a command and modules, so they come before the first release. Where the packages live is to be decided before 2.14.
- **2.24 to 2.34** Added on 2026-12-26 by a decision of the user: the cost contracts and ownership reports of [#575] come before the first release. The text of the epic says that it adds no new condition for the release; this decision replaces that sentence. For all of them:
  - *Order:* 2.24, 2.28 (a) and 2.34 can start at once. After 2.24 come 2.25 and 2.29 in parallel, after 2.25 come 2.26 and 2.27, then the rest of 2.28, then 2.30 and 2.32 in parallel. 2.33 is the last one. The longest chain is 2.24, 2.25, 2.26, 2.28, 2.30, 2.33.
  - *With 2.22:* it changes which functions the compiler writes. 2.24 compares with the generated code after 2.22, so it merges after it.
  - *With Wave 6:* the speed test of 6.1 does not exist yet. 2.30 compares counted operations and uses `make memory-speed` for time. It takes over the speed test when 6.1 is done.
- **2.24** [ADR 0004](../adr/0004-cost-model.md) names the operations, their places and the three answers. `tests/cost_model_tests.rs` traces the generated code of eleven programs and compares the shares of all examples with it. The numbers of 3.9 (54 and 57, 111 and 81) are explained there, with the present ones.
- **2.25** `liyana::cost::analyze` (`src/cost.rs`) gives one of the three answers for each function and operation, with the calls that lead there. 2.26 and 2.27 use it and make no list of their own. It reads the generated code, so it adds 2.8 s for the self-host compiler and 0.02 s for a small program: run it only for a report or an attribute. Section 7 of ADR 0004 has the rules for function values, libraries and limits.
- **2.27** `#[no_alloc]` (`E1382`), `#[no_copy]` (`E1383`) and `#[no_rc]` (`E1384`) are there, as rows of one table in `src/cost/contracts.rs`. `E1385` says "not proven", `E1386` is for a wrong place. What a panic does is not counted. `liyana check` judges an executable, and a build of an object file, a library or `wasm32` judges again. The compiler runs the analysis of 2.25 only when the program has such an attribute.
- **2.31** Moved to 6.14 on 2026-12-26 by a decision of the user. In a survey of 1,667 functions of real programs, 8 got a bound above zero that is known at compile time. `#[no_alloc]` covers the bound 0, and `make memory-counts` shows a change of the bytes for a fixed input.
- **2.33** This item only measures and decides. An optimization that it recommends gets an issue of its own in Wave 6. [The decisions](ownership-optimizations.md): three small changes went in at once, callbacks that borrow and loops that take their items out in place are recommended, and the rest of MEM-T12 is not built.
- **2.35 to 2.39** Added on 2026-12-26 by a decision of the user, after a check of what stops a person from outside. [#602] to [#606] follow after the first release.
- **2.40** Added on 2026-12-26 by a request of the user: the goal is the speed of Rust. It starts when the other performance items are on `main`, because their effect belongs in the numbers.
  - *Result:* [How Liyana gets the speed of Rust](rust-speed-plan.md). 21 programs need 2.3 times the cycles of Rust on average, and 1.2 times with all trials. The largest cause is the C runtime. The user accepted its 14 steps on 2026-12-26. None is needed for the first release, only the promise in `std.fs` about writes to a file.
  - *Measure:* the pairs of `make program-speed`, and larger programs where the time goes to texts, maps, JSON, tasks and sockets. Time, instructions, the largest amount of memory, allocations, size of the program and time of the build. Both sides use the release profile and the same algorithm and data structures, on macOS and Linux, on a computer without other work.
  - *Explain:* for each program that is slower than Rust, the functions and instructions that cost the difference, found with a profiler and proven with an experiment. A guess is not a cause.
  - *Plan:* the causes in the order of their gain, each with the expected factor, the size of the work and the issue that covers it ([#566], [#568], [#571]) or a proposal for a new one. It says where a difference stays by design, such as checks for overflow and for the end of a list, and what it costs.
- **2.34** `t = t + x` copies the whole text at each step: 200,000 steps need 4.1 billion instructions and 400,000 steps 15.7 billion. When `t` has one owner and the old value is not read again, the text grows in place, as `vec.push` does. The rest of [#571] stays 6.8.
- **Decided on 2026-12-26.** [Prove at compile time that a program does not stop](compile-time-proofs-proposal.md): the user accepted the proposal. Missing `requires` clauses in `std` and the defects that the study found come before the first release. The rest is [Wave 7](#wave-7-programs-that-cannot-stop).

2.1, 2.2, 2.3, 2.5 and 2.6 can run in parallel. Then 2.4, then 2.7. 2.9 to 2.12 can run in parallel after the items they need. 2.8 is the last one.

### Wave 2 progress

| Item | Issue | State |
|---|---|---|
| 2.1 | [#464] | Closed (2026-12-04); `e8cb7af` on `origin/main`. |
| 2.2 | [#466] | Closed (2026-12-04); `f40dc32` on `origin/main`. |
| 2.3 | [#487] | Closed (2026-12-04); `494d81f` on `origin/main`; see the note below. |
| 2.4 | [#465] | Closed (2026-12-04); `2bcf191` on `origin/main`; see the note below. |
| 2.5 | [#467] | Closed (2026-12-04); see the note below. |
| 2.6 | [#498] | Closed (2026-12-04); `c61b66e` on `origin/main`; see the note below. |
| 2.7 | [#475] | Closed (2026-12-04); branch `claude/rel-t2-docs-1d49ba` (final commit `9131596`) merged into `origin/main`; see the note below. |
| 2.9 | [#549] | Closed (2026-12-26); `5989a261` on `origin/main`. |
| 2.10 | [#550] | Closed (2026-12-26); `43fef9b6`, `ffce219b` and `e0ae70da` on `origin/main`. |
| 2.11 | [#551] | Closed (2026-12-26); `ceac73a5` on `origin/main`. |
| 2.13 | [#553] | Closed (2026-12-26); `7304c874` on `origin/main`. |

- **2.3** `panic` and `diverge` are effects without a capability: `std.io.panic` needs `effects { panic }` instead of `io`, and a `loop`/`while true` that nothing leaves needs `effects { diverge }`. `total fn` (contextual keyword, `E1371` where it cannot apply) must return for every input: no `panic`/`diverge` callee (`E2012`), only `total` callees and constructors (`E2013`), only `for i in a..b` loops and no recursion (`E2014`, recursion needs `decreases` from [#490]), and no operation that can trap (`E2015`: unproven overflow or division, indexing, run-time contract checks). Closure-free `Option`/`Result` methods are `total`. `unwrap`/`expect` are not added: they need caller-location panics, a follow-up. Docs: `docs/reference/effects.md`; example `examples/core/total_functions.aic`.

- **2.4** `liyana diag apply-fixes` now fixes missing imports (`E1300`, `E1301`, `E1304`, `E1313`, unambiguous `E2102`) and non-exhaustive matches (`E1246`-`E1249`, `E1290`) in one run: the match fix inserts one `<witness> => unreachable("unhandled pattern: ..")` arm per missing pattern and declares `panic` on the function and every caller, merged with the other effect fixes for those functions. No fix inside a `total fn`. `unreachable(msg)` is a builtin (`!`, `effects { panic }`, no import). The response adds `applied_count`, `skipped_count` and `skipped[]` (`no-fix`, `unsafe-fix`, `conflict`); `ok` is false on a conflict or when errors remain and nothing applied. No new diagnostic codes. Example `examples/core/unreachable_arms.aic`, fix input `examples/agent/fixable_match_and_imports.aic`.

- **2.5** `liyana explain` prints per-code text built from `docs/errors/catalog.md`, which is compiled into the binary (`src/diagnostic_catalog.rs`): cause, wrong and right example (or how the code is produced), self-host meaning, and a fix strategy (the edit between the examples, `liyana diag apply-fixes` where it applies, how to confirm). Catalog-remaining-work sections 3 to 6 are settled: self-host meanings of `E5001`-`E5004`/`E5010`-`E5013` are documented as aliases (no renumbering, the self-host compiler is frozen); every `package` row cites a test in `tests/e7_cli_tests.rs`; the self-host claims were run with a built `aic_selfhost` and `source_diagnostics_check`. `liyana lock` reports `E2125` as a diagnostic (exit 1). No new diagnostic codes.

- **2.6** `std.rand` has `secure_bytes`, `secure_int` and `secure_range` from the operating system's generator (`RandError` on failure, no PRNG fallback, not affected by test seeds); `crypto.random_bytes` now reads the same source instead of falling back to the seeded PRNG. New `std.args` (typed `Bool`/`Int`/`String` flags, positionals, `rest`, generated help, structured `ArgsError`) and `std.testing` (`assert`, `assert_eq`, `assert_ne`, `_msg` forms, `fail`, with a structured failure report that `liyana test --json` copies into an `assertion` object). Five compiler bugs found on the way are fixed: trait-bound methods in files with a `module` line (`E1228`), `Char` method receivers in codegen, `Ok(())` payloads, resources moved into returned structs being closed, and wrong panic locations inside std. Not fixed in 2.6: codegen did not share one branch's type with the other branches (`E5016`/`E5007` on code `liyana check` accepts); fixed afterwards by passing the checker's `if`/`match` type to codegen, see "`if` / `match` Branch Types for Codegen" in `docs/maintainer/ai-agent-implementation.md`. No new diagnostic codes.

- **2.7** `tests/doc_code_blocks_tests.rs` compiles every `aic` code block in the repository's Markdown (`aic fragment` skips a block on purpose, `aic error=E1234` expects a failure), and `tests/grammar_conformance_tests.rs` checks `docs/grammar.ebnf` (now `mvp-grammar-v8`) against the parser; both run in `make docs-check`. All 11 pages under `docs/reference/` were audited against the compiler, `memory.md` states what is freed today (heap data is not freed until MEM-T2, #470), the README has a status matrix linked to this roadmap, and `AICore_Analysis.md` / `REST_Microservice_Issues.md` moved to `docs/archive/`. A check/build gap found while merging (a `match` arm whose body is a block ending in a context-free constructor failed codegen with `E5016`) is fixed afterwards: block tails now take the arm's expected type (`docs/maintainer/ai-agent-implementation.md`, "`if` / `match` Branch Types for Codegen").

## Wave 2b: REL-T2 audit findings

Goal: fix what the REL-T2 ([#475]) documentation audit found on 2026-12-04: checks that are silently skipped, programs that pass `liyana check` and fail `liyana build`, and valid code that is rejected. Some of these break the Wave 1 exit criteria. They come after Wave 2, so they do not block 2.8; the release notes list the ones still open.

| # | Item | Issue | Size | Needs |
|---|---|---|---|---|
| 2b.1 | Repeated `requires` / `ensures` clauses are not dropped | [#504] (CORR-T14) | S | – |
| 2b.2 | `pub(crate)` stops at the package boundary | [#505] (CORR-T15) | S-M | – |
| 2b.3 | Match-arm and `if let` bindings inside closures (`E5031`) | [#506] (PARITY-T5) | S | – |
| 2b.4 | f-string in an unannotated `let` without `std.string` | [#507] (PARITY-T6) | S | – |
| 2b.5 | Integer width inside generic arguments | [#508] (PARITY-T7) | S-M | – |
| 2b.6 | Untyped literal passed to `buf_write_u8` (`E5011`) | [#509] (PARITY-T8) | S | – |
| 2b.7 | `()` as a local, parameter, field or tuple element | [#510] (PARITY-T9) | S-M | – |
| 2b.8 | Type arguments on numeric primitives | [#511] (PARITY-T10) | S | – |
| 2b.9 | `?` with an error type that only widens | [#512] (PARITY-T11) | S | – |
| 2b.10 | `let` typed only by a later use | [#513] (PARITY-T12) | M | – |
| 2b.11 | Bounded method calls with any type parameter name | [#514] (TRAIT-T10) | S | – |
| 2b.12 | Bounds on struct and enum parameters | [#515] (TRAIT-T11) | S-M | – |
| 2b.13 | Integer literals above `Int64::MAX` | [#516] (SYNTAX-T17) | S-M | – |
| 2b.14 | Imports that share a last segment | [#517] (SYNTAX-T18) | S | – |
| 2b.15 | `Char` and `UInt8` range iteration | [#518] (SYNTAX-T19) | S-M | – |
| 2b.16 | `_` discard in `let` and `for` | [#519] (SYNTAX-T20) | S | – |
| 2b.17 | Four parser gaps | [#520] (SYNTAX-T21) | S | – |
| 2b.18 | Relative entry paths keep the project root | [#521] (REL-T10) | S | – |

Notes:

- Start with 2b.1 and 2b.2: both accept a program and then ignore a rule it states.
- **2b.16** The cleanup time of a discarded value must agree with 3.2.
- **2b.18** The default `liyana check` (`src/main.aic`) is affected.
- [#421] (CORR) and [#423] (SYNTAX) are closed epics. Their new children are tracked here.
- No item has a diagnostic code block. Follow the rule in [Diagnostic code blocks](#diagnostic-code-blocks).

All items can run in parallel.

### Wave 2b progress

| Item | Issue | State |
|---|---|---|
| 2b.1 | [#504] | Done, issue closed on 2026-12-25; `700fc44`; see the note below. |
| 2b.2 | [#505] | Done, issue closed on 2026-12-25; `aad6e1b`; see the note below. |
| 2b.3 | [#506] | Done, issue closed on 2026-12-25; `9fded4c`; see the note below. |
| 2b.4 | [#507] | Done, issue closed on 2026-12-25; `30b6546`; see the note below. |
| 2b.5 | [#508] | Done, issue closed on 2026-12-25; `6f8510a`; see the note below. |
| 2b.6 | [#509] | Done, issue closed on 2026-12-25; `3083264`; see the note below. |
| 2b.7 | [#510] | Done, issue closed on 2026-12-25; `90d32e0`; see the note below. |
| 2b.8 | [#511] | Done, issue closed on 2026-12-25; `ffb9616`; see the note below. |
| 2b.9 | [#512] | Done, issue closed on 2026-12-25; `be03b6c`; see the note below. |
| 2b.10 | [#513] | Done, issue closed on 2026-12-25; `5570c1b`; see the note below. |
| 2b.11 | [#514] | Done, issue closed on 2026-12-25; `caa218d`; see the note below. |
| 2b.12 | [#515] | Done, issue closed on 2026-12-25; `296691d`; see the note below. |
| 2b.13 | [#516] | Done, issue closed on 2026-12-25; `5cb649d`; see the note below. |
| 2b.14 | [#517] | Done, issue closed on 2026-12-25; `f233fad`; see the note below. |
| 2b.15 | [#518] | Done, issue closed on 2026-12-25; `7770325`; see the note below. |
| 2b.16 | [#519] | Done, issue closed on 2026-12-25; `3c20e18`; see the note below. |
| 2b.17 | [#520] | Done, issue closed on 2026-12-25; `676af82`; see the note below. |
| 2b.18 | [#521] | Done, issue closed on 2026-12-25; `2ca414e`; see the note below. |

- **2b.1** Repeated `requires` / `ensures` clauses mean "and" (conjunction, not a diagnostic). The parser folds them into one `&&` chain in source order and records the clause count on `ast::Function` / `ir::Function`, so every pass sees all clauses. The formatter prints the clauses as written, `E1200`/`E1201` and `E4001`-`E4005` are reported per clause, and each clause the verifier cannot discharge becomes its own runtime assert, so the first false clause panics at its own location. `liyana symbols` and `liyana testgen` quote the clauses joined with `&&`. Free functions and impl methods are covered. No new diagnostic codes. Examples `examples/core/repeated_contract_clauses.aic` and `examples/core/repeated_contract_clause_violation.aic` (run-fail).

- **2b.2** `pub(crate)` items are visible only inside the declaring package. The package loader records the package of every loaded non-std module (the deepest package root that contains its file); a project without `aic.toml` is one package, and std is exempt. Using a `pub(crate)` function, impl method, struct, enum (type, variant or pattern), trait (bound, `impl`, `dyn` or method call) or field from another package is `E2102`, naming both packages. No new diagnostic codes. Example `examples/core/pub_crate_boundary/` (`app` runs, `app_invalid` fails with `E2102`). Private traits and private impl methods are still not checked across modules (not in #505's scope).

- **2b.3** Names bound by a pattern inside a closure (`match` arms, `if let`, `while let`, `let ... else`; nested, tuple, struct, or- and `@` patterns) are locals of the closure: codegen's capture walker adds them to its scope for the arm's guard and body, so they are no longer captured (`E5031`), and a binding named like an outer local no longer captures that local. The same walker took the root of a module-qualified call (`map.get(m, k)`) inside a closure for a capture (also `E5031`); it is now captured only when it is a local. The inline `match` + `lock` in a `spawn_named` closure builds and runs, and the `E5031` workaround note is gone from `docs/io-concurrency-runtime.md`. No new diagnostic codes. Example `examples/core/closure_pattern_bindings.aic`. Found while testing, not fixed: a `Mutex[Map[String, Int]]` loses its map after `guard_set` + `unlock_guard` (after a later `lock`, `map.get` finds no entry, even in one thread without closures; `Mutex[Int]` keeps its value).

- **2b.4** f-strings build whatever the file imports. Template lowering now produces `$template_format(template, args...)`, which code generation formats with `aic_rt_string_format` from an entry-block array of strings, with no `std.string` or `std.vec` declaration. Before, without `std.string`, an unannotated `let` lost its binding (`E5001`, plus `E5012` with only `import std.vec;`), and the tail and annotated `let` forms built but returned an empty string. A `let` whose initializer fails in code generation without a diagnostic now reports the new internal backstop `E5038` at the `let`. Example `examples/core/fstring_without_imports.aic` (no imports, exit code 42, also built as `obj`). Found while testing, not fixed: literal `{N}` text in an f-string (`f"{{0}}-{a}"`) is replaced by an argument; `let` slots inside loops are allocated per iteration (two `int_to_string` lets in a 1,000,000-iteration loop overflow the stack); an annotated `let` with a diverging initializer (`let y: Int = return 3;`) fails to build with `E5007`.

- **2b.5** Type arguments are invariant in their integer width: lossless widening converts values, not the `T` of `Vec[T]`. A `Vec[UInt8]` where `Vec[Int]` is expected is now rejected by `liyana check` at every position (`let` `E1204`, argument `E1214`, return `E1202`, field `E1226`, assignment `E1269`, closure result `E1281`; also nested arguments, tuples, `Fn` types, user generic types, and `Vec[Int64]` for `Vec[Int]`), with a help line naming both integer types. Before, these built with `E5014`, `E5007`, `E5004` or `E5035`. Generic inference keeps the first binding of a type parameter and widens only a later value (`pick(n, small)`, `vec.push(ints, small)`), which used to become a hole and fail with `E5012`. A value still widens where its type is fixed: `Some`, `Ok`, `Err` and user enum payloads under an expected type, and struct field values (code generation now converts them; `P { a: small }` failed with `E5004` before). No new diagnostic codes. Examples `examples/core/integer_width_type_arguments.aic` (runs, prints 42) and `examples/core/integer_width_type_arguments_invalid.aic`. Found while testing, not fixed: a concrete type argument where a `dyn Trait` one is expected (`Vec[Sq]` for `Vec[dyn Shape]`, `Option[Sq]` for `Option[dyn Shape]`) passes `liyana check` and fails `liyana build` with `E5014`.

- **2b.6** An argument of a std call that code generation lowers directly to a runtime builtin is lowered like a user call's argument: its parameter's numeric type is the expected type, and a narrower integer widens into it. Before, `buffer.buf_write_u8(buf, 1)` passed `liyana check` and failed `liyana build` with `E5011`, as did `-2`, `1 + 2` and `(1)` for every fixed-width buffer writer and `buf_patch_*` value, and a `UInt8` or `UInt16` value passed to `print_int`, `string.repeat`, `vec.get` (a generic std function's fixed `Int` parameter) or `buffer.new_buffer`. The checker is unchanged: an out-of-range literal is still `E1204` and an `Int` value for a fixed-width parameter `E1214`. The other std functions with a fixed-width parameter (`bytes.find_byte`, `http.status_reason`, the `http_server` response helpers, `env.exit`, the `net` keepalive `_u32` setters) run as std code and already built. The suffix advice in `docs/io-cookbook.md` is gone. No new diagnostic codes. Example `examples/data/buffer_untyped_literals.aic` (prints 42).

- **2b.7** `()` is an ordinary value in every position: a `let` binding, a function, method, closure or extern C parameter, a struct field, a tuple element, a `break` value and a type argument (user generic functions, structs and enums, `Vec[()]`, `Option[()]` combinators, `Deque[()]`). Code generation stores a `()` slot as an `i8` that always holds 0 (as an enum's `()` payload already was) and keeps `void` only for function results; before, `alloca void`, `void %arg0` and `{ void }` passed `liyana check` and failed in clang. A trait implemented for `()` can now be used as a `dyn` object (codegen rejected it with `E5014`), and a `()` parameter of an extern C function is not passed to C. The check/build parity gate now also fails when a generated module uses `void` as a value type. The checker is unchanged (`() == ()` is `E1291`, `Map[K, ()]` is `E1292`). No new diagnostic codes. Example `examples/core/unit_values.aic` (prints 42). Found while testing, not fixed: `concurrent.join(task)` passes `liyana check` and fails `liyana build` with `E5010` (`join expects two arguments`) for any `Task[T]`, because the bare name `join` reaches the `std.path` / `std.string` `join` lowering.

- **2b.8** A type that takes no type arguments cannot be given any. `Int[Bool]`, `Float64[Bool]`, `String[Int]`, `Char[Int]` and every other primitive with type arguments is now `E1250` (`generic arity mismatch for 'Int': expected 0, found 1`, help ``'Int' takes no type arguments; write `Int` ``) wherever a type is written: parameters, returns, struct fields, enum payloads, `let` annotations, aliases, consts, closure signatures, trait and impl method signatures, extern parameters, `as` targets (newly checked), explicit call type arguments, and nested in tuples, `Fn` types and other type arguments. A generic parameter (`T[Int]`, `Self[Int]` in a trait signature) is `E1250` too; non-generic structs and enums already were. Before, the checker had no expected count for these, so `liyana check` passed and `liyana build` failed with `E5019` and `E5012`, or built when the type was never lowered (an unused field, alias or const). No new diagnostic codes. Examples `examples/core/non_generic_type_arguments_invalid.aic` (`E1250` only) and `examples/core/type_argument_arity.aic` (prints 42).

- **2b.9** `?` returns the error value unchanged, so the operand's error type must be the enclosing function's error type exactly. A `Result[Int, Int8]` operand in a function returning `Result[Int, Int]` is now `E1262` in `liyana check` (before, it passed and `liyana build` failed with `E5022` and two `E5001`s); so are `Int64` for `Int`, any narrowing, a concrete error for a `dyn Trait` error, and the same differences inside type arguments, generic functions, generic struct methods and closures. Aliases, holes and `dyn` module qualification still match. For two integer error types the help line shows the conversion (``.map_err(|e: Int8| -> Int { e as Int })?``); a `match` that returns `Err(e)` also works, because the payload widens into the function's fixed error type. General error conversion stays with [#485]. Checker only; no new diagnostic codes. Examples `examples/core/try_error_types.aic` (prints 42) and `examples/core/try_error_type_widening_invalid.aic` (`E1262` only). Found while testing, not fixed: code generation lowers `Float` and `Float64` to different types while the checker treats them as one, so `?` on a `Result[_, Float64]` in a function returning `Result[_, Float]` still fails `liyana build` with `E5022` (and `return r` with `E5007`); `?` on a constructor whose error type is unknown (`let v = Ok(4)?;`) fails `liyana build` with `E5022` unless the function's error type is `Int`; a constructor with an unknown type argument passed to a closure (`f(Ok(6))` for `f: Fn(Result[Int, UInt8]) -> Int`) fails `liyana build` with `E5014`.

- **2b.10** An unannotated `let` whose initializer type is incomplete (`vec.new_vec()`, `map.new_map()`, `None`, `Ok(1)`, a call of `fn mk[T]() -> Option[T]`) takes its type from a later use, and `liyana build` now agrees: the checker checks the initializer again with the type the use fixed, as if it were the annotation (recording the generic instances it needs), and the driver writes that type into the binding in every function. Before, `let v = vec.new_vec(); let w = vec.push(v, 42);` passed `liyana check` and failed `liyana build` with `E5012` (`aic_vec_new_intrinsic`) and `E5001`; the same held for `Map`, `Option`, `Result` and user generic functions and types. A use can follow other uses, be a later `let` that hides the binding, or sit in an `if`, `while`, `loop`, `for` or `{ }` body inside the binding's block (`let mut v = vec.new_vec(); for i in 0..3 { v = vec.push(v, i); }` builds); uses in a closure body or a `match` arm do not count. A chain (`let a = None; let b = a; take(b)`) is typed together. A binding no use fixes is still `E1204`, which now also covers a binding hidden by a new `let` of the same name before any use (it passed `liyana check` and failed `liyana build` with `E5012`). An initializer that is wrong on its own keeps its error: `let inc = |x| -> Int { x + 1 };` stays `E1280` and `let t = Leaf;` (unit variant of a user generic enum) stays `E1212`, whatever the later use. No new diagnostic codes. Examples `examples/core/let_typed_by_later_use.aic` (prints 42) and `examples/core/let_typed_by_later_use_invalid.aic` (`E1204` only). Not changed: a type parameter of the enclosing function never fixes such a binding (`let v = vec.new_vec(); vec.push(v, x)` with `x: T` is `E1204`; annotate it `Vec[T]`), and a generic call whose result is discarded and whose type parameter nothing fixes (`mk();`) still passes `liyana check` and fails `liyana build` with `E5012`.

- **2b.11** A method of a bound trait works on a bounded value whatever the type parameter is called. In the method's signature, the trait's own type parameter and `Self` stand for the bounded parameter, so `fn s[X: Show](y: X) -> Int { y.show() }` passes `liyana check` and builds (before, `E1214`: `receiver for 'Show::show' expected 'T', found 'X'`). This covers several parameters bounded by one trait (`fn two[A: Show, B: Show]`, which stay different types), several bounds on one parameter, `where` clauses, bounded parameters of `impl` methods (also on generic structs), and the trait's parameter in method parameters and results (`other: T`, `-> T`, `-> Option[T]`). A method on no bound of the parameter is still `E1228`. A trait with two or more parameters used as a bound is still `E1259`, now without the follow-on `E1214`/`E1202`. Checker only; no new diagnostic codes. Example `examples/core/bound_trait_methods.aic` (prints 42). Found while testing, not fixed: passing a bounded type parameter on to another bounded generic function (`fn outer[T: Show](y: T) -> Int { inner(y) }` with `fn inner[T: Show]`) is `E1258` for any parameter name, because the bound check looks only at `impl` blocks; documented in `docs/reference/generics.md`.

- **2b.12** Bounds on struct and enum parameters are checked. An unknown bound trait or one whose arity is not 1 is `E1259` at the declaration (also on type alias parameters), and every type argument that does not satisfy a bound is `E1258` (`type 'Bool' does not satisfy trait bound 'T: Show' of struct 'Holder'`): in written types (signatures, struct fields, enum payloads, aliases, `let` and closure annotations, `impl` headers, nested type arguments) and in the arguments that struct literals, tuple-struct constructors and enum constructors infer. An argument the expected type already fixed is reported once, where that type is written. A type parameter in scope now satisfies a bound when its own inline or `where` bounds include the trait, so the 2b.11 gap is fixed (`fn outer[T: Show](y: T) -> Int { inner(y) }` builds) and `fn wrap[U: Show](x: U) -> Holder[U]` checks; bounds are not implied (`fn wrap[U]` is `E1258`, help ``add the bound to 'U' (`U: Show`)``). Checker only; no new diagnostic codes. Examples `examples/core/bounded_type_parameters.aic` (prints 42) and `examples/core/bounded_type_parameters_invalid.aic` (`E1258` only).

- **2b.13** Integer literals hold their exact value from the lexer on, so a literal can be any value of its type: `UInt64`, `USize` and `UInt` up to `18446744073709551615` (suffixed or not, also hex), `Int` and `Int64` down to `-9223372036854775808`, and the unsuffixed `Int128`/`UInt128` extremes. Before, the lexer reported `E0004` for every value above `i64::MAX` without an `i128`/`u128` suffix. The token and `ExprKind::Int` hold a `u128` magnitude; literal patterns and range bounds hold `ast::IntPatternValue` (sign and magnitude). A literal outside its type is `E1204` (`E1234` for patterns), now also for an unsuffixed literal with no expected type (`let x = 9223372036854775808;` is an `Int`); `E0004` is left for values above `UInt128`'s maximum and for integer attribute arguments outside `Int`, and its catalog row has a new trigger. Check, build, `const` evaluation (`-literal` is a constant down to `Int128`'s minimum), `liyana fmt` and IR JSON (numbers when they fit `i64`/`u64`, decimal strings otherwise) use the exact value; the contract verifier reasons in `i64`, so a clause with a wider literal keeps its run-time check. No new diagnostic codes. Examples `examples/core/integer_literal_limits.aic` (prints the limits) and `examples/core/integer_literal_limits_invalid.aic` (`E1204` only). Found while testing, not fixed: `buffer.buf_write_u64_le`/`_be` and `buf_patch_u64_*` return an error for every `UInt64` value above `Int64::MAX`, literal or computed (the runtime takes `int64_t` and rejects negatives); a `UInt128` `const` above `Int128`'s maximum is still `E1317` (the const evaluator is `i128`; a `let` takes it).

- **2b.14** Two imports whose paths end in the same segment (`import a.util; import b.util;`, or a user `app.vec` next to `std.vec`) are no longer an error. Before, the resolver reported `E2104` at the program for every shared alias, even when every call used the full path or nothing was used. Full-path calls (`a.util.one()`, `b.util.same()`) check, build and reach their own module, also from a module other than the entry module and when both modules declare a function of the same name; a one-segment qualifier that is itself an imported module's path (`import util;` next to `import a.util;`) names that module. The short alias is `E2104` where it is used (`util.one()`, or `util.one` as a value), in the module that uses it: ``ambiguous module alias 'util': imports 'a.util' and 'b.util' both end in 'util'``, with a help that names the one module declaring the function and a fix that writes its full path (otherwise the help lists the full paths). Checker only; no new diagnostic codes. Example `examples/core/shared_import_tails/` (prints 42; `main_invalid.aic` is `E2104` only). Found while testing, not fixed: module-qualified function values (`let f = a.util.one;`, also through a single import's alias) are `E1208`; `liyana check --warn-unused` reports imports of package projects as unused even when a qualified call uses them.

- **2b.15** `for` counts through `Char` ranges and every integer range, in the loop head and as a `Range` value. The loop head steps the hidden counter with the builtin `$for_range_step` instead of `cur + 1`, so `for c in 'a'..='z'` no longer fails with `E1230` (`Char + Int`); a `Char` counter skips the surrogate gap (U+D800 to U+DFFF). A `Range` of any integer type other than `Int`, or of `Char`, is stepped by the compiler (std's `Iterator` impl covers `Range[Int]` only, and a second impl for `Range[Char]` would collide on `Range::next`), so a `Range[Char]` or `Range[UInt8]` value that is stored, passed, returned or borrowed (`for c in &r`, now also for `Range[Int]`) iterates; before, it was `E1214` on `Range::next` plus `E1269` on the hidden `aic_for_iter_0`. `..` and `..=`, empty ranges and the type's maximum (`0u8..=255u8` runs 256 times, `'\u{10FFFF}'`) behave as for `Range[Int]`. Bounds that cannot be counted are `E1311` in the loop head (`for x in 0.5..2.5`) and `E1228` for a `Range` value (`Range[Float64]`, a generic `Range[T]`). An iterator whose `next` returns a state of another type reports `E1269` with both types instead of the hidden binding, and a `for` over a source that already failed no longer adds `E1228`/`E1245`/`E1251` cascades. Cleanup is unchanged (no drop timing involved, see 2b.16). No new diagnostic codes. Examples `examples/core/char_and_byte_ranges.aic` (prints 42 last) and `examples/core/char_and_byte_ranges_invalid.aic` (`E1311`, `E1228`). Found while testing, not fixed: an unsuffixed literal bound does not take an expected element type (`let r: Range[UInt8] = 0..3;` is `E1204`, like `let v: Vec[UInt8] = [1, 2];`), and `for b in 0..n` with `n: UInt8` is `E1232` (the counter is an `Int`; write `0u8..n`).

- **2b.16** `let _ = expr;`, `let _: T = expr;` and `for _ in items` are accepted, for every `for` source (range heads, `Range` values, `Vec`, user iterators). Before, `let _` was `E1031`, and `for _` was `E1031` plus a cascading `E1003`. `_` binds no name: reading it is `E1041`, repeated discards do not clash, and it is never reported as unused. `let mut _` is `E1031` with a fix that removes `mut`; a value whose type cannot be inferred (`let _ = None;`) is `E1204`. Cleanup of a discarded value with a `Drop` impl, a resource handle or a future follows rule 3 of ADR 0001: a value no local owns is cleaned up at the end of the statement. `let _` never moves a local, so a value that may still belong to a local the expression names (`let _ = x;`, `let _ = p.x;`, `let _ = map.insert(m, k, v);`) stays with that local and is cleaned up at its scope exit; branches of `if`, `match` and `loop` decide separately. `for _` cleans up each item before the body runs, so `break`, `continue` and `return` change nothing, unless the iterator state may still hold the item (the elements of a `Vec`). For 3.2: no move analysis was added, and `let _ = x;` needs no change when moves are tracked, because it binds and moves nothing. No new diagnostic codes. Examples `examples/core/discard_bindings.aic` (prints `close 1` last) and `examples/core/discard_bindings_invalid.aic` (`E1031`, `E1041`). Not covered (documented in `docs/reference/memory.md`): the result of an expression statement `f();`, the `_` parts of a destructuring `let`, the items of `for x in items` and values inside containers are still not cleaned up ([#470], [#471]), and the result of calling a closure or `dyn` local is left alone because it may be a captured value. Found while testing, not fixed: `let k = { let z = f(); z };` drops the value twice; an `async fn` drops its locals twice, and a local or parameter it passes on loses its value (`map.insert(m, k, v);` then `map.size(m)` gives 0).

- **2b.17** The four parser gaps are closed. (1) A missing comma after a method receiver (`self`, `&self`, `&mut self`, `self: T`; methods and trait signatures) is one `E1024` with a fix that inserts the comma, also through `liyana diag apply-fixes`; before, it parsed silently. Two parameters without a comma (`a: Int b: Int`) report the same error and fix. (2) `struct S(pub (Int, Int));` parses; `pub(crate) T` is unchanged and `pub(crat) T` is still `E1090`. (3) An assignment index may contain braces (`v[{ 0 }] = 2;`, `v[if a { 0 } else { 1 }] += 1;`, nested paths); it is evaluated once, before the right-hand side. (4) `name {}` in an `if` or `while` condition, a `match` scrutinee or a contract is the name and the block that follows, as it already was in `for`, `if let` and `while let`. Struct literals and block expressions are allowed again inside blocks, brackets, `match` arms and struct fields of a head. Programs that parsed before and are errors now: an empty struct literal without parentheses in such a head (`if F {}.on { .. }`, `match F {} { .. }`); write `(F {})`. No program was found that still checks and means something else, and nothing in `std/`, `examples/`, `tests/` or `compiler/` used the old form. `liyana fmt` prints struct literals, blocks and closures of a head in parentheses, so its output parses back. Rules L1 and L3 are gone from `docs/grammar.ebnf`, and the others are renumbered L1 to L4. No new diagnostic codes. Examples `examples/core/heads_indexes_and_pub_fields.aic` (prints 42) and `examples/core/receiver_missing_comma_invalid.aic` (`E1024`). Found while testing, not fixed: an index inside an f-string (`f"{v[0]}"`) passes `liyana check` and fails `liyana build` with `E5012` (`unknown function '$index' in codegen`).

- **2b.18** Every way to write an entry path finds the same project: `liyana check`, `src/main.aic`, `./src/main.aic`, `.`, an absolute path, `main.aic` inside `src/`, `../src/main.aic`, and a project path from its parent directory. Before, the search for `aic.toml` walked the path as written: the default `liyana check` found the root as an empty path that cannot be opened (`E2100` for imports by declared module name, a false `E2106` lockfile drift, no workspace lockfile), and `main.aic` inside `src/` found no project. The loader, driver, CLI, daemon, language server, symbol index, `[metrics]` limits and both test runners each had a copy of that search and now share `src/project_root.rs`. The search uses the path as written first (`..` as the file system does), and the real path, with symlinks resolved, only when that finds no `aic.toml`; so a symlinked source directory belongs to the project that contains the link. Diagnostics and generated files keep the path form they had for each invocation, with one exception: `E2108` without a lockfile printed an empty file name for `src/main.aic` and prints `.`. Also changed: `liyana doc main.aic` no longer fails on the empty parent directory; `liyana lock`, `liyana pkg` and `--project` in a subdirectory use the project around it, as an absolute path already did; `liyana lock` keeps a directory with `aic.workspace.toml` as its root inside another project. No new diagnostic codes. Example `examples/core/relative_entry_paths/` (prints 42), which `scripts/ci/examples.sh` checks and runs from the project directory, `src/` and `lib/`. Found while testing, not fixed: `liyana test <file>` fails with `internal error: Not a directory (os error 20)`; `liyana check --warn-unused` on a project directory reports no unused code when the manifest names another `main` than `src/main.aic`.

## Wave 3: Memory

Design: [ADR 0002](../adr/0002-ownership-memory-model.md) (accepted 2026-12-23: one owner for each value, inferred borrowing, counted shares for ordinary data). It builds on 3.1 and 3.2, which follow ADR 0001 (hybrid reference counting with copy-on-write, last-use transfer, and single-owner resource handles).

| # | Item | Issue | Size | Needs |
|---|---|---|---|---|
| 3.1 | Free String, Vec, closure, struct and enum memory; leak gate | [#470] | L | Wave 0 |
| 3.2 | Moves, last-use transfer, moves of resource handles | [#471] | L | Wave 0 |
| 3.6 | Ownership summaries for all data, share report | MEM-T7, needs issue | M | 3.2 |
| 3.7 | Types with `Drop` have one owner | MEM-T8, needs issue | M | 3.6 |
| 3.8 | Borrowed parameters in generated code | MEM-T9, needs issue | L | 3.6, 3.7 |
| 3.9 | Borrowing locals, patterns, loops and closures | MEM-T10, needs issue | L | 3.8 |
| 3.3 | `Box[T]` and recursive types | [#473] | L | 3.8 |
| 3.4 | Dereference, `RefMut` write-through, flow-sensitive borrows | [#472] | L | 3.8 |
| 3.5 | Panic recovery boundary and drop on panic | [#474] | M | 3.7, 3.9 |
| 3.10 | Show parameter modes, `#[no_share]`, guide for agents | MEM-T11, needs issue | M | 3.6 |
| 3.11 | Optional: reuse of blocks, borrowed parameters of `Fn` values | MEM-T12, [decided](ownership-optimizations.md#mem-t12) with [#585] | M | 3.9, 3.3 |
| 3.12 | Runtime tables that several threads can use | MEM-T13, needs issue | M | 3.8 |
| 3.13 | Memory test gates: sanitizers and generated programs | MEM-T14, needs issue | M | 3.12 |
| 3.14 | Out of memory and stack overflow stop with a message | MEM-T15, needs issue | M | 3.5 |
| 3.15 | Owners for channels, locks, tasks and sockets; no fixed limits | MEM-T16, needs issue | L | 4.9 |
| 3.16 | Take values out of containers; views of large buffers | MEM-T17, needs issue | S | 3.9 |
| 3.17 | Production gate for memory management | [#591] | M | 3.3 to 3.16, 4.7, 4.9 |

Notes:

- **3.1** A loop that builds a 1,000-item `Vec[String]` leaked 1,009 allocations before this item (`liyana run --check-leaks`). Freeing must be correct without elision; elision is 3.2.
- **3.2** Also covers two REL-T2 audit findings: moves are missed for locals without a written type, and cleanup is skipped for a local passed in a `let` initializer ([comment on #471](https://github.com/keaz/aicore/issues/471#issuecomment-7413789240)).
- **3.3** With multi-field variants (#454), `enum Tree { Node(Tree, Tree) }` reports `E1294` (recursive type not supported). Point that diagnostic at `Box`.
  - *Done:* `std.box` has `Box[T]` and `box.new_box`. `*b` reads, changes and moves the contents, and a pattern looks through a box at any depth. A type can contain itself through a `Box`, a `Vec` or a function type; `E1294` names the field and shows it with a `Box`, `E1337` refuses a type that grows with each step, and `E1338` a `*` on another value. The code is described in [`Box` and Recursive Types](../maintainer/implementation/ownership.md#box-and-recursive-types-mem-t5), the rules in [Types](../reference/types.md#box-and-recursive-types) and [Memory](../reference/memory.md#box).
  - *No recursion in the runtime:* releases and deep copies go through a list of pending blocks when they are 128 levels deep. The order in which `drop` methods run is the same at every depth. A deep copy keeps the sharing inside a value.
  - *JSON:* a box is its contents. The nesting limit of 128 levels applies to `encode` and `decode_with`; a deeper value is `InvalidInput`.
  - *Defects fixed on the way:* a call in tail position inside a bare match arm was no tail call; a call at the end of a block inside an operand was one, and lost the rest of the expression (`1 + match n { 0 => { a }, _ => { f(n - 1, a) } }`); clang stopped at a tail call with a large result; tail calls did not build for `wasm32`; `h.set(None())` was `E5014` in a build. A `Vec` could come to hold itself (`s.past = vec.push(s.past, s)`): recursive types follow the rule that a commit before this item added for closures and `dyn` values.
  - *Changed on the way:* a function that calls itself in tail position borrows a parameter when it only passes on a part of it that a pattern or a `let` names (`Cons(value, rest) => sum(*rest, total + value)`). Before, generated code took such a parameter, which cost two counts for each step. A temporary with a `drop` method that is passed to such a function is now released at the end of the statement, as for every other function that borrows.
  - *Inference:* `Cons("a", box.new_box(Nil()))` and `Node { item: 1.5, kids: [] }` need no annotation. The expected result of a generic call gives its arguments their type, and earlier parts of a literal or a variant give later ones theirs. Before, the first form was `E1212`; the second passed `liyana check` and failed in `liyana build`.
  - *Speed* (`--release`, best of 6, busy machine): a list with 10,000,000 cells is built in 132 ms, summed 10 times in 172 ms and released in 361 ms. A tree with 4,194,303 nodes is built in 115 ms, summed 10 times in 348 ms and released in 156 ms. The sums change no count.
  - *Left:* `Map` values are still limited to the types of `E1292`. `cmp`, `hash`, `debug` and `clone` on a recursive value are recursive functions of the program, so a value with much more than 100,000 levels ends the program with the message about nested calls (3.14).
  - *Core traits:* a `Box` has `Eq`, `Ord`, `Hash`, `Debug` and `Clone` when its contents have them. `==` on a recursive value works at any depth ([Core Traits](../reference/core-traits.md#recursive-types)).
- **`&&` and `||` (changed behaviour, 2026-12-23)** The right operand runs only when the left one does not decide the result. Before, both operands always ran, so `i < v.len() && v[i] > 0` panicked at the end of the vector, and no page of the reference said it. A program that needs both sides gives the right one a name first. The checker still looks at both operands. A constant follows the same rule (`false && 1 / 0 == 0` is `false`). No program in `std`, `examples`, `tests` or the self-host compiler relied on the old behaviour. `requires 10 / n > 1 && n != 0` divided by zero without a check before; it panics with `division_by_zero` now. See [Expressions](../reference/expressions.md).
- **3.4** References never keep heap data alive and never point into reference-counted storage beyond the borrow (ADR rule 7).
- **3.5** Includes per-request recovery in `std.http_server`.

Order of work: three lanes at the same time, first 3.12, 3.13, 4.9, 3.15, second 3.9, 3.3, 3.4, 3.5, 3.14, and third 3.10, 3.16, 4.1, 4.7; then 3.17. 4.1 is part of Wave 4, but 4.7 needs its traits. The [ownership implementation plan](ownership-implementation-plan.md) lists the known limits of the memory management and what closes each one. It has the scope, tests and acceptance criteria of 3.6 to 3.17, and what changes for 3.3, 3.4, 3.5 and 4.9. 3.10 can run in parallel with 3.8 or later. Wave 4 items that do not need memory work can run alongside.

### Wave 3 progress

| Item | Issue | State |
|---|---|---|
| 3.1 | [#470] | Done, issue closed on 2026-12-25; `99fccc2` and `cbe6af5`; see the note below. |
| 3.2 | [#471] | Done, issue closed on 2026-12-25; `bd241e5` to `1531bce`; see the note below. |
| 3.3 | [#473] | Done, issue closed on 2026-12-25. `Box[T]` holds one value on the heap, and types can contain themselves through it; see the note below. |
| 3.4 | [#472] | Done, issue closed on 2026-12-25. `*r` reads and writes the value behind a reference, a borrow ends at its last use, and a reference cannot leave the function that made it; see the note below. |
| 3.5 | [#474] | Done, issue closed on 2026-12-25: a panic runs `drop` methods and closes handles, and ends only its task. `panic.catch` lets a program go on after it, and a lock that a panic opened is marked. A request whose handler panics gets status 500, and the server goes on. On Windows and WebAssembly a panic still ends the program; this stays a limit, decided on 2026-12-24. See the status in the [ownership implementation plan](ownership-implementation-plan.md#35-474-panic-boundary). |
| 3.6 | MEM-T7, no issue yet | Done, on `main`; `0a72939`. It changes no program and no generated code; see the note below. |
| 3.7 | MEM-T8, no issue yet | Done, on `main`; `b38b042`. A copy of a value with a `drop` method is an error now; see the note below. |
| 3.8 | MEM-T9, no issue yet | Done, on `main`; two commits. A call of a function that only reads its argument changes no count; see the note below. |
| 3.9 | MEM-T10, no issue yet | Done, on `main`. A name for a part of a value, a pattern binding, an item of a `for` loop and a capture of a closure that nothing keeps change no count while they are only read. The gates of 3.13 pass on it, with 100,000 random programs; see the note below. |
| 3.10 | MEM-T11, no issue yet | Done, on `main`. The tools show what a function does with its parameters, and `E1277` shows the line that keeps the value; see the note below. |
| 3.12 | MEM-T13, no issue yet | Done, on `main`. Several threads can use every table of the runtime at the same time; see the note below. |
| 3.13 | MEM-T14, no issue yet | Done, on `main`. The gates pass in `make ci`, and 100,000 random programs passed on macOS on 2026-12-24. The gates also pass on Linux. Open: the first complete nightly run (3.17). See the note below. |
| 3.14 | MEM-T15, no issue yet | Done, on `main`. A program that has no memory or no stack left ends with a message, and `vec.try_reserve` returns an error for a size from outside. The tests for `NULL` that only a failed allocation made necessary are gone from `part03.c` to `part05.c` too. See the note below. |
| 3.15 | MEM-T16, no issue yet | Done, on `main`. Channels, locks, tasks, atomics, thread-locals, pools, sockets, processes and routers close themselves, and none of them has a fixed limit; see the note below. |
| 3.16 | MEM-T17, no issue yet | Done, on `main`. `vec.take_at` and `vec.swap_remove` take a value of any type out of a vector, and a vector that lost most of its items gives its memory back; see the note below. |
| 3.17 | [#591] | In progress. The soak test, the Linux x86-64 baseline, agent trials (27 of 27 tasks correct) and documented limits are in place. Seven complete paired runs remain to be verified. See the [ownership implementation plan](ownership-implementation-plan.md#317-mem-t18-production-gate) and [current queue](#performance-and-memory-queue). |

- **3.1** Heap memory is freed. `String`, `Bytes`, `Vec` buffers, closure environments, `dyn` boxes, and everything that contains them follow ADR 0001: a copy adds a reference, a change copies storage that another value still uses, and the last copy frees it. This covers locals, parameters, temporaries, expression statements, `let _`, overwritten bindings and fields, the parts that a destructuring `let` skips, `for` items, captures, collection elements, values stored in `Map`, `Set`, channels, mutexes, `RwLock`, `Arc` and thread-locals, async frames, and every early exit. A workload of 1,000,000 passes over strings and vectors peaks at the same heap size as one of 1,000 passes (about 1.5 KB). `Drop` of a type without handles runs once, for the last copy; types with handles keep the single-owner rule. `make examples-leak-check` (new, part of `make ci`, about 30 s) runs every example with leak, double-release and use-after-free detection.
  - *Defects fixed on the way:* `let k = { let z = f(); z };` dropped the value twice; an `async fn` dropped its locals twice and could close a map it still used; reassigning a `let mut` local or field did not drop the old value; `Mutex[Map[..]]` lost its map after `guard_set` and `unlock_guard`; `let` slots in a loop took new stack space on every pass; `let _ = g();` with a closure or `dyn` value `g` did not clean up its result; a refused HTTP request kept its header map.
  - *Changed on the way:* values of `Mutex`, `RwLock` and `Arc` are deep copies instead of JSON text. `Vec` has no JSON form (`E1319`): before, `json.encode` wrote the address of the buffer. A `String` that a C function returns is copied.
  - *Speed:* `liyana bench` is unchanged (codegen 0.42 ms before, 0.44 ms after; budgets untouched). In `--release` programs, building strings and structs is about 35% faster, `v[i] = x` on a 3,000-item vector about 24 times faster, `for x in v` about 5 times slower and passing a string through a small function about 12 times slower (8 ns more for each pass), because each copy updates a count. Last-use transfer (3.2) removes those updates.
  - *Left for 3.2:* last-use transfer; handles that sit in a field, payload, container, mutex or closure, or that an expression statement returns, are not closed (the four entries of `LEAK_ALLOWLIST` in `scripts/ci/leak-gate.py`, and the request and response maps in `std.http_server.async_serve_connection`); a handle moved on one branch only; a handle passed to a function that returns another handle of the same type (`set.union(a, b)`) counts as moved.
  - *Found, not fixed:* a scalar operand that is still needed after an `await` in the same expression (`a + await two()`) passes `liyana check` and fails in clang; `f"{v[2]}"` with an element that is not a `String` passes `liyana check` and fails with `E5012`; the tables of maps, buffers and files have no lock, so opening them from two threads at once is a race; decoding JSON into a handle type makes a second owner; a `drop` with effects needs no declared effect in the function that owns the value.
  - No new diagnostic codes. Example `examples/core/constant_memory.aic` (prints 200000 last).
- **3.2** A value that holds a resource handle or a future has one owner, and moves are checked on every path: `let`, assignment, calls, returns, fields, payloads, tuples, containers, captures, patterns, branches, loops, `?`, `break`, `continue` and async code, with the checker's resolved types (`src/ownership.rs`). The body of a function decides whether it takes an argument over; signatures did not change. Shared values are never move-checked: a second use of a struct without handles, also one with `drop`, is no longer `E1277`. Each handle is closed once by its owner, wherever it lives, and one that moved on some paths is closed on the others; a move empties its place, so there are no drop flags. `LEAK_ALLOWLIST` is empty, and `--check-leaks` also reports open handles, such as an empty map. The rules are in [Memory](../reference/memory.md#ownership-of-resource-handles).
  - *Now an error:* using a handle after a call that closes or keeps it, after a move into a value, container, closure, task or channel, or on a path into a join or loop where one branch moved it (`E1277`); moving a handle out of a `Vec` element, an `Arc`, a captured variable, a type with `drop` or `&mut self` (`E1327`); a generic function that copies its argument, called with a type that holds a handle (`E1328`).
  - *Last use:* a shared value hands its reference over at its last use (`src/last_use.rs`), so the next change is in place, also for `v = vec.set(v, i, x)`. Values whose release is visible (types with `drop`, closures, `dyn` values, futures) are not handed over: ADR rule 6 fixes when their `drop` runs. Counts of strings and closures change in generated code instead of a call.
  - *Speed* (`--release`, best of 12, user time on a loaded machine; before #470 / after #470 / now): `for x in v` over 3,000 items 10,000 times 0.24 / 1.14 / 0.09 s; a string through a small function 50,000,000 times 0.06 / 0.18 / 0.08 s; 30,000,000 `vec.push` 0.40 / 0.34 / 0.35 s (not improved, and not slower than before #470: the 0.01 s quoted for the time before #470 probably came from a program that crashed); 30,000,000 `v[i] = v[i] + 1` 0.41 / 0.41 s after #470 / now (5.06 s before #470, in its own measurement); 2,000,000 structs with strings 0.71 / 0.46 s (0.55 s before #470). The new passes add about 0.05 s to `liyana check` of a small program that imports `std.json` with a debug build of the compiler (0.26 s before).
  - *Left for 3.3:* `Box[T]` needs entries in the retain, release and clone glue and in `Analysis::holds` of the ownership pass; a `Box` of a handle type has to be single-owner. *Left for 3.4:* a borrow is still lexical, so `E1278` keeps a value from moving until the scope of the borrow ends. *Left for 3.5:* a panic closes no handle; the resource layer in `src/codegen/generator_memory.rs` is what an unwinder has to run.
  - *Limits:* the ids in `Sender`, `Receiver`, `Mutex`, `RwLock`, sockets and processes are not owned by the type system (5.8 can change that); the tables of maps, buffers and files still have no lock.
  - Codes `E1327` and `E1328`; `E1329`-`E1331` are unused. Examples `examples/core/handle_ownership.aic` (prints 42 last) and `examples/core/handle_ownership_invalid.aic`.
- **3.3** `Box[T]` (`std.box`) holds one value on the heap. A struct or enum can contain itself in a `Box` or a `Vec`; any other way is still `E1294`. A copy of a box adds a reference, and a write through `*b` first gives the box a value of its own. Releases, copies and comparisons of deep values do not use the stack. See [Types](../reference/types.md#box-and-recursive-types).
  - Codes `E1337` (a type that grows with each step) and `E1338` (`*` on another value); `E1339` is not used.
- **3.4** `*r` reads and writes the value behind a `Ref` or `RefMut`, and fields, methods, indexes, `for` and `match` look through a reference. A reference can name a local, a field, a tuple element, the contents of a box or an element of a `Vec`. A borrow ends at the last use of the reference, on every path (`src/ownership/loans.rs`); the lexical check in `src/typecheck.rs` is gone. A write through a `RefMut` never reaches another owner of the storage.
  - *Now an error:* a reference that is stored, returned, kept by a closure, used after an `await` or given to a thread (`E1332`); an argument that stays in a place which the call changes (`E1333`); a reference that is used after its place ended (`E1334`); `&mut` of a part of a struct with an `invariant` (`E1335`); a reference to the number of a handle (`E1336`); and a `&mut self` method on an element of a vector that cannot change (`E1266`), which lost the change before.
  - *Defects fixed on the way:* a name in a `match` or a borrow from a shared box could read freed memory after a change of the owner; `f(b, || b.name)` with the last use of `b` read a released block; a `Vec` of a struct without fields had the length 0; a closure that calls a function took a local with the name of the function (false `E1277`); a `&mut self` method on a part of a struct did not check the `invariant` of the struct.
  - *Cost* (debug build of the compiler, instructions, before / now): `liyana check` of small programs that import `std.net` about 1% more. The programs of `make memory-speed` are unchanged.
  - *Limits:* all elements of one vector count as one place. An entry of a `Map` and a slice have no place (`E1268`).
  - Examples `examples/core/references.aic`, `element_references.aic` and `references_invalid.aic`.
- **Equal type names** (part of the memory work, needed for 3.17). Every type, trait and constant with the name of another one has a name of its own from the IR on (`src/type_names.rs`). Before, a type of the program with the name of a handle of `std` lost a bit of its number or its `drop`, and types and constants of two modules with one name stood for each other. A name that two imports declare is `E2104`, and `a.util.Id` names the one of a module. See [Modules](../reference/modules.md).
  - *Now an error:* a type with the name of a primitive type, `Fn` or `Tuple` (`E1100`).
  - *Defects fixed on the way:* a variant without its enum could build a value of a private enum of another module; a tuple struct or unit struct lost against a variant of an enum that the module does not import; the items after a struct with only default fields counted as items of another module.
  - *Cost:* `liyana check` 0.6 to 1.7% fewer instructions than before (debug build of the compiler). The generated code of a program without equal names is the same, except that the functions for struct defaults now come last.
  - Example `examples/core/equal_type_names/`.
- **Defects of the ownership and code generation lane.** Found while the steps above were made:
  - A value with one owner can move out of a place behind a reference in the statement that fills the place again: `*m = map.insert(*m, k, v)`. The place cannot stay empty: a way out of the statement before that, and a reference that gets another place, are `E1327`. Example `examples/core/change_behind_reference.aic`.
  - `v[i] = change(v[i])` and `*r = change(*r)` change data in place. Before, `change` copied the old value each time. Example `examples/core/update_element.aic`.
  - A closure that only reads through a captured `RefMut` lends its place as one with a `Ref` does (false `E1264` before).
  - A `&mut self` call that reads a part of the receiver which has moved out is `E1277`. It read an empty value before.
  - After a panic, the read of a `Box`, a closure or a `dyn` value in a place that waited for its new value is a panic, `empty_place`. It ended the program with signal 11 before. Example `examples/core/empty_place_after_panic.aic`.
  - `liyana build --debug-info` gives `.aic` code its files, lines and function names on macOS and Linux (`docs/debugging.md`). Local variables are not in it.
  - A call in the right side of a final `&&` or `||` is a tail call.
- **3.6** The compiler knows for every function which data parameters it borrows and which it takes, and for every kept value whether it is handed over or shared (`src/ownership/data.rs`). `liyana check --report-shares` prints the shares, as text or with `--json`. One table of type categories serves the ownership passes and the code generator, and the table of intrinsics is complete; a test compares it with `std/`. Summaries are computed by call group.
  - *No change to programs:* the generated LLVM of 371 example and `std` files is byte for byte the same as before, and the other 58, which are examples of errors, give the same messages. The self-host compiler builds to the same executable.
  - *Survey (ADR 0002):* the report has 39 shares in the examples of the survey and 86 in `std`; the survey script, run again on this commit's sources, has 24 and 82. The differences have these reasons. A closure for another thread takes what it captures, while the survey lets every closure borrow (15 async file calls). A share is listed where something keeps the value, once for each such place, not at the `let` or the branch that gives an element or a local another name; where nothing keeps it, no share is listed. An element that has to outlive a change of its `Vec` owns its value, so the `Vec` itself is taken (`std/pool.aic`). An element that goes from `vec.get` straight into a call that keeps it is a share too, and the survey counted only values with a name (3 in `examples/e7/task_cli_tooling`). A part of a parameter that also holds a handle stays with the caller (`std/args.aic:538`).
  - *Cost:* none measurable without the flag (`std.json` 0.32 s before and after, self-host build 95.1 s before and 94.8 s after on a loaded machine). The report adds 0.2 s to `std.json` and 2.4 s to the self-host compiler.
  - *Left for 3.7:* types with `drop` count as data; a part that leaves such a value is a share with the reason `drop`. *Left for 3.8:* the modes in `Ownership::data` are only computed for the report.
  - No diagnostic codes. Example `examples/core/ownership_shares.aic` with its expected report.
- **3.7** A type with a `Drop` impl, and every type that contains one, has one owner. Its values move like resource handles, and `drop` runs once, in the scope of the owner. This replaces rule 6 of ADR 0001. The hidden counted block (drop cell) is gone: a flag inside the value says whether it still has to run `drop`. The rules are in [Memory](../reference/memory.md#ownership-of-resource-handles).
  - *Changed on the way (breaks programs):* using a value with a `drop` method after it moved is `E1277`, moving it while it is borrowed `E1278`, moving it out of a `Vec` element, closure or other keeper `E1327`, and passing it to a generic function that copies its argument `E1328`. The message names the type with the `drop` method and the part of the value that has it. Before, such a copy was allowed and `drop` ran for the last one. `drop` can also run earlier than before: a `for` loop drops each item at the end of its turn, and a closure or container that took a value over drops it with itself. No example, `std` module, documentation example or self-host source needed a change.
  - *Defects fixed on the way:* a value that a call returns inside another value (`check(x)?`, `open(hold(x))`) was `E1327` when its type had a handle and a `drop` method. A `Drop` impl for one instance of a generic type (`impl Drop[Result[Int, String]]`) also counted for every other instance.
  - *No other change to programs:* the generated LLVM of 367 example and `std` files is byte for byte the same as before, and that of the self-host compiler too. The three files that differ are the ones with a `Drop` impl: `discard_bindings.aic`, `handle_ownership.aic` and `drop_trait_cleanup.aic`; their output is the same.
  - *Speed:* a loop that creates 1,000,000 values of `struct Lease { id: Int }` made 1,000,000 allocations and makes none now. In `--release`, 50,000,000 turns take 0.03 s instead of 1.40 s. `liyana bench` is unchanged.
  - *Kept:* a part without a `drop` method, such as a `String` field, can still leave the value; it is a share with the reason `drop` in the report. *Left for 3.8:* `drop` still receives the value as an owned parameter and releases its fields.
  - No new diagnostic codes. Examples `examples/core/drop_single_owner.aic` (prints 42 last) and `examples/core/drop_single_owner_invalid.aic`.
- **3.8** A function borrows a parameter that its body only reads. The caller adds no reference, the callee releases none, and the caller keeps the value alive during the call. The modes come from the data analysis of 3.6 (`src/ownership/calls.rs`). Function values take every argument, `dyn` methods take what any implementation takes, and a wrapper releases what the function itself only borrows. An `async fn`, `drop`, and the functions of an `obj` or `lib` artifact take everything. The code is described in [Borrowed Parameters](../maintainer/implementation/ownership.md#borrowed-parameters-mem-t9).
  - *Output:* every example prints the same as before, also under `--check-leaks`; the only differences are times, trace ids, temporary paths and the addresses in stack traces. `scripts/ci/leak-gate.py` compares a checked run with a normal run now; `NOT_COMPARED` has one program, which prints the time.
  - *Changed on the way:* a temporary with a `drop` method that is passed to a function that only reads it (`show(make());`) drops at the end of the statement, not when the function returns. The same holds for a handle, and for a part of a temporary: in `look(Pair { a: open("1"), b: open("2") }.b);` the part stays in the pair, so `1` closes before `2` now (`a_call_closes_what_it_takes_and_nothing_else` in `tests/handle_cleanup_tests.rs` expects the new order). No example shows this. A local without a visible release is freed after the statement of its last use, also when that use only borrows it.
  - *Speed* (`--release`, best of 8, user time, before / now): a string through a small function 50,000,000 times 0.073 / 0.056 s; `for x in v` 0.098 / 0.098 s; 30,000,000 `vec.push` 0.266 / 0.271 s; 30,000,000 `v[i] = v[i] + 1` 0.246 / 0.256 s; 2,000,000 structs with strings 0.488 / 0.489 s. The loop of the first program calls neither `aic_rt_retain` nor `aic_rt_release`. `examples/core/constant_memory.aic` peaks at 3,426 bytes before and now.
  - *Compile time* (debug build of the compiler, before / now): a small program that imports `std.json` 0.504 / 0.525 s; the self-host compiler 76.9 / 75.4 s, and its executable is 37.6 MB instead of 43.3 MB. Only functions that the program can call are analyzed. `liyana bench`: parser 0.24 ms, typecheck 1.42 ms, codegen 2.12 / 2.53 ms, within the budgets.
  - *Left for 3.9:* `let x = p;` and `match p` on a borrowed parameter still add a reference, and a `for` loop takes the vector it runs over. *Left for 3.11:* function values take every argument.
  - No new diagnostic codes. Example `examples/core/borrowed_parameters.aic` (prints 42 last).
- **3.9** A local name, a pattern binding, the item of a `for` loop and the captures of a closure that nothing keeps borrow their value while its source does not change, move or end. Otherwise they own it: by a take where the source is not read again, by a share where it is. The analysis of 3.6 says which names may borrow (`Borrows` in `src/ownership/data.rs`), `src/last_use.rs` confirms it on the final IR, and the generator borrows only when it also knows an owner that outlives the name (`src/codegen/generator_borrow.rs`). Without all three, the answer stays take or share. The code is described in [Borrowed Names](../maintainer/implementation/ownership.md#borrowed-names-mem-t10), the rules in [Memory](../reference/memory.md).
  - *`for` over a `Vec`:* a loop that only reads its items goes through the vector by index and counts nothing. A loop that keeps its items gets them handed over when the vector ends with the loop, and shares each kept item otherwise. A body that changes the vector still sees the old items. Loops over ranges and iterators are unchanged.
  - *Changed on the way:* when a `dyn` value that hides a `drop` method has a second name that is not used again, assigning to the first name runs `drop` at the assignment. Before, it ran at the end of the scope of the second name. No example shows this. `liyana check --report-shares` has the new reason `scope_end` for a closure or `dyn` value that keeps its value until the scope ends.
  - *Output:* every example prints the same as before, also under `--check-leaks`; the only differences are times, trace ids, temporary paths and the addresses in stack traces.
  - *Shares:* the report has 54 shares in the examples and generated code makes 57; the other three are results of `json.encode` and `json.decode_with` that are copied out of a temporary. In `std` the report has 111, and generated code makes 81 in the functions that a program uses, because instances of a generic function with a plain type share nothing.
  - *Speed* (`--release`, best of 25, user time, before / now): `for x in v` over 3,000 items, 10,000 times, 0.118 / 0.030 s; a loop over structs with a named field and a nested loop 0.552 / 0.029 s; 10,000,000 closures that capture a string 0.299 / 0.045 s. The programs of 3.8 with strings, `vec.push`, `v[i] = v[i] + 1` and structs take the same time as before.
  - *Compile time* (debug build of the compiler, busy machine, best of 2, user time, before / now): the self-host compiler 104 / 76 s, and its executable is 33.3 MB instead of 37.6 MB. `liyana bench` is within the budgets.
  - *Kept:* `Fn` and `dyn` values are never handed over at their last use, because they can hide a `drop` method; keeping one is a share (`scope_end`). A closure that goes to a function value or to a parameter that is kept owns its captures; 3.11 can change the first of the two. The results of `json.encode` and `json.decode_with` are copied out of a temporary that ends in the same statement.
  - No new diagnostic codes. Example `examples/core/borrowing_loops.aic` (prints 42 last).
  - *Follow-up:* random programs of MEM-T14 found names that read freed or empty values. A guard that assigns the matched value inside a call, a tuple or a nested `match`; a `let` that takes the value of a `match` with an assignment apart; and a closure in a call whose later argument assigns what the closure reads: all of them now give a value of their own to the name. A guard that changes a matched value with one owner is `E1265`, because such a value cannot be copied. The compiler no longer runs for ever on a loop that assigns several fields on different paths, and its time no longer grows threefold with each nested loop and twofold with each name in a chain of names. Example `examples/core/match_guard_assigns.aic` (prints 42 last).
- **3.10** The tools show for every parameter that is not plain whether a function borrows or takes it: `liyana context` (also for `std`, such as `map.close_map`), `liyana query`, `liyana symbols`, `liyana doc` and the hover text of `liyana lsp`. `docs/std-api-baseline.json` has schema version 2 and records the mode of each parameter that can hold a value with one owner; `liyana std-compat --check` fails when a function takes what it borrowed before. `#[no_share]` before a function makes a second owner in its body an error. An `E1277` after a call also points to the line in the called function that keeps the value, and to the last line of a chain of calls. The guide for agents is [Memory And Ownership Recipe](../agent-recipes/memory-ownership.md).
  - *No change to programs:* the analyses are the ones of 3.2 and 3.6, and generated code does not use the new results. `E1277` has more places and the same text; no other diagnostic changed.
  - *Cost* (debug build of the compiler, before / now, user instructions): `liyana check` of a small program that imports `std.json` 505 / 508 million, the self-host compiler 28.44 / 28.42 billion. `liyana std-compat` compiles every `std` file now and takes 3 s.
  - *Limits:* a mode is not known for a function in a file with errors, for a trait method that nothing implements, and in a folder with more than 64 programs outside the project (`MAX_PROGRAMS` in `src/parameter_modes.rs`). A mode of data describes the body of the function; an `async fn` and a call through a function value take every argument anyway. The hover text compiles the file it is asked in.
  - Codes `E1372` (a second owner in a `#[no_share]` function) and `E1373` (the attribute in a wrong place). Examples `examples/core/no_share.aic` (prints 42 last), `examples/core/no_share_invalid.aic` and `examples/core/moved_by_call_invalid.aic`.
  - *Follow-up:* a call of the `drop` method of a `Drop` implementation ran `drop` a second time. It is now `E1374`, in every form that reaches the method, also as a function value. No program in `std/`, `examples/`, `tests/` or `docs/` made such a call. `E1277` says "the list" for a list literal and no longer names `vec_of` or `push`. Example `examples/core/explicit_drop_invalid.aic`.
  - *Second follow-up:* an `impl Drop` for a `Vec`, a `String`, an `Int`, a tuple, `Fn`, `dyn`, `Async` or a reference was accepted, but its `drop` never ran. For `Option` and `Set` it caused errors inside `std`. Only structs and enums of the program and the handles of `std` except `Async` and `Set` can have one now; every other type is `E1375`. An impl for an alias (`type Short = Lease; impl Drop[Short]`, also in an argument, `Drop[Named[Number]]`) never ran either; it runs now. `E1372` and `--report-shares` say "the list" for a list literal, and `kept_by.kind` is `list` in the JSON. Example `examples/core/drop_target_invalid.aic`.
- **3.12** Several threads can create, use and close maps, sets, buffers, files, processes, sockets, TLS streams, routers and async operations at the same time. All of them are in one kind of table (`AicSlotTable` in `src/codegen/runtime/part01.c`): slots have fixed addresses, a lock-free list holds the free ones, and a handle is checked in the same atomic step that lets a thread in. Each object has a lock of its own, and no lock is held during a wait. The rules and the lock order are in [Objects and Threads](../io-concurrency-runtime.md#objects-and-threads); the list of all `static` variables of the runtime, with the reason why each is safe, is in [Runtime Tables and Threads](../maintainer/implementation/runtime.md#runtime-tables-and-threads-mem-t13).
  - *Different from the plan:* the plan says that the entries of a map need no lock because a map has one owner. An `Arc[Map[..]]` compiles and lets two tasks reach one map, so each map and buffer has a lock.
  - *Defects fixed on the way:* a close did not wake a thread that waits for the same socket; `env.set` raced with every read of the environment; the first use of a limit, of the log level or of OpenSSL could run in two threads; the parts of one log line could mix with another line; a cancelled task ran the `drop` of its result while it held its own lock.
  - *Changed on the way:* a thread that waits for a socket or TLS stream which another thread closes gets `ConnectionClosed`. Ids of tasks, payloads, `Arc` values and processes are larger numbers after their slot was used again; they still fit `UInt32`.
  - *Speed* (`--release`, best of 8, user time, before / now, load average about 45): 10,000,000 empty maps created and dropped 0.112 / 0.108 s; 3,000,000 maps with one entry 0.553 / 0.175 s; 10,000,000 pairs of `map.insert` and `map.get` with `Int` keys 0.101 / 0.131 s, because each call takes the lock of its map; 3,000,000 rounds with `String` keys 1.095 / 0.270 s, because the runtime reads `AIC_RT_DISABLE_MAP_SSO` once and not in every call; 100,000,000 `vec.push` 1.120 / 1.178 s (not changed; the difference is noise); 100,000 files opened and closed 0.121 / 0.123 s; 5,000,000 buffers 0.179 / 0.184 s.
  - *Left for 3.13:* ThreadSanitizer reports nothing for the new tests and examples, but no gate runs it. *Left for 3.15:* the fixed limits of channels, locks, tasks and sockets, and closing them automatically. The reference counts became safe for threads in 4.9.
  - *Limits:* functions of the C library that read the environment themselves (name service, time zone, OpenSSL) can still race with `env.set`.
  - No new diagnostic codes. Example `examples/io/maps_in_threads.aic` (prints 2042000).
- **3.13** Four gates in `make ci` look for mistakes of the analysis and for data races: every example in three builds that must print the same (`examples-leak-check`), with AddressSanitizer (`examples-asan-check`), those with threads under ThreadSanitizer (`examples-tsan-check`), and 200 random programs (`memory-fuzz`). The reference build (`liyana run --count-every-copy`, hidden) borrows nothing and hands nothing over, so its output is the right one. The nightly workflow runs 100,000 random programs and all gates on Linux and macOS. [Memory gates](../verification-quality/memory-gates.md) says what each gate finds, and which errors were put in on purpose to test it.
  - *Defect fixed on the way:* `liyana run --asan` checked only the C runtime, not the generated code, since the option was added in `a285e92` (2026-02-26), because the generated functions did not have the attribute that LLVM needs. A read of a released block in generated code was reported only when the runtime touched the same block later.
  - *Changed on the way:* when `liyana run` ends for any reason, the program that it started ends too. `liyana run --tsan` is new.
  - *Found by the first long run, corrected in 3.9:* in 26,500 random programs, nine were right in the reference build and wrong in the normal one, and for one the compiler never ended. Three tests in `tests/memory_management_tests.rs` show these mistakes.
  - *The run that passed:* 100,000 random programs (seeds 1 to 100,000) with the compiler of `6763ed6` on a Mac, in about 4.4 hours with four jobs. Clang 23.1.7 stopped with an internal error at nine of the 1,000 batches with `--asan`; the gate builds such a batch with `-O1`, and all nine passed.
  - *Limits:* ThreadSanitizer cannot see atomic steps in a wrong order; the stress test of 3.12 stays for them. The workflow files were only read, because nothing is pushed.
  - No new diagnostic codes. Example `examples/core/names_keep_their_value.aic` (prints 42).
- **3.14** The allocator of the runtime never returns `NULL`. It writes `Liyana runtime: out of memory: cannot allocate N bytes` and ends the process with exit code 71, also for sizes that cannot exist. A recursion that is too deep ends with `Liyana runtime: stack overflow: the program has too many nested calls` and exit code 70, on the main thread and in tasks. Neither is a panic, so recovery from a panic (3.5) cannot catch them. Rules: [Running out of memory](../reference/memory.md#running-out-of-memory).
  - *Tests:* `AIC_TEST_FAIL_ALLOCATION=n` makes the n-th allocation fail in a build that checks for leaks. `tests/out_of_memory_tests.rs` lets each allocation of two programs and seven examples fail in turn. The same was done by hand for 207 examples, up to 400 allocations each: every run ended with the message, or gave the right output when the program had asked with `try_reserve`.
  - *Before:* `vec.reserve` for 10^12 elements returned the old vector. A `push` without memory lost the item.
  - *Changed on the way:* the stack of a task is 8 MiB on every system. The default of macOS was 512 KiB. A map that has no memory ends the program in the same way; it was a panic.
  - *Speed* (processor time, best of 5 to 11 in turns, against the compiler before this step): the programs of 3.8 and 3.9 and nine programs with maps take between 0.94 and 1.03 times as long, with `--release` and in debug builds. The one exception is `keys` and `entries` of a `Map[String, Int]` with `--release`, 54 to 58 ms. The loops of its sort have the same instructions as before at other addresses.
  - *Limits:* the handler for the stack covers Linux and macOS on x86-64 and arm64. The one for Windows was never run. Linux and macOS promise more memory than they have, so the system can still stop a process that uses too much.
  - No new diagnostic codes. Example `examples/core/try_reserve.aic` (prints 42 last).
- **3.16** `vec.take_at(v, i)` and `vec.swap_remove(v, i)` return the element and the vector without it, for every element type. The help of `E1327` for an element of a `Vec` names them. A removal (`pop`, `remove_at`, `take_at`, `swap_remove`) that leaves less than a quarter of a buffer of 1,024 bytes or more in use moves the elements to a buffer with room for twice as many.
  - *Only the sole owner moves its elements.* A vector that shares its buffer keeps it, because the other owner keeps it too, and each removal from the same old value would copy again. The next removal after the other owner ended gives the room back. A loop or a borrowed name that needs the old items holds a reference, so nothing moves below it.
  - *Memory:* the view program of the limit review (50 vectors of one `Int`, made from 20,000) has a peak of 443 KB instead of 13.2 MB. 393 KB of that is the vector that is being built; the 50 vectors hold 50 KB. The queue program still never holds more than 301 bytes.
  - *Speed* (`--release`, best of 12 to 25 in turns, user and system time, before / now): 1,000,000 `Int` values pushed and removed from the front, 40 times, 0.889 / 0.893 s; the same with `pop` 0.727 / 0.731 s; 200,000 strings removed from the front, 20 times, 0.347 / 0.357 s; a queue of three strings, 3,000,000 turns, 0.527 / 0.506 s; 60 values pushed and removed, 300,000 times, 0.485 / 0.511 s. The worst cases move their elements in every round: a queue between 1 and 2,000 items 0.410 / 0.457 s, a stack between 1 and 200 items 0.369 / 0.414 s, which is about 1 ns for each operation.
  - *Changed on the way:* room that `reserve` or `new_vec_with_capacity` made can go with a removal. `clear` keeps the buffer.
  - No new diagnostic codes. Example `examples/core/take_from_vec.aic` (prints 42 last).

## Wave 4: Traits

| # | Item | Issue | Size | Needs |
|---|---|---|---|---|
| 4.1 | Core traits `Eq`, `Ord`, `Hash`, `Display`, `Debug`, `Clone` | [#481] | M | Wave 0 |
| 4.2 | Default trait method bodies | [#477] | M | Wave 0 |
| 4.3 | Supertraits | [#479] | M | Wave 0 |
| 4.4 | Generic inherent impls and blanket impls | [#480] | L | Wave 0 |
| 4.5 | Associated types and constants | [#478] | L | 4.4 recommended |
| 4.6 | `#[derive(...)]` | [#482] | M | 4.1 |
| 4.7 | Generic `Map`/`Set` keys and values | [#483] | M | 4.1 |
| 4.8 | Explicit error conversion for `?` | [#485] | S | Wave 0 |
| 4.9 | Native concurrency payloads | [#484] | M | 3.7, 3.9 |

Done, issues closed on 2026-12-25: 4.1 to 4.4 and 4.6 to 4.9.

Notes:

- **4.1** `std.traits` declares `Eq`, `Ord`, `Hash`, `Display`, `Debug` and `Clone`. The operators use `Eq` and `Ord`, `f"{x}"` uses `Display`, and `vec.contains` and `vec.index_of` use `Eq`. The types of the language and of `std` have the traits by a rule of the compiler. [Core Traits](../reference/core-traits.md) has the table and the reasons.
  - *Decisions:* a struct or enum has `==` when every part has it, and an `impl Eq` replaces that; the other traits need a `#[derive(..)]` (4.6) or an `impl`. `Float` has `Eq` and no `Ord` or `Hash`, because of NaN. A hash is the same in every run and on every platform. A value with one owner has no `Clone` unless its author writes one.
  - *Memory:* comparing, hashing and formatting only borrow, make no second owner, and work for values with one owner.
  - Codes `E1355` (`<` without `Ord`), `E1356` (an `impl` for a type that is not of the program) and `E1357` (a method that takes a value with one owner). `E1204`, `E1228` and `E1291` name the part that has no trait. Examples `examples/core/core_traits.aic` (prints 42 last) and `examples/core/core_traits_invalid.aic`.
- **4.2** A trait method can have a default body, and an `impl` can leave the method out. [Generics](../reference/generics.md#default-method-bodies) has the rules.
  - *Checks:* the body is checked once, with the trait, also without an `impl`. In a loaded program it is a generic function in the module of the trait, and an `impl` that leaves the method out gets a method that calls it. So bounds, `dyn`, `async`, `&mut self`, ownership and leak checks work as for every other method.
  - *Decisions:* `drop` of the trait `Drop` cannot have a default body. Contracts on trait methods came with 5.3. In a default body `self.name()` always means the method of the trait. Two traits can give one type the same method; only a call that does not say which one is an error (`E2104`).
  - Code `E1342`; `E1098` is retired, and `E1343` and `E1344` are not used. Examples `examples/core/trait_default_methods.aic` (prints `end of lease 2` last) and `examples/core/trait_default_methods_invalid.aic`.
- **4.3** A trait can name supertraits: `trait Solid[T]: Shape + Convert[T, Int]`. [Generics](../reference/generics.md#supertraits) has the rules.
  - *Checks:* an `impl` without the `impl` of a supertrait is an error at the `impl`. A bound gives the methods of all supertraits, and a trait that two paths reach counts once. The bounds of the other type parameters of a trait now hold at each `impl` (`E1258`); before, only an inherited default body checked them. A private trait of another module is `E2102` in a bound, a supertrait, an `impl` and a `dyn` type; before, only traits with `pub(crate)` were checked.
  - *Decisions:* a method hides the one with its name in a supertrait. A `dyn Solid` becomes a `dyn Shape` without a copy, because the vtable has a pointer to the vtable of each supertrait. A supertrait with several type parameters names all its type arguments, and this is the way to a bound for such a trait. A public trait can have a private supertrait: only the module of the supertrait can implement it.
  - *Limits:* a `dyn` value satisfies no bound, also not one of its supertraits, and `f"{value}"` does not take a `dyn` value with the supertrait `Display`; `value.display()` works.
  - Codes `E1349` and `E1350`. Examples `examples/core/supertraits.aic` (prints 42 last) and `examples/core/supertraits_invalid.aic`.
- **4.4** An `impl` can have type parameters with bounds: `impl[T] Stack[T]` adds methods to a type, and `impl[T: Shape] Describe[T]` implements a trait for every type with another one. [Generics](../reference/generics.md#generic-implementations) has the rules.
  - *Checks:* two blocks that fit one type are an error (`E1351`), over all modules, with bounds counted. A type parameter of the header has to be declared (`E1352`, with a fix); before, the methods declared it. A type now satisfies a bound by a block for a generic type (`impl Show[W[T]]` for a `W[Int]`); before, that was `E1258`.
  - *Decisions:* no block goes before another one, so there is no specialization. Every module can implement every trait for every type. The price: a new `impl` in a package can give a program an overlap error, and two packages with an `impl` of one trait for one type cannot be used together. An inherent method hides the ones of traits as soon as its header fits, also when its bound does not hold. `Drop` and the traits of `std.traits` are not for all types (`E1353`).
  - *Memory:* `impl[T] Drop[Lease[T]]` ends every lease once. `impl Drop[Lease[Int]]` is for this instance, and other leases end without a `drop`.
  - *Limits:* a recursion through two functions that needs endlessly many types passes `liyana check` and fails in `liyana build` (`E5037`), as for other generic functions.
  - Codes `E1351` to `E1353`. Examples `examples/core/generic_impls.aic` (prints 42 last) and `examples/core/generic_impls_invalid.aic`.
- **4.5** Done in three parts.
  - *Part 1, constants:* a trait can declare constants with or without a default value, and `T::SIZE`, `Self::SIZE`, `Header::SIZE` and `Packet::SIZE::[Header]` use them. An `impl` without a trait can have constants too. `T::zero()` calls a function without `self` through a bound; before, only a value could reach the methods of a bound. [Generics](../reference/generics.md#associated-constants) has the rules.
  - *Decisions:* the value is a constant expression, as for a module constant. An overflow that only a generic function meets is a panic at run time, so a `total` function cannot use a constant that an `impl` with type parameters computes with arithmetic (`E2015`). A trait with a constant cannot be `dyn`. In `impl[T] Stack[T]`, `Self::new()` is the function for this `Stack[T]`; before, `Self` stood for `Stack` there, and the call could make a stack of another type.
  - Codes `E1345` to `E1348`; `E1085` is retired. Examples `examples/core/associated_constants.aic` (prints 42 last) and `examples/core/associated_constants_invalid.aic`.
  - *Part 2, types:* a trait can declare types with or without bounds (`type Item: Display;`), each `impl` gives them (`type Item = Int;`), and `T::Item`, `Self::Item`, `Counter::Item`, `T::Inner::Item` and `Source[T]::Item` name them wherever a type can stand. Bounds are `where S::Item: Display` and `S: Source[Item = Int]`. [Generics](../reference/generics.md#associated-types) has the rules.
  - *Decisions:* `T::Item` follows the rules of a type parameter, so it moves and its `drop` runs once. `Item` alone is no type; the fix writes `Self::Item`. A trait with a type cannot be `dyn`. `where` can now also stand at structs, enums and traits, for all bounds.
  - *Limits:* no default type, no type parameters of an associated type, no `[Item = ..]` in the bound of an associated type, and no associated type in the header of an `impl` (`E1352`). Blocks that only differ in `[Item = ..]` overlap (`E1351`).
  - Examples `examples/core/associated_types.aic` and `examples/core/associated_type_owners.aic` (both print 42 last), and `examples/core/associated_types_invalid.aic`.
  - *Part 3, iterators:* `Iterator[State]` and `Iterable[Collection]` say with `type Item` what their items are, so an own iterator needs no type parameters without a use: `impl Iterator[Counter] { type Item = Int; fn next(self: Counter) -> .. }`. `fn sum[I: Iterator[Item = Int]](it: I)` takes each iterator, and `for` steps through it. [Iterators](../reference/iterators.md#iterators-in-generic-functions) has the rules.
  - *Decisions:* the former form is an error (`E1345`) and not a second valid form. `liyana diag apply-fixes` rewrites it. An `Iterator` is not `Iterable` by itself, so a program can give a type both.
  - *Limits:* `Range[Int]` is the only range with `Iterator`.
  - Examples `examples/core/generic_iterators.aic` (prints 42 last) and `examples/core/generic_iterators_invalid.aic`.
- **4.6** `#[derive(..)]` gives a struct or enum traits by its parts. [Derive](../reference/core-traits.md#derive) has the rules. The work has three steps after a first one for defects:
  - *Step 0, done.* Defects of JSON that a derive would build on: a text kept only what was before a NUL character, `config.load_json` read a file with several entries wrongly, `std` handles were written as numbers (`E1319` now), and `decode_with` did not check the `invariant` of a struct.
  - *Step 1, done.* `Eq`, `Ord`, `Hash`, `Display`, `Debug` and `Clone`. A derive is the rule by parts that tuples have, and not a hidden `impl`. `Display` is only for a struct with one field and an enum without payloads. A derive next to an `impl` of the same trait is `E1351`. `Hash` and `Ord` are not derived next to an `impl Eq`, and `Clone` not for a type with `drop`. A map protects keys with a derived `Hash` against chosen keys, which it cannot do for an `impl Hash`.
  - *Step 2, done.* `Serialize` and `Deserialize` in `std.json`. [JSON Forms of Types](../reference/json.md) has the rules. `Vec` and `Map[String, V]` have a form, also for `encode` and `decode_with`. A variant is written with its name; its number, which older programs wrote, can be read. An unknown name is the new error `JsonError::UnknownVariant(text)`. A type has an `impl` for both traits or for none. Integers of all widths are exact now: `encode` wrote a large `UInt64` as a negative number, and a field of the type `Int128` stopped the build.
  - *Step 3, done.* `Arbitrary` in `std.testing` and property tests with derived generators. [Property tests](../std-api/testing.md#property-tests) has the rules. The program makes the values, and `liyana test` only sends a seed or a list of numbers, so a property can take every type with `Arbitrary`. The counterexample shrinks for each type and each written generator, and keeps what the generator promises. `Vec` and `Option` parameters work now; they were a compile error before. A derive for a struct with an `invariant`, or for a type without a first value, is `E1360`.
  - Codes `E1358` to `E1360`. Examples `examples/core/derive.aic` and `examples/data/json_derive.aic` (print 42 last), `examples/test/derived_generators.aic` (for `liyana test`), `examples/core/derive_invalid.aic`, `examples/data/json_derive_invalid.aic` and `examples/test/derived_generators_invalid.aic`.
- **4.7** A `Map` takes every key type with `Hash` and `Eq`, and every value type that is data; a `Set` the same types as members. [Maps and Sets](../reference/maps-and-sets.md) has the rules.
  - *Order:* ascending keys when the key type has `Ord`, otherwise the order in which the keys came. It never depends on hashes, so it is the same in each run and on each platform. `UInt64` keys from 2^63 on came first before, because they were compared as signed numbers.
  - *Runtime:* one map for all types, with a hash index. The five kinds of entries, the short strings inside of entries and `AIC_RT_DISABLE_MAP_SSO` are gone. An operation of a large map took O(n) before.
  - *Memory:* a map owns its keys and values, and `insert` takes them over. In the API baseline, the key and value of `map.insert` and `set.add` change from "borrows" to "takes"; this breaks no program, because a type with one owner could never be stored. When a second thread can reach a map, the storage of its entries is marked as shared (see 4.9), and values go in and out without a copy.
  - Codes `E1361` (no `Hash` or `Eq`) and `E1362` (one owner, or a reference); `E1292` is retired. New function `map.clear`. Examples `examples/data/generic_map_keys.aic` (prints 42 last) and `examples/data/generic_map_keys_invalid.aic`.
- **4.8** `x?` converts an error with `impl IntoError[E, Target]` of `std.traits`. [Error conversion](../reference/core-traits.md#error-conversion) has the rules.
  - *Checks:* `?` runs the method of the `impl` for exactly the two error types. Without one, `E1262` shows the `impl` to write. A program without such an `impl` means the same as before.
  - *Decisions:* one step only, no widening and no `dyn` by itself. The trait has the error as `self`, so a generic function can ask for a conversion with a supertrait: `trait IntoApp[E]: IntoError[E, AppError] {}`. One of the two types has to be a struct or enum of the program. `std` has no `impl`, because its conversions lose the reason of an error (`FsError.NotFound` becomes `IoError.EndOfInput`).
  - *Also fixed:* the early exit of `?` checks `ensures`. Before, a function could return an error through `?` that its `ensures` rules out.
  - Code `E1365`; `E1366` is not used. Examples `examples/core/error_conversion.aic` (prints 42 last) and `examples/core/error_conversion_invalid.aic`.
- **4.9** Follows the thread rules of ADR 0002, which replace the concurrency rule of ADR 0001: blocks with one owner are handed over, and `Arc[T]` shares with atomic counts. Done:
  - *Values between threads.* `send`, `try_new_mutex`, `unlock_guard` and the closure of a task take their value. A block with one owner is handed over, and a block with several owners is copied. `try_arc_new` marks the blocks of its value as shared between threads, and `arc_get` returns the shared value. Only marked blocks use atomic operations. Rules: [Values that cross threads](../reference/memory.md#values-that-cross-threads).
  - *Constructors.* Every constructor of `std.concurrent` has a form that returns a `Result`: `try_channel`, `try_spawn`, `try_arc_new` and so on. The old forms keep their signature and are deprecated (`E6001`), because a change of their result would break every program that uses threads. The functions for `Int` only are deprecated too. Table: [migration guide](../io-migration.md#7-stdconcurrent-constructors-that-return-a-result).
  - *Guards.* A `MutexGuard` has one owner. `unlock_guard` takes it, so a use after the unlock is `E1277`. No program in the repository has to change.
  - *Closing by hand.* `close_lock` closes a `Mutex[T]` and drops its value, like `close_rwlock` for an `RwLock[T]`. `close_mutex` only takes an `IntMutex` and is deprecated.
  - *Different from the plan:* the errors have codes already (`E1277` for a guard, `E1258` for a value that cannot leave its thread), so `E1363` and `E1364` stay free.
  - *Memory:* sending a list of 1,000 strings 200 times allocates nothing for the sends (before: 1,002 blocks for each). Eight threads that read this list 20 times each share one copy.
  - *Speed* (`--release`, best user time in turns, before / now, load average about 40): a list of 1,000 strings through a channel, 20,000 times, 0.777 / 0.059 s; eight threads that read it from an `Arc` 2,000 times each 0.913 / 0.005 s; 20,000 lines appended to a list in a mutex 7.566 / 0.521 s; 200,000 records through a channel 0.079 / 0.059 s, and as JSON text 1.49 s; 5,000,000 integers through a channel 0.625 / 0.591 s. Programs of 3.8 and 3.9 with one thread: `for` over a vector 0.034 / 0.036 s, 60,000,000 `vec.push` 0.338 / 0.331 s, structs 0.575 / 0.548 s, strings 0.041 / 0.041 s, closures 0.071 / 0.074 s (one instruction more for each closure), arguments 0.077 / 0.068 s.
  - *Limits:* `unlock_guard` and `send` still visit every element of the value, so a long list in a mutex costs time for each unlock. *Left for 3.15:* owners for channels, locks and tasks, and tables without a fixed size.
  - No new diagnostic codes. Examples `examples/io/shared_values.aic` (prints `130 52188 400`) and `examples/io/lock_guard_invalid.aic` (`E1277`).
- **3.15**, first part: channels and locks. Done:
  - *Owners.* `Sender`, `Receiver`, `Mutex[T]` and `RwLock[T]` count their copies, also in other threads, and the last one closes the object and releases what it holds. A receiver whose senders are gone gets the rest of the queue and then `Closed`. Rules: [Channels and Locks Close Themselves](../io-concurrency-runtime.md#channels-and-locks-close-themselves).
  - *Guards.* A guard that goes away gives the value back and opens the lock, on every way out of a scope. When its value moved out, the lock closes.
  - *No fixed limits* for channels, mutexes, reader-writer locks, `Arc` values and payloads. The variables `AIC_RT_LIMIT_CONC_CHANNELS`, `_MUTEXES` and `_ARCS` still set one. A reader-writer lock no longer waits in a loop with a pause.
  - *Leak report.* `--check-leaks` lists open channels and locks by type. Only a channel or lock that holds a copy of itself stays open: rule 12 of ADR 0002 has this exception.
  - *Different from the plan:* `Pool.handle` stays an `Int`, so the manager task owned the channel of a pool until the third part. Six internal functions of `std.pool` and `std.concurrent` are gone, see the [migration guide](../io-migration.md#8-stdconcurrent-channels-and-locks-close-themselves).
  - *Memory:* 100,000 channels and mutexes one after the other use one slot each. 5,000 channels, mutexes and reader-writer locks are open at the same time in a test.
  - *Speed* (`--release`, best processor time of five runs in turns, before / now, load average about 60): 3,000,000 integers through a channel 0.364 / 0.374 s; 3,000,000 times lock and unlock 0.256 / 0.292 s; 1,000,000 strings to another thread 0.471 / 0.453 s. 300,000 channels and mutexes, created, used and closed: 0.153 s, before the program stopped after 128 mutexes.
  - No new diagnostic codes. Example `examples/io/channels_close_themselves.aic` (prints `200 1 6000`).
- **3.15**, second part: sockets, listeners, TLS streams, processes and routers. Done:
  - *Owners.* `TcpListener`, `TcpStream`, `UdpSocket`, `ProcHandle` and `Router` have one owner, which closes them, and a use after a move is `E1277`. `std.net`, `std.http_server`, `std.tls` and `std.io` use the types instead of `Int`. `std.proc` had `UInt32`. The [migration guide](../io-migration.md#9-sockets-and-processes-have-one-owner) lists each change. The API baseline is updated for this decision of 2026-12-23.
  - *Names.* The compiler treats a type as a handle only when `std` declares it. Before, a type of the program with the name `FileHandle` or `Map` got the error `E1277` for its copies.
  - *Close during a wait.* When the owner goes away, a thread that waits in accept, read, write or a TLS read gets `ConnectionClosed`, and a thread that waits for a process gets its exit status. See [Second names](../reference/memory.md#what-is-freed-and-when).
  - *SIGPIPE.* A write to a TLS peer that has closed the connection returns `ConnectionClosed`. Before, the program ended with exit code 141.
  - *No fixed limits* for files, sockets, TLS streams, processes, routers and routes. The runtime waits with `poll` instead of `select`, which cannot use more than 1,024 descriptors.
  - *Also fixed:* an async accept, send or receive in one call that times out cancels its operation. Before, 512 of them stopped all later ones. `router.add` gave the router back only on success, so `router.add_route` is new for programs that go on after a refused route.
  - *Different from the plan:* a process whose handle goes away runs on, as before, and the runtime collects its exit status. `ResponseBodyWriter.conn` stays an id, because the writer does not own the connection.
  - *Counts:* 10,500 listeners, UDP sockets, routers, TCP connections and processes one after the other, 1,000 of each at the same time, 10,000 TLS streams one after the other and 2,000 at the same time. The tests use smaller numbers for connections, TLS and processes.
  - No new diagnostic codes. Examples `examples/io/sockets_close_themselves.aic` (prints `200 404 6 closed`) and `examples/io/socket_moved_invalid.aic` (`E1277`).
- **3.15**, third part: tasks, scopes, atomics, thread-locals and pools. With it 3.15 is done:
  - *Owners.* `Task[T]`, `AtomicInt`, `AtomicBool`, `ThreadLocal[T]` and `Pool[T]` count their copies. A task without a `Task` runs to its end and drops its result, also when it was cancelled. Before, its thread and result stayed until the program ended. `scoped` waits for such tasks too. Rules: [Tasks, Atomics and Thread-Locals End by Themselves](../io-concurrency-runtime.md#tasks-atomics-and-thread-locals-end-by-themselves), changes: [migration guide](../io-migration.md#10-tasks-atomics-thread-locals-and-async-operations-end-by-themselves).
  - *Pools.* The last `Pool` closes the pool: its manager destroys the connections and ends. `close_pool` still closes it early and waits for the manager.
  - *No fixed limits* for tasks, scopes, atomics and thread-locals. The system limits the number of threads. `AIC_RT_LIMIT_CONC_TASKS` still sets a limit.
  - *Thread-locals.* A task drops its values at its end, before a join returns. `tl_get` of a thread-local that does not exist ends the program with a message. Before, it called itself without an end.
  - *Cancelled TLS reads.* The read and the end of the operation happen under one lock, so a cancelled read leaves the data in the stream. Before, a test program lost 194 of 200 messages. Now it loses none of 2,000.
  - *Leak report.* `--check-leaks` waits up to 5 seconds for tasks that still run, and lists the rest as `Task`. It lists scopes, atomics and thread-locals too.
  - *Limits:* the program does not wait for tasks at its end, and no `drop` runs for them then. The async operations of `std.fs`, `std.net` and `std.tls` are plain ids, and the program must wait for each one.
  - *Counts:* 10,500 tasks, scopes, atomics and thread-locals one after the other, and 1,000 of each at the same time.
  - No new diagnostic codes. Example `examples/io/tasks_end_by_themselves.aic` (prints `12750 20 3`).

4.1, 4.2, 4.3, 4.4 and 4.8 do not depend on Wave 3. They all touch trait resolution in `src/typecheck.rs`, so run at most two at a time.

## Wave 5: Verification

| # | Item | Issue | Size | Needs |
|---|---|---|---|---|
| 5.1 | SMT contract verification with call-site `requires` | [#489] | L | Wave 0 |
| 5.2 | `old()`, quantifiers, loop invariants, `decreases` | [#490] | M | 5.1 |
| 5.3 | Contracts on trait methods | [#491] | M | Wave 0 (4.2 helps) |
| 5.4 | Refinement types and opaque newtypes | [#494] | M | 5.1 |
| 5.5 | `liyana testgen` without placeholder tests | [#496] | S | 5.1 |
| 5.6 | Effect polymorphism | [#492] | L | Wave 0 |
| 5.7 | User-declared effects | [#493] | M | Wave 0 |
| 5.8 | Typestate and unforgeable handles | [#495] | L | 3.2 |
| 5.9 | Capabilities as values | [#497] | L | Wave 0 (ADR first) |

Done, issues closed on 2026-12-25: 5.1 to 5.9.

Notes:

- **5.1** Done, issue closed on 2026-12-25:
  - *In each `liyana check` and `liyana build`:* several `requires` clauses that are never true together are `E4001`, and a call that always breaks a clause is `E4006`: `safe_div(10, 0)` against `requires b != 0` passed `liyana check` before and failed only at run time.
  - *With `liyana check --solver`:* the program `z3` (version 5.5.0, or `E4009`) gets the clauses and calls that are still open. A clause is proved (`E4005`), broken with an example (`E4007` for a call, `E4008` for a result or an invariant), or it stays open (`E4003`) with the reason. It knows integers, `Bool`, structs, tuples, enums, `match`, `?`, `mut` names, loops over a range, and small functions behind a call.
  - *No false error:* the compiler runs the function with the arguments of each example before it reports it. *No lost check:* a proof by the solver removes no check at run time. The table is in `docs/reference/contracts.md`.
  - *Wrong results found on the way, all fixed:* a `return` or a `?` in the guard of a `match` arm left the function without the check of `ensures` (the other places of `?` came with [#485]); a local with the name of a parameter, constant or function changed what a clause said; `result` inside of an `if` in a clause passed `liyana check` and failed to build.
  - *Tests:* `tests/contract_proof_tests.rs` and `tests/contract_data_proof_tests.rs` compare each verdict about random functions with real runs. `make solver-check` runs the tests that need `z3`; without `z3`, its last line says `NOT RUN`.
  - *Time* (load average about 80): a generated program with 1,500 functions, 500 `ensures` clauses and 500 calls with two `requires` clauses each: `frontend.verify` 3 ms before, 16 ms now; an example without contracts 0.15 ms before, 0.18 ms now; one with several 0.17 ms before, 0.42 ms now. `--solver` asks 2,000 questions about the generated program in 11 s, and needs 0.7 s when the answers are in `.aic-cache/solver/`.
  - *Limits:* the solver does not know `Float`, strings, containers, bit operations, closures, `dyn`, functions with effects, and what a loop writes. It does not count on the invariant of an argument, because a panic in the middle of a change can leave a struct whose invariant is false (a `drop` method or `clear_panic` shows it). A `total` function needs a proof by the interval verifier.
  - Codes `E4006` to `E4009`. Examples `examples/verify/checked_calls.aic`, `checked_calls_invalid.aic`, `contract_exits.aic`, `solver_proofs.aic` and `solver_counterexamples.aic`.
- **5.2** Clauses for loops, recursion, old values and collections. Unblocks `total` functions from 2.3.
  - *`old(e)`* in `ensures` is a copy of the value from before the call. A value with one owner and a reference have no copy (`E4010`). A program that has a function `old` gets an error in such a clause, and not another meaning.
  - *`forall x in xs { c }` and `exists x in xs { c }`* are `Bool` expressions for clauses and bodies, over everything that a `for` loop accepts. The panic of a clause names the value that breaks it: ``requires failed in total for `x` = -4``.
  - *`while cond invariant i decreases d { .. }`*: the invariant is true each time before the condition, and the measure is 0 or more and gets smaller in each pass. `for`, `loop` and `while let` have no clauses.
  - *`decreases d` of a function* counts for each call by name that leads back into it, also through other functions. Calls through function values, `dyn` values and bounds, and those of a `drop` method, are not compared.
  - *Proofs without `z3`:* a prover for linear facts about integers follows the ways through a function, and removes the checks of the clauses that it proves. A clause that could panic itself, because a number does not fit, is never proved. A clause that is always wrong is `E4012` or `E4013`. `liyana check --solver` proves more and shows arguments that break a clause.
  - *`total` functions* can have `while` loops and recursion with proved measures. The same prover allows more arithmetic in them, such as `i += 1` below `while i < n` (`E2015`).
  - *Tests:* `tests/contract_loop_proof_tests.rs` compares each verdict about random loops and recursive functions with real runs, and `tests/contract_language_tests.rs` has the rules.
  - *Defects found on the way, fixed:* the invariant of a struct literal in the guard of a `match` arm was not checked; a `let` in a clause of an `async fn` passed `liyana check` and failed to build (`E5020`).
  - *With 5.3:* a clause of a trait method can have `old(e)` and quantifiers, and a `total` method counts on the `requires` clauses that it takes over. A trait method has no `decreases`; the methods of the `impl` blocks have.
  - Codes `E4010` to `E4014`. Examples `examples/verify/loops_and_recursion.aic` and `old_and_quantifiers.aic`, each with an `_invalid` one.
- **5.3** A trait method can have `requires` and `ensures`, and each `impl` takes them over. [Contracts](../reference/contracts.md#contracts-of-trait-methods) has the rules.
  - *Checks:* a clause is checked once, with the trait. An `impl` can require less and ensure more; one that requires more is `E4015` with a value that the trait allows, and a note (`E4016`) says when the compiler cannot tell. `liyana check --solver` decides more of these. A call through a bound or on a `dyn` value must fulfill the contract of the trait (`E4006`, `E4007`).
  - *Decisions:* at run time a method checks only its own contract, so a value that the `impl` allows and the trait does not is an error of `liyana check` where only the trait is known, and never a panic. A `requires` clause in an `impl` is an error when the trait method has none; before, code that only knew the trait could not see it. `drop` cannot require anything.
  - *Tools:* `liyana doc` shows the clauses in the trait, and `liyana impact`, rename and the unused warnings know them.
  - *Limits:* the compiler does not compare clauses that use a constant of a generic `impl` (`Pair[A]::MAX`); they get the note. The frozen self-host compiler still refuses contracts in a trait (`E1089`).
  - Codes `E4015` to `E4017`. Examples `examples/verify/trait_contracts.aic` (prints 14 last) and `examples/verify/trait_contracts_invalid.aic`.
- **5.4** Part 1, newtypes: `newtype UserId = Int;` is a type of its own, see [Newtypes](../reference/types.md#newtypes).
  - *Also new:* `let UserId(n) = id;` for each tuple struct, and tuple structs in constants and field defaults with the invariant computed by `liyana check` (`const HTTP: Port = Port(80);`, `E1317` when it is false).
  - *Decisions:* the value is private to the module unless the declaration says `= pub Int`. The JSON of a newtype is its value (`4`); that of `struct UserId(Int);` stays `{"0": 4}`.
  - Examples `examples/verify/newtypes.aic` and `examples/verify/newtypes_invalid.aic`. Tests `tests/newtype_tests.rs`.
  - *Part 2, refinement types:* `type Port = Int where 1 <= self && self <= 65535;`, see [Refinement types](../reference/types.md#refinement-types). Each `Port` is an `Int`. `Port(0)` is `E4006`, `Port(n)` checks the condition at run time, and `Port::try_new(n)` gives an `Option[Port]`. A `newtype` can have a condition too.
  - *Decisions of part 2:* the type has the core traits of its base without a derive. Its JSON is the bare value, and a false condition is `Err(InvalidInput)`. Type arguments stay invariant: a `Vec[Port]` is no `Vec[Int]`. Only a number, `Bool`, `Char` and `String` can have a condition; a value with parts takes a struct with an `invariant`.
  - *Part 3, facts:* the verifiers count on the condition of each value. `Port(port - 1)` below `if port > 1` has no check, `100 / port` and `port + 1` have no guard, and a `total fn` can have all of them and call `Port::try_new`. Properties and `liyana testgen` make values from the condition, and `liyana diff --semantic` compares conditions.
  - *Decisions of part 3:* the compiler knows conditions that compare `self` with constants; the solver knows the whole condition of an argument. The invariant of a struct with fields stays no fact about an argument, because a panic can leave one that is false.
  - *Defect found and fixed:* `Port(n)` or a struct literal inside of a `requires`, `ensures` or `invariant` clause had no check.
  - *Limits:* a `total fn` cannot call `try_new` of a type whose condition calls a function or can overflow.
  - Examples `examples/verify/refinement_types.aic`, `refinement_facts.aic`, `examples/test/condition_values.aic`, `examples/verify/refinement_types_invalid.aic` and `refinement_values_invalid.aic`. Tests `tests/newtype_tests/` and `tests/contract_condition_proof_tests.rs`.
- **5.5** Done locally (not pushed) on branch `claude/kind-solomon-cf028a`:
  - *Before:* `liyana testgen` wrote `assert(true)`, called a copy of the target, and read only clauses with one parameter and one number. A target that broke its `ensures` clause passed.
  - *Now:* the compiler runs the target with many arguments, one change at a time and a fixed number of steps, and keeps the arguments at the edges: of clauses with several parameters, fields and calls, of each `if` and loop, and of each arm of a `match`. The tests call the real target and assert each `ensures` clause, or expect the panic.
  - *Proof:* `tests/testgen_tests.rs` breaks each target of a table in several ways, and the tests of each strategy must find every one.
  - *A target that is wrong now:* the test is written and fails, and a note names the clause and the arguments. `--solver` adds the examples of `z3`.
  - *Private targets:* the command gives test functions for the file of the target (new kind `module-tests`), and an error with `--emit-dir`. The program must pass `liyana check`.
  - *Limits:* no parameters that are functions, `RefMut` or types with a `drop` method. The command writes no `#[property]` tests: a property gets 100 values from -100 to 100 and cannot refuse one, so a `requires n >= 1000` would never see a value that it accepts.
  - No new codes; `E4018` and `E4019` are free again. Example `examples/verify/generated_tests/`, which `scripts/ci/examples.sh` runs with `liyana test`.
- **5.6** The type of a function value has its effects: `Fn(Int) -> Int effects { io }`. [Effects](../reference/effects.md#effects-in-function-types) has the rules.
  - *Decisions:* a `Fn` type without a clause is pure. An effect counts where a value is called. A value with fewer effects fits where more are allowed, and inside of a type the effects are equal. A function has the effects of its arguments through a variable, `[T, effect E]`, that a call never writes. Types have no effect variables.
  - *Library:* every function of `std` that calls its argument has such a variable. `panic.catch`, tasks and `serve_requests` take `panic` away.
  - *`drop` methods:* a function needs the effects of each written `drop` that runs in it without a panic; before, nothing said that such a function prints. The rule covers early exits, parts of a value and generic functions. A closure or a function value shows the effects in its type (`E2016`), and a `dyn` value needs a trait method with them (`E2018`). [Effects](../reference/effects.md#effects-of-drop-methods) has the places. 7 of 509 example files needed a new clause, and `std` none.
  - *Tools:* hover, completion and rename know effect variables; `liyana doc` shows the effects in function types; `liyana suggest-effects` names the function value or the `drop` method; `liyana validate-call` reports `E2016`.
  - *Limits:* `iter.map` and `iter.filter` take pure functions only, because the iterator has no place for the effects. A function that lets a closure or a `dyn` value go without a call to it needs no effect. `liyana testgen` and `liyana synthesize` cannot make a value for a parameter with a function type.
  - *Time of `liyana check`:* 2 to 4 % less than before the rule about `drop` for the example programs and the self-host compiler, 1.5 % more for a small program that needs the rule, and 14.5 % more for a generated one with 3,000 functions that let values go in a loop.
  - `E1283` is retired. Codes `E2016` to `E2020`. Examples `examples/core/effect_polymorphism.aic` and `drop_effects.aic` (both print 42 last), `effect_polymorphism_invalid.aic` and `drop_effects_invalid.aic`.
- **5.7** A program declares effects of its own: `pub effect db;`. [Effects](../reference/effects.md#declared-effects) has the rules.
  - *Decisions:* an effect belongs to its module, so equal names in two modules are two effects, and a caller imports the module of the effect. It needs the capability with its name. It does not include other effects, and the names of the language are taken (`E2022`). A function cannot be more visible than its effects (`E2023`).
  - *Checks:* the names in the clauses of methods and of trait methods are now checked too (`E2003`, `E2004`, `E2007`, `E2008`); before, a misspelt effect there passed `liyana check`.
  - *Tools:* the fixes write the name that is right in the file and add the import; rename, hover, `liyana context`, `liyana doc`, `liyana query --kind effect`, `liyana suggest-effects`, `liyana testgen` and the semantic diff know declared effects.
  - *Limit:* methods need no `capabilities`, as before; 5.9 changed that.
  - Codes `E2021` to `E2024`. Example `examples/core/user_effects/` (prints 42 last; `main_invalid.aic` shows the errors).
- **5.8** Programs declare the protocol of a value, and only `std` makes handles. [Memory](../reference/memory.md#values-that-must-be-ended) has the rules.
  - *Shared values:* `close_sender`, `close_receiver`, the joins and `cancel_task` use up the variable that they get, also through a helper function, in one branch or in a part of a struct. A use afterwards is `E1277`. The table with 63 functions behind `E2006`, which saw only a variable in the same function, is gone.
  - *Values that must be ended:* `#[must_end(commit, rollback)]` before a struct or an enum names the methods that end a value. A path that loses one is `E2025` with the code to write, a place where nobody can check the end is `E2026` (a closure, a task, a channel, a `dyn` value), and a wrong list is `E2027`. The attribute changes no generated code.
  - *States:* `Conn[Closed]` and `Conn[Open]` are types with their own methods. The error for a call in the wrong state names the way to the right one, and the help of `E2025` goes through the states to the end.
  - *Closed handles:* no program can write `FileHandle { handle: 0 }`, or read, change or match the number of a handle (`E2102`). The same holds for `Vec.ptr` and `Vec.cap`, and `Vec.len` is read-only. `liyana diag apply-fixes` writes `return 1` for an arm in `main`. JSON, `default`, the derives, `extern` functions, casts and intrinsics gave no handle and are tested.
  - *Accepts:* `async_accept_submit` returns an `AsyncAcceptOp`, whose result is the `TcpStream`. Before, the result was a number, and `net.tcp_stream(number)` made a stream of any number. That function is gone.
  - *Also closed:* the functions of `std.concurrent` that read a stored value by its number were public. A program could read a text as a `Vec` with them.
  - *Decisions:* an error at once and no time with a warning, because each such program worked with a handle that nobody had opened. A handle that several tasks use is in an `Arc`, one that a task gets for good goes through a channel, and a connection that copies of a value share is in a `Mutex`, instead of a second name. The help of the error names the lock and its [recipe](../agent-recipes/memory-ownership.md#share-one-connection). No type of `std` has `#[must_end(..)]`, because their owners close them.
  - *Limits:* a panic calls no method of `#[must_end(..)]`. A program cannot take over a socket that its parent process opened. A folder `std` in a project counted as a part of the library; since then it is the error `E1314`.
  - *Tests:* `tests/must_end_tests.rs`, `tests/std_fields_tests.rs` (reads the closed types from the sources of `std`) and `tests/ownership_tests.rs`.
  - Codes `E2025` to `E2027`; `E2006` and `E1336` are retired. Examples `examples/verify/used_up_values.aic`, `must_end.aic` and `conn_states.aic`, `examples/io/shared_listener.aic` and `shared_connection.aic`, and `used_up_values_invalid.aic`, `must_end_invalid.aic`, `must_end_list_invalid.aic`, `conn_states_invalid.aic`, `conn_protocol_invalid.aic` and `forged_handles_invalid.aic` in `examples/verify/`.
- **5.9** `capabilities { fs }` says that a function can use every file, and one that works on a value has only `effects { fs }`. [ADR 0003](../adr/0003-capabilities.md) has the decision, and [Effects](../reference/effects.md#capabilities) the rules.
  - *Part 1, the rule:* a function needs the clause when it uses a function that has it, also in a method, a closure, a function as a value and a `drop` method. In `std` 190 of 514 functions with effects have it. An `impl` cannot have more than its trait (`E1108`). A clause that is too large is a warning (`E2030`).
  - *Changed programs:* in `examples/` 11 working files got a clause, all by `liyana diag apply-fixes`. 88 functions in 71 files have a clause that is too large now.
  - *Part 2, a directory as a value:* a function with a `Dir` or a `ReadDir` can use the files below this directory only. The operating system checks each name, so `..`, absolute paths and links do not lead out. `fs.open_dir` needs the clause, and `fs.scratch_dir` does not.
  - *Limit:* Windows and Linux before 5.6 have no such check, so both functions return an error there.
  - Code `E2030`. Examples `examples/core/capability_clause.aic` and `examples/io/scoped_directory.aic` (both print 42 last), `capability_clause_invalid.aic` and `scoped_directory_invalid.aic`.

5.1, 5.6, 5.7 and 5.9 can start any time after Wave 0.

After the memory steps, Waves 4 and 5 run in three lanes (decided on 2026-12-24):

- Lane 1: [#477], [#479], [#480], [#478], [#495].
- Lane 2: [#489], [#496], [#490], [#491], [#494].
- Lane 3: [#485], [#482], [#493], [#492], [#497] (design document first, then a decision).

## Wave 6: Before version 1.0

Goal: programs are fast, faults are easy to find, and a new version does not break a program without a warning. It starts after the first release (2.8). The reasons and the measurements are in [the readiness plan](production-readiness-plan.md).

### Performance and memory queue

**First fix the stale check in [#716].** A daemon returned success after an imported external `std.math` became invalid. A fresh check reported `E1022`. Check build invalidation separately. Block wider reuse across requests until this regression passes. Keep the existing work on CI and independent components moving.

The [Linux Memory Gates failure](https://github.com/keaz/aicore/actions/runs/52201413153/job/161425179704) at [7f4563f4](https://github.com/keaz/aicore/commit/7f4563f45f7ce1a190080f6fa699909dfaca1c9b) stopped before the seven programs ran. The zero-reading guard reached main at [e6d94f79](https://github.com/keaz/aicore/commit/e6d94f794f5fd249e5c06d38cb3d19bdf39ad64e). Keep the remaining comparison tests and Linux verification in [#702].

Use priority first within this queue. Step numbers are stable references. Start with an unclaimed, unblocked item. “Requires” and “after” apply to the named step. Coordination means that work may proceed in parallel with separate integration and measurements. Existing claims and the issue tracker determine status.

#### P0 · Correctness and required checks

| Priority | Step | Issue | Deliverable | Dependencies and evidence |
|---|---|---|---|---|
| P0 | 6.37 | [#716] | Invalidate stale daemon checks and builds | Start now. Match fresh diagnostics for changes to external std, including removal and restoration. Test changed build output separately. Blocks broader daemon reuse. |
| P0 | 6.23 | [#702] | Compare reports with zero CPU time safely | The zero guard landed with [#656]. Finish invalid-number and skipped-pair tests and show a measured Linux result. |
| P0 | 3.17 | [#591] | Seven complete paired memory runs in a row | The Linux baseline is in place. Affected runs need the fix in [#702] to reach measurement. Keep valid earlier evidence. |

#### P1 · Measured costs and rollout

| Priority | Step | Issue | Deliverable | Dependencies and evidence |
|---|---|---|---|---|
| P1 | COST-T13 | [#645] | Enable ownership and memory counts separately | [#640] and [#641] landed. Review each check's own findings and demonstrate a seeded failure and recovery before promotion. |
| P1 | SPEED-T15 | [#643] | Require a Linux verdict for all 17 application pairs | [#655] landed. At one stable revision, review three independent reports against the fixed 20% boundary and require a verdict. |
| P1 | 6.24 | [#703] | Locate the extra CPU and memory in full ownership reports | Compare plain, short and full checks. Isolate [#648] and [#653] against their parents before choosing a fix. |
| P1 | 6.25 | [#704] | Bound extra storage for a single pass over split text | After [#650]. Separate whole-file splitting from line reads. Preserve owned results that escape. |
| P1 | 6.26 | [#705] | Explain the fixed-length vector gap in `bodies` | After [#652] and [#653]. Compare fixed and dynamic lengths on both sides. Require a benefit beyond this one program. |
| P1 | 6.38 | [#717] | Bound work and retained space for both deque ends | Start now. Compare view offsets and rebalancing with exact order checks, aliases, drops and sustained churn at bounded RSS. |
| P1 | 6.39 | [#718] | Reuse one regex scan across all matches | Start now. Reuse pattern, input and scratch per scan. Cover captures, empty matches, anchors and Unicode offsets. |
| P1 | 6.40 | [#719] | Build and query dynamic JSON with one validation and ordering pass | Start now. Separate repeated dynamic updates from the typed paths in [#571]. Preserve duplicate-key checks and canonical output. |
| P1 | 6.41 | [#720] | Avoid repeated map and set snapshots during simple drains | Start now. Prefer the existing iterator when safe. Protect intermediate observations and mutation. Coordinate with [#654], [#666] and [#715] only on shared map internals. |
| P1 | 6.42 | [#721] | Measure compiler work and flag scaling regressions | Start now. Integrate [#703] phase events and [#710] pass counts as they land. Keep [#694] separate. Test seeded regressions and recovery. |
| P1 | 6.43 | [#722] | Avoid parsing unused dependencies for each package entry | Start within one request. Preserve error discovery and std trust. Coordinate module resolution with [#716]. |
| P1 | 6.44 | [#723] | Eliminate name-order sensitivity in generic containment | Start now. Use reverse dependencies and test both naming directions, cycles and diagnostic stability. |
| P1 | 6.45 | [#724] | Recheck affected bodies during text inference and recovery | Start now. Count rechecked bodies and compare CLI and editor recovery. Integrate separately from [#723] in the type checker. |
| P1 | 6.46 | [#725] | Reuse validated source and frontend data across editor requests | Requires [#716] before reusing data across requests and [#722] for module invalidation. Include editor overlays, effects, capabilities and dependency edits. Keep [#710] request-local. |
| P1 | 6.47 | [#726] | Avoid redundant work after all objects hit the cache | Profile key construction, link and sign after [#574] and [#657]. Coordinate with [#706]. Any change to daemon artifact reuse requires [#716]. |
| P1 | 6.56 | [#735] | Avoid whole-program clones in lowering | Use [#703] phase separation. Coordinate IR ownership with [#734]. Keep [#706] responsible for downstream partition peaks. |

#### P2 · Targeted optimization and reproducibility

| Priority | Step | Issue | Deliverable | Dependencies and evidence |
|---|---|---|---|---|
| P2 | SPEED-T22 | [#654] | Finish the approved `map.update` change | Check snapshots, re-entry, panic cleanup and scalar overhead. Coordinate map internals with [#666], which covers borrowed reads and nested maps. |
| P2 | 6.27 | [#706] | Lower peak memory of partitioned rebuilds | After [#657]. Verify an observable edit reaches the executable. Preserve object reuse, debugger results and edit latency. |
| P2 | 6.28 | [#707] | Reduce temporary storage for stable sort | After [#649]. Measure live buffers with unique and retained input. Verify equal-key order and cleanup. |
| P2 | 6.29 | [#708] | Measure bytes per live boxed tree node | After [#618] and [#620]. Separate headers, padding and pool occupancy. Preserve the CPU gain. |
| P2 | 6.30 | [#709] | Move elements directly from a consumed vector | [Candidate 6](ownership-optimizations.md#6-a-loop-that-keeps-all-its-items) from [#585]. Match the indexed control and verify cleanup on every exit. |
| P2 | 6.31 | [#710] | Avoid duplicate analysis within one agent request | After [#648]. Coordinate shared frontend changes with [#703]. Keep separate evidence for each revision and editor buffer. |
| P2 | 6.32 | [#711] | Preserve the exact historical 11 program pairs | Recover sources now. Use [#702] for final comparison tests. Keep the reconstructed `lists` set intact. |
| P2 | 6.34 | [#713] | Measure residual vector construction and update CPU | Requires [#711]. Use [#647] counters to distinguish filling, growth, snapshot copies and indexed writes. |
| P2 | 6.48 | [#727] | Reserve safe known-length vector results | Recheck after [#713]. Test output capacity and callback effects in map, zip and enumerate. Require evidence beyond fewer growth requests. |
| P2 | 6.49 | [#728] | Bound comparison work for byte sequences and long needles | Build on [#571]. Retain short-search performance and test binary data, prefixes and reverse search. Coordinate with [#704]. |
| P2 | 6.50 | [#729] | Traverse UTF-8 once without a whole character vector | Start now. Compare indexed access, materialization and sequential UTF-8 scans. Check boundaries and early exits. |
| P2 | 6.51 | [#730] | Reuse temporary input storage without delaying interactive reads | After [#617] and [#650], both landed. Check partial reads, flush, retained output and interactive latency. |
| P2 | 6.52 | [#731] | Remove periodic polling from channel selection | After [#619] and [#655], both landed. Check registration races, timeout, cancellation, fairness and idle CPU. |
| P2 | 6.53 | [#732] | Dispatch readiness to matching operations | Start now. Index socket readiness by generation. Preserve order and close semantics on Linux and macOS. |
| P2 | 6.54 | [#733] | Bound async file and TLS worker overhead | File worker trials can start now. Readiness-based TLS integration needs [#732]. Measure pressure, starvation and live threads. |
| P2 | 6.55 | [#734] | Limit per-name and syntax tree allocations | Profile names and retained bytes now. Coordinate AST ownership with [#722]. Preserve token positions and stable IR. |
| P2 | 6.57 | [#736] | Remove repeated specialization searches | Start now. Preserve stable emission and ambiguity diagnostics. Coordinate shared codegen changes with [#705]. |
| P2 | 6.58 | [#737] | Build debug record layouts once | Start now. Compute each alignment once per type and validate debugger values separately from [#706]. |
| P2 | 6.59 | [#738] | Share ownership indexes across distinct root sets | Requires the [#703] and [#710] baseline. Share immutable graph data only. Keep root-specific solutions separate. |
| P2 | 6.61 | [#740] | Avoid redundant contract proof work | Measure after [#703]. Coordinate with [#735]. Reuse only identical assumptions, preserving first failure and cleanup. |

#### P3 · Experiments requiring safety or performance evidence

| Priority | Step | Issue | Deliverable | Dependencies and evidence |
|---|---|---|---|---|
| P3 | 6.33 | [#712] | Transfer closures only when earlier cleanup is unobservable | [Candidate 5](ownership-optimizations.md#5-closures-that-move) after [#621]. Decide the lifetime rule first. Coordinate last-use changes with [#709]. |
| P3 | 6.35 | [#714] | Explain the peak memory of nested vector rows | Use [#596] and [#647] as controls. Compare growing and reserved rows around allocation boundaries. |
| P3 | 6.36 | [#715] | Account for map index bytes and rebuild peaks | Measure now. Rebase storage changes after [#654] and [#666] if they touch the same representation. |
| P3 | 6.60 | [#739] | Evaluate structured cost evidence against LLVM | After [#703], [#721] and [#735]. Compare structured events to the existing LLVM reader. Require exact agreement on unknowns and verdicts. |
| P3 | 6.62 | [#741] | Measure generic ownership precision | After [#738]. Coordinate specialization with [#736]. Require measured reference traffic and a code-size budget. |
| P3 | 6.63 | [#742] | Measure eligible direct calls and temporary trait boxes | Measure escaping and local receivers separately. Review [#736] and [#741] before adoption. Preserve ABI, fallback and drop behavior. |
| P3 | 6.64 | [#743] | Preserve prefix overflow in optimized reductions | After [#653], already landed. Coordinate with [#705] and [#713]. Prove prefix safety or replay scalar operations with exact panic behavior. |

#### Audit results and parallel work

The 2026-12-28 audit used the Rust reference compiler at `e6d94f79`, a separate local integration snapshot at `f9f8ec56` and isolated std trials on macOS arm64. The machine was busy. These observations guide experiments and do not set CI limits.

| Workstream | Evidence | Order and acceptance |
|---|---|---|
| Incremental check and build | A daemon hit took 170 ms and a comment edit took 1,379 ms on the large demonstrator. The external std defect reproduced on both builds. | Fix [#716] first. Start [#722] within a request. Use both before module reuse in [#725]. Keep the [cost-model rule on reuse](../adr/0004-cost-model.md#9-nothing-is-kept-between-runs). |
| Standard library | Alternating 16,000 pops took 154.72 ms CPU on main and 4.76 ms in a private trial. A larger steady queue grew from 3.20 to 4.22 MiB peak RSS. | Run [#717], [#718], [#719] and [#720] independently. Verify order, aliases, retained space and cleanup. Integrate regex and JSON changes separately because both use the same runtime file. |
| Cumulative work | A 16 KB regex input produced 128 MB of counted copies. At 400 fields dynamic JSON used 164,405 allocations. A 2,000-entry drain allocated 48 MB versus 54 KB with one snapshot. | Track copies, allocations and peak RSS separately. Double the input twice and check actual values and order. Normal map iteration already uses one snapshot. |
| Compiler frontend | With 100 unused modules, load rose from 2.05 to 56.21 ms. Reversing generic names changed type checking from 59.35 to 3.77 ms. Interpolation with an inferred parameter raised it from 11.79 to 33.66 ms. | Start [#721], [#722], [#723] and [#724] together. Give each fixture a deterministic work count. Validate cold and edited diagnostics before accepting a speedup. |
| Reports and files | Full-report CPU fell from 9.79 to 5.01 s on the integration snapshot. Only the program digest differed and both reports had unknown costs. File benchmark output matched while peak RSS fell from 23.41 to 5.81 MiB. | Verify [#703], [#704] and [#710] separately on landed revisions. Use the new report baseline for [#735], [#738] and [#740]. Keep the current reader as the reference for [#739]. |
| Native backend | With all objects reused, the unchanged build still performed key, link and signing work. LLVM emission with 1,024 fields took 25.04 ms with debug data and 1.22 ms without. | Profile [#726] independently from [#706]. Run [#736] and [#737] with deterministic symbol and debugger checks. Recheck output after actual edits and preserve signing. |
| Generated programs and runtime | Reserving a two-million-item map result halved vector growth requests without a measurable CPU gain. Networking and dispatch candidates have source evidence only. | Keep [#713] focused on checked loop cost and [#727] on result storage. Establish a workload benefit before changing scheduling, ownership specialization, dispatch or arithmetic. Preserve first-panic location and exact drops. |

Use one warm-up, matched inputs and outputs, repeated medians and spread on quiet Linux and macOS hosts. Time release builds separately from instrumentation. Measure p50 and p95 for agent requests, and tail latency under load for concurrency. For each speculative change, publish the tested decision even when the existing implementation wins.

#### Which results count

- **Memory production gate** — Follow [the full-run rules](../verification-quality/memory-gates.md#what-a-full-run-is) for [#591]. Each pair needs the same commit on Linux and macOS, fresh seeds, complete soak and sanitizer evidence, and a measured pass on Linux x86-64. At least one pair must run on GitHub. A push job cannot add a night or reset the streak.
- **Ownership and counts** — Update [the gate record](../verification-quality/memory-gate-record.md) for [#645]. Ownership needs 14 consecutive days without a false finding. Counts has its own promotion decision. Missing evidence cannot qualify either check. A local enforced pass alone does not enable CI enforcement.
- **Application speed** — [#643] uses [the application gate](../verification-quality/program-speed.md) and its own baseline. Its result does not affect [#591]. The [Rust comparisons](../verification-quality/rust-comparison.md) support investigations. Keep checked and release Rust separate and aggregate only complete, matching sets.

#### Measurement and integration

The comparison of `bdbbed49` with `7f4563f4` used macOS arm64, Apple clang 21 and Rust 1.100.1 under variable load. The 17 core programs went from 1.262× to 1.032× Rust release CPU. The wider run excluded the TCP server, so it covers 20 of 21 programs. The historical 11 use checked Rust O2 and user CPU. For the wider comparison, each factor is the median of 11 paired total CPU ratios after warmup, then the geometric mean across programs. These observations guide triage. They do not change a CI limit.

| Signal | Observation | Next decision |
|---|---|---|
| Full ownership report | CPU 5.31 → 9.35 s, peak 420 → 468 MiB | [#703] separates phases before attributing the increase. |
| Debug-info body edit | Wall 22.78 → 7.52 s, peak 595 → 784 MiB | [#706] keeps the speedup while reducing storage. |
| `files`, `sort`, `trees` | Peak 23.41, 25.88 and 8.09 MiB against Rust 5.97, 19.41 and 4.03 MiB | [#704], [#707] and [#708] measure live data and temporary space separately. |
| `bodies` and `tasks` | 3.15× and 3.18× Rust release CPU. A second run gave 3.23× and 3.27×. | [#705] isolates code generation. [#655] separates scheduling from channel cost. |

Repeat timings on a quiet host with matched inputs, output checks, raw samples and spread. The compiler figures use only three measured trials after warmup. Measure allocation and reference traffic in separate instrumented runs. Preserve checked arithmetic, alias behavior, panic locations and destruction order. Keep the checked Rust controls for `collatz`, `updates` and `closures` before attributing a gap to ownership.

Work on different components can proceed in parallel. Integrate overlapping changes separately and repeat the affected measurements after each merge. The [speed plan](rust-speed-plan.md) records earlier trials. The future compiler's performance gate remains [#694] under [#659].

### Completed Wave 6 work

Items 6.1 to 6.22 are closed. The table and implementation notes below record their original order.

The later channel payload change [#655] landed in [bf6a96a2](https://github.com/keaz/aicore/commit/bf6a96a2). Its successor [#731] covers waiting on multiple receivers. The [#643] baseline can proceed independently.

| # | Item | Issue | Size | Needs |
|---|---|---|---|---|
| 6.1 | Speed test against the last version | [#564] | S-M | – |
| 6.2 | Inline access to `Vec`, `Bytes` and `String` | [#565] | M | 6.1 |
| 6.3 | Prepared runtime, optimization across the runtime | [#566] | M | 2.22, 6.1 |
| 6.4 | Lines in stack traces, variables in the debugger | [#567] | L | – |
| 6.5 | An enum is as large as its largest variant | [#568] | L | 6.1 |
| 6.6 | A constant as a pattern | [#569] | S | – |
| 6.7 | JSON errors name the field, other names for fields | [#570] | M | – |
| 6.8 | Faster sort, JSON and strings (growing text is 2.34) | [#571] | M | 6.1 to 6.3 |
| 6.9 | Real documentation for `std`, two functions for editors | [#572] | L | 2.14 to 2.16, 2.19 |
| 6.10 | A policy for language versions | [#573] | M | – |
| 6.11 | Reuse the results of the last build | [#574] | L | 2.17, 2.22 |
| 6.12 | `liyana check` runs functions without effects and tries their contracts | [#586] | M | – |
| 6.13 | `liyana diff --behavior` compares the results of two versions | [#587] | M | 6.12 |
| 6.14 | `#[allocation_limit(N)]` (was 2.31) | [#583] | L | 2.27, 2.29 |
| 6.15 | Reserve the size of a list before a loop, and explain when not | [#596] | M-L | 6.1 |
| 6.16 | Less memory at the moment when a list grows | [#595] | L | 6.1 |
| 6.17 | Writes to a file go through a buffer | [#617] | S | – |
| 6.18 | An allocator for small blocks in the runtime | [#618] | M-L | 6.3 |
| 6.19 | Channels wake only who waits, sockets read without a `poll` before | [#619] | S-M | – |
| 6.20 | A `Box` with one owner ends the short way | [#620] | S | – |
| 6.21 | A callback borrows what its result cannot hold | [#621] | M | – |
| 6.22 | A local remembers that it is the only owner | [#622] | M | – |

- **6.3, 6.5, 6.8 and 6.17 to 6.22** are the steps of [the plan for the speed of Rust](rust-speed-plan.md), which the user accepted on 2026-12-26. Its order is: the first part of 6.8, 6.3, sort in 6.8, 6.20, 6.19, 6.21, 6.22, 6.17, 6.18, the last part of 6.8, and 6.5.
- **6.17** The user chose a buffer. The documentation of `std.fs` says this before the first release.
- **6.10** The user accepted the policy for language versions on 2026-12-26.

- **6.6** Done. A constant with an integer type, `Bool`, `Char` or `String` is a pattern, alone, at the ends of a range, and with the path of a module or a type. [Pattern matching](../reference/pattern-matching.md#constants-as-patterns) has the rules.
  - *Checks:* the values of the constants count for missing arms, for arms that are never reached and for empty ranges. The checker compares the arms of such a `match` after it knows all constants (`src/typecheck/constant_patterns.rs`).
  - *Decisions:* the first letter decides, as before: a name alone with a small letter is a new variable, and a name with a capital letter never is one. So a misspelled constant is an error with the right name, and not a warning. The type of the matched value decides between a constant and a variant of the same name. `T::SIZE` is no pattern, because its value is another one for each type.
  - Codes `E1393` and `E1394`. Examples `examples/core/constant_patterns.aic` (prints 42 last) and `examples/core/constant_patterns_invalid.aic`.

- **6.14** Done, in a smaller form that the user chose on 2026-12-27: `#[allocation_limit(N)]` stands on a `#[test]`, and `liyana test` compares `N` with the counts of the run. There is no proved limit. [ADR 0004](../adr/0004-cost-model.md#8-a-limit-in-bytes-is-measured-and-not-proven) has the measurements, and [Memory](../reference/memory.md#allocation_limit) the rules.
  - *Cost:* none for other tests. The tests with a limit are a program of their own.
  - *Decisions:* a property has no limit. A thread that still runs at the end of the test is an error. The first reason to fail stays the first one in the message.
  - Codes `E1387` to `E1389`. Examples `examples/test/allocation_limit.aic` and `examples/test/allocation_limit_exceeded.aic`.

- **6.4** Done. `liyana build --debug-info` gives a debugger the parameters and local variables with their types, and a stack trace has the file, the line and the column of each call. [Debugging](../debugging.md) has the details.
  - *Traces:* the program reads its own line table (`src/codegen/runtime/trace_lines.c`), so nothing has to be installed. A missing, cut or changed table gives a trace without lines and changes nothing else.
  - *Variables:* structs, enums, `String`, `Vec`, tuples, closures and boxes have named parts. The layouts are in one file, `src/codegen/debug_types.rs`, and a test compares them with those of clang. A script in the debug information shows texts, elements and the variant of an enum, after the user allows it.
  - *Decisions:* with an optimization level from 1 on, only a variable that is one number or one address has a value, because a debugger can show 0 for a part of a larger value that LLVM removed. The names in a trace are those of the program and not of the source.
  - *Defect fixed on the way:* a release build lost all lines of the functions that LLVM made a part of `main`.
  - *Limits:* a value that moved can still show under its old name. `print` in a debugger knows the rules of C only. WebAssembly has no trace.
  - *Cost:* none without `--debug-info`; the programs have the same bytes. No diagnostic codes. Example `examples/ops/stack_trace/`. `make debugger-check` runs the tests with lldb or gdb.

- **6.7** Done. An error of `std.json` says where it is, such as `notes[2].title`, and `#[name("userId")]` gives a field another name in written data. [JSON Forms of Types](../reference/json.md) has the rules.
  - *Error:* five variants of `JsonError` have the path as a value, and `UnknownVariant` has it before its text. The path has only names and positions, and never a value of the text. A name that comes from outside, the key of a map, is written with escapes and cut.
  - *Cost:* none without an error. The path is made on the way out of the functions that failed (`src/codegen/generator_json_path.rs`), and a test counts the allocations.
  - *Decisions:* the attribute is for fields with a name only. On a variant it stays `E1376`, so that a later version can add it.
  - *For every program:* a pattern or a value without the value that its variant has now is an error with the new form in its help, and `liyana diag apply-fixes` corrects the pattern.
  - Codes `E1395` and `E1396`. Examples `examples/data/json_field_names.aic` (prints 42 last) and `examples/data/json_field_names_invalid.aic`.

## Wave 7: Programs that cannot stop

Goal: a package can say that no overflow, no bad index and no broken contract stops it, and the compiler proves this in each build. It starts after the first release (2.8). It only adds something, so it does not block version 1.0 and can run next to Wave 6. The measurements and the design are in [the proposal](compile-time-proofs-proposal.md). The numbers there come from a trial compiler.

| # | Item | Issue | Size | Needs |
|---|---|---|---|---|
| 7.1 | `liyana check --show-checks`: the list of open places | [#607] | M | – |
| 7.2 | The proofs know the length of a list, a text and bytes | [#608] | M | 7.1 |
| 7.3 | `ensures` clauses about lengths in `std` | [#609] | M | 7.2 |
| 7.4 | The proofs know the limits of a loop, `Bool` results, `&` and `%` | [#610] | M | 7.2 |
| 7.5 | `panic = "deny"` for a package, and `#[may_panic]` | [#611] | M | 7.1 to 7.4 |
| 7.6 | `liyana check --trust`: what a program believes without a proof | [#612] | S | 7.5 |
| 7.7 | `#[no_panic]` | [#613] | M | 7.1 to 7.4 |
| 7.8 | Contracts of `extern` functions | [#614] | S | 7.1 |
| 7.9 | `z3` gives input that breaks an operation, and proposes a clause | [#615] | M | 7.1 |

- `liyana init` does not switch the strict form on. This is decided again when agents have written ten programs in it.
- [#653] uses proved ranges to omit redundant overflow checks for addition and subtraction. Unproved operations retain their checks. The [speed plan](rust-speed-plan.md#what-did-not-work) records why the index-check experiment was dropped.

## Diagnostic code blocks

Codes collided when parallel branches each took "the next free code". Each open item below owns a block. Take codes from your block in order and register only the ones you emit; unused codes stay unregistered. An item without a block, or one that runs out, takes the lowest unassigned code in the right range and adds a row to this table in its branch. A conflict on this table means two branches claimed the same codes.

Subsystem ranges are defined in `docs/diagnostic-codes.md`. The parser range `E1001` to `E1099` is full: new syntax errors use the type checker range, as #457 and #458 did. New `E5xxx` codes are allowed only as internal backstops (check/build parity policy).

| Range | Owner |
|---|---|
| `E1111` | a name declared twice in one parameter list (no issue) |
| `E1314`-`E1319` | [#445] parity gaps (1.1) |
| `E1320`-`E1321` | [#486] checked arithmetic (1.3) |
| `E1322`-`E1326` | [#466] parse errors (2.2) |
| `E1327`-`E1331` | [#471] moves (3.2) |
| `E1332`-`E1336` | [#472] references and borrows (3.4) |
| `E1337`-`E1339` | [#473] `Box` and recursive types (3.3); `E1339` is not used |
| `E1340`-`E1341` | [#474] panic boundary (3.5) |
| `E1342`-`E1344` | [#477] default methods (4.2); `E1343` and `E1344` are not used |
| `E1345`-`E1348` | [#478] associated items (4.5) |
| `E1349`-`E1350` | [#479] supertraits (4.3) |
| `E1351`-`E1354` | [#480] generic and blanket impls (4.4); `E1354` is not used |
| `E1355`-`E1357` | [#481] core traits (4.1) |
| `E1358`-`E1360` | [#482] derive (4.6) |
| `E1361`-`E1362` | [#483] generic map keys (4.7) |
| `E1363`-`E1364` | [#484] concurrency payloads (4.9) |
| `E1365`-`E1366` | [#485] error conversion (4.8); `E1366` is not used |
| `E1367`-`E1369` | [#494] refinement types and newtypes (5.4) |
| `E1370` | [#466] parse errors (2.2): `dyn` object safety, split from `E1214` |
| `E1371` | [#487] `total` on a declaration that cannot be total (2.3) |
| `E1372`-`E1375` | 3.10 (MEM-T11, no issue yet): `#[no_share]`; `E1374`: a call of a `drop` method; `E1375`: `Drop` for a type that cannot have it |
| `E1376` | attributes that would do nothing (no issue) |
| `E1377` | a struct literal without parentheses before a block (no issue) |
| `E1378`-`E1380` | [#549] (2.9): a function changes a value of its caller |
| `E1381` | code with too many levels, and types that are too large (no issue) |
| `E1382`-`E1386` | [#579] (2.27): `#[no_alloc]`, `#[no_copy]` and `#[no_rc]` |
| `E1387`-`E1389` | [#583] (6.14): `#[allocation_limit(N)]` |
| `E1390`-`E1392` | [#613] (7.7): `#[no_panic]` |
| `E1393`-`E1394` | [#569] (6.6): constants as patterns |
| `E1395`-`E1396` | [#570] (6.7): another name for a field |
| `E1395`-`E1399` | unassigned |
| `E2010`-`E2011` | [#488] `extern` effects (1.4) |
| `E2012`-`E2015` | [#487] `panic` and `diverge` effects (2.3) |
| `E2016`-`E2020` | [#492] effect polymorphism (5.6) |
| `E2021`-`E2024` | [#493] user-declared effects (5.7) |
| `E2025`-`E2029` | [#495] typestate (5.8) |
| `E2030`-`E2034` | [#497] capabilities as values (5.9) |
| `E2035`-`E2099` | unassigned |
| `E4006`-`E4009` | [#489] SMT verification (5.1) |
| `E4010`-`E4014` | [#490] contract language (5.2) |
| `E4015`-`E4017` | [#491] trait contracts (5.3) |
| `E4018`-`E4020` | [#551] (2.11): clauses and tests that say nothing |
| `E4021`-`E4025` | [#611] (7.5): `panic = "deny"` and `#[may_panic]` |
| `E4026`-`E4028` | [#586] (6.12): functions that fail when `liyana check` runs them |
| `E4029` | [#615] (7.9): input that breaks an operation, from `z3` |
| `E4030`-`E4099` | unassigned |
| `E5038` | [#507] f-string `let` parity (2b.4): codegen backstop for a `let` initializer that fails without a diagnostic |
| `E5039` | no `main` in the entry file of an executable |
| `E5040` | a program with TLS and no OpenSSL at build time |
| `E5041` | a program with C code under a sandbox policy that denies something |
| `E5042` | [#809] the output of a build is a folder |
| `E6008` | [#550] (2.10): an unused result of a call that does nothing else |
| `E6009` | [#550] (2.10): an ignored `Result` |
| `E2132`-`E2134` | [#557] packages from git |
| `E2135`-`E2137`, `E6010` | [#573] the language of a package and the unstable parts of `std` that it uses |
| `E2138` | [#773] a file of the project with both of its names |
| `E0012`+, `E1112`-`E1199`, `E2139`+, `E5043`+, `E6011`+ | unassigned (lexer, resolver, packages, codegen backstops, std policy) |

## Conflict hot spots

Most items change some of these files, so rebase daily while you work on them:

- `src/typecheck.rs`, `src/parser.rs`, `src/ast.rs`, `src/ir.rs`, `src/formatter.rs`, `src/driver.rs`
- `src/codegen/generator_core.rs`, `src/codegen/mod.rs`
- `src/diagnostic_codes.rs`
- `docs/maintainer/implementation/`: only the page of the part that you change, `tests/execution_tests.rs`, `tests/golden_tests.rs`

## Exit criteria

The roadmap's exit criteria and the waves that meet them:

| Exit criterion | Waves |
|---|---|
| No known silent-wrong-result bugs, and `liyana check` passing implies `liyana build` succeeds | 0, 1, 2b |
| Heap memory is reclaimed and long-running services run in bounded memory | 1 (channel slots), 3 |
| The core constructs of the SYNTAX, MEM and TRAIT epics are available | 0, 3, 4 |
| Contracts are checked at call sites, arithmetic is checked, and effects are polymorphic | 1, 5 |
| CI is green on Linux, macOS and Windows, docs match the implementation, and a tagged release exists | 0, 2 |

[#420]: https://github.com/keaz/aicore/issues/420
[#421]: https://github.com/keaz/aicore/issues/421
[#423]: https://github.com/keaz/aicore/issues/423
[#429]: https://github.com/keaz/aicore/issues/429
[#430]: https://github.com/keaz/aicore/issues/430
[#444]: https://github.com/keaz/aicore/issues/444
[#445]: https://github.com/keaz/aicore/issues/445
[#446]: https://github.com/keaz/aicore/issues/446
[#463]: https://github.com/keaz/aicore/issues/463
[#464]: https://github.com/keaz/aicore/issues/464
[#465]: https://github.com/keaz/aicore/issues/465
[#466]: https://github.com/keaz/aicore/issues/466
[#467]: https://github.com/keaz/aicore/issues/467
[#468]: https://github.com/keaz/aicore/issues/468
[#469]: https://github.com/keaz/aicore/issues/469
[#470]: https://github.com/keaz/aicore/issues/470
[#471]: https://github.com/keaz/aicore/issues/471
[#472]: https://github.com/keaz/aicore/issues/472
[#473]: https://github.com/keaz/aicore/issues/473
[#474]: https://github.com/keaz/aicore/issues/474
[#475]: https://github.com/keaz/aicore/issues/475
[#476]: https://github.com/keaz/aicore/issues/476
[#477]: https://github.com/keaz/aicore/issues/477
[#478]: https://github.com/keaz/aicore/issues/478
[#479]: https://github.com/keaz/aicore/issues/479
[#480]: https://github.com/keaz/aicore/issues/480
[#481]: https://github.com/keaz/aicore/issues/481
[#482]: https://github.com/keaz/aicore/issues/482
[#483]: https://github.com/keaz/aicore/issues/483
[#484]: https://github.com/keaz/aicore/issues/484
[#485]: https://github.com/keaz/aicore/issues/485
[#486]: https://github.com/keaz/aicore/issues/486
[#487]: https://github.com/keaz/aicore/issues/487
[#488]: https://github.com/keaz/aicore/issues/488
[#489]: https://github.com/keaz/aicore/issues/489
[#490]: https://github.com/keaz/aicore/issues/490
[#491]: https://github.com/keaz/aicore/issues/491
[#492]: https://github.com/keaz/aicore/issues/492
[#493]: https://github.com/keaz/aicore/issues/493
[#494]: https://github.com/keaz/aicore/issues/494
[#495]: https://github.com/keaz/aicore/issues/495
[#496]: https://github.com/keaz/aicore/issues/496
[#497]: https://github.com/keaz/aicore/issues/497
[#498]: https://github.com/keaz/aicore/issues/498
[#499]: https://github.com/keaz/aicore/issues/499
[#500]: https://github.com/keaz/aicore/issues/500
[#501]: https://github.com/keaz/aicore/issues/501
[#502]: https://github.com/keaz/aicore/issues/502
[#503]: https://github.com/keaz/aicore/issues/503
[#504]: https://github.com/keaz/aicore/issues/504
[#505]: https://github.com/keaz/aicore/issues/505
[#506]: https://github.com/keaz/aicore/issues/506
[#507]: https://github.com/keaz/aicore/issues/507
[#508]: https://github.com/keaz/aicore/issues/508
[#509]: https://github.com/keaz/aicore/issues/509
[#510]: https://github.com/keaz/aicore/issues/510
[#511]: https://github.com/keaz/aicore/issues/511
[#512]: https://github.com/keaz/aicore/issues/512
[#513]: https://github.com/keaz/aicore/issues/513
[#514]: https://github.com/keaz/aicore/issues/514
[#515]: https://github.com/keaz/aicore/issues/515
[#516]: https://github.com/keaz/aicore/issues/516
[#517]: https://github.com/keaz/aicore/issues/517
[#518]: https://github.com/keaz/aicore/issues/518
[#519]: https://github.com/keaz/aicore/issues/519
[#520]: https://github.com/keaz/aicore/issues/520
[#521]: https://github.com/keaz/aicore/issues/521
[#535]: https://github.com/keaz/aicore/issues/535
[#544]: https://github.com/keaz/aicore/issues/544
[#545]: https://github.com/keaz/aicore/issues/545
[#549]: https://github.com/keaz/aicore/issues/549
[#550]: https://github.com/keaz/aicore/issues/550
[#551]: https://github.com/keaz/aicore/issues/551
[#552]: https://github.com/keaz/aicore/issues/552
[#553]: https://github.com/keaz/aicore/issues/553
[#554]: https://github.com/keaz/aicore/issues/554
[#555]: https://github.com/keaz/aicore/issues/555
[#556]: https://github.com/keaz/aicore/issues/556
[#557]: https://github.com/keaz/aicore/issues/557
[#558]: https://github.com/keaz/aicore/issues/558
[#559]: https://github.com/keaz/aicore/issues/559
[#560]: https://github.com/keaz/aicore/issues/560
[#561]: https://github.com/keaz/aicore/issues/561
[#562]: https://github.com/keaz/aicore/issues/562
[#563]: https://github.com/keaz/aicore/issues/563
[#564]: https://github.com/keaz/aicore/issues/564
[#565]: https://github.com/keaz/aicore/issues/565
[#566]: https://github.com/keaz/aicore/issues/566
[#567]: https://github.com/keaz/aicore/issues/567
[#568]: https://github.com/keaz/aicore/issues/568
[#569]: https://github.com/keaz/aicore/issues/569
[#570]: https://github.com/keaz/aicore/issues/570
[#571]: https://github.com/keaz/aicore/issues/571
[#572]: https://github.com/keaz/aicore/issues/572
[#573]: https://github.com/keaz/aicore/issues/573
[#574]: https://github.com/keaz/aicore/issues/574
[#575]: https://github.com/keaz/aicore/issues/575
[#576]: https://github.com/keaz/aicore/issues/576
[#577]: https://github.com/keaz/aicore/issues/577
[#578]: https://github.com/keaz/aicore/issues/578
[#579]: https://github.com/keaz/aicore/issues/579
[#580]: https://github.com/keaz/aicore/issues/580
[#581]: https://github.com/keaz/aicore/issues/581
[#582]: https://github.com/keaz/aicore/issues/582
[#583]: https://github.com/keaz/aicore/issues/583
[#584]: https://github.com/keaz/aicore/issues/584
[#585]: https://github.com/keaz/aicore/issues/585
[#586]: https://github.com/keaz/aicore/issues/586
[#587]: https://github.com/keaz/aicore/issues/587
[#597]: https://github.com/keaz/aicore/issues/597
[#598]: https://github.com/keaz/aicore/issues/598
[#599]: https://github.com/keaz/aicore/issues/599
[#600]: https://github.com/keaz/aicore/issues/600
[#601]: https://github.com/keaz/aicore/issues/601
[#602]: https://github.com/keaz/aicore/issues/602
[#606]: https://github.com/keaz/aicore/issues/606
[#595]: https://github.com/keaz/aicore/issues/595
[#596]: https://github.com/keaz/aicore/issues/596
[#607]: https://github.com/keaz/aicore/issues/607
[#608]: https://github.com/keaz/aicore/issues/608
[#609]: https://github.com/keaz/aicore/issues/609
[#610]: https://github.com/keaz/aicore/issues/610
[#611]: https://github.com/keaz/aicore/issues/611
[#612]: https://github.com/keaz/aicore/issues/612
[#613]: https://github.com/keaz/aicore/issues/613
[#614]: https://github.com/keaz/aicore/issues/614
[#615]: https://github.com/keaz/aicore/issues/615
[#617]: https://github.com/keaz/aicore/issues/617
[#618]: https://github.com/keaz/aicore/issues/618
[#619]: https://github.com/keaz/aicore/issues/619
[#620]: https://github.com/keaz/aicore/issues/620
[#621]: https://github.com/keaz/aicore/issues/621
[#622]: https://github.com/keaz/aicore/issues/622
[#591]: https://github.com/keaz/aicore/issues/591
[#604]: https://github.com/keaz/aicore/issues/604
[#640]: https://github.com/keaz/aicore/issues/640
[#641]: https://github.com/keaz/aicore/issues/641
[#643]: https://github.com/keaz/aicore/issues/643
[#645]: https://github.com/keaz/aicore/issues/645
[#647]: https://github.com/keaz/aicore/issues/647
[#648]: https://github.com/keaz/aicore/issues/648
[#649]: https://github.com/keaz/aicore/issues/649
[#650]: https://github.com/keaz/aicore/issues/650
[#652]: https://github.com/keaz/aicore/issues/652
[#653]: https://github.com/keaz/aicore/issues/653
[#654]: https://github.com/keaz/aicore/issues/654
[#655]: https://github.com/keaz/aicore/issues/655
[#656]: https://github.com/keaz/aicore/issues/656
[#657]: https://github.com/keaz/aicore/issues/657
[#659]: https://github.com/keaz/aicore/issues/659
[#666]: https://github.com/keaz/aicore/issues/666
[#694]: https://github.com/keaz/aicore/issues/694
[#702]: https://github.com/keaz/aicore/issues/702
[#703]: https://github.com/keaz/aicore/issues/703
[#704]: https://github.com/keaz/aicore/issues/704
[#705]: https://github.com/keaz/aicore/issues/705
[#706]: https://github.com/keaz/aicore/issues/706
[#707]: https://github.com/keaz/aicore/issues/707
[#708]: https://github.com/keaz/aicore/issues/708
[#709]: https://github.com/keaz/aicore/issues/709
[#710]: https://github.com/keaz/aicore/issues/710
[#711]: https://github.com/keaz/aicore/issues/711
[#712]: https://github.com/keaz/aicore/issues/712
[#713]: https://github.com/keaz/aicore/issues/713
[#714]: https://github.com/keaz/aicore/issues/714
[#715]: https://github.com/keaz/aicore/issues/715
[#716]: https://github.com/keaz/aicore/issues/716
[#717]: https://github.com/keaz/aicore/issues/717
[#718]: https://github.com/keaz/aicore/issues/718
[#719]: https://github.com/keaz/aicore/issues/719
[#720]: https://github.com/keaz/aicore/issues/720
[#721]: https://github.com/keaz/aicore/issues/721
[#722]: https://github.com/keaz/aicore/issues/722
[#723]: https://github.com/keaz/aicore/issues/723
[#724]: https://github.com/keaz/aicore/issues/724
[#725]: https://github.com/keaz/aicore/issues/725
[#726]: https://github.com/keaz/aicore/issues/726
[#727]: https://github.com/keaz/aicore/issues/727
[#728]: https://github.com/keaz/aicore/issues/728
[#729]: https://github.com/keaz/aicore/issues/729
[#730]: https://github.com/keaz/aicore/issues/730
[#731]: https://github.com/keaz/aicore/issues/731
[#732]: https://github.com/keaz/aicore/issues/732
[#733]: https://github.com/keaz/aicore/issues/733
[#734]: https://github.com/keaz/aicore/issues/734
[#735]: https://github.com/keaz/aicore/issues/735
[#736]: https://github.com/keaz/aicore/issues/736
[#737]: https://github.com/keaz/aicore/issues/737
[#738]: https://github.com/keaz/aicore/issues/738
[#739]: https://github.com/keaz/aicore/issues/739
[#740]: https://github.com/keaz/aicore/issues/740
[#741]: https://github.com/keaz/aicore/issues/741
[#742]: https://github.com/keaz/aicore/issues/742
[#743]: https://github.com/keaz/aicore/issues/743
[#773]: https://github.com/keaz/aicore/issues/773
[#809]: https://github.com/keaz/aicore/issues/809
