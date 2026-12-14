#!/usr/bin/env bash
# Places the native components where the Tauri bundler expects them.
#   scripts/prepare-bundle.sh macos | windows
# Run fetch-deps.sh first. Tesseract is built from source here.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT/src-tauri/binaries"; RES="$ROOT/src-tauri/resources"
mkdir -p "$BIN" "$RES/tessdata" "$RES/licenses"
cp "$ROOT/vendor/tessdata/eng.traineddata" "$RES/tessdata/"
cp "$ROOT/licenses/"* "$RES/licenses/"
cp "$ROOT/vendor/pdfium/LICENSE" "$RES/licenses/PDFium-LICENSE.txt"
cp -R "$ROOT/vendor/pdfium/licenses" "$RES/licenses/pdfium-third-party"

case "${1:?usage: prepare-bundle.sh macos|windows}" in
  macos)
    for pair in arm64:aarch64 x86_64:x86_64; do
      arch="${pair%:*}"; triple="${pair#*:}-apple-darwin"
      # Without CMAKE_SYSTEM_NAME, CMake replaces CMAKE_SYSTEM_PROCESSOR with the build
      # machine's, and Tesseract then expects NEON code in the Intel build.
      cross=()
      [ "$arch" = "$(uname -m)" ] || cross=(-DCMAKE_SYSTEM_NAME=Darwin "-DCMAKE_SYSTEM_PROCESSOR=$arch" -DLEPT_TIFF_RESULT=1)
      TESSERACT_WORK="$ROOT/target/tesseract-$arch" "$ROOT/scripts/build-tesseract.sh" "$BIN/tesseract-$triple" \
        "-DCMAKE_OSX_ARCHITECTURES=$arch" -DCMAKE_OSX_DEPLOYMENT_TARGET=11.0 ${cross[@]+"${cross[@]}"}
    done
    lipo -create -output "$BIN/tesseract-universal-apple-darwin" "$BIN/tesseract-aarch64-apple-darwin" "$BIN/tesseract-x86_64-apple-darwin"
    cp "$ROOT/vendor/pdfium/lib/libpdfium.dylib" "$BIN/"
    install_name_tool -id @rpath/libpdfium.dylib "$BIN/libpdfium.dylib"
    lipo -info "$BIN/libpdfium.dylib" "$BIN/tesseract-universal-apple-darwin"
    ;;
  windows)
    "$ROOT/scripts/build-tesseract.sh" "$BIN/tesseract-x86_64-pc-windows-msvc.exe" -A x64
    cp "$ROOT/vendor/pdfium/bin/pdfium.dll" "$BIN/"
    ;;
  *) echo "unknown platform $1" >&2; exit 2 ;;
esac
