#!/usr/bin/env bash
#
# Build the ndi-viewer Android APK without Gradle or Android Studio.
#
# Requirements:
#   - Android SDK platform 35 + build-tools 35.0.0
#   - Android NDK 29 (installed automatically through sdkmanager if needed)
#   - The NDI SDK for Android (run ./fetch-ndi-sdk.sh, or set NDI_ANDROID_SDK)
#   - A JDK (uses $NDI_VIEWER_JDK, $JAVA_HOME, or downloads Temurin 21)
#
# Output: android/build/ndi-viewer-android-<debug|release>.apk
#         android/build/ndi-viewer-androidtv-<debug|release>.apk
#
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP="$ROOT/app/src/main"
VARIANT="${VARIANT:-phone}"
case "$VARIANT" in
    phone|tv) ;;
    *) echo "error: VARIANT must be phone or tv (got $VARIANT)" >&2; exit 1 ;;
esac
BUILD_TYPE="${BUILD_TYPE:-debug}"
case "$BUILD_TYPE" in
    debug|release) ;;
    *) echo "error: BUILD_TYPE must be debug or release (got $BUILD_TYPE)" >&2; exit 1 ;;
esac
if [[ "$VARIANT" == "tv" ]]; then
    MANIFEST="$ROOT/app/src/tv/AndroidManifest.xml"
else
    MANIFEST="$ROOT/app/src/main/AndroidManifest.xml"
fi
BUILD="$ROOT/build/intermediates-$VARIANT-$BUILD_TYPE"
VERSION="$(tr -d '[:space:]' < "$(dirname "$ROOT")/VERSION.txt")"
VERSION_CODE="${VERSION_CODE:-$(awk -F. '{print ($1 * 10000) + ($2 * 100) + $3}' <<< "$VERSION")}"
if [[ ! "$VERSION_CODE" =~ ^[0-9]+$ ]]; then
    echo "error: could not derive Android versionCode from $VERSION" >&2
    exit 1
fi

SDK="${NDI_VIEWER_ANDROID_SDK:-${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}}"
API="${API_LEVEL:-35}"
BUILD_TOOLS_VERSION="${BUILD_TOOLS_VERSION:-35.0.0}"
CMDLINE_TOOLS_VERSION="${CMDLINE_TOOLS_VERSION:-13114758}"
NDK_VERSION="${NDK_VERSION:-29.0.14206865}"
NDI_SDK="${NDI_ANDROID_SDK:-$ROOT/ndi-sdk}"
ABIS="${ABIS:-arm64-v8a x86_64}"
JDK_DIR="${NDI_VIEWER_JDK:-$ROOT/.toolchain/jdk-21}"

setup_java() {
    if [[ -n "${NDI_VIEWER_JDK:-}" && -x "$NDI_VIEWER_JDK/bin/javac" ]]; then
        export JAVA_HOME="$NDI_VIEWER_JDK"
        export PATH="$JAVA_HOME/bin:$PATH"
        return
    fi
    if [[ -n "${JAVA_HOME:-}" && -x "$JAVA_HOME/bin/javac" ]]; then
        export PATH="$JAVA_HOME/bin:$PATH"
        return
    fi
    if command -v javac >/dev/null 2>&1 && command -v keytool >/dev/null 2>&1; then
        return
    fi
    if [[ -x "$JDK_DIR/bin/javac" ]]; then
        export JAVA_HOME="$JDK_DIR"
        export PATH="$JDK_DIR/bin:$PATH"
        return
    fi

    echo "Downloading Temurin JDK 21..."
    case "$(uname -m)" in
        x86_64|amd64) JDK_ARCH=x64 ;;
        aarch64|arm64) JDK_ARCH=aarch64 ;;
        *) echo "error: unsupported CPU architecture $(uname -m)" >&2; exit 1 ;;
    esac
    mkdir -p "$(dirname "$JDK_DIR")"
    local tmp
    tmp="$(mktemp -d)"
    curl -fL --retry 3 -o "$tmp/jdk.tar.gz" \
        "https://api.adoptium.net/v3/binary/latest/21/ga/linux/${JDK_ARCH}/jdk/hotspot/normal/eclipse"
    mkdir -p "$JDK_DIR"
    tar -xzf "$tmp/jdk.tar.gz" -C "$JDK_DIR" --strip-components=1
    rm -rf "$tmp"
    export JAVA_HOME="$JDK_DIR"
    export PATH="$JDK_DIR/bin:$PATH"
}

