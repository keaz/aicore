#!/usr/bin/env bash
# Check and install the files of a release like a user, with the commands of
# docs/release/verify-download.md. The release workflow runs this before it
# publishes the files, and tests/release_files_tests.rs runs it with files that
# somebody changed.
#
# usage: check_download.sh [--no-attestation] FOLDER VERSION TARGET
#
# FOLDER has the archive, SHA256SUMS and attestations.jsonl. A build that is not
# for a tag has no attestation, so it needs --no-attestation.
set -euo pipefail

ATTESTATION=1
if [[ "${1:-}" == "--no-attestation" ]]; then
  ATTESTATION=0
  shift
fi
if [[ $# -ne 3 ]]; then
  echo "usage: check_download.sh [--no-attestation] FOLDER VERSION TARGET" >&2
  exit 2
fi
FOLDER="$(cd "$1" && pwd)"
EXAMPLE="$(cd "$(dirname "$0")/../.." && pwd)/examples/io/http_exchange.liy"
VERSION="$2"
TARGET="$3"
NAME="liyana-$VERSION-$TARGET"
PROGRAMS=(liyana aic)
ENDING=liy
# The releases before 0.3.0 are from before the language was called Liyana, and their files
# keep their names. `Cargo.toml` can have such a version until the release.
if [[ "$VERSION" =~ ^v0\.[12]\. && ! -e "$FOLDER/$NAME.tar.gz" ]]; then
  NAME="aicore-$VERSION-$TARGET"
  PROGRAMS=(aic)
  ENDING=aic
  # The commands below are the same ones there, with the former name of the program.
  liyana() { aic "$@"; }
fi
ARCHIVE="$NAME.tar.gz"
if [[ "$TARGET" == windows-* ]]; then
  ARCHIVE="$NAME.zip"
  PROGRAMS=(liyana.exe aic.exe)
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/liyana-download.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
for file in "$ARCHIVE" SHA256SUMS; do
  if [[ ! -f "$FOLDER/$file" ]]; then
    echo "there is no $file in $FOLDER" >&2
    exit 1
  fi
  cp "$FOLDER/$file" "$WORK/"
done
if [[ "$ATTESTATION" == 1 ]]; then
  cp "$FOLDER/attestations.jsonl" "$WORK/"
fi
cd "$WORK"

if [[ "$TARGET" == macos-* ]]; then
  # A browser marks each download like this.
  xattr -w com.apple.quarantine "0081;00000000;Safari;" "$ARCHIVE"
fi

echo "== checksum"
if [[ "$TARGET" == macos-* ]]; then
  shasum -a 256 --check --ignore-missing SHA256SUMS
else
  sha256sum --check --ignore-missing SHA256SUMS
fi

if [[ "$ATTESTATION" == 1 ]]; then
  echo "== attestation"
  gh attestation verify "$ARCHIVE" \
    --bundle attestations.jsonl \
    --repo keaz/aicore \
    --signer-workflow keaz/aicore/.github/workflows/release.yml \
    --source-ref "refs/tags/$VERSION" \
    --deny-self-hosted-runners
fi

echo "== install"
if [[ "$TARGET" == windows-* ]]; then
  unzip -q "$ARCHIVE"
else
  tar -xzf "$ARCHIVE"
fi
if [[ ! -d "$NAME" ]]; then
  echo "$ARCHIVE has no folder $NAME, so it is the archive of another release or system" >&2
  exit 1
fi
if [[ "$TARGET" == macos-* ]]; then
  xattr -dr com.apple.quarantine "$NAME"
fi
for file in LICENSE-MIT LICENSE-APACHE COPYRIGHT.md \
  THIRD-PARTY-LICENSES.txt RUST-LIBRARY-LICENSES.html; do
  test -s "$NAME/$file"
done
# A computer that never had `liyana`: an empty home folder, and no `liyana` in PATH.
export HOME="$WORK/home"
unset LIYANA_HOME LIYANA_STD_ROOT AIC_HOME AIC_STD_ROOT
mkdir -p "$HOME/.local/bin"
for program in "${PROGRAMS[@]}"; do
  cp "$NAME/$program" "$HOME/.local/bin/"
done
export PATH="$HOME/.local/bin:$PATH"

FOUND="$(liyana --version)"
if [[ "$VERSION" != vtest-* && "$FOUND" != "${PROGRAMS[0]} ${VERSION#v}" ]]; then
  echo "the program says \`$FOUND\`, and the release is $VERSION" >&2
  exit 1
fi
OLD_NAME="$(aic --version)"
if [[ "$OLD_NAME" != "$FOUND" ]]; then
  echo "\`aic\` says \`$OLD_NAME\`, and \`liyana\` says \`$FOUND\`" >&2
  exit 1
fi
liyana setup

echo "== first program"
liyana init hello
liyana check hello
if [[ "$TARGET" != windows-* ]]; then
  # The runtime does not build on Windows at the moment (#429).
  liyana run hello

  echo "== built programs"
  liyana build hello -o hello-program
  ./hello-program
  # A server and a client in one program. It is no part of the archive.
  SOURCE="http_exchange.$ENDING"
  cp "$EXAMPLE" "$SOURCE"
  liyana build --release "$SOURCE" -o http-exchange
  ./http-exchange | tee http-exchange.txt
  grep -qx "/hello: HTTP/1.1 200 OK: hello from Liyana" http-exchange.txt
  grep -qx "served 2" http-exchange.txt
fi
echo "$ARCHIVE: ok"
