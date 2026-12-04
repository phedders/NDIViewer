# ndi-viewer

A native, low-latency **NDI® viewer for Wayland and X11**, written in Rust.

It loads the installed NDI runtime at run time, so the same binary works with
NDI 5 and NDI 6 and can display **full NDI, NDI|HX2 and NDI|HX3** sources,
including alpha and 10-bit formats. No NDI SDK is required to build it.

![ndi-viewer source menu with more than nine discovered sources](docs/screenshot.png)

## Features

- **Wayland and X11** through `winit`; software presentation through
  `softbuffer` (no GPU or Vulkan requirement).
- **NDI 5 / NDI 6 runtimes** are loaded dynamically (`libndi.so.6`,
  `libndi.so.5`, or an explicit `--ndi-lib` path).
- **Full NDI, NDI|HX2 and NDI|HX3** decoding. HX decoding is performed inside
  the NDI runtime, not reimplemented here: install the **NDI 6** runtime for
  HX3 (and native HX2). `ndi-viewer --info` reports what your runtime supports.
- **Transport-agnostic receive path**: NDI negotiates TCP (multi-TCP/base TCP),
  UDP unicast, RUDP and multicast; the viewer adds no transport restriction.
  See [`docs/ndi-transports.md`](docs/ndi-transports.md) for the verification
  matrix and runtime configuration.
- **All uncompressed NDI video pixel formats**:
  `UYVY`, `UYVA`, `P216`, `PA16`, `YV12`, `I420`, `NV12`, `BGRA`, `BGRX`,
  `RGBA`, `RGBX` — with alpha compositing and 16-bit YUV support.
- **Colour handling**: BT.709 / BT.601 auto-selection, limited/full range,
  optional overrides.
- **Aspect-correct scaling** with bilinear (default) or nearest filtering and
  black letterbox/pillarbox bars.
- **Source discovery**, automatic reconnect, and switching between sources.
- **NDI audio**: planar float audio, mixed to the output device, linearly
  resampled to the device rate, with a short jitter buffer, mute and volume
  controls.
- **Android client** in [`android/`](android/): discovery, persistent source
  cache, manual `host:port` connections, preview and a stream/protocol info
  dialog.
- **Resolution menu** on `R`: choose native/highest bandwidth, NDI low
  bandwidth (proxy), or local display caps at 1920×1080, 1280×720, 960×540 or
  640×360. Display caps reduce render size locally; only the low-bandwidth
  mode reduces network bitrate.
- **Automatic low-bandwidth fallback**: after a source connection loss or a
  five-second video stall, the viewer reconnects to that source with NDI's
  lowest-bandwidth mode (proxy resolution, typically 640×360), retries there,
  and shows `LIVE LOW BW` in the HUD. Selecting a source again restores the
  configured bandwidth. This keeps a stream running on marginal Wi-Fi links.
- **Active LAN scan** on `S` (or `--scan`): probes local IPv4 subnets for
  unicast NDI devices on TCP 5960/5961 and Discovery Servers on TCP 5959,
  then adds discovered NDI hosts to the finder.
- **Source menu** on `M`: lists every discovered source, including more than
  nine, with name, endpoint/URL and live stream details. Navigate with
  Up/Down/Home/End and Enter, or hover/click and scroll with the mouse.
- **HUD** (hidden by default; toggle with `H` or `?`) with source, format,
  frame rate, negotiated transport
  (TCP/UDP/RUDP/multicast), decoded data rate, total ingested data,
  queue/drop stats and audio status; fullscreen; auto-hiding cursor. The
  transport type is read from the NDI runtime log; data rate and totals are
  decoded payload bytes (the public NDI API does not expose wire bytes).
- **Headless tools** in `examples/`: a colour-bar/tone sender and a receive
  probe that can save a PPM frame and measure throughput.

## Rebuilding artifacts

Every rebuild that produces distributable artifacts increments the minor
version and resets the patch (`0.1.0 -> 0.2.0`, `0.2.3 -> 0.3.0`). Use:

```sh
make rebuild
```

This bumps `VERSION.txt` once, synchronises Cargo/Debian/RPM metadata, and
rebuilds the Debian package, RPM/SRPM, and Android release APKs. The Android
`versionCode` is derived from the semantic version (`0.2.0` -> `200`).

## Requirements

### Build

- Rust 1.85 or newer.
- ALSA development files (for `cpal`), e.g. on Debian/Ubuntu:

  ```sh
  sudo apt install build-essential pkg-config \
      libasound2-dev libwayland-dev libxkbcommon-dev \
      libx11-dev libxcb1-dev libxkbcommon-x11-dev
  ```

