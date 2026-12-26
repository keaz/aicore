# Copyright and Licenses

Copyright (c) 2026 AICore contributors

AICore is licensed under one of these two licenses, at your option:

- the MIT License ([LICENSE-MIT](LICENSE-MIT))
- the Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

The short form of this is `MIT OR Apache-2.0`. It covers the compiler, the standard library, the runtime, the tools, the examples and the documents of this repository.

## Programs that you build with `aic`

`aic` puts parts of AICore into the programs, libraries and object files that it builds: the C runtime (`src/codegen/runtime/`), code of the standard library (`std/`), and code that the compiler generates. For these parts there is an additional permission:

> The copyright holders of AICore give you permission to use, copy, change, sell and distribute the parts of AICore that `aic` puts into its output, as a part of that output, without conditions. You can choose each license for the output, and you do not have to add a copyright notice or the text of a license of AICore.

The permission does not cover AICore itself. When you distribute the compiler, or the source files of the standard library or of the runtime, one of the two licenses above applies.

The disclaimers of warranty and the limits of liability of the two licenses also apply to the parts in the output.

## Other software in the compiler

The program `aic` contains Rust packages of other authors, and the Rust standard library. Each archive of a release has their licenses in two files:

- `THIRD-PARTY-LICENSES.txt`: the name, the version, the license and the text for each package
- `RUST-LIBRARY-LICENSES.html`: the text that the Rust project gives for its standard library

These packages are not a part of the programs that you build with `aic`.

## Other software in a built program

A program can use libraries that are not a part of AICore, and these have their own licenses. Examples are the C library of the system, OpenSSL in a program that opens TLS connections, C libraries that a package names, and AICore packages of other authors.

## Contributions

Each contribution to this repository is licensed under both licenses above, with the additional permission, without other conditions, unless its author says something else before it is accepted.