setup_java
export JAVA_HOME="${JAVA_HOME:-$(dirname "$(dirname "$(command -v javac)")")}"
export PATH="$JAVA_HOME/bin:$PATH"

for tool in curl unzip zip tar javac keytool java; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        echo "error: required tool '$tool' not found" >&2
        exit 1
    fi
done

ANDROID_JAR="$SDK/platforms/android-$API/android.jar"
AAPT2="$SDK/build-tools/$BUILD_TOOLS_VERSION/aapt2"
D8="$SDK/build-tools/$BUILD_TOOLS_VERSION/d8"
ZIPALIGN="$SDK/build-tools/$BUILD_TOOLS_VERSION/zipalign"
APKSIGNER="$SDK/build-tools/$BUILD_TOOLS_VERSION/apksigner"
SDKMANAGER="$SDK/cmdline-tools/latest/bin/sdkmanager"

ensure_cmdline_tools() {
    if [[ -x "$SDKMANAGER" ]]; then
        return
    fi
    echo "Downloading Android command-line tools..."
    mkdir -p "$SDK/cmdline-tools"
    local tmp
    tmp="$(mktemp -d)"
    curl -fL --retry 3 -o "$tmp/tools.zip" \
        "https://dl.google.com/android/repository/commandlinetools-linux-${CMDLINE_TOOLS_VERSION}_latest.zip"
    unzip -q "$tmp/tools.zip" -d "$tmp"
    rm -rf "$SDK/cmdline-tools/latest"
    mv "$tmp/cmdline-tools" "$SDK/cmdline-tools/latest"
    rm -rf "$tmp"
}

ensure_packages() {
    if [[ -f "$ANDROID_JAR" && -x "$AAPT2" && -x "$D8" ]]; then
        return
    fi
    ensure_cmdline_tools
    echo "Installing Android platform $API and build-tools $BUILD_TOOLS_VERSION..."
    yes | "$SDKMANAGER" --sdk_root="$SDK" --licenses >/dev/null 2>&1 || true
    "$SDKMANAGER" --sdk_root="$SDK" \
        "platforms;android-$API" "build-tools;$BUILD_TOOLS_VERSION"
}

ensure_ndk() {
    local ndk="${NDI_VIEWER_NDK:-${ANDROID_NDK_HOME:-$SDK/ndk/$NDK_VERSION}}"
    if [[ -x "$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin/clang++" ]]; then
        echo "$ndk"
        return
    fi
    ensure_cmdline_tools
    echo "Installing Android NDK $NDK_VERSION..."
    yes | "$SDKMANAGER" --sdk_root="$SDK" --licenses >/dev/null 2>&1 || true
    "$SDKMANAGER" --sdk_root="$SDK" "ndk;$NDK_VERSION"
    echo "$ndk"
}

ensure_packages
for path in "$ANDROID_JAR" "$AAPT2" "$D8" "$ZIPALIGN" "$APKSIGNER"; do
    if [[ ! -e "$path" ]]; then
        echo "error: expected Android SDK component missing: $path" >&2
        exit 1
    fi
done

NDK="$(ensure_ndk)"
TOOLCHAIN="$NDK/toolchains/llvm/prebuilt/linux-x86_64"
if [[ ! -x "$TOOLCHAIN/bin/clang++" ]]; then
    echo "error: NDK toolchain not found at $TOOLCHAIN" >&2
    exit 1
fi

if [[ ! -f "$NDI_SDK/include/Processing.NDI.Lib.h" ]]; then
    echo "NDI Android SDK not found at $NDI_SDK"
    echo "Run $ROOT/fetch-ndi-sdk.sh (subject to the NDI SDK licence) or set NDI_ANDROID_SDK."
    "$ROOT/fetch-ndi-sdk.sh"
fi
if [[ ! -f "$NDI_SDK/include/Processing.NDI.Lib.h" ]]; then
    echo "error: NDI Android SDK is still missing" >&2
    exit 1
fi

for abi in $ABIS; do
    if [[ ! -f "$NDI_SDK/lib/$abi/libndi.so" ]]; then
        echo "error: NDI runtime missing for ABI $abi" >&2
        exit 1
    fi
done

