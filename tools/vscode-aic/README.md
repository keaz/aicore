# AICore VS Code Extension

This extension starts the AICore language server using:

```bash
aic lsp
```

## Features

- Syntax highlighting for `.aic` files
- Syntax highlighting for AICore attributes (`#[...]`), char literals, and template strings
- AICore file icons in Explorer via language icon contribution
- Autocomplete (language server completions + editor suggestions)
- Completions and hover help for the attributes that the compiler knows (`derive`, `name`, `must_end`, `no_share` and those of tests)
- Doc-aware hover/completion (`///` summary in completion detail + full markdown docs in hover/completion docs)
- Auto-import suggestions for unimported module symbols (completion inserts `import ...;`)
- Code snippets for common AICore patterns (`fn`, `struct`, `match`, contracts, effects)
- Status bar language server health indicator (starting/running/error/stopped + diagnostics count)
- Inline error lens diagnostics with severity colors (error/warning/info)
- Semantic highlighting for mutable/readonly variables, effectful calls, and deprecated APIs
- Document outline (`textDocument/documentSymbol`) and workspace symbol search (`workspace/symbol`)
- Call hierarchy (`textDocument/prepareCallHierarchy`, incoming/outgoing calls)
- Folding ranges (`textDocument/foldingRange`) and semantic selection expansion (`textDocument/selectionRange`)
- Inlay hints for inferred types and effectful call sites
- Diagnostics (matches `aic check` diagnostics)
- Automated extension integration tests (activation, LSP lifecycle, diagnostics, completion, restart command, grammar contract)
- Hover
- Go-to-definition, also into the source of `std` and on the names of modules (see [The source of `std`](#the-source-of-std))
- Find all references in the files of the project, also in files that are not saved
- Help for arguments: the names, the types and the current one
- Formatting
- Debugger integration (`type: "aic"`) backed by `aic debug dap` and LLDB DAP backends

## Screenshots

![Completion and auto-import](./assets/screenshots/completion-auto-import.png)
![Diagnostics and status bar](./assets/screenshots/diagnostics-status-bar.png)
![Semantic tokens and inlay hints](./assets/screenshots/semantic-inlay.png)

## Installation

### VS Code Marketplace

1. Open Extensions (`Ctrl/Cmd + Shift + X`)
2. Search for `AICore Language Tools`
3. Click Install

### Manual VSIX install

```bash
cd tools/vscode-aic
npm ci
npm run build
npx -y @vscode/vsce package
code --install-extension aic-language-tools-*.vsix
```

## Settings

- `aic.server.path` (default: `aic`)
- `aic.server.args` (default: `["lsp"]`)
- `aic.trace.server` (`off` | `messages` | `verbose`)
- `aic.debug.adapterPath` (optional absolute path to `lldb-dap`/`lldb-vscode`)
- `aic.errorLens.enabled` (default: `true`)
- `aic.errorLens.showOnlyFirstPerLine` (default: `true`)
- `aic.inlayHints.typeAnnotations` (default: `true`)
- `aic.inlayHints.effectAnnotations` (default: `true`)
- `aic.inlayHints.contractAnnotations` (default: `false`)
- `aic.hover.ownership` (default: `false`): the hover of a function also says what a call can cost, and whether the program keeps promises such as `#[no_alloc]`. The server analyzes the whole program for each hover

Changes to `aic.server.path`, `aic.server.args`, and `aic.trace.server` automatically restart the language server.

### Formatter Consistency (VS Code vs terminal)

If `aic fmt` in a terminal is correct but format-on-save in VS Code is different,
VS Code is usually launching a different `aic` binary than your shell.

Use one of these:

- Set `aic.server.path` to an absolute path for the intended binary.
- Open `AICore: Show Language Server Output` and verify the logged `Resolved server executable`.

The extension also prefers resolving bare command names (for example `aic`) from your user shell PATH before VS Code's process PATH to reduce mismatches.

### The source of `std`

Go to definition (`F12`) on a name of `std`, such as `println_str` or `Map`, opens its real source. On a module name, as in `import std.io;`, it opens the file of the module. The files are in one folder for all projects, `~/.liyana/toolchains/<aic-version>/std`, and `aic` uses the same files to compile your program.

`aic` writes this folder when it is missing. The files are read-only. VS Code lets you type in such a file and asks before it saves. To stop typing too, set `"files.readonlyFromPermissions": true` in the VS Code settings.

After an update of `aic`, run `aic setup`. Until then, the first import of `std` has the warning `E2127`.

## Development

```bash
cd tools/vscode-aic
npm install
npm run build
npm test
```

Press `F5` in VS Code to launch an Extension Development Host.

Use `examples/e7/lsp_project/` as a sample workspace.

## Debugging (DAP)

Create a launch template:

```bash
Command Palette -> "AICore: Create launch.json"
```

Generated configuration:

```json
{
  "type": "aic",
  "request": "launch",
  "name": "Debug AICore",
  "program": "${workspaceFolder}/src/main.aic",
  "args": [],
  "cwd": "${workspaceFolder}",
  "breakOnContractViolation": false
}
```

Runtime behavior:

- If `program` points to a `.aic` file, the extension runs `aic build <program> --debug-info` before launch.
- The debug pre-launch build runs asynchronously with a cancellable progress notification.
- Debug adapter process is `aic debug dap`, which delegates to `lldb-dap` or `lldb-vscode`.
- Set `breakOnContractViolation` to `true` to inject a startup breakpoint at `aic_rt_panic`.

## Packaging

The extension needs `vscode-languageclient` when it runs. So package without
`--no-dependencies`, and never put `node_modules/` into `.vscodeignore`. Otherwise the VSIX
installs, but the language server does not start.

```bash
cd tools/vscode-aic
npm ci
npm run build
npx -y @vscode/vsce package
```

## Release

Publishing is automated by GitHub Actions on release tags via
`.github/workflows/vscode-extension-publish.yml` and requires `VSCE_PAT`.