### Runtime

- The **NDI 6 runtime** is recommended (it provides native HX2/HX3 decoding).
  The NDI 5 runtime also works for full NDI and, depending on the install,
  HX2.
- An audio output device is optional; use `--no-audio` on headless or
  audio-less machines.

The viewer looks for the runtime in this order:

1. `--ndi-lib PATH`
2. `$NDI_VIEWER_LIB`
3. `$NDI_RUNTIME_DIR_V6`, `$NDI_RUNTIME_DIR_V5`, `$NDI_RUNTIME_DIR`
4. Standard locations such as `/usr/local/lib`, `/usr/lib`,
   `/usr/lib/x86_64-linux-gnu`, `~/.local/lib`
5. Bare sonames (`libndi.so.6`, `libndi.so.5`, `libndi.so`) via the dynamic
   linker

## Build and install

```sh
cargo build --release
sudo install -Dm755 target/release/ndi-viewer /usr/local/bin/ndi-viewer
```

`make install` also installs the desktop entry and icon under `/usr/local`.

## Packaging

The project version is stored in [`VERSION.txt`](VERSION.txt). Packaging
metadata can be checked and synchronised with:

```sh
make check-version
make sync-version
```

Build packages:

```sh
make deb     # binary Debian package
make srpm    # source RPM
make rpm     # binary RPM from the SRPM
```

The `.deb` is written next to the project directory; RPM artifacts are written
under `build/rpmbuild/`. See [`packaging/README.md`](packaging/README.md) for
build requirements, output paths and the NDI runtime note.

The packages install the viewer, a desktop entry, an icon and a man page; the
proprietary NDI runtime is not bundled.


## Usage

```sh
# Show the NDI runtime, API level and HX capability
ndi-viewer --info

# List discoverable sources and exit
ndi-viewer --list

# Open the viewer and auto-connect to the first discovered source
ndi-viewer

# Connect by exact name or case-insensitive substring
ndi-viewer --source "Camera 1"

# Prefer the highest-quality format (may be P216/PA16) and fullscreen
ndi-viewer --source "Camera 1" --color-format best --fullscreen

# Explicit runtime and no audio
ndi-viewer --ndi-lib /usr/local/lib/libndi.so.6 --no-audio
```

### Key bindings

| Key | Action |
| --- | --- |
| `1` … `9` | Connect directly to source N |
| `M` | Open/close the source menu |
| `R` | Open/close the resolution menu |
| `↑` / `↓` | Move the menu selection |
| `Home` / `End` | First / last item in the menu |
| `Enter` / `Space` | Open a source / apply a resolution |
| Mouse hover / click | Highlight / open a source-menu row |
| Mouse wheel | Move through the menu |
| `Enter` (scan prompt) | Start the active scan |
| `Esc` (scan prompt/running) | Cancel or close the scan |
| `S` (scan results) | Scan again |
| `Tab` / `N` / `→` | Next source |
| `Shift+Tab` / `P` / `←` | Previous source |
| `F` / `F11` | Toggle fullscreen |
| `S` | Open the active LAN scan prompt |
| `U` | Mute / unmute audio |
| `+` / `-` | Volume up / down by 1.5 dB |
| `C` | Toggle bilinear / nearest scaling |
| `H` / `?` | Show / hide the HUD (hidden by default) |
| `I` | Log current stream information |
| `Esc` | Close the scan/source menu, leave fullscreen, or quit |
| `Q` | Quit |

### Useful options

```
--source NAME             exact name or case-insensitive substring
--color-format FORMAT     fastest | best | uyvy | bgra | rgba
--bandwidth MODE          highest | lowest | audio-only | metadata-only
                           (a source loss automatically falls back to lowest)
--scale FILTER            bilinear | nearest
--full-range              treat YUV as full range (default: limited)
--bt709 / --bt601         force the colour matrix (default: auto by height)
--discovery-server HOSTS  NDI Discovery Server address(es), e.g. 127.0.0.1:5959
--scan                    actively scan local IPv4 networks and exit
--scan-timeout-ms MS      TCP connect timeout for --scan (default 150)
--groups GROUPS           NDI discovery groups
--extra-ips IPS           extra hosts to query for sources
--no-local                hide sources running on this machine
--no-tally                do not send program tally to the source
--hud                     start with the HUD visible (hidden by default)
--no-audio                disable audio output
--audio-device NAME       output device name substring
--gain DB                 initial gain (-60 … +24 dB)
--window-size WxH         initial window size (default 1280x720)
--fullscreen              start fullscreen
--ndi-lib PATH            explicit path to libndi.so
-v / -vv                  more logging
```