echo "Using SDK:     $SDK"
echo "Using NDK:     $NDK"
echo "Using NDI SDK: $NDI_SDK"
echo "Using JDK:     $JAVA_HOME"
echo "ABIs:          $ABIS"

rm -rf "$BUILD"
mkdir -p "$BUILD/gen" "$BUILD/classes" "$BUILD/dex" "$BUILD/lib"
if [[ ! -f "$MANIFEST" ]]; then
    echo "error: manifest not found: $MANIFEST" >&2
    exit 1
fi
BUILD_MANIFEST="$BUILD/AndroidManifest.xml"
sed -E "s/android:versionCode=\"[0-9]+\"/android:versionCode=\"${VERSION_CODE}\"/" \
    "$MANIFEST" > "$BUILD_MANIFEST"

echo "Compiling resources..."
"$AAPT2" compile --dir "$APP/res" -o "$BUILD/resources.zip"
"$AAPT2" link \
    -o "$BUILD/unsigned.apk" \
    -I "$ANDROID_JAR" \
    --manifest "$BUILD_MANIFEST" \
    --java "$BUILD/gen" \
    --min-sdk-version 24 \
    --target-sdk-version "$API" \
    --version-code "$VERSION_CODE" \
    --version-name "$VERSION" \
    "$BUILD/resources.zip"

echo "Compiling Java..."
find "$APP/java" "$BUILD/gen" -name '*.java' > "$BUILD/sources.txt"
javac --release 8 -encoding UTF-8 \
    -classpath "$ANDROID_JAR" \
    -d "$BUILD/classes" \
    @"$BUILD/sources.txt"

echo "Dexing..."
find "$BUILD/classes" -name '*.class' > "$BUILD/classes.txt"
"$D8" --release --min-api 24 --lib "$ANDROID_JAR" \
    --output "$BUILD/dex" @"$BUILD/classes.txt"

echo "Compiling native bridge..."
for abi in $ABIS; do
    case "$abi" in
        arm64-v8a) TRIPLE=aarch64-linux-android ;;
        armeabi-v7a) TRIPLE=armv7a-linux-androideabi ;;
        x86_64) TRIPLE=x86_64-linux-android ;;
        x86) TRIPLE=i686-linux-android ;;
        *) echo "error: unsupported ABI $abi" >&2; exit 1 ;;
    esac
    CXX="$TOOLCHAIN/bin/${TRIPLE}24-clang++"
    if [[ ! -x "$CXX" ]]; then
        echo "error: compiler not found: $CXX" >&2
        exit 1
    fi
    mkdir -p "$BUILD/lib/$abi"
    if [[ "$BUILD_TYPE" == "release" ]]; then
        CXX_FLAGS=(-O3 -g0 -std=c++17 -Wall -Wextra -Wno-unused-parameter)
        LINK_FLAGS=(-static-libstdc++ -Wl,--no-undefined -Wl,-z,max-page-size=16384 -Wl,--strip-all)
    else
        CXX_FLAGS=(-O2 -g -std=c++17 -Wall -Wextra -Wno-unused-parameter)
        LINK_FLAGS=(-static-libstdc++ -Wl,--no-undefined -Wl,-z,max-page-size=16384)
    fi
    "$CXX" -shared -fPIC "${CXX_FLAGS[@]}" \
        -I "$NDI_SDK/include" \
        -o "$BUILD/lib/$abi/libndi_viewer_jni.so" \
        "$APP/cpp/ndi_jni.cpp" \
        -llog -landroid -ldl \
        "${LINK_FLAGS[@]}"
    cp "$NDI_SDK/lib/$abi/libndi.so" "$BUILD/lib/$abi/"
done

echo "Packaging APK..."
cp "$BUILD/unsigned.apk" "$BUILD/with-dex.apk"
zip -q -j "$BUILD/with-dex.apk" "$BUILD/dex/classes.dex"
( cd "$BUILD" && zip -q -r with-dex.apk lib )
"$ZIPALIGN" -f 4 "$BUILD/with-dex.apk" "$BUILD/aligned.apk"

