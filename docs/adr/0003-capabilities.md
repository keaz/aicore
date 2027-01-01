# ADR 0003: The `capabilities` clause and values that need none

*For contributors to the compiler.*

- Status: accepted (2026-12-25). Implemented: the rule for the clause (part 1) and directories as values (part 2).
- Date: 2026-12-25
- Applies to: the Rust reference compiler (`src/`) and `std/`. The self-host compiler is frozen and out of scope.
- Builds on: [ADR 0002](0002-ownership-memory-model.md) (one owner for handles and for types with a `drop` method), VERIFY-T6 ([#492]), VERIFY-T9 ([#495])
- Issue: VERIFY-T11 ([#497])

## Summary

`effects { fs }` says that a function uses files. `capabilities { fs }` says that it can use **all** files of the
computer. A function that works only on values it gets, for example an open file, has the effect and does not need the
capability.

So the two clauses are no longer equal, and the shorter signature is the safer one:

```liyana fragment
// Can read every file.
fn load(path: String) -> Result[String, FsError] effects { fs } capabilities { fs }

// Reads the file that the caller opened, and no other.
fn first_line(file: FileHandle) -> Result[String, FsError] effects { fs }
```

## Context

Before this record a function needed a capability for each of its effects. The two clauses had to be equal:

- In 565 of the 570 functions of `examples/` with a clause, both had the same names. In 4 of the other 5 the clause had
  one name too many. No reader learned anything from it.
- A function that reads a line of an open file needed `capabilities { fs }`, the same as one that deletes a directory.
- A method needed no clause, not even for `fs.read_text("/etc/hosts")`. So an `impl` was a way around the rule.

The language could already protect a value that stands for a right. Another module cannot make a value of a type with a
private field: not with a literal, a write, an `impl`, an own intrinsic, `clone`, `default`, `Arbitrary` or `extern`.
Two parts were missing: a rule that stops a function from going around such a value, and a value for a directory.

## Options considered

### (a) A parameter for each capability

`main` gets the capabilities as values, and each function of `std` takes one: `fs.read_text(sys.fs, "app.conf")`.

- For: one idea only. A value is the right, and there is no clause.
- Against: every program that prints or reads changes, at each call. Each function on the way gets a parameter for each
  kind. The protection is the same as in (b).

### (b) The clause is the parameter (chosen)

The clause stays and means "without a value for it". Values that exist already, such as `FileHandle` and `TcpStream`,
count as the narrow right.

- For: `main` and most programs keep their form. Signatures get shorter where a function works on a value.
- Against: two ideas, a clause and values. A reader must know that a missing capability is a statement.

### (c) Remove the clause

- For: 570 clauses less in `examples/`, and nothing was lost at that time.
- Against: no way to say in a signature that a function has narrow access.

### (d) No change

- Against: each function repeats its effects. The clause costs text and says nothing.

## Decision

AICore uses option (b).

### Rules

1. **A function needs a capability when it uses a function that has it.** It uses the function when it calls it, when it
   writes its name as a value, or when it lets a value go whose `drop` method has the capability.
2. **In `std`, a function has the clause when it takes a path, an address or a command, or makes something from
   nothing.** `fs.read_text(path)`, `net.tcp_connect(addr)`, `proc.run(command)`, `time.now_ms()`, `rand.random_int()`
   and `print_int(x)` have it. A function that works on a value has not: `fs.file_read_line(file)`,
   `net.tcp_stream_send(stream, data)`, `concurrent.send(tx, 1)`.
3. **Methods follow the same rule as functions**, also `drop` and the default bodies of traits.
4. **An `impl` cannot have a capability that the method of its trait does not have** (`E1108`). A call through a bound or
   a `dyn` value sees only the trait.
5. **An `extern` function has no clause, so its effects count for the caller.** For a declared effect (`effect db;`) the
   author decides, with the clause at the function that does the work.
6. **A clause that is too large is valid.** `aic check --warn-unused` names what is too much (`E2030`), with a fix. It
   says nothing about declared effects and about methods in traits, because there the clause is a decision of the author.

`panic` and `diverge` are no capabilities. Nothing changes in `effects { .. }`.

### Closures and function values

Who **writes** the closure, or the name of a function as a value, needs the capability. Who calls the value does not. A
closure carries the right with it, as an open file does. Function types say nothing about capabilities. The effects of
the closure still count where it is called.

### The end of a value

The end of a value counts as a call of its `drop` method, without an exception. Otherwise a struct whose `drop` method
deletes files would be a way around the rule.

### Intrinsics and deadlines

An intrinsic has no clause. Outside of `std` its effects count for the caller, as for an `extern` function. Inside of
`std` the author of the function writes the clause, and `tests/capability_tests.rs` has the list of the functions that
have it. So the clause of `std` is a statement of its author, and the checker looks at everything above the intrinsics.

This is also the answer for deadlines. `net.tcp_stream_recv_exact(stream, 4, 1000)` reads the clock for its own deadline.
It has the effect `time`, and it does not need the capability, because the caller learns nothing about the time from it.

### Readers and writers of `std.io`

The functions on a `Reader` or a `Writer` (`read_stream`, `write_stream`, `flush_stream`, `close_reader`, `close_writer`,
`stream_copy`) have `capabilities { io }`, although they work on a value. Anybody can write `Reader::ReadStdin`, so the
value is no proof of a right. The functions for one kind only (`write_file_stream`, `write_tcp_stream`) have none.

### Unix domain sockets

`net.unix_listen(path, ..)` and `net.unix_connect(path, ..)` have `capabilities { net, fs }` (#757). They open a
socket, as `tcp_connect` does, and they take the path of any file, as `fs.write_text` does. A listener also makes a file
and removes one. With one of the two capabilities alone, a function could do something that its clause does not say.

### Directories as values

`Dir` and `ReadDir` of `std.fs` are open directories. A function with one can use the files below it and no others.

1. **Two functions make a `Dir` from nothing.** `fs.open_dir(path)` has `capabilities { fs }`. `fs.scratch_dir()` has no
   clause: the new directory has only what the program puts there. The field of both types is `pub(crate)`, so a program
   gets `E2102` for a literal, a read or a write of it.
2. **The system resolves every name below the open directory**, and refuses a name that leads out. The text of a path is
   never compared. A comparison would miss links, and a link can change between the check and the use. macOS has
   `O_RESOLVE_BENEATH` for this, and Linux has `openat2` with `RESOLVE_BENEATH`.
3. **No system, no `Dir`.** An older system can ignore the flag without an error. So `open_dir` and `scratch_dir` first ask
   for the name `/`. When the system does not refuse it, they return `Err(Io())`. The same holds for Windows.
4. **`create_dir` and `delete` open the directory around the name first**, with the same check, and then use the last part
   alone. The calls of the system for these two have no flag of their own.
5. **Two types, and no value that says no at run time.** A write through a `ReadDir` is an error of `aic check`.
   `read_only()` returns a `Result`, because it opens the directory a second time, and that can fail.
6. **The directory of `scratch_dir` goes away with its value**, also after a panic. A `subdir` or a view does not keep it.
   After `env.exit` or a crash it can stay. `aic test` refuses real files, but not those in a scratch directory.

## What this does not do

**It protects against mistakes, not against hostile code.** An `extern` function with an empty `effects { }` clause can
delete a file, and the compiler cannot look into C. `aic run` refuses a program with C code when its policy denies
something (`E5041`), but `aic check` and `aic build` do not. Code that nobody trusts needs a container or a virtual
machine.

A hard link or a mounted disk below a directory counts as a part of it. Whoever puts it there has the right to do so.

A review gets shorter: the functions with `capabilities { fs }` are the ones that can touch any file.

## Consequences

- Functions on open files, sockets, processes, channels and locks lose the clause. `--warn-unused` finds them.
- A `drop` method that prints needs `capabilities { io }`, and the method in the trait too.
- A function that only makes a closure needs the clause of the closure's body.
- No function of `std` uses a file that a program names without the clause. `std.tls` did: a `TlsConfig` had the paths
  of certificates. It has their text now, and the program reads the files itself.
- The change can stop an existing program from compiling, so it is made before the first release. In `examples/` it
  changed 11 programs that work and 5 that show errors, and nothing in two projects outside of this repository.

## Not decided

Left out on purpose: capabilities for one host or one program, a directory in memory for tests, taking a right back, and
a list of capabilities for each dependency in `aic.toml`. `proc.run` takes a line for the shell, so a value for "one
program" would need another function first.

[#492]: https://github.com/keaz/aicore/issues/492
[#495]: https://github.com/keaz/aicore/issues/495
[#497]: https://github.com/keaz/aicore/issues/497
