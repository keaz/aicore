# What Is Missing Before AICore Is Production Ready: Study And Plan

*For the maintainer of AICore.*

Status: proposal of 2026-12-26. The user has made the decisions 1, 3, 4, 6, 8 and 9 and approved the proposed issues 1 to 6 and 18 for the first release. These are #557 to #562 and #563 now. The proposed issues 7 to 17 for version 1.0 are #564 to #574. They start after the first release. The rest is a proposal, and no issue exists for it yet. The programs ran with a compiler of 2026-12-25. Numbers such as `#476` are issues of this repository.

Each statement comes from a program that I ran or a measurement, unless it has the mark *(read)*. That mark means: I saw it in a file or in the CI results, and did not run it. The mark *(estimate)* means: I calculated it from other numbers.

- [Conclusion](#conclusion)
- [Part 1: Production readiness](#part-1-production-readiness)
- [Part 2: A web application](#part-2-a-web-application)
- [Part 3: Speed of built programs](#part-3-speed-of-built-programs)
- [Part 4: Completing the self-hosting](#part-4-completing-the-self-hosting)
- [Proposed issues in order](#proposed-issues-in-order)
- [Decisions for the user](#decisions-for-the-user)
- [Method and limits](#method-and-limits)

## Conclusion

**The language is close to ready. The way to deliver programs and packages is not.** A web application with login, forms, file upload, a JSON interface and live updates works today, and most of it passed the compiler at the first try. The largest gaps are outside of the language: how a program gets a package, and how a built program gets to another computer.

The five most important results:

1. **Packages cannot be shared between computers.** A dependency can only be a folder. Issues #554 to #556 move HTTP, routing, pools, retry, configuration and logs out of `std` before the first release. Then a user of the first release has no web server, if there is no way to fetch a package. So dependencies from git must come before the first release.
2. **The language is ready for such packages.** I wrote the HTTP server, the router and the logger the way a package must do it, in plain AICore without intrinsic functions. It answers as many requests per second as the server in `std` today, for 44 % more processor time. No gap of the language stops it.
3. **The compiler sends all functions to clang, also those that nothing calls.** Of the 2,757 functions in a program with the Postgres client, `main` reaches 344. With only these, clang needs 1.4 s instead of 13.1 s in a debug build.
4. **Loops over integers and floats are as fast as Rust. Collections are not:** a sort is 26 times slower, `Vec` 7 times, enums and structs 5.6 times. One cause explains most of it: each `v[i]` calls a C function. In a trial with an inline check, the enum program became as fast as Rust.
5. **The self-host compiler is not a start for a real one.** It accepts 16 of the 132 valid core examples and builds 1 of these 16. It cannot build a program that prints a number. Its backend knows functions of its own source by name. I recommend a new port of the Rust compiler, part by part, after version 1.0.

The recommended order:

| Step | What | Issues below |
|---|---|---|
| Before the first release | Packages from git, processes without a shell, the last library parts out of the core, license and support documents, a release that users can verify, only the functions that a program needs, true documents about the self-host compiler | 1 to 6 (#557 to #562), 18 (#563) |
| Before version 1.0 | Speed of collections, build time, stack traces and debugger, small gaps of the language and `std`, documentation of `std`, a policy for language versions | 7 to 17 (#564 to #574) |
| After version 1.0 | The self-host compiler, WebAssembly in the browser, a registry on the network | 19 to 24 |

Work that is already tracked stays where it is: the open issues for the first release (among them #553 to #562), green CI (#429), the first release (#476), the editor extension (#217), and the seven nightly runs for memory. The defects that this study found are in the defect list of the project, and other work fixes them. This report names them with "defect", and the list of issues does not repeat them.

## Part 1: Production readiness

### Packages first

This is the largest gap, because #554 to #556 make each web program depend on packages.

**What works** (ran): publishing to a folder, installing from it, the choice of the right version for `^0.1.0`, a lock file with checksums, packages that use other packages, and C libraries in a package *(read)*.

**What does not:**

- `{ git = "..", tag = ".." }` gives `internal error: dependency table missing 'path'`. A registry address with `https://` is read as a folder and gives `no packages found` (defects).
- Two packages that need different versions of a third one: `liyana lock` writes a lock file without a word, and then `liyana check` says `E2105: duplicate module declaration`. Nothing names the two versions.
- `liyana check` of a package without a `main` does not look at modules that nothing imports (defect).

**The order:**

| When | What |
|---|---|
| Needed for #554 to #556 | Dependencies from git with a tag, also for the dependencies of a package, a checksum in the lock file, a cache, and a clear error for two versions of one package (issue 1, now #557) |
| Before version 1.0 | The language version that a package needs (issue 16), and packages compiled once for all projects (issue 17) |
| Later | A registry server with search and version ranges (issue 24) |

**Where the packages live.** Decided on 2026-12-26: each package has its own public repository. For #554 to #556 these are six: [aicore-http](https://github.com/keaz/aicore-http), [aicore-routing](https://github.com/keaz/aicore-routing), [aicore-pool](https://github.com/keaz/aicore-pool), [aicore-retry](https://github.com/keaz/aicore-retry), [aicore-config](https://github.com/keaz/aicore-config) and [aicore-log](https://github.com/keaz/aicore-log). Each has its own versions and tags, such as `v0.1.0`, and a user fetches only what the program needs. The package is at the root of its repository. This has three results for the work:

- **Dependencies between repositories.** When the routing package uses the HTTP package, a program can get HTTP in two ways. So the clear error for two versions of one package is necessary from the start.
- **A change of the language can break six repositories.** One CI job in the compiler repository must build each package with the new compiler, each night and before a release, and name the package that breaks. It reads the packages from a list. This is part of #557.
- **The same setup six times.** Each repository needs a license, a CI file and a `README.md`. A small template keeps them equal.

**The order is decided too:** #557 comes before the first release, and the modules leave `std` only when it works.

### What is good

- **Correctness of the tools.** `liyana check` and `liyana build` agree in all my programs. Error messages have a position, a code and mostly a useful hint.
- **Load.** The web application of part 2 answered 128,000 requests, and its memory grew from 3,008 KB to 3,040 KB. With 4,000 open connections it had 4,002 threads and 143 MB, and it still answered in 0.05 to 0.13 s. After the connections closed it had 2 threads and 15 MB.
- **Hostile input.** The HTTP server refuses a request with two different lengths, or with a length and chunks. JSON with 100,000 levels, or 5 million times `[`, gives an error and no crash. The regular expression `^(a|aa)+$` on 36 characters needs less than 1 ms.
- **TLS as a client.** A wrong host name, an expired and a self-signed certificate give three different errors.
- **Check time.** It grows with the size of the program: 0.49 s for 9,109 lines, 1.07 s for 18,209, 2.59 s for 36,409 (processor time, 92 to 247 MB of memory).

### What is missing

| Area | Today | Needed for |
|---|---|---|
| Built programs | All macOS programs link two OpenSSL libraries by the path of Homebrew, so they do not start on a Mac without them. When `pkg-config` is not found, the build says nothing, and each TLS call of the program returns `ProtocolError`. | first release (defect). #476 needs the solution, see decision 2 |
| Manifest | Unknown keys and sections of `aic.toml` are ignored. `aic = ">=9.0"` passes with compiler 0.1.0. `liyana pkg install` writes the absolute path of the registry folder into `aic.toml`. | first release (defects) |
| Processes | `std.proc` starts each command with `/bin/sh -c`. There is no function that takes a list of arguments. `proc.run("echo converting " + name)` with `name = "photo.png; echo INJECTED"` ran the second command. | first release |
| CI | The last green run on `main` was on 2026-11-16 *(read)*. The Windows jobs are red by decision. See [below](#red-jobs-on-github) for the others. | first release, tracked (#429) |
| Release | No tag and no download *(read)*. The provenance file is signed with a shared secret (HMAC), so only the owner of the secret can verify it, and a user cannot *(read: `src/release_ops.rs`)*. | first release |
| Documents | `README.md` links to `LICENSE`, but the files are `LICENSE-APACHE` and `LICENSE-MIT`. No text says which license the C runtime has inside of a built program. There is no `SECURITY.md` and no change log. The support policy promises 18 months for a branch `release/0.1` that does not exist, and critical corrections in 2 days *(read)*. | first release |
| Debugging | With `--debug-info`, breakpoints and lines work in lldb. Variables do not: `no variable information is available`. A stack trace has names of functions, without files and lines. | version 1.0 |
| Language versions | No field, no policy. After the first release, each change of the language breaks programs without a warning. | version 1.0 |
| Build | Each build compiles the C runtime again: 0.47 s in a debug build and 3.1 s in a release build. The user must have `clang`. | version 1.0 |
| Documentation of `std` | Hundreds of functions have the text "with module-specific arguments" and no example. The list of the project counts 4,423 such lines *(read: `scripts/ci/std_doc_placeholders.json`)*. | version 1.0 |
| Editor | Completion, hover, definition, rename, formatting and actions exist. "Find all references" and help for arguments do not *(read)*. The extension is not published (#217). | version 1.0 |
| Security of `std` | `crypto.pbkdf2` is 10 times slower than OpenSSL (defect). `crypto.random_bytes` returns an empty value when the system gives no random numbers, and no error *(read: `part01.c`)*. | version 1.0 |
| Packages without a program | `liyana check` says `check: ok` for a library with a broken module, because it checks only what `main` reaches. | defect |
| Platforms | macOS on Apple processors and Linux have tests. The release list names macOS on Intel, but the job runs on an Apple processor *(read)*. | tracked (#476) |

### Red jobs on GitHub

I read the failed jobs of the last 10 runs of `CI` with a failure, all from 2026-12-25 *(read)*. Without the Windows jobs, these are the causes:

| Job | Runs | Cause | State |
|---|---|---|---|
| Linux Full Validation | 3 (`70cf1e80` to `38c97888`) | `the_solver_checks_conditions_and_names_the_value` in `newtype_tests` | passes in the runs after that |
| Linux Full Validation | 3 (`b1bd9e49` to `1a931f24`) | the size limit in `a_function_that_binds_a_large_enum_adds_little_code` | corrected in `792f97ef` |
| Execution Matrix (macOS) | 1 | `parse_pipeline_benchmark`: 108 ms, limit 57 ms. The other tests of the gate were 32 to 47 % slower than normal, so the machine was slow | the gate can fail again |
| Self-Host Bootstrap (macOS) | 1 | stage 0 needed 300,179 ms, limit 300,000 ms | the limit is reached. Issue 9 makes this build a little cheaper, but the limit needs a new value |

In 4 of the 10 runs, only Windows was red, or Windows and the time limit of the self-host job. So without Windows, the two time limits are the remaining risk for a green run.

## Part 2: A web application

### The test

I wrote a notes application: about 600 lines in 6 modules, and tests. It has pages in HTML with escaped text, a form, a file upload, static files, a JSON interface with checks of the input, accounts with a password hash and a session cookie, notes that stay in a file, configuration from the environment, JSON logs, and a clean stop at `SIGTERM`. Two small programs add live updates (server-sent events and a WebSocket). A client in Node.js and `curl` talked to all of them. A check of the whole application needs 0.27 s, and a release build 6 s of processor time and 770 KB.

### The result

The language contains only language features, and a web framework is a package. So each gap has one of two answers.

**Gaps of the language, `std` or the tools.** These are issues:

| Gap | Issue |
|---|---|
| No way to get a package from another computer | 1 |
| `tls_accept` does the handshake inside of the accept call. One client that connects and says nothing stopped the server for all others for 40 s, although the limit was 5 s | defect, together with #547 |
| A process needs a shell | 2 |
| An error of `json.decode` does not say which field is missing or wrong. A field cannot have another name in JSON | 13 |
| A `const` cannot be a pattern of a `match` (`E1245`), so numbers of routes stay numbers | 12 |
| Password hashes are slow, so a server must choose between slow logins and weak hashes | defect |

**Gaps that a package fills.** They need no issue for the language. They are a list of work for the packages of #554 and #556:

- An answer can be only text. `Bytes` gives `E1214`, and an image that goes through a `String` is damaged.
- The headers are a `Map`, so an answer can have only one `set-cookie`, and a second header with the same name replaces the first.
- No streaming, no WebSocket, and no HTTP over `TlsStream`.
- A refused request (too large, too many headers, wrong method) gets no answer. Status 303 is sent as `303 Unknown`.
- The router cannot tell a wrong method from a wrong path, and it does not decode `%2F`.
- No decoding of forms and uploads, no cookies, no HTML escape, no HTTP client.
- At a stop, 11 of 40 running requests lost their answer. The program must count its connections itself.
- A log entry has one text and no fields, and no number for each request. The log writes one character at a time while it holds a lock. In a test with 16 connections, most threads waited there.

### Can a package do this in plain AICore?

Yes. I wrote the parts of #554 and #556 the way a package must do it, without intrinsic functions and without C code. About 150 lines compiled at the first try.

| Package | What I tried | Result |
|---|---|---|
| HTTP/1.1 server | Limits for the head, connections that stay open, one thread for each connection, an answer of `Bytes`, two headers with one name, `400` and `431` for a wrong request | works |
| HTTP over TLS, answers in parts | One trait for `TcpStream` and `TlsStream`. The handler gets a function that sends the next part | works, `curl` read the chunked answer over both |
| Change to another protocol (WebSocket) | The package owns the stream, so it can give it to the handler | follows from the design. My WebSocket program did the same by hand |
| Routing | A `Vec` of routes, each with its own function, parameters in the path, 405 and 404 | works |
| A handler that panics | `panic.catch` around the handler | works, answer 500 |
| Logs | A logger is a value. 8 threads wrote 24,000 lines with `io.eprint_str` | works, no line was mixed |
| Pools, retry, configuration | These modules use no intrinsic function today | nothing is missing |

Measured in turns with the server in `std` and a small server in Rust, best of 4 runs of 40,000 requests:

| Server | Requests per second | Processor time for one request |
|---|---|---|
| Package form, plain AICore | 65,415 | 33 microseconds |
| `std.http_server`, C code | 63,725 | 23 microseconds |
| Rust, standard library | 72,269 | 13 microseconds |

So the limit of 20 % in #554 is reachable for requests per second. The processor time grows by 44 %. Issue 8 reduces that, because the package reads each byte in AICore: to read a request with 9 lines takes 7 microseconds, and Rust needs 1.4.

**No general gap stops these packages.** Two gaps make them harder: a package cannot be fetched (issue 1, now #557), and a TLS server cannot limit the handshake (defect). The features of the handler that were missing in the notes application are work for the package and need no issue for the language.

### Other library parts in the core

#553 to #556 cover the largest parts. I looked at each module of `std`, the commands of `liyana` and the runtime with the same rule. These parts are left:

| Part | What it is | Users in the repository | Recommendation |
|---|---|---|---|
| `std.args` (677 lines) | A parser for options with a help text. No intrinsic function. `env.args()` gives the arguments already | 1 example | Package. It was added on purpose by #498, so this is decision 9 |
| `std.error_context` (144 lines) | Text about the cause of an error. No intrinsic function | none | Remove |
| `std.url` (232 lines, 3 intrinsics in C) | A parser for addresses of the web | 2 | With the HTTP package of #554, without C code |
| `recv_framed` and its variants in `std.net` and `std.tls` (16 functions) | One form of a protocol: a length of 4 bytes, then the data. Written with `recv_exact` | tests only | Package or example. `recv_exact` stays |
| `spawn_task(value, delay_ms)`, `spawn_group`, `select_first`, `IntChannel` in `std.concurrent` | Old functions for tests. `spawn_task` waits and returns its number. The generic `spawn`, `scoped`, `Channel[T]` and `select2` replace them | up to 4 examples | Remove |
| `aic release` (1,934 lines) | Builds the release of `liyana` itself: list of parts, provenance, support table, self-host mode | the CI of this project | Scripts of the project, and out of the command for users |

These stay, by the same rule: `net`, `tls`, `crypto`, `fs`, `proc`, `time`, `rand`, `signal` need the system. `json` and `testing` belong to `derive` and to `liyana test`. `bytes`, `buffer`, `regex`, `path`, `math` and the collections are a basic part of a standard library.

### The part in the browser

`liyana build --target wasm32` makes modules of 458 to 2,964 bytes. But a program with a `Vec` or a text needs functions such as `aic_rt_vec_new` from its host, and the project ships no such host. A panic is not possible there, which is a documented limit. So the browser part of an application must be JavaScript today.

That does not matter for the goal. A server sends HTML and JavaScript, as most web applications do. I recommend to keep WebAssembly out of version 1.0 (issue 23).

## Part 3: Speed of built programs

### Measurements

Processor time in seconds, `liyana build --release` against `rustc -C opt-level=2`. Both programs of a pair print the same result. Each number is the best of 3 to 5 runs that took turns, because the machine was busy.

| Program | AICore | Rust | Factor | AICore with `-flto` |
|---|---|---|---|---|
| Integers (Collatz) | 0.956 | 0.683 (0.965 with overflow checks) | 1.4 (1.0) | 0.958 |
| Floats (Mandelbrot) | 0.333 | 0.329 | 1.0 | – |
| `Map` against `HashMap` | 0.085 | 0.069 | 1.2 | 0.083 |
| Trees with `Box` | 0.266 | 0.185 | 1.4 | 0.244 |
| Strings: split, join, format | 0.247 | 0.106 | 2.3 | 0.153 |
| JSON against `serde_json` | 0.189 | 0.062 | 3.1 | – |
| Enums and structs in a `Vec` | 0.595 | 0.107 | 5.6 | 0.215 |
| `Vec[Bool]` (sieve) | 0.163 | 0.023 | 7.3 | 0.107 |
| Sort of 1 million numbers | 0.796 | 0.031 | 26 | 0.464 |
| Small HTTP server, requests per second | 56,398 | 68,402 | 1.2 | – |

### Causes, ranked by gain and effort

| Rank | Cause | Evidence | Gain | Effort |
|---|---|---|---|---|
| 1 | The compiler writes each function of each imported module, and makes it visible outside of the program. clang must compile all of them. A program of 10 lines has 838 functions and 43,445 lines of LLVM text. | See the next table. | Debug builds up to 9 times cheaper for clang, release builds 2.5 to 17 times. A program that uses most of its functions gains about 10 %. Programs get 1.6 to 7 times smaller | S for `internal`, M for only the necessary functions |
| 2 | `v[i]` calls the C function `aic_rt_vec_get`, which checks its input again and copies with `memcpy`. | With an inline check in its place: enums 0.595 to 0.106 s (Rust: 0.107), sort 0.796 to 0.493 s, sieve 0.163 to 0.141 s. Writes and `push` still call C, which is the rest of the sieve. | 1.2 to 5.6 | M |
| 3 | The C runtime is a separate object, so nothing of it can go inline, and each build compiles it. | `-flto` works today through a replacement for `clang`: up to 2.8 times faster, small programs 636 KB to 58–76 KB. With a prepared runtime, a release build needs about half the time *(read: earlier measurement of the project)*. | 1.0 to 2.8, and 3 s for each release build | M |
| 4 | An enum has room for all its variants, one after the other, and not for the largest one. A move copies all of it. | The LLVM type of an enum with 7 small variants has 8 fields. One function that binds a large enum has 13,171 bytes on arm64 and 25,019 on x86-64 *(read, #540)*. | Memory and code size of programs with large enums | L |
| 5 | Sort is a merge sort that makes new vectors at each step. | `std/vec.aic`, profile | up to 10 for sorting *(estimate)* | S to M |
| 6 | JSON and strings allocate for each token and each part, and number formatting uses 128 bits. | profile | 1.5 to 2 *(estimate)* | M |
| 7 | Overflow checks | Rust with the same checks is equally slow | none: keep them | – |

### Functions that nothing calls

I kept only what `main` reaches in the LLVM text. "All" is the build of today. Processor time of clang for the text of the program, without the C runtime:

| Program | Functions: all, reached | Text in MB: all, reached | Debug: all, reached | Release: all, `internal`, reached |
|---|---|---|---|---|
| 10 to 60 lines | 838, 13 | 2.5, 0.05 | 0.31 s, 0.04 s | 1.21 s, 0.22 s, 0.07 s |
| Notes application | 1,192, 326 | 4.0, 1.3 | 0.48 s, 0.18 s | 1.92 s, 0.75 s, 0.74 s |
| Program with the Postgres client | 2,757, 344 | 67, 3.5 | 13.1 s, 1.4 s | about 70 s, about 13 s, 6.9 s |
| Self-host compiler | 3,808, 2,485 | 83, 60 | 30.7 s, 28.1 s | – |

So functions that nothing calls are still sent to clang. The program with the Postgres client calls little of the package, so a real application gains less than this one.

**Profile of that program** (18,629 lines, debug build): 15.4 s of processor time in the best run. clang needs 13.1 s of it, almost all of it for these functions, and `liyana` itself 2.4 to 3.4 s. The C runtime needs only 0.4 s. The text has 67 MB for 2,757 functions, because each type is written out at each use. With the reached functions only, a debug build would need about 4 s *(estimate)*.

### What the two best changes can break

**Only the necessary functions, and `internal`** (issue 6). I built the same programs with and without `internal`:

| Risk | What I saw |
|---|---|
| Stack traces | The same names in a debug build. In a release build more functions go inline and leave the trace |
| Debug information | A breakpoint in lldb stops at the same line |
| Position of a panic | The same |
| `liyana test` and threads | The same results. The notes application answered 30,000 requests |
| `--artifact lib` and `obj` | They must keep visible names. Today a library shows more than 500 functions, among them all of `std`, and no document says which names are for users. The rule could be: the `pub` functions of the entry package. The weak `aic_rt_panic` and its group must stay weak and visible |
| Functions that only data refers to | Tables for `Box`, `dyn` and closures hold pointers to functions. My first count missed them, and clang refused the text. The search must follow data too |
| `extern` | AICore calls C, and C does not call AICore by name *(read)*. So nothing breaks today |
| Errors of code generation | A function that nothing calls gives no `E5xxx` any more in `liyana build`. The tests that compare `check` and `build` need a mode that writes all functions |

**Inline access to vectors and bytes** (issue 8):

| Risk | Answer |
|---|---|
| Message and position of a wrong index | In the trial both were the same. Only the comparison goes inline. The call that panics, with its line and column, stays |
| A negative index | One comparison without sign covers it: a negative number becomes a very large one |
| Reading a value that is shared (`String`, `Vec`, a type with `Drop`) | The code after the read takes its share as today. The trial did not change it, and all results were equal |
| Writing and `push` | They must first ask whether another copy exists. This test is one load and one comparison. Only the copy stays in C. The trial did not cover writes |
| Checks that go away | The C function also checks for a missing pointer and a size that is too large. A valid vector cannot have them, but a fault of the compiler would show later. Keep the C function in the builds for AddressSanitizer |
| Code size | The inline check needs a few instructions at each place. Not measured: measure a large program |

### Time to build

| Program | `liyana check` | Debug build | Release build |
|---|---|---|---|
| Notes application, 600 lines | 0.27 s | – | 6 s |
| Generated, 18,209 lines | 1.07 s | 4.9 s | 17.4 s with `internal` |
| Self-host compiler, 44,000 lines | 1.1 s | 41 s | 194 s, and 174 s with `internal` |

The self-host compiler uses two thirds of its functions, so it gains little. `internal` alone does not help a debug build, because clang still compiles all functions. For programs of this size, the compiler must also reuse the results of the last build (issue 17).

## Part 4: Completing the self-hosting

### The gap of today

I built the frozen compiler in `compiler/aic/` and gave it the same files as the Rust compiler.

| | Rust compiler | Self-host compiler |
|---|---|---|
| Size | 212,509 lines without tests | 43,985 lines, of them 2,643 in a test tool |
| Core examples that pass `check` | 132 of 181 (the other 49 are not meant to pass) | 16 of these 132 |
| Of these 16: build and run | 16 | 1 (the others stop with `E5101` or `E5102`) |
| Names of runtime functions in its source | 567 | 24 |
| Intrinsic functions of `std` that it knows | 480 | 0 |
| Commands | about 45 | 5 (`check`, `ir`, `ir-json`, `build`, `run`), without `--release`, `--target`, `-O` |
| `check` of its own parser package | 0.21 s | 12 s |
| `check` of its own lexer package | 0.06 s | 13 to 15 s |

Of the 116 examples that it refuses, about 70 stop already in the parser: `while`, `if` without `else`, blocks with a value, references, generic `impl`, `total fn`, and more.

Three facts are more important than the numbers:

1. **It cannot build a program that prints.** `print_int(42)` gives `E5101: self-host backend cannot emit this executable statement yet`. Only programs of pure functions with numbers work.
2. **Its backend knows its own source.** It compares the name of a called function with a list of 21 names, and most of them are functions of the compiler itself: `driver_join_path`, `concat2` to `concat5`, `shell_quote`, `source_path_for_input` and others (`compiler/aic/libs/backend_llvm/src/main.aic`, from line 5179). So the proof "it builds itself" does not show that it can build other programs.
3. **It gives wrong results.** `add(9223372036854775807, 1)` stops with an overflow error in the Rust compiler. The program of the self-host compiler continues with a negative number.

Its slowness is a fault of its design and not of the language: it searches for each name in a list from start to end.

### Three ways

| Way | For | Against | Verdict |
|---|---|---|---|
| Extend the frozen compiler | It exists | Almost nothing of it is usable: shapes and names of its own source in the backend, slow lists, a language subset of last year | no |
| Start again with an own design | A clean design in good AICore | No reference for each step. Two compilers with different decisions for years | no |
| **Port the Rust compiler part by part** | Each part has an exact reference, and the test programs exist already | Needs a stable language, and changes must go into both during the port | **recommended** |

A part-by-part port is possible, because the parts have clear results that can be compared. I ran `liyana ast --json` and `liyana ir --emit json` twice on 320 files, and all results were equal. The LLVM text of the web application was equal too, byte for byte. So the gate of each step is simple: **the new part gives the same bytes as the Rust part, for all 708 AICore files of the repository and for all wrong programs of the tests.**

### Milestones

About 150,000 lines of Rust are necessary for `check` and `build`: code generation 60,000, type check 33,000, ownership 17,000, contracts 15,500, parser and syntax tree 12,000, packages 4,600, and smaller parts. The language server, the formatter and the other tools (60,000 lines) come last, or stay in Rust.

| Milestone | Content | Gate | Size |
|---|---|---|---|
| S0 | Decision record, true documents, one interface for each part | Record accepted, documents checked against part 4 | S |
| S1 | Lexer, parser, syntax tree | `ast --json` is equal for all files, parse errors are equal, at most 3 times slower than Rust | L |
| S2 | Names, types, ownership, contracts, intermediate form | `ir --emit json` and all diagnostics are equal | XL |
| S3 | Code generation | LLVM text is equal, so all run-time tests hold | XL |
| S4 | Packages, driver, `check`, `build`, `test`, `run` | Stage 2 and stage 3 are equal bytes, all `make ci` tests pass with the new compiler | L |
| S5 | New compiler is the default, then the decision of #419 | One release with both compilers, no difference reported | M |

The C runtime (33,043 lines) stays in C. "Self-hosting" means the compiler, not the runtime.

**Effort.** Since 2026-11-11 the project added 161,000 lines to `src/` in 46 days, with several sessions at the same time. At that pace, the 150,000 lines are 2 to 3 months of the whole capacity, plus the work to keep both compilers equal *(estimate, and a weak one: a port needs less thought for each line, but an exact match needs more)*.

**Risks.**

| Risk | Answer |
|---|---|
| The language changes during the port | Start only after version 1.0, when the language has a version policy (issue 16) |
| The new compiler is too slow | Do issues 6, 8, 9 and 11 first. The gate of S1 stops the work early if it is not enough |
| Nobody needs the result | S1 is useful alone: it is the largest real program in AICore, and it will find defects |
| First build without an older `liyana` | Keep the last Rust compiler as a tagged release for the first stage |

### What must be ready first

1. Inline access to `Vec`, `Bytes` and `String` (issue 8). A compiler does little else.
2. Enums as large as their largest variant (issue 11). A syntax tree is made of enums.
3. Only reachable functions (issue 6) and reuse of the last build (issue 17). A debug build of 44,000 lines needs 41 s today, so 150,000 lines would need more than 2 minutes for each change *(estimate)*.
4. Stack traces with lines and variables in the debugger (issue 10).
5. Starting `clang` without a shell (issue 2).

## Proposed issues in order

Sizes are as in the execution plan: S, M, L, XL. "High" means that the step of the plan cannot end without it.

### Before the first release

The user approved these six on 2026-12-26. The GitHub issues have the full text, and this is the short form.

#### 1. `[PKG-T1]` Dependencies from a git repository (#557)

- **Problem:** A dependency must be a folder on the same computer. #554 to #556 move large parts of `std` into packages, so most programs will need packages. Two versions of one package give a lock file without an error, and then `E2105`.
- **Scope:** `{ git, tag }` and `{ git, rev }` in `aic.toml`, for the project and for the packages that it uses. The package is at the root of its repository. The lock file has the commit and the checksum. A cache for all projects, `--offline`, and the credentials of the installed `git`. One version of each package in a program. No version ranges and no server. A CI job builds a list of packages with the new compiler, each night and before a release.
- **Acceptance criteria:** A project with a git dependency builds on a second computer from `aic.toml` and `aic.lock` only. A changed tag is an error with the two commits. Two versions of one package are one error of `liyana lock`, with both paths to the package. `--offline` works after the first fetch and gives a clear error before it. A repository address cannot start another command. The packages of #554 are used this way in a test. The CI job names the package that a change of the compiler breaks.
- **Priority:** high. **Size:** L. **Depends on:** nothing. It must land before or with #554, and before the first release.

#### 2. `[PROC-T1]` Start a program with a list of arguments (#558)

- **Problem:** `std.proc` gives each command to a shell, so text from outside can start other commands. The self-host compiler had to write its own `shell_quote`.
- **Scope:** Functions that take a program and a `Vec[String]`, without a shell, with the same options as `run_with`. The shell functions stay, and their names or documents say that they use a shell.
- **Acceptance criteria:** An argument with spaces, quotes, `;`, `$(..)` and a new line arrives unchanged in a test. A missing program is `NotFound`. The documents recommend the new form, and the examples use it.
- **Priority:** high (security). **Size:** S to M. **Depends on:** nothing.

#### 3. `[LANG-ONLY-T5]` The last library parts of the core (#559)

- **Problem:** `std.args`, `std.error_context`, `std.url`, the framed reads, the old functions for tests in `std.concurrent`, and `aic release` are no features of a language. After the first release, their removal breaks programs. See [the table](#other-library-parts-in-the-core).
- **Scope:** What the table recommends, as decision 9 says. The import of a removed module names the package or the replacement, as in #554 to #556.
- **Acceptance criteria:** No example uses a removed function. A test covers each error. `aic release` is gone from the help, and the release workflow of the project still works. `docs/std-compatibility.md` and the migration notes are updated.
- **Priority:** medium, but only cheap before the first release. **Size:** M. **Depends on:** nothing, because decision 9 is made. After #554 and #555, because they touch the same files.

#### 4. `[REL-T12]` License, security contact, change log and a true support promise (#560)

- **Problem:** The link to `LICENSE` is broken, and the license of the runtime in built programs is open. There is no address for security reports. The support policy promises work that nobody can do today.
- **Scope:** `LICENSE` or a corrected link, `license` in `Cargo.toml`, one sentence about the runtime in built programs, `SECURITY.md`, `CHANGELOG.md`, and a support policy for version 0.x.
- **Acceptance criteria:** All links of `README.md` work, and a check in CI proves it. The support policy names only branches that exist. A person can report a security problem in private.
- **Priority:** high. **Size:** S. **Depends on:** nothing, because the decisions 3 and 4 are made.

#### 5. `[REL-T11]` A user can verify a download (#561)

- **Problem:** The signature uses a shared secret, so a user cannot check it. On macOS, the system may also stop a downloaded program that has no signature of Apple *(not tested)*.
- **Scope:** A public signature or the build attestation of GitHub, a file with checksums, and a page that shows the check. Decide about the signature of Apple, or document the way without it.
- **Acceptance criteria:** A user checks a download with public information only. A changed file fails. The installation text works on a Mac that never had `liyana`.
- **Priority:** high. **Size:** S to M. **Depends on:** nothing. #476 depends on it.

#### 6. `[SPEED-T1]` Write only the functions that a program can reach (#562)

- **Problem:** Rank 1 of part 3. A program of 10 lines gives 838 functions, and clang compiles all of them. For a program with the Postgres client, they cost 12 of the 15 s of a debug build.
- **Scope:** Two steps, each one useful alone. First `internal` for each function except `main` and the names that a library exports. Then write only what `main`, the exported functions and the tests reach, through calls, closures, tables for `dyn` and `Box`, and `Drop`. A rule for the names that `--artifact lib` and `obj` export. A mode that writes all functions, for the tests of the compiler.
- **Acceptance criteria:** The program of 10 lines has fewer than 100 functions. The debug build of the program with the Postgres client needs at most half of its processor time of today, and its release build at most a quarter. Each risk of [the table](#what-the-two-best-changes-can-break) has a test. Errors of `liyana check` in functions that nothing calls are still reported.
- **Priority:** high: the best gain for its size. **Size:** S for the first step, M for the second. **Depends on:** nothing.

### Before version 1.0

#### 7. `[SPEED-T2]` A speed test that compares with the last version (#564)

- **Problem:** No test shows when a change makes programs slower.
- **Scope:** The programs of part 3 in `benchmarks/`, with processor time or counted instructions, build time and size of the program. One command, and a report in the nightly run.
- **Acceptance criteria:** Two runs of the same compiler differ by less than 5 %. A change that makes one program 20 % slower turns the nightly run red. The Rust programs are there for comparison.
- **Priority:** high, as the first of the speed issues. **Size:** S to M. **Depends on:** nothing.

#### 8. `[SPEED-T3]` Inline access to `Vec`, `Bytes` and `String` (#565)

- **Problem:** Rank 2 of part 3.
- **Scope:** Reading, writing, `len` and the fast path of `push`, in the LLVM text. The slow paths (grow, copy, panic) stay in C.
- **Acceptance criteria:** The enum program is at most 1.5 times slower than Rust, and the sieve at most 2 times. The memory gates pass. Each risk of [the table](#what-the-two-best-changes-can-break) has a test. The message and the position of an index error are unchanged.
- **Priority:** high. **Size:** M. **Depends on:** 7. Useful before the measurement of #554.

#### 9. `[SPEED-T4]` A prepared runtime, and optimization across the runtime (#566)

- **Problem:** Rank 3 of part 3.
- **Scope:** `liyana` ships the compiled runtime for debug and release, or keeps it in a cache. `--release` uses link-time optimization where the linker has it.
- **Acceptance criteria:** A release build of a small program needs less than 1 s of processor time. The strings and enum programs reach the values of the column with `-flto`. A changed `clang` or runtime never uses an old file. Builds stay reproducible.
- **Priority:** medium. **Size:** M. **Depends on:** 6, 7, decision 5.

#### 10. `[DEBUG-T1]` Files and lines in stack traces, and variables in the debugger (#567)

- **Problem:** A stack trace has names only, and lldb shows no variables. The lost frames, the missing file name in a panic and the missing line of a failed `assert` are defects that the sessions fix already.
- **Scope:** Debug information for parameters, locals, structs, enums, `String` and `Vec`. A stack trace with file and line, on macOS and Linux.
- **Acceptance criteria:** A test in lldb and gdb prints an `Int`, a `String`, a struct and an enum. The trace of a panic in the third function shows three lines of source.
- **Priority:** high. **Size:** L. **Depends on:** the correction of the lost frames.

#### 11. `[SPEED-T5]` An enum is as large as its largest variant (#568)

- **Problem:** Rank 4 of part 3.
- **Scope:** One area for the data of all variants. A small number for the variant, and no number where a pointer can show it (`Option[Box[T]]`).
- **Acceptance criteria:** An enum with 7 variants has the size of the largest one plus at most 8 bytes. The limit of the code size test from #540 falls below 5,000 bytes on both processors. The memory gates pass.
- **Priority:** medium. **Size:** L. **Depends on:** 7.

#### 12. `[LANG-T7]` A constant as a pattern (#569)

- **Problem:** `match n { NOT_FOUND => .. }` is `E1245`. Programs repeat the number, and two places can become different.
- **Scope:** A `const` of an integer, `Bool`, `Char` or `String` type as a pattern, also in ranges. A name that is not a constant stays a new variable. The compiler warns when a new variable looks like a constant that is not known.
- **Acceptance criteria:** Missing and double cases are found with constants too. A constant with a wrong type is one error. `docs/reference` and the grammar have the rule.
- **Priority:** medium. **Size:** S. **Depends on:** nothing.

#### 13. `[STD-T6]` JSON errors name the field, and a field can have another name (#570)

- **Problem:** The error is `MissingField` or `InvalidType`, without the place. A program cannot tell its user what is wrong. Names such as `userId` need a field with that name.
- **Scope:** A path such as `notes[2].title` in the error. One attribute for the name of a field, which `Serialize` and `Deserialize` read.
- **Acceptance criteria:** Tests for a missing field, a wrong type and a wrong number, each inside of a list and a struct. A renamed field works in both directions, and two equal names are an error.
- **Priority:** medium. **Size:** M. **Depends on:** nothing.

#### 14. `[SPEED-T6]` Faster sort, JSON and strings (#571)

- **Problem:** Ranks 5 and 6 of part 3.
- **Scope:** Measure again after 8 and 9. Then sort in place, read JSON without a new value for each token, and format numbers without 128 bits.
- **Acceptance criteria:** Sort at most 3 times slower than Rust, JSON and strings at most 2 times. Equal elements keep their order.
- **Priority:** medium. **Size:** M. **Depends on:** 7, 8, 9.

#### 15. `[DOC-T6]` Real documentation for `std`, and two functions for editors (#572)

- **Problem:** Hundreds of functions have only a placeholder text. An AI agent learns `std` from these texts. The language server has no "find all references" and no help for arguments.
- **Scope:** For each public function: what it does, when it fails, and an example that the documentation test compiles. The modules that stay in `std` after #554 to #556 come first. The two functions of the language server.
- **Acceptance criteria:** The list of placeholders is empty, and its check refuses new ones. "Find all references" finds the uses of a function in all files of a project.
- **Priority:** medium. **Size:** L (many small parts). **Depends on:** #554 to #556.

#### 16. `[LANG-T8]` A policy for language versions (#573)

- **Problem:** No rule says how the language may change after the first release, and a program cannot say for which version it was written.
- **Scope:** Version 0.x may break programs, with a migration note and an automatic `liyana migrate` where possible. From 1.0, a program names its language version in `aic.toml`, and old versions stay valid. The parts of `std` have a mark for stable and unstable.
- **Acceptance criteria:** A decision record. A test with a program of the last version for each later release. A warning for each function that goes away, one version earlier.
- **Priority:** high for 1.0. **Size:** M. **Depends on:** the correction of the ignored `aic = ".."` in `aic.toml` (defect).

#### 17. `[BUILD-T1]` Reuse the results of the last build (#574)

- **Problem:** One changed line compiles the whole program again. The debug build of 44,000 lines needs 41 s.
- **Scope:** One object for each module or package, with a key from its source and the interfaces that it uses. Packages from git are compiled once.
- **Acceptance criteria:** After a change of one function, the debug build of the self-host compiler needs less than 5 s. A build with old results and a clean build give the same program. A changed interface compiles all its users again.
- **Priority:** medium. **Size:** L. **Depends on:** 6.

### After version 1.0

#### 18. `[SELF-T0]` Decision about the self-host compiler, and true documents

**Decided on 2026-12-26** (#563). It is done before the first release: the record is [The Way To A Self-Hosted Compiler](../selfhost/port-decision.md).

- **Problem:** The documents describe a "supported" self-host compiler that builds itself. It cannot build a program that prints, and its backend knows its own functions by name. This misleads readers.
- **Scope:** A decision record that replaces `docs/selfhost/scope-decision.md`: way, milestones, gates. Correct the documents now, before the first release. Decide what happens with the frozen compiler and its gates in CI.
- **Acceptance criteria:** Each statement of `docs/selfhost/` has a command that proves it. The record names the conditions of "What must be ready first".
- **Priority:** the documents: high and cheap. The rest: low. **Size:** S. **Depends on:** decision 6.

#### 19 to 22. `[SELF-T1]` to `[SELF-T4]` The port

- **Problem:** Part 4.
- **Scope:** Milestones S1 (19), S2 (20), S3 (21), and S4 with S5 (22).
- **Acceptance criteria:** The gate of each milestone in part 4: equal bytes for all AICore files of the repository and for all wrong programs of the tests, and the limit for the time.
- **Priority:** low until version 1.0. **Size:** L, XL, XL, L. **Depends on:** 18, and 2, 6, 8, 10, 11, 16, 17. Each one needs the one before it. The end of 22 is the condition of #419.

#### 23. `[WASM-T1]` WebAssembly modules that run in a browser

- **Problem:** Each module with a `Vec`, a text or a panic needs functions of the host, and nobody ships them.
- **Scope:** The runtime for memory, texts and vectors inside of the module. Exported functions of the program. Small JavaScript code for texts in both directions. Work with the page is a package.
- **Acceptance criteria:** An example with a text and a `Vec` runs in a browser without own JavaScript for the runtime. The module of a small program has less than 100 KB.
- **Priority:** low. **Size:** L. **Depends on:** 6, decision 7.

#### 24. `[PKG-T2]` A registry on the network

- **Problem:** Git dependencies have no search and no version ranges.
- **Scope:** A separate proposal after experience with issue 1. It needs an operator, money, and rules for names and abuse.
- **Acceptance criteria:** An accepted proposal, before any code.
- **Priority:** low. **Size:** L. **Depends on:** 1.

## Decisions for the user

| No. | Question | Recommendation |
|---|---|---|
| 1 | How do programs get packages in the first release, and where do the packages of #554 to #556 live? | **Decided on 2026-12-26.** From git, with a lock file and no server of our own (#557), before the first release. Each package has its own public repository, such as `aicore-http` |
| 2 | How does a program get OpenSSL? | Static on macOS, the library of the system on Linux, and nothing for programs without TLS |
| 3 | License | **Decided on 2026-12-26.** "MIT or Apache 2.0", as the two files suggest. Add a sentence that built programs have no conditions from the runtime |
| 4 | Support | **Decided on 2026-12-26.** For 0.x: only the newest version, corrections as soon as possible, no numbers of days. Decide about long support with 1.0 |
| 5 | How does the compiled runtime reach the user? | A cache on the computer of the user first, because it works with each version of `clang`. Prepared files in the release later |
| 6 | What happens with the self-host compiler? | **Decided on 2026-12-26** (#563, [record](../selfhost/port-decision.md)). Correct its documents now. Keep it frozen until 1.0. Then port the Rust compiler part by part, and delete the frozen one when milestone S1 passes its gate |
| 7 | Is the browser a goal of version 1.0? | No. The server is |
| 8 | Performance work was planned after the language features. Is issue 6 an exception? | **Decided on 2026-12-26.** Yes. It is small, and each user of the first release gets the faster builds |
| 9 | Do `std.args` and the other parts of [the table](#other-library-parts-in-the-core) leave the core too? | **Decided on 2026-12-26.** Yes, before the first release. Only `std.args` is a close call, because each command line program needs it |

## Method and limits

- **Machine:** one Mac with an Apple processor and 14 cores. Other builds ran at the same time (load 15 to 80). So I used processor time and the best of several runs. Differences below 10 % mean nothing.
- **Comparison:** the programs of a pair do the same steps and print the same result. They are small, so they show the cost of one feature and not of a real application.
- **Trials:** for `internal`, inline access and `-flto`, a small script stood between `liyana` and `clang` and changed the text or the options. For the reached functions I used the passes `internalize` and `globaldce` of LLVM. The compiler did not change.
- **Not tested:** nothing ran on Linux, on Windows or on a second Mac. I did not run programs for days, because the nightly runs do that. I did not run the bootstrap of the self-host compiler, because it needs about 6 GB of memory *(read: `docs/selfhost/bootstrap-budgets.v1.json`)*.
- **Results can be old soon.** Several sessions change the compiler each day. Check the evidence of an issue again before the work starts.
