#!/usr/bin/env bash
# Fails if a networking library or remote reference has crept into the application.
set -euo pipefail
cd "$(dirname "$0")/.."
BANNED='^(reqwest|hyper|hyper-util|ureq|curl|curl-sys|isahc|surf|attohttpc|h2|quinn|tungstenite|native-tls|rustls|openssl-sys|tauri-plugin-http|tauri-plugin-updater|tauri-plugin-websocket|tauri-plugin-upload|sentry) '
for target in x86_64-unknown-linux-gnu x86_64-pc-windows-msvc aarch64-apple-darwin x86_64-apple-darwin; do
  found="$(cargo tree -p pdfx --target "$target" -e normal --prefix none | grep -E "$BANNED" || true)"
  [ -z "$found" ] || { echo "networking crates for $target:"; echo "$found"; exit 1; }
done
if [ -d dist ] && grep -rEoh "https?://[^\"' )]+" dist | grep -vE "^http://(ipc\.localhost|www\.w3\.org)"; then
  echo "remote URL in the built interface"; exit 1
fi
grep -q '"type": "offlineInstaller"' src-tauri/tauri.conf.json || { echo "WebView2 must use offlineInstaller"; exit 1; }
echo "offline checks passed"