### Backend selection (Wayland vs X11)

`winit` uses Wayland when `WAYLAND_DISPLAY` is set and falls back to X11
otherwise. To force the X11 backend:

```sh
env -u WAYLAND_DISPLAY DISPLAY=:0 ndi-viewer
```

### Notes

- NDI does not signal colour primaries/EOTF in the video frame, so the viewer
  treats streams as SDR and picks BT.709 for HD (height ≥ 720) or BT.601 for SD.
  Use `--bt709`, `--bt601` and `--full-range` to override this.
- `--color-format best` may give 10-bit semi-planar (P216/PA16) or alpha
  (UYVA/PA16) output; `fastest` lets the runtime choose UYVY or BGRA.

## How HX2 / HX3 support works

NDI|HX2 and NDI|HX3 are compressed transport variants. The NDI runtime performs
the decoding and hands applications ordinary uncompressed frames; this viewer
therefore does not need an HX decoder of its own.

| Runtime | Full NDI | NDI|HX2 | NDI|HX3 |
| --- | --- | --- | --- |
| NDI 5.x | yes | usually (depends on install) | no |
| NDI 6.0 – 6.2 | yes | yes | yes |
| NDI 6.3+ | yes | yes | yes |

Because the runtime also handles protocol compatibility, sources produced by
older NDI versions (NDI 3/4/5 senders) can be viewed as long as the installed
runtime supports them. The viewer itself requires an NDI **5 or newer** runtime
for the `recv_create_v3` / `recv_capture_v3` API.

`--color-format fastest` lets the runtime return UYVY or BGRA as appropriate;
`best` may return P216/PA16 for 10-bit or alpha sources. All of those are
handled natively.

## Resolution menu

Press `R` to choose the video mode:

- **Source / native** uses the configured highest bandwidth and restores it
  after an automatic low-bandwidth fallback.
- **NDI low bandwidth (proxy)** asks the source for NDI's lowest bandwidth;
  this is typically 640×360 and is the only option that reduces network use.
- **Display 1920×1080 / 1280×720 / 960×540 / 640×360** cap the local render
  size. The stream is still received at its native resolution, so these do not
  reduce network traffic. They reduce the size of the image before it is
  scaled to the window.

## Active LAN scan

Press `S` to open a confirmation prompt, then `Enter` to scan every local
IPv4 interface. The scan probes TCP **5960/5961** for unicast NDI devices and
TCP **5959** for NDI Discovery Servers. It scans at most 2,048 hosts; for a
network larger than a /24 it scans the local /24 of each interface.

```sh
ndi-viewer --scan
ndi-viewer --scan --scan-timeout-ms 100
```

The UI adds discovered NDI hosts to the finder's unicast discovery list and
restarts discovery. A discovered Discovery Server cannot be applied to an
already-initialized NDI runtime, so the result panel tells you the server
address; relaunch with `--discovery-server IP:5959` to use it.

Hosts protected by a firewall may not respond. Multicast addresses are ignored
because they are not unicast device addresses.

## Discovery Server

NDI Discovery Server is a registry, not an automatic replacement for mDNS.
Running the server is not enough: the viewer must also be pointed at it.

Use the command-line option (host defaults to port 5959):

```sh
ndi-viewer --discovery-server 127.0.0.1:5959
ndi-viewer --list --discovery-server 127.0.0.1:5959
```

Or add it to `~/.ndi/ndi-config.v1.json`:

```json
{
  "ndi": {
    "networks": {
      "discovery": "127.0.0.1:5959"
    }
  }
}
```