# ---------------------------------------------------------------------------
# Signing
# ---------------------------------------------------------------------------
# Release builds are signed with a local release keystore. Supply production
# credentials with NDI_VIEWER_KEYSTORE, NDI_VIEWER_KEY_ALIAS,
# NDI_VIEWER_STORE_PASS and NDI_VIEWER_KEY_PASS. If no release key is supplied
# on the first release build, a local key is generated and its credentials are
# stored in android/.release-signing.properties (git-ignored, mode 0600).
if [[ "$BUILD_TYPE" == "release" ]]; then
    if [[ -n "${NDI_VIEWER_KEYSTORE:-}" ]]; then
        KEYSTORE="$NDI_VIEWER_KEYSTORE"
        KEY_ALIAS="${NDI_VIEWER_KEY_ALIAS:-ndiviewer}"
        STORE_PASS="${NDI_VIEWER_STORE_PASS:?set NDI_VIEWER_STORE_PASS with NDI_VIEWER_KEYSTORE}"
        KEY_PASS="${NDI_VIEWER_KEY_PASS:-$STORE_PASS}"
    else
        KEYSTORE="$ROOT/release.keystore"
        KEY_ALIAS="ndiviewer"
        SIGNING_FILE="$ROOT/.release-signing.properties"
        if [[ -f "$SIGNING_FILE" ]]; then
            # shellcheck disable=SC1090
            source "$SIGNING_FILE"
            KEYSTORE="$NDI_VIEWER_KEYSTORE"
            KEY_ALIAS="$NDI_VIEWER_KEY_ALIAS"
            STORE_PASS="$NDI_VIEWER_STORE_PASS"
            KEY_PASS="$NDI_VIEWER_KEY_PASS"
        elif [[ -f "$KEYSTORE" ]]; then
            echo "error: $KEYSTORE exists but $SIGNING_FILE was not found." >&2
            echo "Set NDI_VIEWER_STORE_PASS / NDI_VIEWER_KEY_PASS or remove the keystore." >&2
            exit 1
        else
            STORE_PASS="$(head -c 48 /dev/urandom | base64 | tr -dc 'A-Za-z0-9' | head -c 32)"
            KEY_PASS="$STORE_PASS"
            keytool -genkeypair \
                -keystore "$KEYSTORE" \
                -storetype PKCS12 \
                -storepass "$STORE_PASS" \
                -keypass "$KEY_PASS" \
                -alias "$KEY_ALIAS" \
                -dname "CN=NDI Viewer Release,O=NDI Viewer,C=GB" \
                -keyalg RSA -keysize 4096 -validity 10000 \
                >/dev/null 2>&1
            cat > "$SIGNING_FILE" <<EOF
NDI_VIEWER_KEYSTORE=$KEYSTORE
NDI_VIEWER_STORE_PASS=$STORE_PASS
NDI_VIEWER_KEY_ALIAS=$KEY_ALIAS
NDI_VIEWER_KEY_PASS=$KEY_PASS
EOF
            chmod 600 "$SIGNING_FILE" "$KEYSTORE"
        fi
    fi
else
    KEYSTORE="$ROOT/debug.keystore"
    KEY_ALIAS="androiddebugkey"
    STORE_PASS="android"
    KEY_PASS="android"
    if [[ ! -f "$KEYSTORE" ]]; then
        keytool -genkeypair \
            -keystore "$KEYSTORE" \
            -storetype PKCS12 \
            -storepass "$STORE_PASS" \
            -keypass "$KEY_PASS" \
            -alias "$KEY_ALIAS" \
            -dname "CN=Android Debug,O=Android,C=US" \
            -keyalg RSA -keysize 2048 -validity 10000 \
            >/dev/null 2>&1
    fi
fi

if [[ "$VARIANT" == "tv" ]]; then
    APK="$ROOT/build/ndi-viewer-androidtv-$BUILD_TYPE.apk"
else
    APK="$ROOT/build/ndi-viewer-android-$BUILD_TYPE.apk"
fi
"$APKSIGNER" sign \
    --ks "$KEYSTORE" \
    --ks-key-alias "$KEY_ALIAS" \
    --ks-pass "pass:$STORE_PASS" \
    --key-pass "pass:$KEY_PASS" \
    --out "$APK" \
    "$BUILD/aligned.apk"
"$APKSIGNER" verify "$APK" >/dev/null

echo
"$AAPT2" dump badging "$APK" | grep -E 'package:|application-label|native-code' || true
echo
echo "APK: $APK"
ls -lh "$APK" | awk '{ print "Size:", $5 }'
echo
echo "Install with:"
echo "  adb install -r $APK"
