#!/usr/bin/env bash
# BUILD TIME ONLY. Downloads the pinned PDFium binary and OCR language data into vendor/,
# checking every file against a known SHA-256. The application itself downloads nothing.
#   scripts/fetch-deps.sh linux-x64 | mac-univ | win-x64
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TARGET="${1:?usage: fetch-deps.sh linux-x64|mac-univ|win-x64}"
case "$TARGET" in
  linux-x64) SHA=d9a0530e58ba813240eb699ad47c1c699e4dd6f967941b4a76ca1e9e61f38d89 ;;
  mac-univ)  SHA=e10ba3e47c70dbd9d16f087d132568d543d3bc8bf243136e66aa853323318bbf ;;
  win-x64)   SHA=6b24b1d1247e2471ef90042546ec8500bffc3d6948b03c367bc148e87dd45489 ;;
  *) echo "unknown target $TARGET" >&2; exit 2 ;;
esac
check() { # file sha256
  local got
  if command -v sha256sum >/dev/null; then got="$(sha256sum "$1" | cut -d' ' -f1)"; else got="$(shasum -a 256 "$1" | cut -d' ' -f1)"; fi
  [ "$got" = "$2" ] || { echo "checksum mismatch for $1: $got" >&2; exit 1; }
}
mkdir -p "$ROOT/vendor/downloads" "$ROOT/vendor/tessdata"
cd "$ROOT/vendor/downloads"
curl -fsSL -o "pdfium-$TARGET.tgz" "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8206/pdfium-$TARGET.tgz"
check "pdfium-$TARGET.tgz" "$SHA"
rm -rf "$ROOT/vendor/pdfium"; mkdir -p "$ROOT/vendor/pdfium"
tar -xzf "pdfium-$TARGET.tgz" -C "$ROOT/vendor/pdfium"

TESSDATA_COMMIT=87416418657359cb625c412a48b6e1d6d41c29bd
curl -fsSL -o eng.traineddata "https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/$TESSDATA_COMMIT/eng.traineddata"
check eng.traineddata 7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2
cp eng.traineddata "$ROOT/vendor/tessdata/"
echo "dependencies are ready in vendor/"
