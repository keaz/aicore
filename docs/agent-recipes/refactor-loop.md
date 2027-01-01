# Refactor Loop Recipe

*For AI agents that write Liyana programs.*

## Goal

Perform behavior-preserving refactors while keeping deterministic formatting and build outputs.

## Protocol Example

- Check envelope: `examples/agent/protocol_check.json`
- Build envelope: `examples/agent/protocol_build.json`
- Comparison of the results: `examples/agent/protocol_behavior_diff.json`

## Workflow

1. Enforce formatting stability.
2. Re-check type/effect/contracts invariants.
3. Compare the results of the changed functions with those of the old version: `liyana diff --behavior <old> <new> --json`.
4. Decide about each entry (see [change, compare, decide](../agent-tooling/commands/liyana-diff.md#change-compare-decide)):
   - `different`: a refactoring must not have one. The arguments in `example` show it; repair the code and compare again.
   - `equal`: proved, nothing to do.
   - `no_difference`, `same_when_both_return` and `not_compared`: no proof. Test these functions, and name them in the review.
5. Emit a non-executable artifact for ABI-safe review.

## Fallback Behavior

- If format check fails: run formatter and restart the loop.
- If check fails: isolate changed files and re-run only affected commands.
- If the comparison has `ok: false`: a version has errors, and nothing was compared. `error.message` says which one.
- If artifact build fails: reduce scope and split refactor into smaller commits.

## Docs Test

<!-- docs-test:start -->
liyana fmt examples/agent/lsp_workspace/src/main.liy --check
liyana check examples/agent/lsp_workspace/src/main.liy
liyana diff --behavior examples/e7/behavior_diff_v1.liy examples/e7/behavior_diff_v2.liy --json
liyana build examples/agent/lsp_workspace/src/main.liy --artifact lib -o target/agent-recipes/librefactor-loop.a
<!-- docs-test:end -->
