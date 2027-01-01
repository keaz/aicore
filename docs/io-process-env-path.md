# Process, Environment, and Path APIs (IO-T2)

*For users of Liyana.*

See also the complete IO runtime guide: `docs/io-runtime/README.md`.

This document describes `std.proc`, `std.env`, and `std.path`.
It covers the richer process/environment API set now used by the IO runtime docs and examples.

## Overview

- `std.proc` starts programs, with a list of arguments or through the shell, and connects them.
- `std.env` provides environment-variable snapshots, working-directory APIs, and host metadata.
- `std.path` provides deterministic path utility helpers.
- Effects are explicit and enforced by typechecking.

## Effect Contracts

- Process APIs: `effects { proc }` or `effects { proc, env }`.
- Environment APIs: `effects { env }`; cwd APIs require `effects { env, fs }`.
- Path utilities are pure (no effect annotation).
- Windows caveat: process APIs are available, but backend/runtime failures can still surface as `ProcError::Io`, and missing/invalid handles can surface as `ProcError::UnknownProcess`.

## `std.proc`

```liyana fragment
enum ProcError {
    NotFound,
    PermissionDenied,
    InvalidInput,
    Io,
    UnknownProcess,
}

struct ProcHandle { pub(crate) handle: Int }
type ProcExitStatus = Int32

struct ProcResult {
    status: ProcExitStatus,
    stdout: String,
    stderr: String,
}

struct RunOptions {
    stdin: String,
    cwd: String,
    env: Vec[String],
    timeout_ms: Int,
}

fn run_program(program: String, args: Vec[String]) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn run_program_with(program: String, args: Vec[String], options: RunOptions) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn pipe_programs(stages: Vec[Vec[String]]) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn pipe_programs_with(stages: Vec[Vec[String]], options: RunOptions) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn spawn_program(program: String, args: Vec[String]) -> Result[ProcHandle, ProcError] effects { proc, env } capabilities { env, proc }
fn spawn_program_with(program: String, args: Vec[String], options: RunOptions) -> Result[ProcHandle, ProcError] effects { proc, env } capabilities { env, proc }

// These give their text to the shell.
fn spawn(command: String) -> Result[ProcHandle, ProcError] effects { proc, env } capabilities { env, proc }
fn wait(handle: ProcHandle) -> Result[ProcExitStatus, ProcError] effects { proc }
fn kill(handle: ProcHandle) -> Result[Bool, ProcError] effects { proc }
fn run(command: String) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn pipe(left: String, right: String) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn run_with(command: String, options: RunOptions) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn current_pid() -> Result[UInt32, ProcError] effects { proc } capabilities { proc }
fn is_running(handle: ProcHandle) -> Result[Bool, ProcError] effects { proc }
fn run_timeout(command: String, timeout_ms: Int) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn pipe_chain(stages: Vec[String]) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
```

Notes:
- A program that starts and fails is `Ok(ProcResult)` with a `status` that is not 0.
- `ProcResult.status` carries bounded `Int32` process exit codes.
- A `ProcHandle` has one owner. `wait` and `kill` take it over, and using it afterwards is an error (`E1277`). When it goes away without them, the process runs on and the runtime collects its exit status later.
- `current_pid` returns the process number of this program, not a handle.
- Public wrappers validate runtime `Int` values before exposing `ProcExitStatus`.
- `stderr` is captured independently from `stdout`.
- `stdin` of the options gives every byte to the program, also a zero byte. A program, an argument, a command, a `cwd` and an `env` entry with a zero byte are `InvalidInput`, because the system would end the text there.
- A program gets the input, the output and the errors that it needs, and no other open file or connection of its parent.

### Programs and the Shell

`run_program`, `spawn_program` and `pipe_programs` take a program and a list of arguments. Each argument arrives as it is, with every space, quote, `;`, `$(..)`, `*` and new line. Use them whenever you can.

`run`, `run_with`, `run_timeout`, `pipe`, `pipe_chain` and `spawn` give a text to `/bin/sh -c`. The shell reads it as a program in its own language. With a file name from outside this is dangerous:

```liyana fragment
let name = "photo.png; echo INJECTED";
run("echo converting " + name)                // The shell runs `echo INJECTED` too.
run_program("echo", ["converting", name])     // One program, which gets the whole name.
```

