#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
    printf 'Usage: %s <runtime-directory>\n' "$0" >&2
    exit 2
fi

version='8179'
archive_name='pdfium-linux-x64.tgz'
archive_hash='b4766a6bf2856efbcc6c3cc7d6ae9022bdc6bb36ddc1acdd92d1f1873f773f4b'
download_url="https://github.com/bblanchon/pdfium-binaries/releases/download/chromium/${version}/${archive_name}"
destination="$1"
temporary_root="$(mktemp -d)"
trap 'rm -rf -- "$temporary_root"' EXIT

curl --fail --location --proto '=https' --proto-redir '=https' \
    --retry 3 --max-time 240 --silent --show-error \
    --output "$temporary_root/$archive_name" "$download_url"
printf '%s  %s\n' "$archive_hash" "$temporary_root/$archive_name" | sha256sum --check --status
tar -xzf "$temporary_root/$archive_name" -C "$temporary_root" \
    lib/libpdfium.so LICENSE licenses
test -s "$temporary_root/lib/libpdfium.so"

mkdir -p "$destination"
install -Dm755 "$temporary_root/lib/libpdfium.so" "$destination/libpdfium.so"
install -Dm644 "$temporary_root/LICENSE" "$destination/LICENSE"
cp -a "$temporary_root/licenses" "$destination/licenses"
cat > "$destination/THIRD-PARTY.txt" <<EOF
PDFium Linux x64 runtime, API $version
Source: $download_url
Archive SHA-256: $archive_hash
The upstream license and third-party notices are included in LICENSE and licenses/.
EOF

