# Filesystem API (IO-T1)

*For users of Liyana.*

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
- `open_with` opens a file for reading and writing, for a new file only, or for a file that nobody else can open: see [Open a file with options](#open-a-file-with-options).
- `file_read_at` and `file_write_at` work at a position of a file, and `file_length` and `file_set_length` with its size: see [Read and write at a position](#read-and-write-at-a-position).
- `file_try_lock` and `file_lock` keep a second program away from the same data: see [Locks](#locks).
- `file_sync` and `sync_dir` force data to the disk: see [When a write survives a loss of power](#when-a-write-survives-a-loss-of-power).
- `mkdir`, `mkdir_all`, `rmdir`, `list_dir`, `walk_dir`, `temp_file`, and `temp_dir` cover directory and temp-path workflows.
- `create_symlink`, `read_symlink`, and `set_readonly` are explicit and may fail differently by platform.
- `open_dir` and `scratch_dir` give a `Dir`, a value for one directory: see [One directory only](#one-directory-only).

## Types

```liyana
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

enum LockError {
    Locked,
    Fs(FsError),
}

enum FileAccess {
    ReadOnly,
    ReadWrite,
    AppendOnly,
}

enum FileCreate {
    ExistingOnly,
    CreateMissing,
    CreateNew,
    CreateEmpty,
}

struct OpenOptions {
    access: FileAccess,
    create: FileCreate,
    private: Bool,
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

```liyana fragment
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
- `exists` has no error value. It returns `false` when the program may not look at the disk (a sandbox profile, or a test of `liyana test`, see [mocked IO](./examples/test-framework-workflow.md)), and writes a `sandbox_policy_violation` to standard error. `metadata` tells the two cases apart.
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
- **A handle that reads and writes** (`open_with`) sees its own texts: each read, `file_length` and `file_set_length` give the waiting ones to the system first. `file_write_at` does that too, and then writes its bytes at once.

[`examples/io/file_flush.liy`](../examples/io/file_flush.liy) shows a log that others read while the program runs.

## Open a file with options

`open_read`, `open_write` and `open_append` are enough for most programs. `open_with` has more choices:

```liyana fragment
fn open_options() -> OpenOptions
fn open_with(path: String, options: OpenOptions) -> Result[FileHandle, FsError] effects { fs } capabilities { fs }
fn mkdir_private(path: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
```

`open_options()` reads and writes, and makes a missing file. Change the fields that you need:

| Field | Values |
|---|---|
| `access` | `ReadOnly`, `ReadWrite`, or `AppendOnly`, where each write goes to the end of the file |
| `create` | `ExistingOnly`, `CreateMissing`, `CreateNew`, which gives `AlreadyExists` for a name that is there, or `CreateEmpty`, which empties a file that is there |
| `private` | `true` for a file that only the user of the program can read and write |

`CreateEmpty` with `ReadOnly` gives `InvalidInput`. A `Dir` has `open_with` and `create_private_dir`.

**Files for one user only.** A private file has the permissions `0600` from its first moment, and a directory from `mkdir_private` has `0700`. The `umask` of the program changes nothing about it. So there is no moment in which somebody else can open the file, as there is when a program changes the permissions later.

- A file that is there already is not changed. It has to be a normal file of this user without permissions for others, else `open_with` returns `PermissionDenied`. New permissions would not help: somebody can have the file open already.
- `write_text`, `open_write` and the others use the permissions that the system gives, which is often `0644`: everybody can read the file. For a private file, use `open_with`, or a directory from `mkdir_private`.
- The administrator of the machine can read every file. On macOS, an access control list of the directory can give rights to others, which these numbers do not show.
- Windows has other permissions, so `open_with` and `mkdir_private` return `Io` there.

## Read and write at a position

A program can change a part of a file and leave the rest, for example one page of a database. The file can be larger than the memory.

```liyana fragment
fn file_read_at(file: FileHandle, offset: Int, max_bytes: Int) -> Result[Bytes, FsError] effects { fs }
fn file_write_at(file: FileHandle, offset: Int, data: Bytes) -> Result[Bool, FsError] effects { fs }
fn file_read_bytes(file: FileHandle, max_bytes: Int) -> Result[Bytes, FsError] effects { fs }
fn file_write_bytes(file: FileHandle, data: Bytes) -> Result[Bool, FsError] effects { fs }
fn file_length(file: FileHandle) -> Result[Int, FsError] effects { fs }
fn file_set_length(file: FileHandle, length: Int) -> Result[Bool, FsError] effects { fs }
```

- **A read gives fewer bytes only at the end of the file.** Behind the end there are none, and this is no error.
- **`file_read_at` and `file_write_at` do not move the place** where `file_read_bytes` and `file_read_line` go on. So several tasks can share one handle and work in different parts of the file.
- **`file_write_str` and `file_write_bytes` add to the end**, whatever was read before.
- **A write behind the end** makes the file longer. The gap reads as zeros.
- A handle from `open_append`, or with `AppendOnly`, has no `file_write_at`: the system adds to the end of such a file only. The result is `InvalidInput`.
- `file_write_at` can stop in the middle, for example when the disk is full or the machine loses its power. A program that must not lose data writes the change to a second file first, calls `file_sync`, and then changes the main file. After a start it does the changes in the second file again.

[`examples/io/file_pages.liy`](../examples/io/file_pages.liy) keeps records of a fixed size in a file.

## Locks

Two programs that change the same file at the same time destroy it. A server can lock its data when it starts, so that a second one stops with a message:

```liyana fragment
fn file_try_lock(file: FileHandle) -> Result[Bool, LockError] effects { fs }
fn file_lock(file: FileHandle) -> Result[Bool, LockError] effects { fs }
fn file_unlock(file: FileHandle) -> Result[Bool, FsError] effects { fs }
```

`file_try_lock` returns `Err(Locked())` at once when another handle has the lock, and `file_lock` waits for it. A `Dir` has `try_lock`, `lock` and `unlock` for its directory, which needs no extra file.

- **The lock belongs to the handle.** A second handle for the same file does not get it, also in the same program. A second call for the same handle returns `Ok(true)`. A `ReadDir` from `read_only` shares the lock of its `Dir`.
- **It ends** with `file_unlock`, when the file closes, and when the program ends for whatever reason, also when it is killed or the machine stops. So no old lock stays behind. A program that `std.proc` starts does not have the lock.
- **It stops only programs that ask for it.** Everybody else can still read and change the file.
- **It belongs to the file, and not to its name.** When a program deletes or replaces the file, the next one gets a lock for the new file. So lock a file that always stays, or the directory.
- **`file_lock` waits without an end.** For a limit, call `file_try_lock` again after a pause.
- `file_unlock` gives the waiting texts to the system first, so that the next owner of the lock sees them.
- **Network drives.** The lock is `flock` of Linux and macOS. On a network drive it depends on the server: Linux locks a file over NFS only when it is open for writing, and an old server can refuse it or keep the lock on one machine only. Keep the data of a server on a disk of its machine.
- Windows has no `flock`, so the result there is `Err(Fs(Io()))`.

## When a write survives a loss of power

The system keeps written data in its own memory for some seconds before it goes to the disk. When the machine loses its power in that time, the data is lost. Two functions wait until it is on the disk. They take milliseconds, so call them once for all texts that belong together.

| Function | What lasts after `Ok(true)` |
|---|---|
| `file_sync(file)` | All texts that this program wrote to the file before |
| `sync_dir(path)`, `dir.sync_dir(name)` of a `Dir` | The names in the directory: each new file, `move` and `delete` before |

A new file needs both: its content, and its name in the directory. To replace a file so that nobody ever sees a part of it, take these four steps:

```liyana fragment
let file = fs.open_write(new)?;
fs.file_write_str(file, content)?;
fs.file_sync(file)?;    // 1. the new content is on the disk
fs.file_close(file)?;   // 2. nobody writes to it any more
fs.move(new, old)?;     // 3. the new file has the old name
fs.sync_dir(folder)?;   // 4. the name is on the disk
```

Both files have to be in the same directory. Without step 1, the file can be empty after a loss of power, and without step 4 it can have the old content. [`examples/io/replace_file_safely.liy`](../examples/io/replace_file_safely.liy) is the whole program.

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

```liyana fragment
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
    fn open_with(self, name: String, options: OpenOptions) -> Result[FileHandle, FsError] effects { fs }
    fn create_dir(self, name: String) -> Result[Bool, FsError] effects { fs }
    fn create_private_dir(self, name: String) -> Result[Bool, FsError] effects { fs }
    fn try_lock(self) -> Result[Bool, LockError] effects { fs }
    fn lock(self) -> Result[Bool, LockError] effects { fs }
    fn unlock(self) -> Result[Bool, FsError] effects { fs }
    fn delete(self, name: String) -> Result[Bool, FsError] effects { fs }
    fn sync_dir(self, name: String) -> Result[Bool, FsError] effects { fs }
}
```

`ReadDir` has `subdir` (which gives a `ReadDir`), `read_text`, `open_read`, `exists` and `list`.

- `name` is a path below the directory, such as `logs/today.txt`. `.` is the directory itself.
- A name that leads out gives `PermissionDenied`, and `exists` gives `false`. This holds for `..`, for an absolute path and for a link to the outside. A link with an absolute target is refused too, also when the target is inside.
- An empty name and a name with a zero byte give `InvalidInput`. So do `create_dir`, `create_private_dir` and `delete` for a name that ends with `.` or `..`.
- `delete` removes a file, a link or an empty directory. For a link, the target stays.
- An open `Dir` or `ReadDir` takes one of the file handles of the process and closes itself.
- `scratch_dir` makes its directory in `TMPDIR`, or in `/tmp`. The directory goes away with the value, with all that is in it. Links in it are removed and not followed.
- In `liyana test`, `scratch_dir` and the files in it work. `open_dir` and the functions with a path stay refused.
- Windows has no such check of a name, so both functions return `Io` there.

`examples/io/scoped_directory.liy` shows all of it.

## Effect Enforcement

Pure functions cannot call `std.fs` APIs. The compiler reports `E2001` for the undeclared effect and `E2009` for the missing capability. The functions that take a path have `capabilities { fs }`. The ones that take a `FileHandle` have none, so a function that only reads an open file has only `effects { fs }`.

```liyana error=E2001,E2009
import std.fs;

fn invalid() -> Int {
    let _r = read_text("foo.txt"); // E2001
    0
}
```

Valid usage:

```liyana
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
- `aic_rt_fs_open_with`, `aic_rt_fs_mkdir_private`
- `aic_rt_fs_file_read_bytes`, `aic_rt_fs_file_read_at`, `aic_rt_fs_file_write_at`, `aic_rt_fs_file_length` and `aic_rt_fs_file_set_length`
- `aic_rt_fs_file_lock` and `aic_rt_fs_file_unlock`
- `aic_rt_fs_dir_*`, for `Dir` and `ReadDir` (`src/codegen/runtime/part03.c`)

These are implemented in the C runtime that the code generator links (`src/codegen/runtime/`).

## Example

Reference example:

- `examples/io/fs_backup.liy`

It exercises:

- write/copy/read/delete
- metadata and walk
- temp file creation
- deterministic `FsError` handling via pattern matching
