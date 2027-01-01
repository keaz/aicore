# `liyana lsp` Agent Guide

*For AI agents that write Liyana programs.*

Related docs:
- [Agent-First Liyana Command Playbook](../liyana-command-playbook.md)
- [`docs/cli-contract.md`](../../cli-contract.md)
- [`examples/agent/lsp_workflow.json`](../../../examples/agent/lsp_workflow.json)
- [`src/lsp.rs`](../../../src/lsp.rs)

## What it does

`liyana lsp` starts the Liyana language server over stdio using JSON-RPC 2.0.

Implementation source: [`src/lsp.rs`](../../../src/lsp.rs).

## Editing more than one file

Send the current full text on open and change. Diagnostics and fixes use the
positions in those buffers, including edits to another open module. A save
can include the new text. Closing a document clears its diagnostics and
returns subsequent queries to the copy on disk.

The server can share one checked program across requests. Before reuse it
checks the overlay and the current package, dependencies, workspace, lock
and selected standard library. A change to any of them causes a new check
of callers, even if a function kept its signature. A loose file or a small
program can be cheaper to check again. Ownership and cost queries still
run their own analyses.

## When to use

Use `liyana lsp` for long-lived interactive workflows:

- live diagnostics while editing
- hover/definition/completion driven refactors
- code actions and formatting inside editor loops

## When not to use

- CI and deterministic one-shot validation (prefer `liyana check --json`, `liyana fmt --check`).
- Batch automation that does not need interactive editor state.

## Startup

```bash
liyana lsp
```

Clients should send `initialize`, then `initialized`, then normal text-document requests.

Minimal client launch config (stdio):

```json
{
  "command": "liyana",
  "args": ["lsp"],
  "transport": "stdio"
}
```

Minimal initialize request shape:

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "initialize",
  "params": {
    "rootUri": "file:///workspace"
  }
}
```

## Implemented capability surface

From the server `initialize` response:

- `textDocumentSync` (`openClose`, incremental `change`, `save`)
- `hoverProvider`
- `definitionProvider`
- `referencesProvider`
- `signatureHelpProvider` (trigger characters: `(` and `,`)
- `documentSymbolProvider`
- `workspaceSymbolProvider`
- `documentFormattingProvider`
- `completionProvider` (trigger characters: `.`, `:`, `#`, and `[`)
- `renameProvider`
- `codeActionProvider`
- `semanticTokensProvider` (full)
- `inlayHintProvider`
- `callHierarchyProvider`
- `foldingRangeProvider`
- `selectionRangeProvider`

Attribute-specific support:

- Semantic decorator tokens for `#[...]` attributes, including multi-line attribute forms.
- Hover help for each attribute that the compiler knows. For another name, the help says that it is `E1376`.
- Snippet completions for the same attributes: `test`, `should_panic`, `property`, `allocation_limit`, `no_share`, `no_alloc`, `no_copy`, `no_rc`, `no_panic`, `may_panic`, `must_end`, `derive` and `name`.
- Selection and folding ranges include attribute spans where they are present in source.

References and arguments:

- `textDocument/references` gives the uses of one declaration in all files of the project, with the text of the open files. It leaves out a name that the compiler cannot resolve. So an empty or short answer in a project with errors is no proof that nothing uses the declaration. See `docs/ide-integration.md`, "Find all references".
- `textDocument/signatureHelp` gives the signature of the function that a call names, also while the call is not complete. A client with `labelOffsetSupport` gets the places of the parameters, and another one their texts.

Rename:

- Hover, go-to-definition and rename use the compiled program, so equal names of several modules stay apart.
- A rename changes all uses of one declaration or nothing. When it cannot be sure, the answer is the error `-32803` with the reason. Do not fall back to a text replacement then: correct the named place first. See `docs/ide-integration.md`, "Rename".

## Inlay hint settings

Supports configuration updates via `workspace/didChangeConfiguration`:

- `settings.liyana.inlayHints.typeAnnotations` (bool)
- `settings.liyana.inlayHints.effectAnnotations` (bool)
- `settings.liyana.inlayHints.contractAnnotations` (bool)

The server also reads these and the next setting under their former name, `settings.aic`. When both are there, the one under `liyana` counts.

## Costs in the hover text

`liyana.hover.ownership` (bool, off by default) adds what a call of the function costs, and whether its promises such as `#[no_alloc]` hold: the facts of [`liyana context --ownership`](../../cli-contract.md#costs-in-liyana-context-and-liyana-query).

- Send it in `initialize` as `initializationOptions.liyana.hover.ownership`, or later as `settings.liyana.hover.ownership` in `workspace/didChangeConfiguration`.
- A server that knows the option answers `initialize` with `capabilities.experimental.liyana.hover.ownership`, and with the same under `aic`. A client that does not send it gets the answers as before.
- The server needs the code of the whole program for this, so such a hover takes longer.

## Troubleshooting

- No diagnostics:
  - Ensure client sends `textDocument/didOpen` and `textDocument/didChange` with full text updates.
  - Look at the diagnostics of `liyana.toml`: with an error there (`E2128`, `E2130`) the files of the program are not checked.
- Wrong module resolution:
  - Ensure `rootUri` points at workspace root containing `liyana.toml` and imports.
- Non-deterministic local editor state:
  - Re-check with `liyana check <entry> --json` as canonical confirmation.
- Formatting/code-action mismatch:
  - Verify the client supports `textDocument/formatting` and `textDocument/codeAction`.
  - Re-run `liyana fmt <entry> --check` and `liyana check <entry> --json` to confirm canonical backend behavior.

## Deterministic agent loop handoff

Use `liyana lsp` for interactive editing state, but treat one-shot CLI commands as the canonical gate before applying automated changes or reporting success:

```bash
liyana lsp

# deterministic confirmation before commit/apply
liyana fmt src/main.liy --check
liyana check src/main.liy --json
```
