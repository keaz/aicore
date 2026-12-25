# Filesystem API (IO-T1)

See also the complete IO runtime guide: `docs/io-runtime/README.md`.

This document is the implementation and usage contract for `std.fs`.
It covers the current surface: byte APIs, file-handle APIs, directory helpers, symlink operations, and readonly toggles.

## Overview

- All filesystem APIs are explicit-effect APIs: `effects { fs }`.
- `null` is never used in source-level APIs.
- Fallible APIs return `Result[_, FsError]`.
- Error categories are stable and deterministic across platforms.
- `read_bytes` / `write_bytes` / `append_bytes` are the binary-oriented boundary APIs.
- `open_read` / `open_write` / `open_append` and `file_read_line` / `file_write_str` / `file_close` are the handle lifecycle APIs.
- `mkdir`, `mkdir_all`, `rmdir`, `list_dir`, `walk_dir`, `temp_file`, and `temp_dir` cover directory and temp-path workflows.
- `create_symlink`, `read_symlink`, and `set_readonly` are explicit and may fail differently by platform.

## Types

```aic
enum FsError {
    NotFound,
    PermissionDenied,
    AlreadyExists,
    InvalidInput,
    Timeout,
    Cancelled,
    Io,
}

struct FsMetadata {
    is_file: Bool,
    is_dir: Bool,
    size: Int,
}
```

### Stable error mapping

Runtime maps host errors to `FsError` as follows:

- `NotFound`: missing path/file (`ENOENT`, Windows file/path-not-found)
- `PermissionDenied`: ACL/permission failures (`EACCES`, `EPERM`, Windows access denied)
- `AlreadyExists`: destination/resource already exists (`EEXIST`)
- `InvalidInput`: invalid path/input (`EINVAL`, empty path)
- `Io`: any other IO failure

`Timeout` and `Cancelled` are only produced by the async filesystem submit/wait/control APIs. The synchronous APIs return the other five variants.

## API Surface

```aic fragment
fn exists(path: String) -> Bool effects { fs } capabilities { fs }
fn read_text(path: String) -> Result[String, FsError] effects { fs } capabilities { fs }
fn write_text(path: String, content: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn append_text(path: String, content: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn copy(from_path: String, to_path: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn move(from_path: String, to_path: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn delete(path: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn metadata(path: String) -> Result[FsMetadata, FsError] effects { fs } capabilities { fs }
fn walk_dir(path: String) -> Result[Vec[String], FsError] effects { fs } capabilities { fs }
fn temp_file(prefix: String) -> Result[String, FsError] effects { fs } capabilities { fs }
fn temp_dir(prefix: String) -> Result[String, FsError] effects { fs } capabilities { fs }
```

Notes:

- `Bool` results for write/copy/move/delete are success flags (`true` on success).
- `exists` has no error value. It returns `false` when the program may not look at the disk (a sandbox profile, or a test of `aic test`, see [mocked IO](./examples/test-framework-workflow.md)), and writes a `sandbox_policy_violation` to standard error. `metadata` tells the two cases apart.
- `read_bytes`, `write_bytes`, and `append_bytes` are the binary-oriented path helpers.
- Always pair `open_*` with `file_close` in long-lived flows.
- `walk_dir` returns a `Vec[String]` snapshot shape; `vec_len` is currently the primary utility in MVP.
- `temp_file` and `temp_dir` return absolute paths.
- `list_dir` returns concrete directory entry strings.
- `create_symlink`, `read_symlink`, and `set_readonly` expose platform-sensitive path controls explicitly.

## Effect Enforcement

Pure functions cannot call `std.fs` APIs. The compiler reports `E2001` for the undeclared effect and `E2009` for the missing capability. The functions that take a path have `capabilities { fs }`. The ones that take a `FileHandle` have none, so a function that only reads an open file has only `effects { fs }`.

```aic error=E2001,E2009
import std.fs;

fn invalid() -> Int {
    let _r = read_text("foo.txt"); // E2001
    0
}
```

Valid usage:

```aic
import std.fs;

fn load() -> Int effects { fs } capabilities { fs } {
    match read_text("foo.txt") {
        Ok(_) => 1,
        Err(_) => 0,
    }
}
```

## Runtime ABI

LLVM runtime functions used by codegen:

- `aic_rt_fs_exists`
- `aic_rt_fs_read_text`
- `aic_rt_fs_write_text`
- `aic_rt_fs_append_text`
- `aic_rt_fs_copy`
- `aic_rt_fs_move`
- `aic_rt_fs_delete`
- `aic_rt_fs_metadata`
- `aic_rt_fs_walk_dir`
- `aic_rt_fs_temp_file`
- `aic_rt_fs_temp_dir`

These are implemented in the C runtime that the code generator links (`src/codegen/runtime/`).

## Example

Reference example:

- `examples/io/fs_backup.aic`

It exercises:

- write/copy/read/delete
- metadata and walk
- temp file creation
- deterministic `FsError` handling via pattern matching