`0.0.0.0` is the server *bind* address; a client on the same machine should
connect to `127.0.0.1:5959` (or the server's real LAN address). Comma-separated
server lists are supported for redundancy.

The Discovery Server version must be compatible with the NDI runtime used by
the viewer. In testing, a **6.2.1** server accepted a camera, but an **NDI
6.3.2** client would not attach to it; running the **6.3.2** server from the same
NDI SDK version worked. Check the banner printed at server startup:

```
NDI Discovery Service v6.3.2.0
```

Discovery only locates the source. If the camera is sending NDI multicast to
`224.1.2.3`, the viewer still needs multicast routing/IGMP or a multicast-
capable path to that group; otherwise select TCP/UDP on the camera or move the
viewer onto the same VLAN.

If the server lists a camera but the viewer does not, check the camera's **NDI
Group Name**. Finders default to the `Public` group. Either set the camera's
NDI Group Name to `Public`, or pass the actual group:

```sh
ndi-viewer --list --discovery-server 127.0.0.1:5959 --groups "Your Group"
```

## Android app

An Android client lives in [`android/`](android/). It discovers NDI sources,
keeps a persistent cache of sources it has seen, supports manual
name/`host:port` connections and settings, shows a live preview and provides a
**Stream info** button with runtime, protocol, video/audio format and live
statistics.

| Live sources | Stream info |
|---|---|
| ![Android source list](docs/android-sources.png) | ![Android stream info](docs/android-info.png) |

Build:

```sh
cd android
./fetch-ndi-sdk.sh   # official NDI SDK for Android (subject to NDI's licence)
./build-apk.sh                    # phone/tablet debug APK
VARIANT=tv ./build-apk.sh         # Android TV debug APK
BUILD_TYPE=release ./build-apk.sh                    # phone release
BUILD_TYPE=release VARIANT=tv ./build-apk.sh         # TV release
adb install -r build/ndi-viewer-android-release.apk
adb install -r build/ndi-viewer-androidtv-release.apk  # on a TV device
# or: make android-releases
```

The Android build bundles the proprietary NDI runtime for local
development/testing; do not redistribute the APK without an NDI licence. The
Android preview is video-only — audio format is reported in the info dialog but
audio playback is not implemented in this simple client. It uses the same NDI
transport negotiation as the desktop client and holds a Wi-Fi multicast lock.
See [`android/README.md`](android/README.md) for emulator/test-sender
instructions and [`docs/ndi-transports.md`](docs/ndi-transports.md) for
transport verification.

## Architecture


```
src/
  main.rs            CLI entry point
  cli.rs             argument parsing, --info / --list
  app.rs             winit ApplicationHandler, HUD, input, source switching
  ndi/
    bindings.rs      generated NDI 6.3 ABI declarations
    loader.rs        dlopen + API table selection (v6.3 / v6 / v5)
    find.rs          source discovery
    recv.rs          receiver thread, frame copying, stats
  video.rs           frame storage, YUV/RGB conversion, colour matrices
  render.rs          aspect fitting and bilinear/nearest scaling
  audio.rs           CPAL output, mixing, resampling, jitter buffer
  hud.rs             tiny 5x7 bitmap-font HUD and source-menu drawing primitives
android/             Android client (Java + JNI, manual aapt2 build)
examples/
  send_pattern.rs    NDI colour-bar + tone sender
  probe.rs           headless receive/conversion probe
```

Video frames are copied out of NDI's buffers immediately and the UI always
renders the newest frame, so a slow redraw can never build up latency. Audio is
kept in a short (max 500 ms) ring buffer and resampled on the producer thread.

### Regenerating the bindings

`src/ndi/bindings.rs` was generated with `bindgen` from the public NDI 6.3 SDK
headers. The dynamic-loader unions were flattened to their non-deprecated
member before generation. The generated file is committed so that building the
viewer does not require clang or the NDI SDK. See the comments at the top of
`src/ndi/bindings.rs`.

## Testing

```sh
cargo test

# Terminal 1: send full NDI colour bars + stereo tone
cargo run --release --example send_pattern -- --name "NDI Viewer Test"

# Terminal 2: receive one frame headlessly and measure throughput
cargo run --release --example probe -- \
    --source "NDI Viewer Test" --save /tmp/frame.ppm --measure 5

# CPU conversion/scaling microbenchmark
cargo run --release --example bench
```

The probe resolves partial source names through NDI discovery, prints the
format and mean RGB, and can save a binary PPM.

## Limitations

- Only the public NDI SDK receive API is used; compressed/Advanced-SDK access,
  recording, PTZ control and NDI routing are not implemented.
- Audio resampling is linear (adequate for viewing; not a broadcast-grade
  sample-rate converter).
- The viewer needs the NDI 5+ runtime; NDI 4 runtimes are not supported
  directly, but streams from old senders are handled by an NDI 5/6 runtime.
- Software rendering is used by design, so very large windows on slow CPUs may
  not reach 60 fps. Use `--scale nearest` or a smaller window if needed.

## Licence and trademarks

The viewer's source code is MIT licensed (see `LICENSE`).

NDI® is a registered trademark of Vizrt NDI AB. The NDI runtime is proprietary
software distributed by Vizrt/NDI under its own licence. `src/ndi/bindings.rs`
contains declarations derived from the publicly distributed NDI SDK header
files; use of the NDI SDK and runtime is subject to NDI's licence terms.
