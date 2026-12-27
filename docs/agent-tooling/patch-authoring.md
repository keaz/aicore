# Patch Authoring Guide

*For AI agents that write AICore programs.*

Use `aic patch` for deterministic symbol-aware edits that can be previewed before they are applied.

## Contracts

- Request schema: `docs/agent-tooling/schemas/patch-request.schema.json`
- Response schema: `docs/agent-tooling/schemas/patch-response.schema.json`
- With `--protocol 1.1`: `docs/agent-tooling/schemas/patch-request-1.1.schema.json` and `docs/agent-tooling/schemas/patch-response-1.1.schema.json`
- Example project: `examples/e7/patch_protocol`

## Workflow

1. Author a patch document that satisfies `patch-request.schema.json`.
2. Run preview first:

```bash
aic patch --preview examples/e7/patch_protocol/patches/valid_patch.json --project examples/e7/patch_protocol --json
```

3. Apply only after preview is clean:

```bash
aic patch --apply examples/e7/patch_protocol/patches/valid_patch.json --project examples/e7/patch_protocol --json
```

4. Run `aic test <project>`. The patch has the errors of `aic check` already, so the check needs no run of its own.

These two calls know nothing of each other: when somebody changes the file between them, the apply plans its edits for the new text and can replace a change that you have not seen. Use a [receipt](#apply-only-what-you-previewed) when other people or agents work in the project.

## Apply only what you previewed

With `--protocol 1.1`, a preview gives a `receipt`, and an apply needs it. The apply writes nothing when the project is not the one of the preview any more.

```bash
aic patch --preview patch.json --project . --protocol 1.1 --json > preview.json
jq --slurpfile preview preview.json '.receipt = $preview[0].receipt' patch.json > guarded.json
aic patch --apply guarded.json --project . --protocol 1.1 --json
```

The document of the apply is the document of the preview with the `receipt` of the answer, without a change. A preview does not look at a receipt, so the same document can get a new one. Without `--protocol`, a document with a receipt is checked in the same way, and one without it works as before.

The receipt has:

- `protocol_version` and `compiler`: another version of `aic` can plan other edits
- `project_root`: the folder of the project
- `operations`: a digest of the operations in their order. The layout of the JSON does not matter
- `edits`: a digest of the texts that the patch gives its files
- `files`: a digest of each file that the patch depends on, or `null` for a path that must have no file. These are the files that the patch changes or creates, the files of the program that the type check read (also those of packages and of `std`), and `aic.toml`, `aic.lock` and `aic.workspace.toml`. When an operation has no `target_file` and names a symbol, all `.aic` files of the project belong to it, and a new one makes the receipt old

A change of any other file does not matter. All of this is checked before the first write, and the files once more when the new texts are ready and only the renames are left.

A refused apply has conflicts of the kind `receipt`:

```json
{
  "operation_index": 0,
  "kind": "receipt",
  "message": "files changed after the preview: /work/app/src/main.aic. No file is changed: make a new preview with `aic patch --preview --protocol 1.1 --json`",
  "file": "/work/app/src/main.aic",
  "reason": "files_changed",
  "paths": ["/work/app/src/main.aic"],
  "recovery": "preview_again"
}
```

| `reason` | What is different |
| --- | --- |
| `missing` | The document has no receipt |
| `malformed` | The receipt has another form |
| `other_compiler` | The preview is from another version of `aic` or of the protocol |
| `other_project` | The preview is for another folder |
| `other_operations` | The operations or their order changed |
| `files_changed` | The files in `paths` have another text |
| `files_added` | The files in `paths` are there now, or the type check reads them now |
| `files_removed` | The files in `paths` are gone, or the type check does not read them any more |
| `other_edits` | The same operations and files give other edits |

The recovery is always the same: read the files in `paths`, make a new preview, and look at its edits. `aic patch` never tries again by itself, because the operations can be wrong for the new text.

`aic session conflicts` and `aic session merge` check the receipt of a document in a plan too, and report a conflict of the kind `patch_receipt`.

### What the receipt cannot promise

A file system has no lock that all programs respect. Between the last check and the last rename, which are a few system calls, another program can still do this:

- It can change a file that the patch only depends on, such as an imported module. The patch is written, and `aic check` shows an error if the two do not fit.
- It can create the file that a `create_file` is about to create. The new file of the patch replaces it.
- It can write to a file of the patch that it has open since before the rename. The text goes to the old file, which is removed.

A program that writes a file of the patch in the usual way, by its path, loses nothing: the apply moves the old file away, looks at its text again, and puts it and all files before it back when the text is not the one of the preview. While the files get their new texts one after the other, a reader can see some of them with the old text. After a crash of the machine in this moment, the old texts are in files with the name `.<name>.aic-patch-backup-*.tmp`.

A preview reads the files one after the other. When a program writes during the preview, the receipt can have the text from before for one file and from after for another. The apply plans and checks everything again, so this gives a refusal and no wrong edit.

## Supported operations

| Operation | What it does |
| --- | --- |
| [`create_file`](#create_file) | Creates a file. Later operations of the document can use it. |
| [`add_import`](#add_import) | Adds an `import` after the others. |
| [`add_function`](#add_function) | Adds a function, private or `pub`. |
| [`add_item`](#add_item) | Adds a `const`, a type alias, a struct, an enum, a trait or an `impl`. |
| [`add_doc_comment`](#add_doc_comment) | Puts a `///` comment above an item. |
| [`replace_function_body`](#replace_function_body) | Gives a function a new body. |
| [`add_match_arm`](#add_match_arm) | Adds an arm to a `match`. |
| [`modify_match_arm`](#modify_match_arm) | Changes the pattern of an arm, its body, or both. |
| [`add_field`](#add_field) | Adds a field to a struct. |

No operation adds a variant to an enum, and none removes or renames something. Edit the text of the file for these.

### The file of an operation

Each operation can have a `target_file`, relative to the project. Without it, the file is the one that has the named symbol (`after_symbol`, `symbol`, `target_function` or `target_struct`). When more than one file has the symbol, the conflict lists them. An operation that names no symbol changes `src/main.aic`.

An operation sees the changes of the operations before it: it can name a file, a function or an arm that an earlier operation of the document added.

### The order of new items

`after_symbol` is the name of a function, a `const`, a type alias, a struct, an enum, a trait or an effect. The new item goes after it. Without `after_symbol`, the new item goes to the end of the file.

Operations with the same anchor keep the order of the document. In this document, `first` comes before `second`:

```json
{
  "operations": [
    {
      "kind": "add_function",
      "after_symbol": "handle_result",
      "function": { "name": "first", "return_type": "Int", "body": "1" }
    },
    {
      "kind": "add_function",
      "after_symbol": "handle_result",
      "function": { "name": "second", "return_type": "Int", "body": "first() + 1" }
    }
  ]
}
```

An anchor can be an item that the same document added before. What goes after `first` then still comes before `second`.

### `create_file`

Required fields:

- `kind: "create_file"`
- `target_file`: a path in the project that ends in `.aic`. The file must not exist. Missing folders are created.
- `content`: the text of the file, which can be only the `module` line

Example:

```json
{
  "kind": "create_file",
  "target_file": "src/demo/limits.aic",
  "content": "module demo.limits;\n"
}
```

The file can also be a [spec file](../cli-contract.md#spec-files), which has only `spec fn` declarations for `aic synthesize`:

```json
{
  "kind": "create_file",
  "target_file": "specs/half.aic",
  "content": "spec fn half(x: Float64) -> Float64 {\n    ensures result >= 0.0\n}\n"
}
```

The check of the patch reads it as `aic synthesize --from spec half` does: the declaration has the right form, the project has the types of its signature (an operation of the same document can add them), and no other `spec fn` has the name. The message names the line and the column. The other operations do not change a spec file. Edit its text for this.

### `add_import`

Required fields:

- `kind: "add_import"`
- `module`

Optional fields:

- `target_file`

The import goes after the last one, or after the `module` line. When the file has the import already, the operation changes nothing and is not an error.

Example:

```json
{ "kind": "add_import", "target_file": "src/main.aic", "module": "demo.limits" }
```

### `add_function`

Required fields:

- `kind: "add_function"`
- `function.name`
- `function.return_type`
- `function.body`

Optional fields:

- `target_file`
- `after_symbol`
- `function.visibility`: `"priv"` (the default), `"pub"` or `"pub(crate)"`
- `function.params[]`
- `function.effects[]`
- `function.capabilities[]`
- `function.requires`
- `function.ensures`

Example:

```json
{
  "kind": "add_function",
  "target_file": "src/main.aic",
  "after_symbol": "handle_result",
  "function": {
    "name": "validate_port",
    "visibility": "pub",
    "params": [{ "name": "c", "ty": "Config" }],
    "return_type": "Bool",
    "body": "c.port >= 0"
  }
}
```

Use `add_item` for a function that needs more than these fields, such as a generic one.

### `add_item`

Required fields:

- `kind: "add_item"`
- `source`: the text of one or more items, without a `module` line and without an `import`

Optional fields:

- `target_file`
- `after_symbol`

Example:

```json
{
  "kind": "add_item",
  "target_file": "src/demo/limits.aic",
  "source": "const LIMIT: Int = 100;"
}
```

### `add_doc_comment`

Required fields:

- `kind: "add_doc_comment"`
- `symbol`: an item of the file. A method has no name here.
- `text`: the lines of the comment without `///`

Optional fields:

- `target_file`

The comment goes above the whole item, also above its `pub`. An item that has a `///` comment already is a conflict.

Example:

```json
{ "kind": "add_doc_comment", "symbol": "second", "text": "The number after `first`." }
```

### `replace_function_body`

Required fields:

- `kind: "replace_function_body"`
- `target_function`: a function, or a method as `Trait::method` together with `target_file`
- `new_body`: the text between the braces

Optional fields:

- `target_file`

The signature, the effects and the contracts stay. The operation is an `overlap` conflict when an earlier operation of the document changed an arm in the same function, because the new body would drop that change.

Example:

```json
{
  "kind": "replace_function_body",
  "target_function": "main",
  "new_body": "println_int(second());\n0"
}
```

### `add_match_arm`

Required fields:

- `kind: "add_match_arm"`
- `target_function`
- `match_index`: the number of the `match` in the text of the function, from 0
- `arm_pattern`: the pattern, with a guard if the arm has one
- `body`

Optional fields:

- `target_file`
- `after_pattern` or `before_pattern`: the arm that the new one stands next to

Without a place, the arm goes to the end of the `match`, or before an arm that takes every value (`_`, or a name without a guard). An arm with a guard has to stand before the arm that takes the rest of the same variant:

```json
{
  "kind": "add_match_arm",
  "target_function": "handle_result",
  "match_index": 0,
  "arm_pattern": "Ok(v) if v > 9",
  "before_pattern": "Ok(v)",
  "body": "clamp(v)"
}
```

### `modify_match_arm`

Required fields:

- `kind: "modify_match_arm"`
- `target_function`
- `match_index`
- `arm_pattern`
- `new_pattern`, `new_body`, or both

Optional fields:

- `target_file`

`arm_pattern` is what stands before the `=>`. The guard can be left out when only one arm has the pattern. `new_pattern` replaces all that stands before the `=>`, so an arm with a guard needs the guard in `arm_pattern`, and in `new_pattern` to keep it. A conflict lists the arms of the `match`.

Example:

```json
{
  "kind": "modify_match_arm",
  "target_file": "src/main.aic",
  "target_function": "handle_result",
  "match_index": 0,
  "arm_pattern": "Err(e)",
  "new_pattern": "Err(code)",
  "new_body": "0 - code"
}
```

### `add_field`

Required fields:

- `kind: "add_field"`
- `target_struct`
- `field.name`
- `field.ty`

Optional fields:

- `target_file`

Example:

```json
{
  "kind": "add_field",
  "target_file": "src/main.aic",
  "target_struct": "Config",
  "field": {
    "name": "timeout",
    "ty": "Int"
  }
}
```

The expressions that make the struct need the new field too. Change them in the same document, for example with `replace_function_body`: only the project after the last operation has to pass the type check.

## A new function in a new file

`examples/e7/patch_protocol/patches/new_file_patch.json` creates a module with a `pub fn`, adds its import, and adds the arm that calls it. `failing_new_file_patch.json` has an operation with an error, so it creates no file and changes none.

## Authoring rules

- Keep `target_file` project-relative whenever possible.
- Do not queue two operations against the same semantic target in one document. Overlaps are rejected deterministically.
- Keep operation ordering intentional. `operation_index` in conflicts maps directly to array position.
- Treat preview output as the authoritative diff plan. Do not assume source spans yourself. The offsets of an edit are those of the file after the operations before it.
- Unknown fields are rejected by the parser.

## Response interpretation

Successful responses contain:

- `files_changed[]` (empty when there is a conflict)
- `applied_edits[]`
- `previews[]`

Path fields in patch responses are canonical machine paths:

- absolute
- symlink-resolved for existing prefixes
- separator-normalized to `/`

Conflict responses contain:

- `conflicts[].operation_index`
- `conflicts[].kind`
- `conflicts[].message`
- optional `conflicts[].file`

Common conflict kinds:

- `receipt`: the preview is not for the project as it is now, see [the reasons](#apply-only-what-you-previewed)
- `document`: patch JSON could not be read or parsed
- `resolve_target`: target file or symbol could not be resolved, or a new file exists already or is not in the project
- `plan`: requested symbol/arm/field could not be planned
- `overlap`: two operations target the same semantic location
- `validate`: patched source no longer parses
- `validate_semantics`: `aic check` would refuse the project after the last operation, see [the check of a patch](#the-check-of-a-patch). `operation_index` is the operation that brought the error. The message has up to three errors, each with its code and its place in the new text
- `write_prepare`: failed to stage temporary patch output before commit
- `precondition`: source changed between planning and commit; apply aborted before writes
- `commit`: atomic commit/replace phase failed; rollback attempted automatically

## The check of a patch

A preview and an apply refuse a patch when `aic check` without options would refuse the project afterwards. The check covers the programs that `aic check <project>` covers: the main program, each file under `src` that it does not use, and the members of a workspace. It also covers each changed file that is in none of them, such as one in `tests`. It finds:

- errors of syntax, names, types, effects and contracts;
- with [`[checks] panic = "deny"`](../reference/contracts.md#a-package-that-cannot-stop-by-mistake) in `aic.toml`, each place that can stop the program (`E4021`);
- functions that fail when the check runs them (`E4026` to `E4028`), such as a function that breaks its own `ensures`.

Warnings are not in the answer, and the check does not use `z3`. Run `aic check --solver` for its answers.

An error that the project had before the patch:

- In the main program, or in the program of a changed file, it refuses the patch, and the message says `the project has this error without the patch too`. Correct it in the same document.
- In another file it does not matter.

`examples/e7/patch_protocol/patches/failing_contract_patch.json` adds a function that breaks its own `ensures`, so both modes refuse it.

## Determinism and safety

- `preview` never mutates the workspace.
- `apply` writes only when every operation is valid. A document with a conflict changes no file and creates none.
- The check reads the project in its place, with the new texts in memory. It runs once for the whole document, after the last operation, and only when every operation could be planned
- A changed file keeps its permissions.
- `apply` uses staged temp files plus atomic rename commit per target file.
- Multi-file apply is transactional: precondition/prepare failures abort before commit and commit failures trigger deterministic rollback to the original workspace state.
