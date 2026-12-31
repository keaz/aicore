# ADR 0006: Secrets in memory

*For contributors to the compiler, and for authors of programs with passwords and keys.*

- Status: accepted (2026-12-30), implemented
- Date: 2026-12-30
- Applies to: `std.secret`, and the functions of `std.fs`, `std.env`, `std.net`, `std.tls` and `std.crypto` that make or take a `Secret`
- Issue: STD-T17 ([#760])

## Summary

A `Secret` has its bytes in one block of the runtime. Its owner erases the block at its end. The type has no form as
text, so a message cannot have it by accident. Data comes into a secret where the program reads it, without a `String`
or `Bytes` on the way.

## Context

A program frees the memory of a `String` without erasing it. So a password that a server checked an hour ago can still
be in its memory. An error that shows too much memory, a core dump or a read of freed memory gives it to somebody else.

A program cannot solve this itself. A `String` is a value: a copy, a slice or a join makes new blocks that nobody
knows. The compiler may remove a loop that writes zeros into memory that nothing reads again.

## Decision

1. **The type.** `Secret` is a handle type of `std`, like `FileHandle`. It has one owner. The bytes are in the table
   `aic_rt_secrets` of the runtime, and the program has only a number.
2. **The end.** The compiler calls `aic_rt_secret_close` at the end of the owner, also after an early `return`, `?` and
   a panic. It erases the block with a call that the C compiler cannot remove, at each optimization level.
3. **No text.** A handle type has no `Display`, `Debug`, `Eq`, `Hash` and no JSON. So `f"{password}"` and
   `password == other` are errors of `aic check`.
4. **The inputs.** `fs.read_secret`, `env.take_secret`, `net.tcp_recv_secret` and `tls.tls_recv_secret` write into the
   block at once, or erase each buffer on the way. `secret.from_bytes` is for all other sources. It cannot erase its
   argument, because other values can share it.
5. **The uses.** `crypto.hmac_sha256_raw_secret` and `crypto.pbkdf2_sha256_secret` read the block in place, and erase
   what they computed from the key. `secret.equals` compares in a time that does not depend on the place of a
   difference. `byte_at` and `part` are enough to read a protocol.
6. **The way out.** Only `secret.expose` gives a normal copy. A review can search for this one word.

## What it protects, and what not

| Place | Protected |
|---|---|
| Freed memory and the stack of the program after the end of the secret | yes |
| A message, a log, a panic and JSON | yes |
| The environment of the program after `env.take_secret` | yes |
| The buffers of the runtime and of OpenSSL for received data | yes, after the read that takes the bytes |
| The memory while the secret lives: a debugger, a core dump | no |
| The swap space of the system, and an image of a virtual machine | no |
| The registers of the processor | no |
| The buffers of the kernel, and the file or the program that the secret came from | no |
| `Bytes` that went into `from_bytes` or came from `expose` | no |

A program for a server with high demands turns off core dumps and swap space in the system. `mlock` is not a part of
this decision: it has a small limit on most systems, and a program that reaches the limit has to go on anyway.

After a timeout, an exact read keeps the bytes already received so the caller can retry. A shorter retry erases
the part it takes immediately, even while the unread suffix stays in the stream. Closing the stream erases the rest.
For TLS the runtime asks OpenSSL to clear delivered plaintext from its record buffer. After each read attempt,
including a retry, it overwrites stack scratch space for one 16 KiB record plus 4 KiB for working storage.
This covers the tested builds. The size of a third-party library's
stack frames can vary with the platform and version.

## Other ways that we did not take

- **Erase each `String` at its end.** It makes each program slower, and copies on the stack and in the kernel stay.
- **A marker on normal values,** such as `secret String`. Each function that takes a `String` makes copies, so the
  marker says more than it does.
- **A list of all functions for a `Secret`,** such as `split` and `trim`. Each one is a new place that can keep a copy.
  `byte_at` and `part` are enough so far.

## Checks

`tests/secret_tests.rs` builds one program with `-O0` to `-O3`. A function in C looks for the bytes in all memory that
the program can write to. It finds them while the secret lives and not after its end, for each input and after each use.
The TCP case checks the consumed prefix and the unread suffix separately after a timeout and a shorter retry.

[#760]: https://github.com/keaz/aicore/issues/760
