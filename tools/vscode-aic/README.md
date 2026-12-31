# Liyana VS Code Extension

This extension starts the Liyana language server using:

```bash
liyana lsp
```

## Features

- Syntax highlighting for `.liy` files
- Syntax highlighting for Liyana attributes (`#[...]`), char literals, and template strings
- Liyana file icons in Explorer via language icon contribution
- Autocomplete (language server completions + editor suggestions)
- Completions and hover help for the attributes that the compiler knows (`derive`, `name`, `must_end`, `no_share` and those of tests)
- Doc-aware hover/completion (`///` summary in completion detail + full markdown docs in hover/completion docs)
- Auto-import suggestions for unimported module symbols (completion inserts `import ...;`)
- Code snippets for common Liyana patterns (`fn`, `struct`, `match`, contracts, effects)
- Status bar language server health indicator (starting/running/error/stopped + diagnostics count)
- Inline error lens diagnostics with severity colors (error/warning/info)
- Semantic highlighting for mutable/readonly variables, effectful calls, and deprecated APIs
- Document outline (`textDocument/documentSymbol`) and workspace symbol search (`workspace/symbol`)
- Call hierarchy (`textDocument/prepareCallHierarchy`, incoming/outgoing calls)
- Folding ranges (`textDocument/foldingRange`) and semantic selection expansion (`textDocument/selectionRange`)
- Inlay hints for inferred types and effectful call sites
- Diagnostics (matches `liyana check` diagnostics)
- Automated extension integration tests (activation, LSP lifecycle, diagnostics, completion, restart command, grammar contract)
- Hover
- Go-to-definition, also into the source of `std` and on the names of modules (see [The source of `std`](#the-source-of-std))
- Find all references in the files of the project, also in files that are not saved
- Help for arguments: the names, the types and the current one
- Formatting
- Debugger integration (`type: "liyana"`) backed by `liyana debug dap` and LLDB DAP backends

## Screenshots

![Completion and auto-import](./assets/screenshots/completion-auto-import.png)
![Diagnostics and status bar](./assets/screenshots/diagnostics-status-bar.png)
![Semantic tokens and inlay hints](./assets/screenshots/semantic-inlay.png)

## Installation

### VS Code Marketplace

1. Open Extensions (`Ctrl/Cmd + Shift + X`)
2. Search for `Liyana Language Tools`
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

- `liyana.server.path` (default: `liyana`)
- `liyana.server.args` (default: `["lsp"]`)
- `liyana.trace.server` (`off` | `messages` | `verbose`)
- `liyana.debug.adapterPath` (optional absolute path to `lldb-dap`/`lldb-vscode`)
- `liyana.errorLens.enabled` (default: `true`)
- `liyana.errorLens.showOnlyFirstPerLine` (default: `true`)
- `liyana.inlayHints.typeAnnotations` (default: `true`)
- `liyana.inlayHints.effectAnnotations` (default: `true`)
- `liyana.inlayHints.contractAnnotations` (default: `false`)
- `liyana.hover.ownership` (default: `false`): the hover of a function also says what a call can cost, and whether the program keeps promises such as `#[no_alloc]`. The server analyzes the whole program for each hover

Without `liyana.server.path`, the extension looks for `liyana` and then for `aic`, the name of older compilers.

Changes to `liyana.server.path`, `liyana.server.args`, and `liyana.trace.server` automatically restart the language server.

### From AICore to Liyana

The language was called AICore before. The extension is the same one, `keaz.aic-language-tools`, so VS Code updates it. These names from before work until version 1.0 of the language:

| Before | Now | What happens |
|---|---|---|
| `aic.*` in the settings | `liyana.*` | The old setting counts until you set the new one. VS Code marks it as deprecated |
| Language `aic`, files `.aic` | Language `liyana`, files `.liy` | Each file has the language of its ending. `[aic]` in the settings is for `.aic` files, `[liyana]` is for `.liy` files |
| Command `aic.restartLanguageServer` and the other two in key bindings | `liyana.restartLanguageServer` | Both work. The palette shows the new ones |
| `"type": "aic"` in `launch.json` | `"type": "liyana"` | Both work |
| Scopes such as `keyword.control.aic` in your own color rules | `keyword.control.liyana` | Change the rule. A rule for `keyword.control` needs no change |

An older compiler, with only the program `aic`, works too. After `liyana migrate` moved your files, copy the settings in `[aic]` to `[liyana]`.

### Formatter Consistency (VS Code vs terminal)

If `liyana fmt` in a terminal is correct but format-on-save in VS Code is different,
VS Code is usually launching a different `liyana` binary than your shell.

Use one of these:

- Set `liyana.server.path` to an absolute path for the intended binary.
- Open `Liyana: Show Language Server Output` and verify the logged `Resolved server executable`.

The extension also prefers resolving bare command names (for example `liyana`) from your user shell PATH before VS Code's process PATH to reduce mismatches.

### The source of `std`

Go to definition (`F12`) on a name of `std`, such as `println_str` or `Map`, opens its real source. On a module name, as in `import std.io;`, it opens the file of the module. The files are in one folder for all projects, `~/.liyana/toolchains/<version>/std`, and `liyana` uses the same files to compile your program.

`liyana` writes this folder when it is missing. The files are read-only. VS Code lets you type in such a file and asks before it saves. To stop typing too, set `"files.readonlyFromPermissions": true` in the VS Code settings.

After an update of `liyana`, run `liyana setup`. Until then, the first import of `std` has the warning `E2127`.

## Development

```bash
cd tools/vscode-aic
npm install
npm run build
npm test
```

`npm test` starts a VS Code that it downloads, with a small server in the place of the compiler. It can also test a real compiler, with a project that it writes: colors, definition, format, a module with a new name, and a breakpoint. CI does not run this part, so run it after a change of the language server or the debugger:

```bash
LIYANA_TEST_COMPILER=/path/to/liyana npm test
```

These tests need `lldb-dap` in the `PATH` or in `LIYANA_DEBUG_ADAPTER`. `LIYANA_TEST_VSCODE` names the program of a VS Code that is there already.

Press `F5` in VS Code to launch an Extension Development Host.

Use `examples/e7/lsp_project/` as a sample workspace.

## Debugging (DAP)

Create a launch template:

```bash
Command Palette -> "Liyana: Create launch.json"
```

Generated configuration:

```json
{
  "type": "liyana",
  "request": "launch",
  "name": "Debug Liyana",
  "program": "${workspaceFolder}/src/main.liy",
  "args": [],
  "cwd": "${workspaceFolder}",
  "breakOnContractViolation": false
}
```

Runtime behavior:

- If `program` points to a `.liy` or `.aic` file, the extension runs `liyana build <program> --debug-info` before launch.
- The debug pre-launch build runs asynchronously with a cancellable progress notification.
- Debug adapter process is `liyana debug dap`, which delegates to `lldb-dap` or `lldb-vscode`.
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
