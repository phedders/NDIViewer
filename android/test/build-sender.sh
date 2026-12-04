#!/usr/bin/env bash
# Build the Android test-pattern sender for the emulator (x86_64).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NDK="${NDI_VIEWER_NDK:-$HOME/Android/Sdk/ndk/29.0.14206865}"
NDI_SDK="${NDI_ANDROID_SDK:-$ROOT/ndi-sdk}"
ABI="${SENDER_ABI:-x86_64}"
BUILD="$ROOT/build"

case "$ABI" in
    x86_64) TRIPLE=x86_64-linux-android ;;
    arm64-v8a) TRIPLE=aarch64-linux-android ;;
    armeabi-v7a) TRIPLE=armv7a-linux-androideabi ;;
    x86) TRIPLE=i686-linux-android ;;
    *) echo "unsupported SENDER_ABI: $ABI" >&2; exit 1 ;;
esac

CXX="$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin/${TRIPLE}24-clang++"
if [[ ! -x "$CXX" ]]; then
    echo "error: NDK compiler not found: $CXX" >&2
    exit 1
fi
if [[ ! -f "$NDI_SDK/include/Processing.NDI.Lib.h" ]]; then
    echo "error: NDI Android SDK not found at $NDI_SDK" >&2
    exit 1
fi

mkdir -p "$BUILD"
OUT="$BUILD/ndi_test_sender_$ABI"
"$CXX" -O2 -std=c++17 -Wall -Wextra \
    -I "$NDI_SDK/include" \
    -o "$OUT" "$ROOT/test/ndi_test_sender.cpp" \
    -L "$NDI_SDK/lib/$ABI" -lndi \
    -llog -ldl -static-libstdc++

echo "$OUT"
