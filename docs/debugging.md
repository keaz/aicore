# Debugging Liyana Programs with LLDB/GDB

*For users of Liyana.*

This workflow uses compiler-emitted debug metadata from:

```bash
liyana build <input.liy> --debug-info -o <output-binary>
```

`--debug-info` enables LLVM debug metadata and compiles with `clang -g`.

On macOS, clang writes the debug information of an executable to `<output-binary>.dSYM`
next to it. Move both together. An object file or a library contains its own. The
temporary folder of the build is not needed and is removed.

## 1. Build a debuggable binary

Example:

```bash
liyana build examples/e5/panic_line_map.liy --debug-info -o target/debug/panic_line_map_dbg
```

Expected CLI output format:

```text
built target/debug/panic_line_map_dbg
```

Running the binary directly (outside a debugger) should still show source-mapped panic locations:

```text
Liyana panic at panic_line_map.liy:4:11: panic_line_map example
```

The place is the file, the line and the column of the code that panics, also without `--debug-info`, with `--release` and in `liyana test`:

- The path starts at the folder of the project, such as `src/shop/stock.liy`, or at the folder of the file in a program without `liyana.toml`. A file of another package has the name of this package in front, such as `util/src/half.liy`. The program never contains the other folders of the computer that built it.
- A failed contract names the clause, a failed invariant the clause at the struct.
- `assert`, `assert_eq` and `fail` of `std.testing`, `io.panic`, and each other function of `std` that declares the effect `panic` name the place of their call.
- The message has no place (`Liyana panic: <message>`) for a panic in another function of `std`, such as `string.repeat` with a negative count, and for an assertion that the program calls as a function value. Use a stack trace then.

Enable runtime stack traces when needed:

```bash
LIYANA_BACKTRACE=1 target/debug/panic_line_map_dbg
```

`LIYANA_BACKTRACE` follows `RUST_BACKTRACE`-style semantics: `0/false` disables, any other non-empty value enables.

With `--debug-info`, each call in a source has a line with its place, in the same
form as the place of the message:

```text
Liyana panic at src/shop/stock.liy:16:5: index_out_of_bounds{op:index}: index is out of bounds
stack backtrace:
  ...
  2: 2   stack_trace                         0x0000000104fe4fcb aic_price_at + 239
      at src/shop/stock.liy:16:5
  3: 3   stack_trace                         0x0000000104fe4d73 aic_reduced + 59
      at src/main.liy:11:17
  ...
```

- The program reads these lines from its own debug information. It starts no other
  program, and nothing has to be installed. On macOS they are in `<program>.dSYM`, which
  must be next to the program and from the same build. On Linux they are in the program.
- When the debug information is missing, cut or changed, the trace has no such lines. The
  message and the exit code of the program stay the same.
- A call in the C runtime has no place, and code that the compiler adds has none.
- When the optimizer made one function of several, they have one line together: the place
  in the innermost one.
- The program reads up to 128 MiB of debug information. A larger program has a trace
  without these lines.
- A stack overflow and a WebAssembly program have no trace.

`examples/ops/stack_trace` is a program to try this with.

A trace has each call that is active, up to 64 of them. This holds for a build without an option for the level. With `--release`, and with each `--opt-level` from 1 on, a function can be a part of its caller, and then only the caller is there. So a function that calls itself 20 times can have 19 lines, and `aic_main` can be a part of `main`. Which functions these are depends on the version of clang. The place in the first line of the message is always right. On Linux a trace has the names of the functions only with `--debug-info`. Without it, it has the addresses, and `addr2line -f -e <program> <address>` finds the names in the program. An address in a trace is the last byte of the call, so it always belongs to the caller. The functions of a program keep their frame pointer on macOS, which the trace needs. This costs 0% to 3% of the instructions in the programs that we measured.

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
(lldb) breakpoint set --file main.liy --line 12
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
- The parameters and local variables of `.liy` code with their types, see below.
- With `--release` or `-O1` to `-O3`, LLVM can join or remove lines, and calls in tail
  position have no frame.

### Variables

`frame variable` in lldb, and `info args` and `info locals` in gdb, show the variables
that the source can name at this line:

```text
(lldb) frame variable
(long) n = 21
(String) name = (ptr = "hallo", len = 5, cap = 5)
(Point) p = (x = 4, tall = true, y = 6)
(Shape) s = (variant = Circle, Circle = 9, Named = (ptr = "", len = 4301182624, cap = 6171904896))
(Vec[Int]) list = (ptr = 0x000000010066d8c0, len = 3, cap = 3)
```

| Value | What the debugger shows |
| --- | --- |
| `Int`, `Float`, `Bool`, `Char` and the numbers with a width | The value |
| `String` | `ptr`, `len` and `cap`. `ptr` is a text of C, so a zero byte ends it. |
| struct | Its fields |
| tuple | `_0`, `_1` and so on |
| enum | `variant` is the name of the variant. Below it is one member for each variant that has a value. Only the member with the name in `variant` is valid: the values of all variants share the same bytes. An enum such as `Option[Box[T]]`, or a tree of boxes, has [no number for the variant](llvm-backend.md#enum--adt-layout). There, `variant` is the address itself when the script below does not run. |
| `Vec` | `ptr`, `len` and `cap`. `print list.ptr[2]` shows an element. |
| `Box`, `Ref`, `RefMut` | The address. `print *node.value` shows the value. |
| `Map`, handles | The number that the runtime uses for them |
| closure, `dyn` value, `async` call | The addresses of its parts |

The debug information also has a script that shows a text as a text, the elements of a
`Vec`, and only the variant that an enum has. A debugger runs a script of a program only
after you allow it:

- lldb on macOS says at the start that the program contains a script, and prints the
  command that runs it (`command script import ...`). To allow it for all programs, put
  `settings set target.load-script-from-symbol-file true` into `~/.lldbinit`.
- gdb needs `add-auto-load-safe-path <folder of the program>` in `~/.gdbinit`.
- lldb on Linux does not find the script. Everything else works.

```text
(lldb) frame variable
(String) name = "hallo"
(Shape) s = Circle {
  Circle = 9
}
(Vec[Int]) list = len = 3 {
  [0] = 10
  [1] = 20
  [2] = 30
}
(lldb) frame variable list[1]
(long) list[1] = 20
```

It shows up to 1000 elements and, in lldb, 4096 bytes of a text.

- A variable is there from the end of its `let` to the end of its block. When a second
  `let` uses the same name, the debugger shows the newest one.
- After a value moved to another owner, its old name can still show it, or an empty value.
- `print` and conditions of breakpoints use the rules of C. They know no functions,
  methods and operators of `.liy` code.
- With `-O1` to `-O3` the optimizer removes variables. The debugger then says `optimized
  out`, `not available` or `no location`. It never shows a wrong value. So at these levels
  only numbers, `Bool`, `Char` and references can have a value, and structs, enums,
  `String`, `Vec`, 128-bit integers, `self` behind a reference, captured values and a
  variable whose name a later one takes never have one. Build without `--release` to see
  all values.
- On macOS, a program that lldb starts can wait for a permission when it is on a removable
  disk. Put the program on the disk of the system then.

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
- `list` should resolve to `.liy` source locations when debug info is present.
- `break main.liy:12` stops at a line of a source file.
- `info args` and `info locals` show the [variables](#variables).

## 4. Fast sanity checks

- Confirm build used `--debug-info` (without it, the program has no lines of sources).
- On macOS, `dwarfdump --uuid <program> <program>.dSYM` shows the same UUID twice. A
  debugger ignores a `.dSYM` with another UUID.
- Keep the source tree at the same paths used during build so debugger source lookup works.
- Use a deterministic output path (`-o target/debug/<name>`) so repeated sessions reuse symbols.

## 5. DAP bridge for editors

Liyana exposes a DAP bridge command:

```bash
liyana debug dap
```

Backend resolution order:

1. `--adapter <path>`
2. `LIYANA_DEBUG_ADAPTER`
3. `lldb-dap` on `PATH`
4. `lldb-vscode` on `PATH`

For VSCode, use `tools/vscode-aic` and run the command palette action:

```text
Liyana: Create launch.json
```

The extension launches `liyana debug dap` and auto-builds `.liy` and `.aic` entry files with `--debug-info`.
