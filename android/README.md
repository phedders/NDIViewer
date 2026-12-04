# ndi-viewer for Android

A small native Android client for NDI®. It discovers sources on the LAN, keeps a
persistent cache of sources it has seen, supports manual connections, shows a
live preview and exposes detailed stream/protocol information.

| Live sources | Cached sources |
|---|---|
| ![Android live sources](../docs/android-sources.png) | ![Android cached sources](../docs/android-cache.png) |

| Preview | Stream and protocol info |
|---|---|
| ![Android preview](../docs/android-viewer.png) | ![Android stream info](../docs/android-info.png) |

## Features

- **NDI discovery** using the official NDI SDK for Android:
  - live source list, local-source option, discovery groups and extra IPs;
  - automatic rescan while the source screen is visible.
- **Persistent source cache**:
  - every discovered source is remembered with a last-seen timestamp;
  - cached sources remain visible when they go offline;
  - manual `host:port` endpoints are remembered too;
  - long-press a row to remove it, or use *Settings → Clear cache*.
- **Quick selection**: tap a live or cached source to open it.
- **Graphical in-player menu**: open with the on-screen **Menu** button or the
  remote/keyboard MENU key; select sources, run an active network scan, or
  choose video bandwidth/resolution. The menu is D-pad/focus friendly.
- **Active scan**: probes local IPv4 networks for TCP 5960/5961 NDI devices and
  TCP 5959 discovery servers, then adds discovered addresses to unicast
  discovery.
- **Resolution menu**: native/highest, NDI low-bandwidth proxy, or local
  1080p/720p/540p/360p render caps.
- **Manual controls**:
  - *Manual* dialog for an NDI source name or direct `host:port` endpoint;
  - *Settings*: show-local toggle, groups, extra IPs, receiver format
    (RGBA/BGRA/UYVY/Fastest) and bandwidth (highest/lowest);
  - *Rescan* and *Clear cache*.
- **Video preview**:
  - receiver requests RGBA/RGBX and renders directly to an `ANativeWindow`
    (`SurfaceView`), with aspect-ratio fitting and no GPU dependency;
  - UYVY/UYVA and BGRA/BGRX fallbacks in the native renderer;
  - with the default RGBA setting the NDI runtime converts 10-bit/alpha sources.
- **Status overlay and Info button**:
  - the overlay shows resolution, frame rate, negotiated transport
    (TCP/UDP/RUDP/multicast) and decoded data rate;
  - the live, copyable info dialog shows NDI runtime/API/HX capability,
    transport details, source name/URL, video and audio format, connection
    count, frames, dropped frames, queue depth, decoded data rate, **total
    ingested data**, uptime and last metadata/tally message.
- **No third-party runtime dependencies**: pure Java UI, JNI bridge, and a
  manual aapt2/d8 build (no Gradle/AndroidX).

## Requirements

- Android SDK platform 35 and build-tools 35.0.0 (the build script can install
  missing packages through `sdkmanager`).
- Android NDK **29.0.14206865** (the script can install it).
- A JDK with `javac` and `keytool`. Set `NDI_VIEWER_JDK` or `JAVA_HOME`, or the
  script downloads Temurin JDK 21 into `android/.toolchain/`.
- The **NDI SDK for Android**. It is proprietary and not included in this
  repository. Fetch it with:

  ```sh
  ./fetch-ndi-sdk.sh
  ```

  Downloading and using the SDK is subject to Vizrt/NDI's licence agreement.
  Set `NDI_ANDROID_SDK` to use an SDK already installed elsewhere.
- A device or emulator with **x86_64** or **arm64-v8a** (default ABIs).

## Build

```sh
cd android
./build-apk.sh
```

The APK `versionName` is taken from the repository [`VERSION.txt`](../VERSION.txt).
From the repository root, `make android-apk` runs the same build.

Outputs:

```
android/build/ndi-viewer-android-release.apk      # phone/tablet release
android/build/ndi-viewer-androidtv-release.apk   # Android TV release
android/build/ndi-viewer-android-debug.apk       # phone/tablet debug
android/build/ndi-viewer-androidtv-debug.apk    # Android TV debug
```

Build the TV variant explicitly:

```sh
VARIANT=tv ./build-apk.sh
# or from the repository root: make android-tv-apk
```

Release builds are optimized and signed with `android/release.keystore` by default.
The first release build generates that key and stores credentials in
`android/.release-signing.properties`; both files are git-ignored. For a
production key, set `NDI_VIEWER_KEYSTORE`, `NDI_VIEWER_KEY_ALIAS`,
`NDI_VIEWER_STORE_PASS`, and `NDI_VIEWER_KEY_PASS`. Release APKs use a different
signature from debug builds, so uninstall a debug build before installing a
release build (or use the same signing key for both).

The TV APK uses a separate package (`com.example.ndiviewer.tv`), a leanback
launcher entry, landscape layout, and a TV banner. It is intended for a TV or
TV emulator; the phone APK remains the normal touch build.

Install:

```sh
adb install -r android/build/ndi-viewer-android-release.apk
adb install -r android/build/ndi-viewer-androidtv-release.apk   # TV device
```

