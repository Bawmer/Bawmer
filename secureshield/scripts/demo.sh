#!/usr/bin/env bash
# Phase 1 demo: build, sign + install signatures, scan EICAR, quarantine, restore.
# Everything happens in a throw-away directory; nothing outside it is touched.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release -q --bin ssctl
SSCTL="$PWD/target/release/ssctl"
WORK="$(mktemp -d)"; trap 'rm -rf "$WORK"' EXIT
export SS_DATA_DIR="$WORK/data"
step() { printf '\n\033[1m$ %s\033[0m\n' "$*"; }

step ssctl sigdb keygen;   "$SSCTL" sigdb keygen --out "$WORK/keys"
step ssctl sigdb trust;    "$SSCTL" sigdb trust "$WORK/keys/signing.pub"
step ssctl sigdb build;    "$SSCTL" sigdb build --rules signatures/baseline.yar --hashes signatures/hashes.json --web signatures/web.json --breaches signatures/breaches.json \
                             --version 1 --key "$WORK/keys/signing.key" --out "$WORK/baseline-v1.ssdb"
step ssctl sigdb install;  "$SSCTL" sigdb install "$WORK/baseline-v1.ssdb"

mkdir -p "$WORK/files/Downloads"
# EICAR is assembled at runtime so this script is not itself flagged by other AV products.
printf '%s%s%s' 'X5O!P%@AP[4\PZX54(P^)7CC)7}$' 'EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$' 'H+H*' > "$WORK/files/Downloads/eicar.com"
echo "quarterly numbers" > "$WORK/files/Downloads/report.txt"
echo 'All your files have been encrypted! Send bitcoin to decrypt.' > "$WORK/files/Downloads/README_RESTORE.txt"
(cd "$WORK/files/Downloads" && cp eicar.com inner.com && python3 -c "import zipfile;z=zipfile.ZipFile('invoice.zip','w');z.write('inner.com','docs/invoice.pdf.exe');z.close()" && rm inner.com)

step ssctl scan "$WORK/files"; "$SSCTL" scan "$WORK/files" || echo "(exit code $? = threats found)"
step ssctl quarantine list;    "$SSCTL" quarantine list
ID=$("$SSCTL" quarantine list | awk '/eicar.com/{print $1}')
step ssctl quarantine restore "$ID" --exclude; "$SSCTL" quarantine restore "$ID" --exclude
step ssctl scan "$WORK/files" "(again: allow-listed + cache)"; "$SSCTL" scan "$WORK/files" || true
step ssctl history;            "$SSCTL" history
step ssctl threats --csv;      "$SSCTL" threats --csv
step ssctl status;             "$SSCTL" status
