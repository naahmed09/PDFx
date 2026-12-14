# Source this to run the core tests from a checkout: `source scripts/env.sh`
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")/.." && pwd)"
case "$(uname -s)" in
  Darwin)  export PDFX_PDFIUM_DIR="$ROOT/vendor/pdfium/lib" ;;
  MINGW*|MSYS*) export PDFX_PDFIUM_DIR="$ROOT/vendor/pdfium/bin" ;;
  *)       export PDFX_PDFIUM_DIR="$ROOT/vendor/pdfium/lib" ;;
esac
EXE=""; case "$(uname -s)" in MINGW*|MSYS*) EXE=".exe" ;; esac
export PDFX_TESSERACT="${PDFX_TESSERACT:-$ROOT/vendor/tesseract/bin/tesseract$EXE}"
export PDFX_TESSDATA="${PDFX_TESSDATA:-$ROOT/vendor/tessdata}"
