#!/usr/bin/env bash
# Publish new virus definitions to the free update server: the `definitions`
# branch of the public bawmer/bawmer repository, which the apps download from
# (https://raw.githubusercontent.com/bawmer/bawmer/definitions/).
#
# Usage: SS_SIGNING_KEY=/path/to/signing.key [VALID_DAYS=365] tools/publish-definitions.sh
#
# Builds a bundle from signatures/ (version = minutes since 1970, so it always
# increases), publishes it with deltas from the previous bundles, verifies the
# result like a fresh install would, and pushes the branch. Run it whenever
# signatures/ changes, and at least once before the manifest expires
# (VALID_DAYS, default 365); after that, apps show their definitions as out of date.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
: "${SS_SIGNING_KEY:?set SS_SIGNING_KEY to the release secret key file}"
VALID_DAYS=${VALID_DAYS:-365}
BRANCH=definitions
REMOTE=$(git -C "$ROOT" remote get-url origin)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
export SS_DATA_DIR="$WORK/data"

cargo build -q --release -p ss-cli --manifest-path "$ROOT/Cargo.toml"
SSCTL="$ROOT/target/release/ssctl"

SITE="$WORK/site"
if git ls-remote --exit-code "$REMOTE" "$BRANCH" >/dev/null; then
  git clone -q --depth 1 --branch "$BRANCH" "$REMOTE" "$SITE"
else
  mkdir -p "$SITE" && git -C "$SITE" init -q -b "$BRANCH"
fi

VERSION=$(( $(date -u +%s) / 60 ))
"$SSCTL" sigdb build --rules "$ROOT/signatures/baseline.yar" --hashes "$ROOT/signatures/hashes.json" \
  --web "$ROOT/signatures/web.json" --breaches "$ROOT/signatures/breaches.json" \
  --version "$VERSION" --key "$SS_SIGNING_KEY" --out "$WORK/bundle.ssdb"
"$SSCTL" sigdb publish --repo "$SITE" --bundle "$WORK/bundle.ssdb" --key "$SS_SIGNING_KEY" \
  --valid-days "$VALID_DAYS" --deltas 3

# Keep the 4 newest bundles and only the deltas to the latest version.
ls "$SITE/bundles" | sed -n 's/\.ssdb$//p' | sort -n | head -n -4 | while read -r v; do
  rm -f "$SITE/bundles/$v.ssdb"
done
[ -d "$SITE/deltas" ] && find "$SITE/deltas" -name '*.ssdelta' ! -name "*-$VERSION.ssdelta" -delete

# A fresh install must accept it (signature check against the pinned key).
SS_DATA_DIR="$WORK/check" "$SSCTL" update --source "$SITE"

cd "$SITE"
git add -A
git commit -q -m "Publish virus definitions v$VERSION (valid $VALID_DAYS days)"
git push -q "$REMOTE" "$BRANCH"
echo "Published v$VERSION to $BRANCH; apps pick it up within an hour."
