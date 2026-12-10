#!/bin/bash
# 一键编译并（可选）安装鸿蒙控制端 HAP 到已连接手机。
# 依赖：DevEco Studio 6.0 / HarmonyOS Command Line Tools（API 18+）、Rust `aarch64-unknown-linux-ohos` 目标。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

DEVECO_CONTENTS="/Applications/DevEco-Studio.app/Contents"
if [ -d "$DEVECO_CONTENTS" ]; then
  export DEVECO_SDK_HOME="${DEVECO_SDK_HOME:-$DEVECO_CONTENTS/sdk}"
  if [ -d "$DEVECO_CONTENTS/jbr/Contents/Home" ] && [ -z "${JAVA_HOME:-}" ]; then
    export JAVA_HOME="$DEVECO_CONTENTS/jbr/Contents/Home"
  fi
  for p in \
    "$DEVECO_CONTENTS/tools/node/bin" \
    "$DEVECO_CONTENTS/tools/ohpm/bin" \
    "$DEVECO_CONTENTS/tools/hvigor/bin" \
    "$DEVECO_CONTENTS/sdk/default/openharmony/toolchains"; do
    [ -d "$p" ] && PATH="$p:$PATH"
  done
  export PATH
fi

"$ROOT/scripts/prepare-terminal.sh"
"$ROOT/scripts/build-native.sh"

cd "$ROOT"

HVIGOR="${HVIGOR_BIN:-}"
if [ -z "$HVIGOR" ]; then
  if [ -x "./hvigorw" ]; then
    HVIGOR="./hvigorw"
  elif command -v hvigorw >/dev/null 2>&1; then
    HVIGOR="$(command -v hvigorw)"
  elif [ -x "/Applications/DevEco-Studio.app/Contents/tools/hvigor/bin/hvigorw" ]; then
    HVIGOR="/Applications/DevEco-Studio.app/Contents/tools/hvigor/bin/hvigorw"
  fi
fi

if [ -z "$HVIGOR" ]; then
  echo "error: hvigorw not found. Open $ROOT in DevEco Studio 6.0 or install HarmonyOS Command Line Tools." >&2
  exit 1
fi

if command -v ohpm >/dev/null 2>&1; then
  ohpm install --all
fi

"$HVIGOR" clean --no-daemon
"$HVIGOR" assembleHap --mode module -p product=default --no-daemon

HAP="$(find "$ROOT/entry/build/default/outputs" -name '*signed.hap' -o -name '*.hap' 2>/dev/null | head -n 1 || true)"
echo "Built HAP: ${HAP:-not found}"

if [ "${1:-}" = "--install" ] && [ -n "$HAP" ]; then
  if command -v hdc >/dev/null 2>&1; then
    hdc install -r "$HAP"
  else
    echo "hdc not found; connect phone and install via DevEco Studio Run button." >&2
  fi
fi
