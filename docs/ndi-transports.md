# NDI transports: TCP, UDP, RUDP and multicast

NDI chooses the transport per connection from the modes both endpoints allow.
An application does not hard-code TCP or UDP: the NDI runtime negotiates the
transport, and falls back to the base TCP connection when a preferred mode is
not available.

Both ndi-viewer clients are transport-agnostic:

- desktop: `NDIlib_recv_create_v3` with only colour format, bandwidth, fields
  and receiver name; no transport pinning. The HUD shows the negotiated
  transport by enabling NDI logging in a private config copy and tailing the
  runtime log;
- Android: the same `recv_create_v3` path through JNI, plus a
  `WifiManager.MulticastLock` so Wi-Fi multicast reception works. Its status
  overlay and info dialog use the same log-tail method to show the negotiated
  transport;
- discovery uses the NDI finder (mDNS multicast), with optional unicast
  discovery through `--extra-ips`, an NDI Discovery Server, or the desktop
  active LAN scan (`--scan` / `S`); the Android client has the *Extra IP
  addresses* setting.

## Verification matrix

Tested with the NDI 6.3.2 Linux runtime, a 1280x720p30 UYVY sender, and the
same `ndi-viewer` receiver module used by the desktop app.

| Mode | Configuration | NDI runtime report | Result |
| --- | --- | --- | --- |
| TCP | `tcp.recv.enable = true`, all others false | `receiving via multi-TCP` | 30 fps, stable |
| UDP unicast | `unicast.recv.enable = true`, all others false | `receiving via UDP unicast` | 30 fps, stable |
| RUDP | `rudp.recv.enable = true`, all others false | `receiving via QUIC` | 30 fps, stable |
| Multicast | `multicast.send.enable = true` on sender, `multicast.recv.enable = true` on receiver; TCP/UDP/RUDP disabled | `receiving via UDP multicast`; groups `239.255.186.124` (video) and `239.255.255.102` (audio) | 30 fps, stable |

Notes:

- NDI 6 implements its reliable-UDP mode with a QUIC-based transport; the NDI
  log calls it `QUIC`. NDI 5 calls the same negotiated mode RUDP.
- The multicast test used a sender and receiver on the same Docker bridge
  (`172.18.0.0/16`). Same-host sender/receiver normally optimize the connection
  over loopback and therefore select the base TCP path; multicast negotiation
  requires a real network path (or containers/VMs on a shared L2 segment).
- A sender must explicitly allow multicast sending. Receiver-side multicast is
  enabled by default in NDI; this is why the apps need no transport switch to
  receive a multicast stream.
- If both ends do not support a selected mode, NDI falls back to base TCP.
- HUD data rate and total are decoded video/audio payload bytes, not wire
  bytes; the public NDI SDK does not expose network byte counters.

## Forcing a transport on Linux

NDI reads `$HOME/.ndi/ndi-config.v1.json` (or the directory named by
`NDI_CONFIG_DIR`). These settings are machine/process-level, not ndi-viewer
options. For example:

```json
{
  "ndi": {
    "rudp": {
      "send": { "enable": true },
      "recv": { "enable": true }
    },
    "tcp": {
      "send": { "enable": false },
      "recv": { "enable": false }
    },
    "unicast": {
      "send": { "enable": false },
      "recv": { "enable": false }
    },
    "multicast": {
      "send": { "enable": false },
      "recv": { "enable": false }
    }
  }
}
```

Swap the enabled block for TCP (multi-TCP), UDP unicast, or multicast. For
multicast, the sender needs:

```json
"multicast": {
  "send": {
    "enable": true,
    "ttl": 1,
    "netprefix": "239.255.0.0",
    "netmask": "255.255.0.0"
  },
  "recv": { "enable": true }
}
```

`NDI_CONFIG_DIR=/path/to/config-dir` lets a test select a config without
changing the user's global NDI settings.

On Windows the equivalent settings are under the NDI registry keys; NDI Access
Manager exposes the same modes.

## Android specifics

The Android app uses the same NDI SDK/runtime and inherits its transport
negotiation. It does not pin a transport. The app:

- holds `WifiManager.MulticastLock` while discovering and while viewing, so
  mDNS discovery and multicast media are not filtered on Wi-Fi;
- enables NDI's default receive modes (RUDP, UDP unicast, multi-TCP fallback
  and multicast reception are enabled by the runtime);
- exposes unicast discovery targets through *Settings → Extra IP addresses*.

Multicast delivery still requires the source/sender to enable multicast
sending and a network that forwards the chosen multicast group to the device.
The *Stream info* dialog reports the transport as runtime-negotiated rather
than claiming a specific mode, because the public NDI SDK does not expose the
active transport of a receiver connection.
