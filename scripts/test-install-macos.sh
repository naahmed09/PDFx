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
# .DS_Store holds the window layout. It is missing if the Finder step was skipped.
for f in .DS_Store .background/background.png; do
  [ -e "$TMP/mnt/$f" ] || { echo "the .dmg window was not laid out: $f is missing" >&2; exit 1; }
done
echo "installer window layout present"
cp -R "$TMP/mnt/"*.app "$TMP/"
APP="$(echo "$TMP"/*.app)"
codesign --verify --deep --strict "$APP" 2>/dev/null || echo "note: the app is not signed"
# Build machines may not enforce library validation, so the self-test alone can pass while
# the app fails on a normal Mac. Ad-hoc plus hardened runtime cannot load PDFium there.
SIGNATURE="$(codesign -dv --verbose=2 "$APP" 2>&1 || true)"
echo "$SIGNATURE" | grep -E "flags=|Signature|TeamIdentifier" || true
if echo "$SIGNATURE" | grep -Eq "flags=[^ ]*\(adhoc[^)]*runtime"; then
  echo "ad-hoc signed app has the hardened runtime: PDFium would not load" >&2; exit 1
fi
set +e
env -i HOME="$HOME" TMPDIR="${TMPDIR:-/tmp}" sandbox-exec -p "$NONET" "$APP/Contents/MacOS/pdfx" --selftest "$ROOT/tests/fixtures" "$TMP/report.txt"
status=$?
cat "$TMP/report.txt"
exit $status
