# Local Machine Setup

*For users of Liyana.*

This guide shows how to build `liyana` from the source on a local development machine. For the finished program of a release, see [Check And Install A Download](release/verify-download.md).

## 1. Prerequisites

Install these tools first:

- Rust (stable toolchain)
- `clang` available in `PATH`
- `make`
- `python3`
- OpenSSL 3 or 4 with its headers, and `pkg-config`, to compile programs that open TLS connections (`std.tls`)

Install Rust with [rustup](https://rustup.rs). The commands for the other tools depend on the system.

macOS, with [Homebrew](https://brew.sh) for OpenSSL:

```bash
xcode-select --install
brew install pkgconf openssl
```

Debian or Ubuntu:

```bash
sudo apt-get update
sudo apt-get install -y build-essential clang python3 pkg-config libssl-dev
```

Quick checks:

```bash
rustc --version
cargo --version
clang --version
make --version
python3 --version
pkg-config --modversion openssl
```

Without the last one, `liyana` still builds and runs programs that open no TLS connections. For the others, `liyana build` stops with the error `E5040`. See [OpenSSL versions](std-api/tls.md#openssl).

### Optional: `z3`

Only `liyana check --solver` needs the program `z3`, in `PATH` and in version 5.5.0. Other versions give the error `E4009`. Download it from the [z3 5.5.0 release](https://github.com/Z3Prover/z3/releases/tag/z3-5.5.0), then check it:

```bash
z3 --version
```

[Contracts](reference/contracts.md) explains what the option does.

## 2. Build the CLI

From the repository root:

```bash
cargo build --release
```

This produces the binary at:

```text
target/release/liyana
```

## 3. Install `liyana` for shell usage

Choose one of these options.

### Option A: Cargo install (recommended)

```bash
cargo install --path . --force
```

### Option B: Use the built binary directly

```bash
export PATH="$(pwd)/target/release:$PATH"
```

If you use zsh, add the same `export PATH=...` line to `~/.zshrc` and reload your shell.

This compiler still runs from its build folder, so it uses the `std/` folder of the repository, and section 4 does not apply to it.

## 4. The standard library for all projects

An installed `liyana` uses one folder with the standard library for all projects. The first command that needs it writes it, from the files that this `liyana` was built with. To do it now, or after an update of `liyana`, run:

```bash
liyana setup
```

The path of the folder:

```text
~/.liyana/toolchains/<version>/std
```

Optional overrides:

- `LIYANA_HOME`: changes base directory (`<LIYANA_HOME>/toolchains/<version>/std`)
- `LIYANA_STD_ROOT`: sets an explicit std directory
- `liyana setup --std-root /absolute/path/to/std`

Until version 1.0, each setting also has the name `AIC_*` that it had before, such as `AIC_HOME`. The new name counts when both are set. Without a setting, `liyana` leaves `~/.aic` as it is, and older versions can go on with it. Delete that folder when no older version and no project needs it any more.

An installed `liyana` never reads the source folder that it was built from, so you can change, move or delete that folder. A compiler that is still in the build folder of `cargo` (`target/debug/liyana`) is not installed: it needs its source folder, and says so when the folder is gone.

The files are read-only, so that nobody changes them by accident, for example in an editor that shows the source of a function. `liyana setup` replaces the whole folder, so no file of an older `std` stays, and you can run it as often as you want. It does not touch a folder that has other files.

A `std` with files that end in `.aic`, as older versions wrote it, stays valid as long as the text of each file is the one of this `liyana`. After `liyana setup` the files have the names that this `liyana` was built with.

Run `liyana setup` again after each update of `liyana`. No other command replaces a `std` that is there. When this folder has a `std` that does not belong to the compiler, a program that uses it gets the error `E2127`. The message has the folder and the versions of both. For a `std` that you name with `LIYANA_STD_ROOT`, it is a warning.

## 5. Verify installation

```bash
liyana --version
liyana setup --std-root "$(mktemp -d)/std"
```

The `setup` command should print:

```text
installed Liyana standard library at <path>
```

## 6. Create and run a project

```bash
liyana init hello_liyana
cd hello_liyana
liyana check
liyana run
```

The package has the name of the folder. A name that no module can have is changed: `my-calc` gives the package `my_calc`, and the output says so. The `.gitignore` hides the files that `liyana` writes. In a folder that has a `liyana.toml` or a `src/main.liy` already, or `aic.toml` or `src/main.aic` from before, `liyana init` changes nothing and ends with the exit code 1.

`liyana init` does not copy `std/` into the project. `std` imports resolve from the folder of section 4.

[Your First Project](first-project.md) goes on from here, with a module, tests and a package.

## Troubleshooting

### `liyana: command not found`

- Re-open the terminal after install.
- Confirm `cargo bin` is in `PATH` (typically `~/.cargo/bin`).
- Or add `target/release` to `PATH` if using the local binary directly.

### `liyana setup` cannot resolve install location

When the message says that the folder has other files, choose a folder for `std` alone. Otherwise, set one of these and retry:

```bash
export LIYANA_HOME="$HOME/.liyana"
# or
export LIYANA_STD_ROOT="$HOME/.liyana/toolchains/manual/std"
```

### `error[E5040]`: the program uses a function that needs OpenSSL

`liyana` found no OpenSSL for a program that opens TLS connections. The message says if `pkg-config` or the package `openssl` is missing. If `pkg-config --modversion openssl` prints no version, install the packages from section 1. If OpenSSL is installed with Homebrew and `pkg-config` still does not find it, name its folder:

```bash
export PKG_CONFIG_PATH="$(brew --prefix openssl)/lib/pkgconfig"
```

### `error[E5042]`: the output is the name of a folder

`liyana build hello_liyana` from the folder above the project wants to write the program to `hello_liyana`, and this is the folder of the project. Name a file, or build in the project:

```bash
liyana build hello_liyana -o hello_liyana/main
```

### `std.*` imports fail

- Read the help of the error `E2100`. It says when `liyana` cannot write the folder, when the folder has the `std` of another compiler, or when a compiler that is not installed lost its source folder.
- Run `liyana setup` again.
- If needed, pin explicit location with `LIYANA_STD_ROOT`.
