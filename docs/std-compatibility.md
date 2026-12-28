# Std Compatibility And Deprecation Policy (E6)

*For users of AICore.*

This document defines how std APIs evolve without breaking consumers unexpectedly.

## Baseline

- Canonical snapshot: `docs/std-api-baseline.json`
- Check command:

```bash
aic std-compat --check --baseline docs/std-api-baseline.json
```

CI runs this check and fails when baseline symbols are removed or changed.

The snapshot also records what each function does with the parameters that can hold a value with one owner, such as a `Map` or a value of a generic type: `borrows`, `takes_if_result_kept` or `takes` (see [Memory](reference/memory.md#how-to-see-the-mode-of-a-parameter)). A change to the right in this list breaks callers, who get `E1277`, so the check fails. A change to the left is compatible. Parameters that can only hold data are not recorded: such a change costs a copy at most.

Since schema version 5 it also records which parameters a function [changes](reference/memory.md#changes-of-a-map-or-set-of-the-caller) for its caller (`changes`), as `map.insert` does. A function that starts to change one fails the check, and one that stops is compatible.

The snapshot has no `ensures` clauses of the functions in C ([what they are](intrinsics-runtime-bindings.md#clauses-about-c-code)). A change of such a clause breaks no program: it can only change how many places `aic check --show-checks` proves.

## Deprecation

Deprecated std APIs are declared in `src/std_policy.rs`. `since` there is the first version of the compiler that warns about the API, so it is never later than the version in `Cargo.toml`.

Current warning:

- `E6001`: deprecated API usage warning with replacement guidance

Rule:

1. Introduce replacement API.
2. Keep old API available and mark deprecated.
3. Emit `E6001` warning with migration help.
4. Update docs/examples.
5. Only remove API in a planned compatibility window with baseline update.

## Breaking Changes

Policy lint failure:

- `E6002`: compatibility check detected removed/changed std API symbols, or a function that takes a parameter it only borrowed before.

To intentionally break compatibility, update:

- std API implementation
- deprecation/migration notes
- `docs/std-api-baseline.json`

and document rationale in the related issue/PR.

A module that leaves `std` also gets a row in `REMOVED_MODULES` in `src/std_policy.rs`. The row has the address of the package that has the module now, or a sentence that says what a program does without it. `E2100` shows it for an `import` of the module. A function or a type that leaves a module that stays gets a row in `REMOVED_ITEMS` in the same file, and each error for its name shows the text of the row. A field that leaves a type gets a row in `REMOVED_FIELDS`.

### Migration notes

| Change | What to do |
|---|---|
| An error of `std.json` says where it is (#570). `InvalidType`, `MissingField`, `InvalidNumber`, `InvalidString` and `InvalidInput` of `JsonError` have the path as a value, such as `notes[2].title`. `UnknownVariant` has two values, the path and the text of before. | Write `MissingField(_)` or `MissingField(path)` in a pattern, `UnknownVariant(_, text)`, and `InvalidInput("")` for an error of your own. `aic check` names each place (`E1242`, `E1208`, `E1215`), and `aic diag apply-fixes` corrects the patterns without a value. See [the guide](json-migration.md#an-error-says-where-it-is). |
| After `proc.is_running` returned `Ok(false)`, `proc.wait` returns the status, `proc.kill` returns `Ok(true)`, and `is_running` returns `Ok(false)` again. Before, all three returned `UnknownProcess`, and the status was lost. | Nothing |
| `iter()` of a `Map` or `Set` returns another type. It makes the list of the entries once: `LazyIter[MapEntry[K, V], Vec[MapEntry[K, V]]]` and `LazyIter[T, Vec[T]]`. Before, the state was the map or the set, and a loop took time in the square of its size. A `for` loop does not use the map up any more. | Change the type where a program writes it, for example in a field. A `for` loop and calls such as `m.iter().map(f)` stay as they are. |
| `std.concurrent` has `try_spawn_with_stack`, a task with a larger stack for a deep recursion (#665). A function of the program with this name stays the one that the program calls. | Nothing. A loop with a list of open work that is there only because of the stack can be a recursion again ([sizes and errors](reference/memory.md#running-out-of-stack)). |
| `std.math` has `asinh`, `acosh`, `atanh`, `expm1` and `log1p`, and `std.string` has `float_to_exponent` (#639). A function of the program with one of these names stays the one that the program calls. | Nothing. A function of your own can go when it does the same. |
| These functions have a new `requires` clause: `repeat` (`count >= 0`), `float_to_fixed` (`decimals >= 0`) and `float_to_precision` (`digits >= 1`) in `std.string`; `abs_int`, `floor_div`, `floor_mod`, `to_epoch_days`, `to_utc_millis`, `add_days`, `add_hours`, `diff_seconds` and `diff_days` in `std.time`. A call that breaks a clause panicked before, or ran without an end. `aic check` refuses it now when the argument is always wrong (`E4006`). The panic of the others is `requires failed in repeat`, and not `AIC_RT_STRING_ERROR`. No `total` function breaks: it could not call one of these before (`E2013`), and still cannot. | Check the number before the call. For a time, `time.checked_utc_millis(value)` is `None` when the functions of `std.time` cannot use it. A test that wants the panic needs `#[should_panic]`. |
| Large numbers have a result where the program panicked or did not end before: `add_days`, `add_hours`, `date_from_epoch_days`, `from_utc_millis`, `day_of_week` and `format_offset` in `std.time`, a timeout of the largest `Int`, `skip` of an iterator with a count above its length, and a read with a limit such as the largest `Int`. `buf_slice` returns `InvalidInput`, and `slice_bounds` returns `None`. | Nothing |
| `net.async_tcp_send` with a timeout below 0 sends nothing and returns `InvalidInput`. Before, it returned the error, but sent the data. | Nothing |
| `std.http`, `std.http_server` and `std.router` left `std` (#554). An `import` of them is `E2100`. | Use the packages [`http`](https://github.com/keaz/aicore-http) and [`routing`](https://github.com/keaz/aicore-routing). [HTTP and routing are packages](io-migration.md#14-http-and-routing-are-packages) has a table with the old and the new calls. |
| `std.url` left `std` (#559). An `import` of it is `E2100`. | The package [`http`](https://github.com/keaz/aicore-http) takes the URL of a request as text. For another address see [Addresses without `std.url`](io-migration.md#addresses-without-stdurl). |
| A function takes a parameter over when it changes it and the value has one owner: a `MutexGuard`, a type with `drop`, a struct with a handle in it. Before, the change was lost at the end of the value. A use after the call is `E1277`. A change through a second name (`let mut k = v[0]; k.n = 1;`) and such a value in a `dyn` value are `E1327`. | See [Changes of a value with one owner](reference/memory.md#changes-of-a-value-with-one-owner): take a `RefMut`, use `&mut self`, or change the element in its place. |
| `guard_set(guard, value)` takes the guard over, also when nothing keeps the result. `let _ = guard_set(guard, 1);` stores 1 and gives the lock back. Before, it stored nothing. | Keep the result to go on with the lock: `let next = guard_set(guard, 1);`. |
| A function that changes a `Map` or `Set` of its caller takes a `RefMut` or returns the value (#549). Everything else is `E1378`, also in a method with `self` and through a `Ref`. | Run `aic migrate <path>` (rule `MIG004`), and read its edits: a change that nobody meant is a fault in the function. See [Migration](security-ops/migration.md#hidden-changes-of-a-map-or-set-mig004). |
| A closure that changes a captured `Map` or `Set`, or a value through a captured `RefMut`, has the effect `change` (#549). `Fn() -> Int` does not take it (`E2016`). | Write the effect in the type of the parameter or field, `Fn() -> Int effects { change }`, or give the function an effect variable. The functions of `std` have one already. |
| A contract that changes a `Map` or `Set`, itself or through a call, is `E2002` (#549). | Move the change into the body. A function that only changes a map of its own can stay. |
| A trait for `dyn` cannot change a `Map` in the value behind it (#549), because it has no `&mut self` methods (`E1370`). | Put the map into a `Mutex`, or use a type parameter with the trait as bound in place of `dyn`. |
| `std.panic.PanicInfo` has the field `file`, and `line` and `column` are places in that file, not only in the one with `main`. | Print `file` in front of `line`. A pattern without `..` and a literal need the new field. |
| `std.config` and `std.log` are gone (#556). `E2100` for their `import` names the package that has them. A logger is a value there: `info("text")` is `info(logger, "text")`. | See [Configurations and logs are packages](io-migration.md#16-configurations-and-logs-are-packages). |
| `std.pool`, `std.retry` and `std.secure_errors` are gone (#555). `E2100` for their `import` says what to do. The first two are packages now, with the same names. | See [Pools and retries are packages](io-migration.md#15-pools-and-retries-are-packages). |
| `change` is an effect of the language (#549), so `effect change;` is `E2022`. | Give your effect another name. |
| Only `std` makes handles (#495). A literal such as `FileHandle { handle: 0 }`, a use of the field `handle`, a write to `Vec.len`, and a use of `Vec.ptr` or `Vec.cap` are `E2102`. `net.tcp_stream(number)` is gone, the payload functions of `std.concurrent` are for `std` only, and `async_accept_submit` returns an `AsyncAcceptOp`, whose result is the `TcpStream`. | Run `aic diag apply-fixes` on the file, then see [Only `std` makes handles](io-migration.md#11-only-std-makes-handles). |
| `join`, `join_value`, `join_task`, `cancel_task`, `close_sender` and `close_receiver` use up the variable that they get, also through a helper function or in only one branch (#495). A second join of the same variable, or a `send` after the close, gets `E1277`. Such a call always failed at run time, except a join after `cancel_task`, which returned `Cancelled`. | Move the use before the call. To wait for the end of a cancelled task, or to look at the error of a closed channel, make a copy before the call and use the copy (`let ends = task;`). |
| A float prints as the shortest text that reads back: `0.3` and not `0.29999999999999999`, and a `Float32` of `0.1` as `0.1` (#526). From 1e16 on it has an exponent (`1e+16`). `print_float` writes `NaN` and `inf`, and not `nan.0` and `inf.0`. | Update golden files and hashes of texts. Old texts read back as the same numbers. |
| `parse_float` takes decimal numbers only (#526). `0x10`, `0x1p4` and a text that goes on after a zero byte are errors. Numbers close to zero, such as `4.9e-324`, are no error any more, and `1e-400` is `0.0`. | Read a hexadecimal number with a function of your own. |
| `Iterator[State, Item]` and `Iterable[Collection, Item, State]` have only their first type parameter, and the types `Item` and `State` in the block. `next` and `iter` have no type parameters (#478). A program that writes an own `impl` of one of them gets `E1345`. Calls, loops and adapters do not change. | Run `aic diag apply-fixes` on the file. [Iterators](reference/iterators.md#from-the-former-traits) shows both forms. |
| Property tests also try the edges of a type: the smallest and the largest integers, powers of two, `-0.0`, very large and very small floats, and characters outside ASCII. Before, an integer was from -100 to 100 and a text was ASCII. A property such as `add(a, b) == add(b, a)` can fail now, because the sum overflows. | This is a fault that the property did not find before. When the numbers of the program are smaller, take a smaller type for the parameter (`Int32`), or a type of your own with a generator that calls `gen.int_in(low, high)`. [Property tests](std-api/testing.md#property-tests) has an example. |
| A socket or TLS stream that the program closed gives `ConnectionClosed` (#547). Before, it was `NetError.InvalidInput` and `TlsError.ProtocolError`, as for a wrong argument. This also counts for a second close and for a listener. | An arm for `InvalidInput` or `ProtocolError` that meant a closed handle goes to `ConnectionClosed`. `io.from_net_error` turns `ConnectionClosed` into `EndOfInput`; the readers of `std.io` still give `InvalidInput` for a closed stream. |
| An exact or framed read that fails takes nothing from the stream (#547). Before, the part that came was lost after a timeout. `tls_recv_exact` and `tls_recv_framed` return `Timeout` when the time is over, and not `Io`. | A program can call the function again after a `Timeout`, and does not have to close the connection. A program that went on with another read after an error gets the part now. |
| The time limits of `tls_connect_addr` and `tls_accept_timeout` cover the TLS handshake, and a handshake that the other side ends is `TlsError.ConnectionClosed` with every version of OpenSSL (#547). Before, a peer that sent nothing held the call without an end, and OpenSSL 3 and 4 gave `HandshakeFailed`. | Give a client enough time for the connection and the handshake together. A server for more than one client uses `tcp_accept` and the new function `tls_accept_stream` in a task, and a client on an open connection can use `tls_connect_timeout`. |
| The limit of `tcp_connect` holds for all addresses of a name together, and slow addresses get their tries at the same time (#547). Before, each address had the full limit one after the other, so a limit of 3 seconds could take 6 or more. | A limit that was short, because it counted for each address, can need more time now. A server can see a connection that closes at once, when a client reached it at two addresses. |
| `TlsConfig` holds the text of the certificates and of the key, and not their paths (#497): `ca_cert_path`, `client_cert_path` and `client_key_path` are `ca_cert_pem`, `client_cert_pem` and `client_key_pem`. | Read the file with `fs.read_text(path)`. See [`TlsConfig` holds certificates and not paths](io-migration.md#12-tlsconfig-holds-certificates-and-not-paths). |
| **Security.** A TLS client with `verify_server: true` accepts only a certificate that names the server. Before, a client without a `server_name` accepted the certificate of every other host of a trusted issuer. `tls_connect_addr` takes the host of its address now, and `tls_connect_with_config` and `tls_connect_timeout` return the new error `TlsError.ServerNameMissing`. For an IP address, the certificate has to name the address. | Give `server_name` the name in the certificate, and add an arm for `ServerNameMissing` to a `match` with every variant. See [A TLS client checks the name of the server](io-migration.md#13-a-tls-client-checks-the-name-of-the-server). |
| A program that opens TLS connections does not build on a computer without OpenSSL or `pkg-config`: `aic build` stops with `E5040`. Before, the build ended without a message, and each TLS function of the program returned `ProtocolError`. A program that opens no TLS connections loads no OpenSSL any more, and also runs on a computer without it. | Install OpenSSL and `pkg-config` where the program is built. |
| **Security.** `tls_peer_cn` reads the common name of the certificate as a field, and gives the last one when there are several. Before, it searched for `CN=` in the text of the whole subject, so another part of the subject could contain the name. The function `tls_subject_cn_value` is gone. | A program that lets a client in because of this name has to look at its certificates: with more than one common name the result can be another one. For the names of a server, use `tls_peer_san_entries`. |
| **Security.** A program cannot change its own sandbox. `env.set` and `env.remove` return `PermissionDenied` for `AIC_SANDBOX_*` when the policy of `aic run` denies something, and for `AIC_TEST_NO_REAL_IO` in `aic test`. `proc.run_with` and the other functions with `RunOptions` do so for these names in `env`. Before, `env.set("AIC_SANDBOX_ALLOW_NET", "1")` opened the network. | To let tests use real files, sockets and processes, call `AIC_TEST_NO_REAL_IO=0 aic test`. |
| **Security.** `aic run` does not start a program with C code when its sandbox policy denies something (`E5041`). C code is an `extern` function, also one in a package, and an entry in `[native]`. Before, the program ran, and its C code could do what the policy denies. | Use functions of `std`, or a policy that denies nothing for a program that you trust. |
| **Security.** A `std/` folder of a project or of a package is no part of the standard library any more. A module `std.*` in it is `E1314`, and a file with the name of a module of `std`, such as `std/io.aic`, replaces nothing (warning `E2127`). Before, a module there could make values out of any address in memory, without C code and also in a sandbox. | Give the module another name. To use another standard library, set `AIC_STD_ROOT` to its folder. |
| `fs.walk_dir` returns the names of everything below the directory, also in the directories in it. Before, the list had only a length, the number of entries of the directory itself, and a read of a name could end the program. | For the number of entries of one directory, use `list_dir`. |
| `fs.copy` returns `InvalidInput` when both names are the same file, also through a link. Before, the file was empty afterwards. | Skip the copy when the target is the source. |
| `std.regex` works with characters. Before, `.` was one byte, so it cut a letter such as `é` in two. `find_all` checks each match in its text, so `^` matches only at the start. `find_all_step` and `find_all_collect` are gone. | Use `find_all`. |
| `text[a..b]` panics when `b` is above the number of characters, and `range.slice_string` returns `None`. Before, a text with a letter such as `é` accepted bounds up to its number of bytes, and the result was shorter than the range. | Compare the bounds with `string.char_count`. |
| `tcp_send_timeout` returns when its time is over. Before, it could wait without an end. | After a `Timeout`, a part of the data can be sent already. Close the connection, or use a protocol that can continue. |
| `tcp_recv`, `tls_recv` and their variants return no bytes for a limit of 0. Before, this was `ConnectionClosed`. | Nothing |
| `net_format_host_port` writes an IPv6 address with brackets, `[::1]:80`, and `net_parse_host_port` reads it. The host of `tcp_local_endpoint` and the like has no brackets. Before, these functions refused IPv6. | Join a host and a port with `net_format_host_port`, and not with `:`. |
| `path.dirname("")` is `"."`, as for every name without a folder. Before, it was `"/"`. | Nothing |
| `std.error_context` is gone (#559). No part of `std` used it. | Keep the error and a text in a struct of the program. For an `IoError`, `std.io` has `io_error_context`, `with_context` and `error_chain`. |
| `spawn_task`, `spawn_group`, `select_first`, `IntChannel` and all functions with an `IntChannel` are gone from `std.concurrent` (#559). `spawn_task` waited and gave back `value * 2`, so only tests had a use for it. Each use is an error whose help names the replacement. | Use `try_spawn`, `try_scoped` with `try_scope_spawn`, and the channels with a type: `try_buffered_channel::[Int](n)` gives a `Sender[Int]` and a `Receiver[Int]`. See [Migration Strategy](io-concurrency-runtime.md#migration-strategy-legacy---generic). |
| The framed reads are gone from `std.net` and `std.tls` (#559): `tcp_stream_recv_framed`, `tls_recv_framed`, `byte_stream_recv_framed`, their variants, `tcp_stream_frame_len_be`, `tls_frame_len_be`, `FrameLengthU32` and `TlsFrameLengthU32`. A length of 4 bytes before the data is one protocol of many. | Read the length with `tcp_stream_recv_exact`, `tls_recv_exact` or `byte_stream_recv_exact`, and then so many bytes. Keep the length until the data is complete, because a `Timeout` between the two reads leaves only the data in the stream. `examples/io/exact_reads.aic` has a reader that does it. When several tasks read from one stream, put the reader into a `Mutex`. |
| `std.args` is gone (#559). It is a package now, with the same names and rules. `env.args()` stays. | Add `args = { git = "https://github.com/keaz/aicore-args", tag = "v0.1.0" }` to `[dependencies]` in `aic.toml`, run `aic lock`, and write `import args;` in place of `import std.args;`. |
| A process of `std.proc` gets the input, the output and the errors, and no other open file or connection of its parent (#558). | Give it the data as input or the name of a file. A path such as `/dev/fd/5` in a command does not work any more. |
| `pipe` and `pipe_chain` give each command a shell of its own (#558), so all of its output goes to the next one. Before, they joined the texts: `pipe("echo b; echo a", "sort")` sorted only the output of `echo a`. | A command that begins one thing and ends in the next command, such as `(echo a` and `cat)`, does not work any more: put it into one command for `run`. |
| Writes to an open file wait in a buffer of 8 KiB (#617). Before, `file_write_str` and `write_file_stream` gave each text to the system at once. Now a read of the same path can miss the newest texts, a program that is killed can lose them, and an error can come from a later call. | Call the new `file_flush` where this matters, and look at the result of `file_close`. See [Writes to a file wait in a buffer](io-migration.md#17-writes-to-a-file-wait-in-a-buffer). |
| `concurrent.tl_get` has the clause `requires tl.handle != 0`, and `try_thread_local` promises it for its result (#611). The result of a `thread_local` that failed breaks it. The program stopped there before, too, but with the message `tl_get: the thread-local does not exist`. Now it is `requires failed in tl_get`. | Use `try_thread_local` and handle its error. In a package with `panic = "deny"`, a `ThreadLocal` that comes in as an argument has no proof: accept the call with `#[may_panic(requires, reason = "..")]`, when all of them come from `try_thread_local`. |
