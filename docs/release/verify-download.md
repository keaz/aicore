# Check And Install A Download

*For users of Liyana.*

This page is for a release of Liyana on the [release page](https://github.com/keaz/aicore/releases). It shows how you can prove that a file is the one that this repository built, with public information only, and how you install it.

There are two checks:

| Check | What it finds | What it needs |
|---|---|---|
| Checksum | A download that is damaged or not complete | Nothing more |
| Attestation | A file that somebody else built or changed, also when the list of checksums was changed too | The program [`gh`](https://cli.github.com). You do not have to log in to GitHub |

Only the second check protects you from an attacker. The attestation is signed by the build itself: GitHub gives the running workflow a certificate that is valid for some minutes and names the repository, the workflow and the tag. No person has a key for it. The signature is in a public log of [Sigstore](https://www.sigstore.dev).

## 1. Download

Choose the version and your system: `linux-x64` or `macos-arm64`. The [support policy](lts-policy.md#supported-systems) has the list of systems. The program for Linux needs glibc 2.35 or newer, as in Ubuntu 22.04 and Debian 12.

```bash
VERSION=v0.3.0
TARGET=macos-arm64
NAME="liyana-$VERSION-$TARGET"
ARCHIVE="$NAME.tar.gz"
BASE="https://github.com/keaz/aicore/releases/download/$VERSION"
curl -fLO "$BASE/$ARCHIVE"
curl -fLO "$BASE/SHA256SUMS"
curl -fLO "$BASE/attestations.jsonl"
```

You can also use a browser. Put the three files into one folder.

The releases before v0.3.0 are from before the language was called Liyana. For such a release, write `NAME="aicore-$VERSION-$TARGET"`. Its archive has only the program `aic`, so copy this one in section 4, and write `aic` for `liyana` in all commands. The checks in sections 2 and 3 are the same.

## 2. Check the checksum

On macOS:

```bash
shasum -a 256 --check --ignore-missing SHA256SUMS
```

On Linux:

```bash
sha256sum --check --ignore-missing SHA256SUMS
```

The line for the archive has to end with `OK`. With `FAILED`, delete the files and download them again.

## 3. Check who built the file

```bash
gh attestation verify "$ARCHIVE" \
    --bundle attestations.jsonl \
    --repo keaz/aicore \
    --signer-workflow keaz/aicore/.github/workflows/release.yml \
    --source-ref "refs/tags/$VERSION" \
    --deny-self-hosted-runners
```

The command has to end with the exit code 0. When it fails, do not start the program, and [report it](../../SECURITY.md).

When `gh` does not know one of the options, it is too old. Update it, and do not leave the option out: `--signer-workflow` and `--source-ref` say that the file comes from the release workflow and from the tag, and not from another build in the same repository.

## 4. Install

```bash
tar -xzf "$ARCHIVE"
```

**Only on macOS:** the program has no signature of Apple. A browser marks a downloaded file, and `tar` gives the mark to the files in the archive. macOS then refuses to start the program, and says that Apple cannot check it. Take the mark away, but only after the check in section 3:

```bash
xattr -dr com.apple.quarantine "$NAME"
```

This changes only the folder of this download. Do not turn off Gatekeeper for the whole computer.

Then put the programs into a folder of your `PATH`, and write the standard library into your home folder:

```bash
mkdir -p "$HOME/.local/bin"
cp "$NAME/liyana" "$NAME/aic" "$HOME/.local/bin/"
export PATH="$HOME/.local/bin:$PATH"
liyana --version
liyana setup
```

`aic` is the former name of the command. It starts the `liyana` that is next to it, for scripts and editors that still use this name. You can leave it out.

Add the line with `export` to the file of your shell, for example `~/.zshrc` or `~/.bashrc`.

`liyana` needs `clang` to build programs. On macOS, `xcode-select --install` installs it. For Linux, and for programs that open TLS connections, see the [setup guide](../local-machine-setup.md#1-prerequisites).

The folder also has the licenses: `LICENSE-MIT` and `LICENSE-APACHE` for Liyana, and `THIRD-PARTY-LICENSES.txt` and `RUST-LIBRARY-LICENSES.html` for software of other authors in the program `liyana`. [COPYRIGHT.md](../../COPYRIGHT.md) explains them, also for the programs that you build. When you give `liyana` to other people, give them these files too.

## 5. Try it

```bash
liyana init hello
liyana check hello
liyana run hello
```

[Your First Project](../first-project.md) goes on from here. A project from AICore, with `aic.toml`, works as it is: [upgrade](../upgrade-to-liyana.md).

## Windows

Windows is [not supported](lts-policy.md#supported-systems) at the moment. A release has no file for it.

## How a release gets these files

`scripts/release/release_files.py` writes the archives and the list of checksums, and the workflow `release.yml` asks GitHub for the attestation in the job that built the program. Before the release is published, the workflow runs `scripts/release/check_download.sh` on each system. This script uses the commands of this page, with an empty home folder and, on macOS, with the mark of a browser.
