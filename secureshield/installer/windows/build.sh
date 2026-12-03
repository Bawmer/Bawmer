#!/usr/bin/env bash
# Builds dist/SecureShield-Setup-<version>-x64.exe on Linux:
#   cross-compiles ssctl.exe (x86_64-pc-windows-gnu, release configuration
#   without the development trust store), signs the baseline signature bundle,
#   proves the bundle is accepted by the pinned key, then runs makensis.
#
# Requirements: rustup target x86_64-pc-windows-gnu, mingw-w64, nsis, unzip, node (>= 20).
# Usage: SS_SIGNING_KEY=/path/to/signing.key [SIG_VERSION=1] [WINTUN_ZIP=/path/wintun-0.14.1.zip] \
#          installer/windows/build.sh
# Without WINTUN_ZIP the Wintun driver package is downloaded from wintun.net.
# Either way it must match the pinned SHA-256. Alternatively WINTUN_DIR may point at an
# extracted package (wintun/ with bin/amd64/wintun.dll and LICENSE.txt). The DLL itself is
# pinned too, so every source yields the same signed binary.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
cd "$ROOT"

: "${SS_SIGNING_KEY:?set SS_SIGNING_KEY to the release secret key file}"
SIG_VERSION="${SIG_VERSION:-1}"
if [[ -n "${SS_TEST_PINNED_KEY:-}" && "${SS_ALLOW_TEST_KEY:-}" != 1 ]]; then
  echo "refusing to build a release installer with SS_TEST_PINNED_KEY set" >&2
  exit 1
fi
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
TARGET=x86_64-pc-windows-gnu
STAGE="$ROOT/target/installer-stage"
DIST="$ROOT/dist"
rm -rf "$STAGE"; mkdir -p "$STAGE" "$DIST"

echo "==> ssctl.exe + ssd.exe + SecureShield.exe ($TARGET, release configuration)"
cargo build --release --locked --target "$TARGET" -p ss-cli -p ss-service -p ss-ui -p ss-webhost --no-default-features
cp "target/$TARGET/release/ssctl.exe" "target/$TARGET/release/ssd.exe" "target/$TARGET/release/ss-webhost.exe" "$STAGE/"
cp "target/$TARGET/release/secureshield.exe" "$STAGE/SecureShield.exe"

echo "==> Wintun driver (VPN adapter), pinned"
WINTUN_VERSION=0.14.1
WINTUN_SHA256=07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51
WINTUN_DLL_SHA256=e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce
WT="$ROOT/target/wintun"; mkdir -p "$WT"
if [[ -z "${WINTUN_DIR:-}" ]]; then
  if [[ -z "${WINTUN_ZIP:-}" ]]; then
    WINTUN_ZIP="$WT/wintun-$WINTUN_VERSION.zip"
    [[ -f "$WINTUN_ZIP" ]] || curl -fsSL --retry 3 -o "$WINTUN_ZIP" "https://www.wintun.net/builds/wintun-$WINTUN_VERSION.zip"
  fi
  echo "$WINTUN_SHA256  $WINTUN_ZIP" | sha256sum -c -
  rm -rf "$WT/x"; unzip -q "$WINTUN_ZIP" -d "$WT/x"
  WINTUN_DIR="$WT/x/wintun"
fi
echo "$WINTUN_DLL_SHA256  $WINTUN_DIR/bin/amd64/wintun.dll" | sha256sum -c -
cp "$WINTUN_DIR/bin/amd64/wintun.dll" "$STAGE/wintun.dll"
sed 's/\r*$/\r/' "$WINTUN_DIR/LICENSE.txt" > "$STAGE/wintun-LICENSE.txt"

echo "==> browser extension + Thunderbird add-in, native messaging host manifests"
node extension/build.mjs --out "$STAGE/extensions" --web signatures/web.json
CHROME_ID="$(sed -n 's/^pub const CHROME_ID: &str = "\(.*\)";/\1/p' crates/ss-webhost/src/main.rs)"
cat > "$STAGE/webhost-chrome.json" <<JSON
{
  "name": "com.secureshield.webhost",
  "description": "SecureShield Web Shield",
  "path": "ss-webhost.exe",
  "type": "stdio",
  "allowed_origins": ["chrome-extension://$CHROME_ID/"]
}
JSON
cat > "$STAGE/webhost-mozilla.json" <<JSON
{
  "name": "com.secureshield.webhost",
  "description": "SecureShield Web Shield",
  "path": "ss-webhost.exe",
  "type": "stdio",
  "allowed_extensions": ["webshield@secureshield.test", "mailshield@secureshield.test"]
}
JSON
sed 's/\r*$/\r/' "$HERE/EXTENSIONS.txt" > "$STAGE/extensions/README.txt"

