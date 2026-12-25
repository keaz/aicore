# Local Machine Setup

This guide shows how to set up `aic` on a local development machine.

## 1. Prerequisites

Install these tools first:

- Rust (stable toolchain)
- `clang` available in `PATH`
- `make`
- `python3`
- OpenSSL 3 or 4 with its headers, and `pkg-config`, for programs that use `std.tls`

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

Without the last one, `aic` still builds and runs programs, but the functions of `std.tls` return `TlsError::ProtocolError`. See [OpenSSL versions](std-api/tls.md#openssl-versions-and-host-name-verification).

### Optional: `z3`

Only `aic check --solver` needs the program `z3`, in `PATH` and in version 5.5.0. Other versions give the error `E4009`. Download it from the [z3 5.5.0 release](https://github.com/Z3Prover/z3/releases/tag/z3-5.5.0), then check it:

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
target/release/aic
```

## 3. Install `aic` for shell usage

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

## 4. Install the global standard library

Run setup once after installing the CLI:

```bash
aic setup
```

Default global std install path:

```text
~/.aic/toolchains/<aic-version>/std
```

Optional overrides:

- `AIC_HOME`: changes base directory (`<AIC_HOME>/toolchains/<aic-version>/std`)
- `AIC_STD_ROOT`: sets an explicit std directory
- `aic setup --std-root /absolute/path/to/std`

`aic setup` writes the `std` that this `aic` was built with, also when the source folder is gone. It replaces an older installed `std`, but it does not touch a folder that has other files.

Run `aic setup` again after each update of `aic`. When a program uses an installed `std` that does not belong to the compiler, it gets the warning `E2127`.

## 5. Verify installation

```bash
aic --version
aic setup --std-root "$(mktemp -d)/std"
```

The `setup` command should print:

```text
installed AICore standard library at <path>
```

## 6. Create and run a project

```bash
aic init hello_aic
cd hello_aic
aic check src/main.aic
aic run src/main.aic
```

The package has the name of the folder. A name that no module can have is changed: `my-calc` gives the package `my_calc`, and the output says so. The `.gitignore` hides the files that `aic` writes.

`aic init` does not copy `std/` into the project. `std` imports resolve from the global toolchain install.

## Troubleshooting

### `aic: command not found`

- Re-open the terminal after install.
- Confirm `cargo bin` is in `PATH` (typically `~/.cargo/bin`).
- Or add `target/release` to `PATH` if using the local binary directly.

### `aic setup` cannot resolve install location

When the message says that the folder has other files, choose a folder for `std` alone. Otherwise, set one of these and retry:

```bash
export AIC_HOME="$HOME/.aic"
# or
export AIC_STD_ROOT="$HOME/.aic/toolchains/manual/std"
```

### `std.tls` functions return `TlsError::ProtocolError`

`aic` found no OpenSSL when it compiled the program. If `pkg-config --modversion openssl` prints no version, install the packages from section 1. If OpenSSL is installed with Homebrew and `pkg-config` still does not find it, name its folder, and compile the program again:

```bash
export PKG_CONFIG_PATH="$(brew --prefix openssl)/lib/pkgconfig"
```

### `std.*` imports fail

- Run `aic setup` again.
- Confirm the std root contains files like `io.aic`.
- If needed, pin explicit location with `AIC_STD_ROOT`.
