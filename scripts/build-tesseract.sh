#!/usr/bin/env bash
# Builds a self-contained Tesseract executable: static, English only, with libcurl,
# archive support and every image library switched off (the app feeds it PGM files).
#   scripts/build-tesseract.sh OUTPUT_FILE [extra cmake arguments...]
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$1"; shift
case "$OUT" in /*|[A-Za-z]:*) ;; *) OUT="$PWD/$OUT" ;; esac   # the build changes directory
LEPT_TAG=1.85.0;  LEPT_COMMIT=63aef18d98432b8582a1565e241f7bd2ee9cc8d9
TESS_TAG=5.5.1;   TESS_COMMIT=3b7c70e34dea179549ed3e995872e2e019eb8477
WORK="${TESSERACT_WORK:-$ROOT/target/tesseract-build}"
JOBS="${JOBS:-$(nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 2)}"   # unlimited jobs run out of memory
mkdir -p "$WORK"; cd "$WORK"

fetch() { # url dir tag commit
  [ -d "$2" ] || git clone --quiet --depth 1 --branch "$3" "$1" "$2"
  local got; got="$(git -C "$2" rev-parse HEAD)"
  [ "$got" = "$4" ] || { echo "$2: expected commit $4, got $got" >&2; exit 1; }
}
fetch https://github.com/DanBloomberg/leptonica.git leptonica "$LEPT_TAG" "$LEPT_COMMIT"
fetch https://github.com/tesseract-ocr/tesseract.git tesseract "$TESS_TAG" "$TESS_COMMIT"

COMMON=(-DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DCMAKE_POLICY_DEFAULT_CMP0091=NEW
        -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded "-DCMAKE_INSTALL_PREFIX=$WORK/prefix" "$@")

cmake -S leptonica -B build-leptonica "${COMMON[@]}" -DBUILD_PROG=OFF -DSW_BUILD=OFF \
  -DENABLE_ZLIB=OFF -DENABLE_PNG=OFF -DENABLE_GIF=OFF -DENABLE_JPEG=OFF -DENABLE_TIFF=OFF \
  -DENABLE_WEBP=OFF -DENABLE_OPENJPEG=OFF
cmake --build build-leptonica --config Release --parallel "$JOBS"
cmake --install build-leptonica --config Release

# GRAPHICS_DISABLED removes the ScrollView viewer, which can open a socket.
cmake -S tesseract -B build-tesseract "${COMMON[@]}" "-DCMAKE_PREFIX_PATH=$WORK/prefix" \
  "-DLeptonica_DIR=$WORK/prefix/lib/cmake/leptonica" -DSW_BUILD=OFF -DBUILD_TRAINING_TOOLS=OFF \
  -DDISABLE_CURL=ON -DDISABLE_ARCHIVE=ON -DDISABLE_TIFF=ON -DGRAPHICS_DISABLED=ON \
  -DOPENMP_BUILD=OFF -DENABLE_NATIVE=OFF -DINSTALL_CONFIGS=OFF
cmake --build build-tesseract --config Release --parallel "$JOBS" --target tesseract

BIN="$(find build-tesseract -type f \( -name tesseract -o -name tesseract.exe \) | head -n 1)"
[ -n "$BIN" ] || { echo "tesseract executable not found" >&2; exit 1; }
mkdir -p "$(dirname "$OUT")"
cp "$BIN" "$OUT"