echo "==> host ssctl (release configuration) for signing + verification"
cargo build --release --locked -p ss-cli --no-default-features
HOST="$ROOT/target/release/ssctl"

echo "==> sign baseline bundle v$SIG_VERSION"
"$HOST" sigdb build --rules signatures/baseline.yar --hashes signatures/hashes.json --web signatures/web.json --breaches signatures/breaches.json \
  --version "$SIG_VERSION" --key "$SS_SIGNING_KEY" --out "$STAGE/baseline.ssdb"

echo "==> verify the bundle against the key pinned in the binary"
VERIFY="$(mktemp -d)"; trap 'rm -rf "$VERIFY"' EXIT
"$HOST" --data-dir "$VERIFY" sigdb install "$STAGE/baseline.ssdb"

echo "==> docs + third-party notices"
cp "$HERE/README.txt" "$HERE/LICENSE.txt" "$STAGE/"
{
  echo "SecureShield Premium $VERSION - third-party components"
  echo "========================================================"
  echo "ssctl.exe statically links the following open-source crates. Each is used"
  echo "under the licence shown (SPDX). Full licence texts: https://spdx.org/licenses/"
  echo "and each crate's repository on https://crates.io/."
  echo
  echo "Bundled native code: SQLite (public domain), zstd (BSD-3-Clause)."
  echo "wintun.dll: Wintun $WINTUN_VERSION by WireGuard LLC, unmodified prebuilt and signed"
  echo "binary, redistributed under its licence (wintun-LICENSE.txt)."
  echo
  cargo tree --locked -p ss-cli -p ss-service -p ss-ui -p ss-webhost --no-default-features --target "$TARGET" -e normal,build \
      --prefix none --format '{p} | {l}' 2>/dev/null \
    | sed 's/ (proc-macro)//; s/ (\*)//; s/ ([^)]*)//' | grep -v '^ss-' | sort -u
} | sed 's/$/\r/' > "$STAGE/THIRD-PARTY-NOTICES.txt"
for f in README.txt LICENSE.txt; do sed -i 's/\r*$/\r/' "$STAGE/$f"; done

echo "==> licence texts for embedded fonts (OFL requires shipping them)"
mkdir -p "$STAGE/licenses"
FONTS_DIR="$(cargo metadata --format-version 1 --locked 2>/dev/null | python3 -c 'import json,sys,os; m=json.load(sys.stdin); print(next(os.path.dirname(p["manifest_path"]) for p in m["packages"] if p["name"]=="epaint_default_fonts"))')/fonts"
for f in OFL.txt UFL.txt Hack-Regular.txt emoji-icon-font-mit-license.txt; do
  sed 's/\r*$/\r/' "$FONTS_DIR/$f" > "$STAGE/licenses/font-$f"
done

echo "==> makensis"
OUT="$DIST/SecureShield-Setup-$VERSION-x64.exe"
(cd "$HERE" && makensis -V2 -DVERSION="$VERSION" -DSTAGE="$STAGE" -DOUTFILE="$OUT" secureshield.nsi)
(cd "$DIST" && sha256sum "$(basename "$OUT")" > "$(basename "$OUT").sha256")
ls -la "$OUT"; cat "$OUT.sha256"

echo "==> portable zip"
PORT="$ROOT/target/SecureShield-$VERSION-x64-portable"
rm -rf "$PORT" && cp -r "$STAGE" "$PORT" && cp installer/windows/portable/* "$PORT/"
(cd "$ROOT/target" && rm -f "$DIST/SecureShield-$VERSION-x64-portable.zip" && zip -qr "$DIST/SecureShield-$VERSION-x64-portable.zip" "SecureShield-$VERSION-x64-portable")
(cd "$DIST" && sha256sum "SecureShield-$VERSION-x64-portable.zip" | tee "SecureShield-$VERSION-x64-portable.zip.sha256")