Debug builds use `android/debug.keystore`; release builds use
`android/release.keystore` (both generated locally and git-ignored). Supply a
production release key before distributing.

Useful overrides:

| Variable | Default |
|---|---|
| `NDI_VIEWER_JDK` | `$JAVA_HOME`, then `android/.toolchain/jdk-21`, then download |
| `NDI_VIEWER_ANDROID_SDK` | `$ANDROID_HOME` / `$HOME/Android/Sdk` |
| `NDI_VIEWER_NDK` | `$SDK/ndk/29.0.14206865` |
| `NDI_ANDROID_SDK` | `android/ndi-sdk` |
| `ABIS` | `arm64-v8a x86_64` |
| `API_LEVEL` | `35` |
| `BUILD_TOOLS_VERSION` | `35.0.0` |

To build only one ABI:

```sh
ABIS=x86_64 ./build-apk.sh
```

## Installing the NDI runtime

The preview and discovery need the NDI runtime. The build bundles
`libndi.so` from the NDI Android SDK in the APK (per selected ABI). The NDI
runtime is **proprietary software**; redistribution requires an appropriate NDI
licence. This repository only includes the build scripts and JNI source, not
the SDK itself.

## Testing on an emulator

The repository contains a small test-pattern sender used to validate discovery,
preview and the info dialog without a real NDI camera.

```sh
# Build the x86_64 test sender
cd android
./test/build-sender.sh

# Start/create an x86_64 emulator and install the app
adb install -r build/ndi-viewer-android-debug.apk

# Push the sender and the NDI runtime, then run it
adb push build/ndi_test_sender_x86_64 /data/local/tmp/ndi_test_sender
adb push ndi-sdk/lib/x86_64/libndi.so /data/local/tmp/libndi.so
adb shell chmod 755 /data/local/tmp/ndi_test_sender
adb shell "cd /data/local/tmp && (LD_LIBRARY_PATH=. nohup ./ndi_test_sender --seconds 600 > sender.log 2>&1 &)"

# For a real time source, a desktop sender also works:
#   cargo run --release --example send_pattern -- --name "NDI Viewer Test"
```

The app discovers the sender as `LOCALHOST (Android NDI Test)` on the same
device. If discovery is filtered, open *Manual*, enter the endpoint shown by
the source list (for example `10.0.2.16:5961`) and connect.

## Transport support

The app uses the standard NDI receiver and inherits the runtime's transport
negotiation. It does not pin TCP or UDP. NDI 6 defaults to RUDP and can
negotiate multi-TCP, unicast UDP, multicast or fall back to base TCP. The app
holds a `WifiManager.MulticastLock` while discovering and while viewing so that
mDNS and multicast media work over Wi-Fi.

Multicast reception also requires the sender/source to enable multicast
sending; the receiver option is enabled by default in NDI. On Linux the modes
can be forced in `~/.ndi/ndi-config.v1.json` (or `NDI_CONFIG_DIR`); see
[`../docs/ndi-transports.md`](../docs/ndi-transports.md) for the verified
matrix and configuration examples.

The status overlay shows the negotiated transport and decoded data rate; the
*Stream info* dialog also shows total ingested data. The app obtains the
transport by enabling NDI runtime logging in a private config directory and
tailing the runtime's per-process log, because the public NDI SDK does not
expose it directly.

## How the app works

```
android/
  app/src/main/
    AndroidManifest.xml
    java/com/example/ndiviewer/
      MainActivity.java        discovery, cache UI, manual/settings dialogs
      ViewerActivity.java      SurfaceView preview and stream info dialog
      SourceStore.java         SharedPreferences source cache
      SourceAdapter.java       live/cached source rows
      NdiDiscovery.java        JNI discovery wrapper
      NdiPlayer.java           JNI receiver/render wrapper
      AspectRatioSurfaceView.java
      Ui.java                  programmatic UI helpers
    cpp/ndi_jni.cpp            NDI runtime, finder, receiver thread, renderer
  test/ndi_test_sender.cpp     Android test-pattern sender
  test/build-sender.sh
  build-apk.sh                 aapt2 + javac + d8 + apk packaging
  fetch-ndi-sdk.sh             official NDI SDK download/unpack
```

The discovery wrapper keeps a `NDIlib_find_instance_t` alive and poll results are
passed to `SourceStore`, which merges them with the persisted cache. The player
wrapper creates an `NDIlib_recv_instance_t`, starts a native receiver thread on
`Surface` creation, copies RGBA frames into the `ANativeWindow`, frees every NDI
frame, and exposes a JSON status snapshot for the HUD and info dialog.

## Limitations

- **Audio playback is not implemented** in this simple Android build. Audio
  format and stream statistics are shown in the info dialog, but no sound is
  played. (The desktop viewer implements NDI audio.)
- Only the public NDI receive/find API is used; no PTZ, recording, routing or
  compressed/Advanced-SDK access.
- The preview requests RGBA by default. If you choose *Fastest* and a source
  returns a format the renderer does not handle (P216/YV12/etc.), the info
  dialog reports it; select RGBA in Settings.
- The APK is debug-signed and bundles the NDI runtime for local testing. Build a
  release-signed APK and review NDI's redistribution terms before publishing.
