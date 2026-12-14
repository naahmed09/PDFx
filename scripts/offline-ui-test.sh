#!/usr/bin/env bash
# Linux: runs the UI tests inside a network namespace that has no network at all.
# Needs root (or unprivileged user namespaces), xvfb, webkit2gtk-driver, xclip, tauri-driver.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/env.sh
npm run build
cargo build -p pdfx --features tauri/custom-protocol
NS=(unshare -n); [ "$(id -u)" = 0 ] || NS=(unshare -rn)
export PDFX_TEST_SAVE_DIR; PDFX_TEST_SAVE_DIR="$(mktemp -d)"
"${NS[@]}" bash -c '
  set -e
  ip link set lo up
  # Prove that there is no way out before testing.
  if getent hosts github.com >/dev/null 2>&1 && timeout 3 bash -c "</dev/tcp/1.1.1.1/443" 2>/dev/null; then
    echo "network is reachable; aborting"; exit 1
  fi
  unset http_proxy https_proxy HTTP_PROXY HTTPS_PROXY
  export LIBGL_ALWAYS_SOFTWARE=1 WEBKIT_DISABLE_COMPOSITING_MODE=1
  xvfb-run -a -s "-screen 0 1400x900x24" bash -c "
    tauri-driver >/tmp/tauri-driver.log 2>&1 & D=\$!
    sleep 2
    python3 tests/e2e/ui.py; S=\$?
    kill \$D
    exit \$S
  "
'
