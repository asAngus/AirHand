#!/bin/bash
# 复制远程终端页面（client/mobile-terminal）与 xterm.js 到 entry/src/main/resources/rawfile/terminal/。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REPO="$(cd "$ROOT/.." && pwd)"
CLIENT="$REPO/client"
XTERM="$CLIENT/node_modules/@xterm"
OUT="$ROOT/entry/src/main/resources/rawfile/terminal"

if [ ! -f "$XTERM/xterm/lib/xterm.js" ]; then
  echo "Installing client npm dependencies to obtain @xterm/xterm..."
  (cd "$CLIENT" && npm ci --no-audit --no-fund --omit=dev --ignore-scripts)
fi

rm -rf "$OUT"
mkdir -p "$OUT"
cp "$CLIENT/mobile-terminal/"*.html "$CLIENT/mobile-terminal/"*.js "$OUT/"
cp "$XTERM/xterm/css/xterm.css" "$OUT/"

for f in "$XTERM/xterm/lib/xterm.js" "$XTERM/addon-unicode11/lib/addon-unicode11.js"; do
  sed '/^\/\/# sourceMappingURL=/d' "$f" > "$OUT/$(basename "$f")"
done

echo "Prepared terminal assets in: $OUT"
