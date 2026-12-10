#!/bin/bash
# 编译鸿蒙原生控制端 Rust 核心库（aarch64-unknown-linux-ohos -> entry/libs/arm64-v8a/libairhand_ohos.so）。
# 使用前请安装 DevEco Studio（HarmonyOS 6.0 / API 18+）或 HarmonyOS Command Line Tools。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NATIVE_DIR="$ROOT/native"
OUT_DIR="$ROOT/entry/libs/arm64-v8a"

find_ndk() {
  local candidates=(
    "${OHOS_NDK_HOME:-}"
    "${DEVECO_SDK_HOME:-}/default/openharmony/native"
    "/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/native"
    "$HOME/Library/Huawei/Sdk/openharmony/native"
    "$HOME/command-line-tools/sdk/default/openharmony/native"
  )
  for dir in "${candidates[@]}"; do
    if [ -n "$dir" ] && [ -d "$dir/llvm/bin" ] && [ -d "$dir/sysroot" ]; then
      echo "$dir"
      return 0
    fi
  done
  return 1
}

NDK_DIR="$(find_ndk)" || {
  echo "error: HarmonyOS NDK not found. Install DevEco Studio 6.0 or Command Line Tools, or export OHOS_NDK_HOME=/path/to/openharmony/native" >&2
  exit 1
}

LLVM_BIN="$NDK_DIR/llvm/bin"
SYSROOT="$NDK_DIR/sysroot"
WRAPPER_DIR="$ROOT/.build-tools"
mkdir -p "$WRAPPER_DIR" "$OUT_DIR"

# 为 Cargo 生成 clang / ar 包装脚本，固定传入 --target 和 --sysroot，兼容所有 Rust build script
cat > "$WRAPPER_DIR/ohos-clang" <<EOF
#!/bin/bash
exec "$LLVM_BIN/clang" --target=aarch64-linux-ohos --sysroot="$SYSROOT" "\$@"
EOF
cat > "$WRAPPER_DIR/ohos-clang++" <<EOF
#!/bin/bash
exec "$LLVM_BIN/clang++" --target=aarch64-linux-ohos --sysroot="$SYSROOT" "\$@"
EOF
chmod +x "$WRAPPER_DIR/ohos-clang" "$WRAPPER_DIR/ohos-clang++"

export CC_aarch64_unknown_linux_ohos="$WRAPPER_DIR/ohos-clang"
export CXX_aarch64_unknown_linux_ohos="$WRAPPER_DIR/ohos-clang++"
export AR_aarch64_unknown_linux_ohos="$LLVM_BIN/llvm-ar"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER="$WRAPPER_DIR/ohos-clang"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_AR="$LLVM_BIN/llvm-ar"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_RUSTFLAGS="${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_RUSTFLAGS:-} -C link-arg=-Wl,-soname,libairhand_ohos.so"

echo "Building airhand-ohos for aarch64-unknown-linux-ohos using NDK: $NDK_DIR"
(
  cd "$NATIVE_DIR"
  cargo build --target aarch64-unknown-linux-ohos --release
)

cp "$NATIVE_DIR/target/aarch64-unknown-linux-ohos/release/libairhand_ohos.so" "$OUT_DIR/libairhand_ohos.so"
echo "Installed: $OUT_DIR/libairhand_ohos.so"
