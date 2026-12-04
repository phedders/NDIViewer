#!/usr/bin/env bash
# Download and unpack the official NDI SDK for Android into android/ndi-sdk.
#
# Using the SDK is subject to the NDI SDK licence agreement. The SDK is not
# redistributed with this repository.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEST="${NDI_ANDROID_SDK:-${NDI_ANDROID_SDK_DIR:-$ROOT/ndi-sdk}}"
URL="${NDI_ANDROID_SDK_URL:-https://downloads.ndi.tv/SDK/NDI_SDK_Android/Install_NDI_SDK_v6_Android.tar.gz}"
CACHE="$ROOT/.cache"

if [[ -f "$DEST/include/Processing.NDI.Lib.h" && -f "$DEST/lib/x86_64/libndi.so" ]]; then
    echo "NDI Android SDK already present at $DEST"
    exit 0
fi

for tool in curl tar awk; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "error: required tool '$tool' not found" >&2
        exit 1
    }
done

mkdir -p "$CACHE"
INSTALLER="$CACHE/Install_NDI_SDK_v6_Android.sh"
if [[ ! -f "$INSTALLER" ]]; then
    echo "Downloading NDI SDK for Android…"
    curl -fL --retry 3 -o "$INSTALLER.part" "$URL"
    mv "$INSTALLER.part" "$INSTALLER"
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

ARCHIVE_LINE="$(awk '/^__NDI_ARCHIVE_BEGIN__/ { print NR + 1; exit 0 }' "$INSTALLER")"
if [[ -z "$ARCHIVE_LINE" ]]; then
    echo "error: NDI installer payload not found" >&2
    exit 1
fi

mkdir -p "$TMP/sdk"
tail -n+"$ARCHIVE_LINE" "$INSTALLER" | tar xz -C "$TMP/sdk"

if [[ ! -d "$TMP/sdk/NDI SDK for Android" ]]; then
    echo "error: unexpected NDI SDK archive layout" >&2
    exit 1
fi

rm -rf "$DEST"
mv "$TMP/sdk/NDI SDK for Android" "$DEST"
echo "NDI Android SDK unpacked to $DEST"
echo "Note: use of the NDI SDK is subject to Vizrt/NDI's licence terms."
