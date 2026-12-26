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
- `open_read` / `open_write` / `open_append` and `file_read_line` / `file_write_str` / `file_close` are the handle lifecycle APIs. Close a file before another program or another handle reads it: a later version may keep writes in memory until the file is closed or the program ends normally.
- `mkdir`, `mkdir_all`, `rmdir`, `list_dir`, `walk_dir`, `temp_file`, and `temp_dir` cover directory and temp-path workflows.
- `create_symlink`, `read_symlink`, and `set_readonly` are explicit and may fail differently by platform.
- `open_dir` and `scratch_dir` give a `Dir`, a value for one directory: see [One directory only](#one-directory-only).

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
- `InvalidInput`: invalid path/input (`EINVAL`, empty path, a path with a zero byte)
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
- `copy` of a file onto itself, also through a link, is `Err(InvalidInput())`, and the file keeps its content. A copy that fails in the middle leaves a part of the content in the target.
- `exists` has no error value. It returns `false` when the program may not look at the disk (a sandbox profile, or a test of `aic test`, see [mocked IO](./examples/test-framework-workflow.md)), and writes a `sandbox_policy_violation` to standard error. `metadata` tells the two cases apart.
- `read_bytes`, `write_bytes`, and `append_bytes` are the binary-oriented path helpers.
- Always pair `open_*` with `file_close` in long-lived flows.
- `walk_dir` returns the names of everything below a directory, relative to it: `a`, `a/b.txt`. A directory comes before its content, and the order is not fixed otherwise. Links are in the list, and the walk does not follow them. A directory that the program cannot read ends the walk with its error.
- `temp_file` and `temp_dir` return absolute paths.
- `list_dir` returns concrete directory entry strings.
- `create_symlink`, `read_symlink`, and `set_readonly` expose platform-sensitive path controls explicitly.

## One directory only

A function with a `Dir` or a `ReadDir` can use the files below one directory and no others. It has `effects { fs }` and needs no capability. [The reference](reference/effects.md#a-directory-as-a-value) has the rules.

```aic fragment
fn open_dir(path: String) -> Result[Dir, FsError] effects { fs } capabilities { fs }
fn scratch_dir() -> Result[Dir, FsError] effects { fs }

impl Dir {
    fn subdir(self, name: String) -> Result[Dir, FsError] effects { fs }
    fn read_only(self) -> Result[ReadDir, FsError] effects { fs }
    fn read_text(self, name: String) -> Result[String, FsError] effects { fs }
    fn open_read(self, name: String) -> Result[FileHandle, FsError] effects { fs }
    fn exists(self, name: String) -> Bool effects { fs }
    fn list(self, name: String) -> Result[Vec[String], FsError] effects { fs }
    fn write_text(self, name: String, content: String) -> Result[Bool, FsError] effects { fs }
    fn append_text(self, name: String, content: String) -> Result[Bool, FsError] effects { fs }
    fn open_write(self, name: String) -> Result[FileHandle, FsError] effects { fs }
    fn create_dir(self, name: String) -> Result[Bool, FsError] effects { fs }
    fn delete(self, name: String) -> Result[Bool, FsError] effects { fs }
}
```

`ReadDir` has `subdir` (which gives a `ReadDir`), `read_text`, `open_read`, `exists` and `list`.

- `name` is a path below the directory, such as `logs/today.txt`. `.` is the directory itself.
- A name that leads out gives `PermissionDenied`, and `exists` gives `false`. This holds for `..`, for an absolute path and for a link to the outside. A link with an absolute target is refused too, also when the target is inside.
- An empty name and a name with a zero byte give `InvalidInput`. So do `create_dir` and `delete` for a name that ends with `.` or `..`.
- `delete` removes a file, a link or an empty directory. For a link, the target stays.
- An open `Dir` or `ReadDir` takes one of the file handles of the process and closes itself.
- `scratch_dir` makes its directory in `TMPDIR`, or in `/tmp`. The directory goes away with the value, with all that is in it. Links in it are removed and not followed.
- In `aic test`, `scratch_dir` and the files in it work. `open_dir` and the functions with a path stay refused.
- Windows has no such check of a name, so both functions return `Io` there.

`examples/io/scoped_directory.aic` shows all of it.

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
- `aic_rt_fs_dir_*`, for `Dir` and `ReadDir` (`src/codegen/runtime/part03.c`)

These are implemented in the C runtime that the code generator links (`src/codegen/runtime/`).

## Example

Reference example:

- `examples/io/fs_backup.aic`

It exercises:

- write/copy/read/delete
- metadata and walk
- temp file creation
- deterministic `FsError` handling via pattern matching
