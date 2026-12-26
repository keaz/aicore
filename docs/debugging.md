# Debugging AIC Programs with LLDB/GDB

This workflow uses compiler-emitted debug metadata from:

```bash
aic build <input.aic> --debug-info -o <output-binary>
```

`--debug-info` enables LLVM debug metadata and compiles with `clang -g`.

On macOS, clang writes the debug information of an executable to `<output-binary>.dSYM`
next to it. Move both together. An object file or a library contains its own. The
temporary folder of the build is not needed and is removed.

## 1. Build a debuggable binary

Example:

```bash
aic build examples/e5/panic_line_map.aic --debug-info -o target/debug/panic_line_map_dbg
```

Expected CLI output format:

```text
built target/debug/panic_line_map_dbg
```

Running the binary directly (outside a debugger) should still show source-mapped panic locations:

```text
AICore panic at panic_line_map.aic:4:11: panic_line_map example
```

The place is the file, the line and the column of the code that panics, also without `--debug-info`, with `--release` and in `aic test`:

- The path starts at the folder of the project, such as `src/shop/stock.aic`, or at the folder of the file in a program without `aic.toml`. A file of a package in another folder has the name of that folder in front, such as `util/src/half.aic`. The program never contains the other folders of the computer that built it.
- A failed contract names the clause, a failed invariant the clause at the struct.
- `assert`, `assert_eq` and `fail` of `std.testing`, `io.panic`, and each other function of `std` that declares the effect `panic` name the place of their call.
- The message has no place (`AICore panic: <message>`) for a panic in another function of `std`, such as `string.repeat` with a negative count, and for an assertion that the program calls as a function value. Use a stack trace then.

Enable runtime stack traces when needed:

```bash
AIC_BACKTRACE=1 target/debug/panic_line_map_dbg
```

`AIC_BACKTRACE` follows `RUST_BACKTRACE`-style semantics: `0/false` disables, any other non-empty value enables.

A trace has each call that is active, up to 64 of them. With `--release`, and with each `--opt-level` from 1 on, a function can be a part of its caller, and then only the caller is there. So a function that calls itself 20 times can have 19 lines, and `aic_main` can be a part of `main`. Which functions these are depends on the version of clang. The place in the first line of the message is always right. On Linux a trace has the addresses of the calls and not their names; `addr2line -f -e <program> <address>` finds the names. The functions of a program keep their frame pointer on macOS, which the trace needs. This costs 0% to 3% of the instructions in the programs that we measured.

## 2. LLDB workflow

```bash
lldb target/debug/panic_line_map_dbg
```

Inside LLDB:

```text
(lldb) breakpoint set --name aic_rt_panic
(lldb) run
(lldb) bt
(lldb) frame select 1
(lldb) source list
```

Notes:
- Break on `aic_rt_panic` to stop at runtime panic entry.
- `frame select 1` typically moves from runtime shim into generated program frames.
- `source list` uses DWARF locations emitted by `--debug-info`.

Breakpoints also work with the lines of a source file. Give only the name of the
file, or its path:

```text
(lldb) breakpoint set --file main.aic --line 12
(lldb) run
(lldb) next
(lldb) step
(lldb) finish
```

What the debug information contains:
- Each function, method, closure and `async` function has the lines of the file it is
  written in: a file of the program, of another package, or of `std`.
- A frame of an `async` function is the function that continues it (`__aic_async_poll_<n>`).
  Between it and the function that waits for it are frames of the runtime.
- The code that releases the values of a block has the line of the `}` of the block, so
  the caller of a `drop` method is there. After a panic it is the end of the function.
- The names and values of local variables and the types of `.aic` code are not in it:
  `frame variable` finds no variables in a frame of a `.aic` function. Print the value
  in the program instead.
- With `--release` or `-O1` to `-O3`, LLVM can join or remove lines, and calls in tail
  position have no frame.

## 3. GDB workflow

```bash
gdb target/debug/panic_line_map_dbg
```

Inside GDB:

```text
(gdb) break aic_rt_panic
(gdb) run
(gdb) bt
(gdb) frame 1
(gdb) list
```

Notes:
- `bt` shows mixed runtime and generated frames.
- `list` should resolve to `.aic` source locations when debug info is present.
- `break main.aic:12` stops at a line of a source file.

## 4. Fast sanity checks

- Confirm build used `--debug-info` (without it, the program has no lines of `.aic` files).
- On macOS, `dwarfdump --uuid <program> <program>.dSYM` shows the same UUID twice. A
  debugger ignores a `.dSYM` with another UUID.
- Keep the source tree at the same paths used during build so debugger source lookup works.
- Use a deterministic output path (`-o target/debug/<name>`) so repeated sessions reuse symbols.

## 5. DAP bridge for editors

AICore exposes a DAP bridge command:

```bash
aic debug dap
```

Backend resolution order:

1. `--adapter <path>`
2. `AIC_DEBUG_ADAPTER`
3. `lldb-dap` on `PATH`
4. `lldb-vscode` on `PATH`

For VSCode, use `tools/vscode-aic` and run the command palette action:

```text
AICore: Create launch.json
```

The extension launches `aic debug dap` and auto-builds `.aic` entry files with `--debug-info`.
