#!/usr/bin/env bash
# Puts everything the end-to-end tests run into e2e/.cache: the PocketIC
# server, the latest Internet Identity release and the test apps.
set -euo pipefail

POCKET_IC_SERVER_VERSION=16.1.0

E2E_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CACHE="$E2E_DIR/.cache"
mkdir -p "$CACHE"

case "$(uname -s)" in
  Linux) PLATFORM=linux ;;
  Darwin) PLATFORM=darwin ;;
  *) echo "unsupported OS: $(uname -s)" >&2; exit 1 ;;
esac

if [ "$("$CACHE/pocket-ic" --version 2>/dev/null)" != "pocket-ic-server $POCKET_IC_SERVER_VERSION" ]; then
  echo "Downloading PocketIC server $POCKET_IC_SERVER_VERSION"
  curl -fsSL "https://github.com/dfinity/pocketic/releases/download/$POCKET_IC_SERVER_VERSION/pocket-ic-x86_64-$PLATFORM.gz" \
    | gunzip > "$CACHE/pocket-ic"
  chmod +x "$CACHE/pocket-ic"
fi

# Always the latest release, so a change in Internet Identity that breaks the
# libraries shows up here without anyone bumping a pin.
auth=()
if [ -n "${GITHUB_TOKEN:-}" ]; then
  auth=(-H "Authorization: Bearer $GITHUB_TOKEN")
fi
tag=$(curl -fsSL "${auth[@]+"${auth[@]}"}" https://api.github.com/repos/dfinity/internet-identity/releases/latest \
  | sed -n 's/^  "tag_name": "\(.*\)",$/\1/p')
if [ -z "$tag" ]; then
  echo "could not read the latest Internet Identity release" >&2
  exit 1
fi
echo "Internet Identity release: $tag"
if [ "$(cat "$CACHE/internet_identity.tag" 2>/dev/null)" != "$tag" ]; then
  curl -fsSL "https://github.com/dfinity/internet-identity/releases/download/$tag/internet_identity_production.wasm.gz" \
    -o "$CACHE/internet_identity.wasm.gz"
  echo "$tag" > "$CACHE/internet_identity.tag"
fi

echo "Building the Rust test app"
cargo build --manifest-path "$E2E_DIR/Cargo.toml" --release --target wasm32-unknown-unknown -p e2e-rust-app
cp "$E2E_DIR/target/wasm32-unknown-unknown/release/e2e_rust_app.wasm" "$CACHE/rust_app.wasm"

echo "Building the Motoko test app"
(
  cd "$E2E_DIR/../motoko"
  mops install
  # shellcheck disable=SC2046
  "$(mops toolchain bin moc)" $(mops sources) -Werror "$E2E_DIR/canisters/motoko/main.mo" -o "$CACHE/motoko_app.wasm"
  # Drops 0.3's stable fields, which the compiler warns about once for each.
  # shellcheck disable=SC2046
  "$(mops toolchain bin moc)" $(mops sources) "$E2E_DIR/canisters/motoko/from03.mo" -o "$CACHE/motoko_from_03_app.wasm"
)

echo "Building the Motoko test app on the published 0.3.2"
(
  cd "$E2E_DIR/canisters/motoko-0.3"
  mops install
  # shellcheck disable=SC2046
  "$(mops toolchain bin moc)" $(mops sources) -Werror main.mo -o "$CACHE/motoko_03_app.wasm"
)
