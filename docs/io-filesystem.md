# Filesystem API (IO-T1)

*For users of AICore.*

See also the complete IO runtime guide: `docs/io-runtime/README.md`.

This document is the implementation and usage contract for `std.fs`.
It covers the current surface: byte APIs, file-handle APIs, directory helpers, symlink operations, and readonly toggles.

## Overview

- All filesystem APIs are explicit-effect APIs: `effects { fs }`.
- `null` is never used in source-level APIs.
- Fallible APIs return `Result[_, FsError]`.
- Error categories are stable and deterministic across platforms.
- `read_bytes` / `write_bytes` / `append_bytes` are the binary-oriented boundary APIs.
- `open_read` / `open_write` / `open_append` and `file_read_line` / `file_write_str` / `file_flush` / `file_close` are the handle lifecycle APIs. Writes wait in a buffer: see [When a write reaches the file](#when-a-write-reaches-the-file).
- `file_sync` and `sync_dir` force data to the disk: see [When a write survives a loss of power](#when-a-write-survives-a-loss-of-power).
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

## When a write reaches the file

Each file handle has a buffer of 8 KiB for its writes. Many short texts then need few calls of the system, and a program that writes line by line is about three times as fast. `write_text`, `append_text` and the other functions that take a path open and close the file themselves, so nothing waits after them.

| What happens | Texts that wait |
|---|---|
| The next text does not fit into the buffer | are written. The new text waits, or goes to the file at once when it has 8 KiB or more |
| `file_flush`, `file_close`, `io.flush_stream` of a file, or the end of `io.stream_copy` | are written, and the call returns the error |
| The owner of the handle goes away, also after a panic | are written. Nobody gets the error |
| The program ends: `main` returns, `exit`, a panic, no memory, no stack | are written, also for a task that still runs. Nobody gets the error. Without memory or stack, a file that a task writes to at that moment can be left out |
| A signal ends the program (`kill`, Ctrl-C, the `SIGTERM` that stops a service), or C code calls `_exit` or `abort` | **are lost**: up to 8 KiB for each open file |

- **Pipes, terminals and devices** get each text at once, because another program can wait for it. On Windows, this holds for each file.
- **Others who read the file** see what is written, and not what waits. This includes `read_text`, `metadata` and `copy` in the same program, a second handle, and a program that `std.proc` starts. Call `file_flush` before.
- **Texts stay whole.** The buffer is never filled with a part of a text. So lines that several programs add to one file from `open_append` do not get mixed up, when each line is one text of less than 8 KiB.
- **After an error**, for example of a full disk, the text of this call is not accepted, and the texts from before still wait. The next write, `file_flush` or `file_close` starts again at the first missing byte. `file_close` closes the file also after an error, so call `file_flush` first when you want to try again.
- `file_flush` gives the data to the system. It does not wait until the data is on the disk: `file_sync` does.
- A handle can read or write, and never both, so a read cannot miss a text that waits in the same handle.

[`examples/io/file_flush.aic`](../examples/io/file_flush.aic) shows a log that others read while the program runs.

## When a write survives a loss of power

The system keeps written data in its own memory for some seconds before it goes to the disk. When the machine loses its power in that time, the data is lost. Two functions wait until it is on the disk. They take milliseconds, so call them once for all texts that belong together.

| Function | What lasts after `Ok(true)` |
|---|---|
| `file_sync(file)` | All texts that this program wrote to the file before |
| `sync_dir(path)`, `dir.sync_dir(name)` of a `Dir` | The names in the directory: each new file, `move` and `delete` before |

A new file needs both: its content, and its name in the directory. To replace a file so that nobody ever sees a part of it, take these four steps:

```aic fragment
let file = fs.open_write(new)?;
fs.file_write_str(file, content)?;
fs.file_sync(file)?;    // 1. the new content is on the disk
fs.file_close(file)?;   // 2. nobody writes to it any more
fs.move(new, old)?;     // 3. the new file has the old name
fs.sync_dir(folder)?;   // 4. the name is on the disk
```

Both files have to be in the same directory. Without step 1, the file can be empty after a loss of power, and without step 4 it can have the old content. [`examples/io/replace_file_safely.aic`](../examples/io/replace_file_safely.aic) is the whole program.

**After an error**, the system does not say which data it lost, and it forgets the error. So:

- Do not trust what was written since the last `file_sync` that worked. Reading the file shows nothing, because the data can still be in the memory of the system.
- Each later `file_sync` of the same handle fails too, and so does its `file_close`. Write the content again, to a new file. In the four steps above, the old file is still whole.
- Each later `sync_dir` of the same directory fails too, until the program ends.
- A full disk is different when the texts do not reach the system. Nothing is lost then: they wait in the buffer, and the next call tries again.
- `sync_dir` or `file_sync` can also fail because the file system or the file has no such function, for example a pipe. Nothing is lost then, and nothing is safe either.

**Systems**

- Linux: both are `fsync`.
- macOS: `fsync` leaves the data in the memory of the drive. So both use `F_FULLFSYNC`, which empties that memory too. Some file systems do not have it, for example network drives. They get a plain `fsync`, and the drive can then lose data that it said it has.
- Windows: `file_sync` is `_commit`. A directory has no such call, so `sync_dir` returns `Io`.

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
    fn sync_dir(self, name: String) -> Result[Bool, FsError] effects { fs }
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
- `aic_rt_fs_file_write_str`, `aic_rt_fs_file_flush` and `aic_rt_fs_file_close`, which share the buffer of a handle
- `aic_rt_fs_file_sync` and `aic_rt_fs_sync_dir`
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
