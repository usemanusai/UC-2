#!/usr/bin/env bash
# Stage the release archive and its checksum.
#
# Assumes `cargo build --release -p uc-cli` has run. Writes
# `dist/uc-<version>-x86_64-pc-windows-msvc.zip` plus a `.sha256` sidecar and
# prints the archive name, so both the CI artifact job and the tag publisher
# carry the same bytes under the same name.
set -euo pipefail

cd "$(dirname "$0")/.."

version=$(cargo metadata --no-deps --format-version 1 |
  sed -n 's/.*"name":"uc-cli","version":"\([^"]*\)".*/\1/p' | head -n1)
if [[ -z "${version}" ]]; then
  echo "could not read the uc-cli version from cargo metadata" >&2
  exit 1
fi

binary="target/release/uc"
if [[ -f "${binary}.exe" ]]; then
  binary="${binary}.exe"
fi
if [[ ! -f "${binary}" ]]; then
  echo "${binary} is missing; run 'cargo build --release -p uc-cli' first" >&2
  exit 1
fi

name="uc-${version}-x86_64-pc-windows-msvc"
stage="dist/${name}"
mkdir -p "${stage}"
cp "${binary}" "${stage}/"
cp README.md RUNBOOK.md SECURITY.md "${stage}/"

rm -f "dist/${name}.zip" "dist/${name}.zip.sha256"
if command -v 7z >/dev/null 2>&1; then
  (cd dist && 7z a "${name}.zip" "${name}" >/dev/null)
elif [[ -x "/c/Program Files/7-Zip/7z.exe" ]]; then
  (cd dist && "/c/Program Files/7-Zip/7z.exe" a "${name}.zip" "${name}" >/dev/null)
elif command -v zip >/dev/null 2>&1; then
  (cd dist && zip -qr "${name}.zip" "${name}")
elif command -v powershell >/dev/null 2>&1; then
  powershell -NoProfile -Command \
    "Compress-Archive -Path 'dist/${name}' -DestinationPath 'dist/${name}.zip' -Force"
else
  echo "no archiver found (7z, zip, or PowerShell)" >&2
  exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
  (cd dist && sha256sum "${name}.zip" > "${name}.zip.sha256")
else
  (cd dist && shasum -a 256 "${name}.zip" > "${name}.zip.sha256")
fi

echo "${name}.zip"
