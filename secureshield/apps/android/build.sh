#!/usr/bin/env bash
# Builds the SecureShield APK (master spec §3.9, ADR-0017).
#
#   SS_SIGNING_KEY=/path/signing.key SIG_VERSION=5 \
#   SS_ANDROID_KEYSTORE=/path/release.jks SS_ANDROID_KEYSTORE_PASSWORD=... ./build.sh
#
# 1. cross-compiles libss_mobile.so (cargo-ndk, arm64-v8a + armeabi-v7a + x86_64, API 26),
# 2. signs the baseline signature bundle with the release key (same bundle as
#    the desktop installer) and verifies it against the pinned key,
# 3. runs unit tests + lint, assembles the minified, signed release APK.
# Without SS_SIGNING_KEY the APK ships without a baseline (it downloads one).
set -euo pipefail
cd "$(dirname "$0")"
ROOT="$(cd ../.. && pwd)"
: "${ANDROID_HOME:=/opt/android-sdk}"
: "${ANDROID_NDK_HOME:=$ANDROID_HOME/ndk/28.2.13676358}"
export ANDROID_HOME ANDROID_NDK_HOME
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)"

echo "==> native core $VERSION"
(cd "$ROOT" && cargo ndk -t arm64-v8a -t armeabi-v7a -t x86_64 -P 26 -o "$PWD/apps/android/app/src/main/jniLibs" build --release --locked -p ss-mobile)
# cargo-ndk copies every cdylib in the graph; only ours is loaded.
find app/src/main/jniLibs -name '*.so' ! -name 'libss_mobile.so' -delete

mkdir -p app/src/main/assets
rm -f app/src/main/assets/baseline.ssdb
if [[ -n "${SS_SIGNING_KEY:-}" ]]; then
  echo "==> baseline bundle v${SIG_VERSION:-1}"
  (cd "$ROOT" && cargo build --release --locked -p ss-cli)
  HOST="$ROOT/target/release/ssctl"
  (cd "$ROOT" && "$HOST" sigdb build --rules signatures/baseline.yar --hashes signatures/hashes.json \
     --web signatures/web.json --breaches signatures/breaches.json \
     --version "${SIG_VERSION:-1}" --key "$SS_SIGNING_KEY" --out "$PWD/apps/android/app/src/main/assets/baseline.ssdb")
  VERIFY="$(mktemp -d)"; trap 'rm -rf "$VERIFY"' EXIT
  "$HOST" --data-dir "$VERIFY" sigdb install app/src/main/assets/baseline.ssdb >/dev/null
fi

GRADLE="${GRADLE:-gradle}"
"$GRADLE" --no-daemon -q testReleaseUnitTest lintRelease assembleRelease
APK="app/build/outputs/apk/release/app-release.apk"
[[ -f "$APK" ]] || APK="app/build/outputs/apk/release/app-release-unsigned.apk"
mkdir -p "$ROOT/dist"
cp "$APK" "$ROOT/dist/SecureShield-$VERSION.apk"
sha256sum "$ROOT/dist/SecureShield-$VERSION.apk"

# Google Play: Android App Bundle signed with the upload key (Play App
# Signing re-signs it with the app signing key Google holds). The upload
# keystore is supplied from outside the repository, like the release one.
if [[ -n "${SS_ANDROID_UPLOAD_KEYSTORE:-}" ]]; then
  echo "==> Play bundle (upload key)"
  SS_ANDROID_KEYSTORE="$SS_ANDROID_UPLOAD_KEYSTORE" \
  SS_ANDROID_KEYSTORE_PASSWORD="$SS_ANDROID_UPLOAD_KEYSTORE_PASSWORD" \
  SS_ANDROID_KEY_PASSWORD="$SS_ANDROID_UPLOAD_KEYSTORE_PASSWORD" \
  SS_ANDROID_KEY_ALIAS="${SS_ANDROID_UPLOAD_KEY_ALIAS:-upload}" \
    "$GRADLE" --no-daemon -q bundleRelease
  cp app/build/outputs/bundle/release/app-release.aab "$ROOT/dist/SecureShield-$VERSION.aab"
  sha256sum "$ROOT/dist/SecureShield-$VERSION.aab"
fi
