#!/usr/bin/env bash
# Installs the app from the .dmg and runs every feature check with networking denied.
#   scripts/test-install-macos.sh path/to/app.dmg
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DMG="${1:?path to the .dmg}"
TMP="$(mktemp -d)"
NONET='(version 1)(allow default)(deny network*)'
# The sandbox must really block the network, or the test proves nothing.
if sandbox-exec -p "$NONET" curl -sS -m 10 https://github.com >/dev/null 2>&1; then
  echo "network was not blocked" >&2; exit 1
fi
hdiutil attach "$DMG" -nobrowse -readonly -mountpoint "$TMP/mnt"
trap 'hdiutil detach "$TMP/mnt" >/dev/null 2>&1 || true' EXIT
cp -R "$TMP/mnt/"*.app "$TMP/"
APP="$(echo "$TMP"/*.app)"
codesign --verify --deep --strict "$APP" 2>/dev/null || echo "note: the app is not signed"
set +e
env -i HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" sandbox-exec -p "$NONET" "$APP/Contents/MacOS/pdfx" --selftest "$ROOT/tests/fixtures" "$TMP/report.txt"
status=$?
cat "$TMP/report.txt"
exit $status
