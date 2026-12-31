# IDE Integration Guide (E7)

*For users of AICore.*

AICore exposes an LSP server via:

```bash
liyana lsp
```

For interactive expression evaluation, AICore also exposes:

```bash
liyana repl
```

Use `liyana repl --json` for machine-consumable line-delimited JSON events (`ready`, `result`, `type`, `effects`, `error`, `bye`), which is useful for AI-agent tool integration.

For deterministic tooling artifacts:

- `liyana coverage <input> --report <path>` runs the tests and emits JSON with the functions that they call (and supports `--check --min <pct>` threshold gates).
- `liyana run <input> --profile --profile-output <path>` writes a deterministic profile JSON report with top functions and `self_time_ms`/`total_time_ms`.

Implemented LSP capabilities:

- diagnostics (`textDocument/publishDiagnostics`) for the text in the editor, also when it is not saved, and for `liyana.toml` and `liyana.lock` of the project, which do not have to be open
- hover (`textDocument/hover`, including `///` markdown docs with fenced `liyana` examples; with the setting `liyana.hover.ownership` also [what a call costs](agent-tooling/commands/aic-lsp.md#costs-in-the-hover-text))
- go-to-definition (`textDocument/definition`), see [Go to definition](#go-to-definition)
- find all references (`textDocument/references`), see [Find all references](#find-all-references)
- help for arguments (`textDocument/signatureHelp`), see [Help for arguments](#help-for-arguments)
- formatting (`textDocument/formatting`)
- completion (`textDocument/completion`, including `///` summary + full docs)
- rename (`textDocument/rename`), see [Rename](#rename)
- code actions (`textDocument/codeAction`)
- semantic tokens (`textDocument/semanticTokens/full`)

### Go to definition

Each name leads to its declaration: a function, a type, a method, a variant, a field, a variable. On a part of a module path, as in `import std.io;`, `io.print_str("a")` or `shapes.main.area(3)`, the server opens the file of this module at its `module` line. This works for `std`, for the packages of the project and for its own modules.

For `std`, an installed `liyana` opens the file that your program uses, in the folder that all projects share: `~/.liyana/toolchains/<aic-version>/std` (see [the setup guide](local-machine-setup.md#4-the-standard-library-for-all-projects)). The files are read-only. The server writes the folder when it is missing. When the first import of `std` has the warning `E2127`, the folder belongs to another version of `liyana`, and `liyana setup` replaces it.

To work on `std` itself, start the server from the build folder of the compiler (`target/debug/liyana lsp`), so that it uses the `std/` of the repository.

Addresses (`file://` URIs) can have codes such as `%20`, and the server writes them so. The columns of a position are UTF-16 units, the default of the protocol.

### Find all references

The answer has each place that names the same declaration as the word at the cursor: a function, a type, a method, a variant, a field, a parameter with the labels of arguments, a variable or a module. It covers all files of the project, also tests and examples that are programs of their own, and names in f-strings. For an open file it uses the text in the editor, saved or not, and it finds a new file that is not saved yet.

- The cursor can be at the declaration or at a use. For a declaration of `std` or of a package, the answer has the uses in your project, and those in the file of the declaration.
- The method of a trait and the methods that implement it belong together, as in a rename.
- A function of `std` can have two names: `v.len()` calls `vec_len`. The answer has both.
- A name that the compiler cannot resolve, because of an error near to it, is not in the answer. So correct the errors first when you need all places.
- With `context.includeDeclaration` set to `false`, the declarations are left out.

Each test or example that no other program loads is compiled when it contains the word, so a common name in a project with many of them takes longer.

### Help for arguments

When you type `(` or `,` in a call, the server shows the function with the names and the types of its parameters, its documentation, and which parameter you write now. This works for functions, for methods (`value.method(`), for `Type::method(`, and for the functions that a type of `std` has as methods, such as `text.replace(`.

- The call does not have to be complete.
- With a label, `area(height: `, the current parameter is the one with this name.
- For `value.method(`, the list has the first parameter `self`, and the current parameter is the one after it.
- The constructor of a variant and a variable with a function as its value have no names of parameters, so there is no help for them.

### Rename

Hover, go-to-definition, find all references, help for arguments and rename use the compiled program, not the text of a name. So two modules can each declare `Id`, and a rename of `b.util.Id` changes `b.util.Id` only: its declaration, its `impl` blocks and every use in the files of the project, also in f-strings. `a.util.Id` keeps its name. The same holds for functions, constants, type aliases, variants, traits, fields, methods, parameters with the labels of arguments, type parameters and variables. The method of a trait and all methods that implement it change together. In a pattern such as `P { x }`, a rename of the variable gives `P { x: position }`, and a rename of the field gives `P { left: x }`.

An effect variable (`[effect E]`) belongs to one function, so its rename changes the header and the body of this function only. The hover of `E` names the function, and completion between the braces of `effects { }` offers the variables that are in scope, also in a function type.

A rename uses the text of the open files, saved or not. It never guesses. The server answers with the error `-32803` (`RequestFailed`) and a reason, and changes nothing, in these cases:

- The compiler cannot tell what a use of the name means, because of an error near to it or a file with a syntax error. The reason names the place.
- The new name would change the meaning of the program: it is declared already, or a variable with that name would take a use for itself, or the other way round.
- The new name is a keyword, a type of the language or no name at all.
- The name is not yours to change: a module, `self`, `main`, an effect, an `extern "C"` or `intrinsic` function, or a declaration of `std` or of another package.

Go-to-definition of a name that the compiler cannot resolve gives all declarations with this name. Hover shows nothing then, unless there is only one.

Autofix code actions are sourced from diagnostic `suggested_fixes` payloads and returned as deterministic quick-fix edits.

## REPL commands

Inside `liyana repl`, supported commands are:

- `:type <expr>`
- `:effects <fn>`
- `:history` (print numbered history)
- `!!` (re-run previous entry)
- `!<n>` (re-run history entry `n`, 1-based)
- `:quit`

REPL state persists across entries for bindings/evaluated values during the session.
In non-JSON mode, control characters are applied as line edits before evaluation (`Backspace`/`Delete`, `Ctrl-U`, `Ctrl-W`).

Example history flow:

```text
$ liyana repl
liyana repl ready (:type <expr>, :effects <fn>, :history, :quit)
let x = 7
x = 7 : Int
!!
x = 7 : Int
:history
1: let x = 7
2: let x = 7
```

## VS Code setup

Prototype extension source is included in-repo:

- `tools/vscode-aic/`

Its [README](../tools/vscode-aic/README.md) has the settings and says what happens to the ones from before the new name. The identifier is still `keaz.aic-language-tools`, so an installed extension updates to the new version.

### Option A: `coc.nvim`/`coc`-style language server config

Use any client that accepts a stdio server command:

- command: `liyana`
- args: `lsp`
- language id: `liyana`
- file extension: `.liy`, and `.aic` for files from before the new name

### Option B: `package.json` contribution (custom extension)

`contributes.languages` entry:

- id: `liyana`
- extensions: [`.liy`]

`contributes.configuration` should point format-on-save to the Liyana language server.

Build extension prototype:

```bash
cd tools/vscode-aic
npm install
npm run build
```

Create debugger launch template (command palette):

```text
Liyana: Create launch.json
```

Debugger runtime path:

- VSCode extension starts DAP with `liyana debug dap`.
- `liyana debug dap` resolves `lldb-dap`/`lldb-vscode` (or `--adapter <path>`).
- For `.liy` and `.aic` launch targets, the extension performs `liyana build --debug-info` before launching.

## Neovim setup (`nvim-lspconfig`)

```lua
vim.filetype.add({ extension = { liy = 'liyana', aic = 'liyana' } })

require('lspconfig.configs').liyana = {
  default_config = {
    cmd = { 'liyana', 'lsp' },
    filetypes = { 'liyana' },
    root_dir = function(fname)
      return require('lspconfig.util').root_pattern('liyana.toml', 'aic.toml', '.git')(fname)
    end,
    single_file_support = true,
  },
}

require('lspconfig').liyana.setup({})
```

## Sample workspace

Use:

- `examples/e7/lsp_project/` for hover/definition/formatting smoke
- `examples/agent/lsp_workspace/` for completion/rename/semantic token/code-action workflow checks
- `examples/vscode/doc_hover_completion_showcase.liy` for doc-aware hover/completion behavior
- `examples/vscode/debugger_launch_demo.liy` for debugger launch/step variable inspection workflow