An argument that begins with `-` can still be an option of the program. Put `"--"` before a text from outside when the program knows it: `["rm", "--", name]`.

No quotes around `name` make the first line safe, because the name can have quotes too. Use these functions only for a command that is a constant of your program and needs the shell, such as one with `&&` or `>`.

| | |
|---|---|
| Name of the program | A path when it has a `/`. Otherwise it is searched in the `PATH` that the program gets, so an entry `PATH=..` in `env` counts. A path that is not absolute starts in `cwd`. |
| Input | `run_program` and `pipe_programs`: empty. With options: `stdin`. `spawn_program`: the input of your program. |
| `NotFound` | No such program or no such `cwd`. The shell functions give the `status` 127 instead, because the shell itself started. |
| `PermissionDenied` | The file has not the right to run, or it is a folder. |
| `InvalidInput` | A program without a name, a zero byte, an entry of `env` without `=`, a `timeout_ms` below 0. |
| `Io` | Everything else, such as arguments that are too long for the system, or a script without a first line `#!`. |
| Time limit | The program is stopped, and the `status` is 124. `spawn_program_with` refuses one (`InvalidInput`): use `is_running` and `kill`. |
| `pipe_programs` | The `status` and the output are the ones of the last program, the `stderr` is the one of all. When a program does not start, the others are stopped. |
| Windows | These functions do not work there yet: `Io`. |

## `std.env`

```liyana fragment
enum EnvError {
    NotFound,
    PermissionDenied,
    InvalidInput,
    Io,
}

struct EnvEntry {
    key: String,
    value: String,
}

fn get(key: String) -> Result[String, EnvError] effects { env } capabilities { env }
fn set(key: String, value: String) -> Result[Bool, EnvError] effects { env } capabilities { env }
fn remove(key: String) -> Result[Bool, EnvError] effects { env } capabilities { env }
fn cwd() -> Result[String, EnvError] effects { env, fs } capabilities { env, fs }
fn set_cwd(path: String) -> Result[Bool, EnvError] effects { env, fs } capabilities { env, fs }
fn args() -> Vec[String] effects { env } capabilities { env }
fn arg_count() -> Int effects { env } capabilities { env }
fn arg_at(index: Int) -> Option[String] effects { env } capabilities { env }
fn all_vars() -> Vec[EnvEntry] effects { env } capabilities { env }
fn home_dir() -> Result[String, EnvError] effects { env, fs } capabilities { env, fs }
fn temp_dir() -> Result[String, EnvError] effects { env, fs } capabilities { env, fs }
fn os_name() -> String effects { env } capabilities { env }
fn arch() -> String effects { env } capabilities { env }
fn exit(code: Int32) -> () effects { env } capabilities { env }
```

Notes:
- `args`, `arg_count`, and `arg_at` expose the process argument snapshot.
- `all_vars` returns a deterministic snapshot of environment key/value pairs.
- `home_dir`, `temp_dir`, `os_name`, and `arch` are the stable metadata helpers used by config/bootstrap code.

## `std.path`

```liyana fragment
fn join(left: String, right: String) -> String
fn basename(path: String) -> String
fn dirname(path: String) -> String
fn extension(path: String) -> String
fn is_abs(path: String) -> Bool
```

These functions only work on text and never look at the disk. They keep every byte, also a zero byte. The functions of `std.fs` refuse a path with one (`InvalidInput`).

## Runtime ABI

LLVM/runtime entrypoints used by codegen:

- `aic_rt_proc_spawn`
- `aic_rt_proc_wait`
- `aic_rt_proc_kill`
- `aic_rt_proc_run`
- `aic_rt_proc_pipe`
- `aic_rt_proc_run_programs`
- `aic_rt_proc_spawn_program`
- `aic_rt_env_get`
- `aic_rt_env_set`
- `aic_rt_env_remove`
- `aic_rt_env_cwd`
- `aic_rt_env_set_cwd`
- `aic_rt_path_join`
- `aic_rt_path_basename`
- `aic_rt_path_dirname`
- `aic_rt_path_extension`
- `aic_rt_path_is_abs`

## Example

- `examples/io/run_program.liy`: arguments from outside, errors, options and pipes
- `examples/io/subprocess_pipeline.liy`
- `examples/io/process_pipeline.liy`: the functions with the shell
