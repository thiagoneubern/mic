# WO Mic protocol (Wi-Fi) — reverse engineered

Source: capture `captures/womic_wifi_01.pcapng` (2026-11-29), official PC client ↔ WO Mic app on an
iPhone 16. Audio confirmed by decoding the packets as Opus (speech from 0.5 s to 12 s, silence after).

## Overview

| Channel | Transport | Direction | Port |
|---|---|---|---|
| Control | TCP | PC connects to the phone | 8125 (configurable in the app: "control port") |
| Audio | UDP | Phone sends to the PC | port chosen by the PC in the handshake (60000 in the capture) |

## Control (TCP)

Every message, in both directions: `[type: u8][length: u32 big-endian][payload: length bytes]`.
The phone replies with the same `type` as the request.

| # | PC → phone | Phone → PC | Notes |
|---|---|---|---|
| 1 | `65` len 6: `04 06 04 00 00 00` | `65` len 2: `00 04` | Hello. `04 06 04` looks like the client version (4.6.4?) |
| 2 | `66` len 6: `02 02 00 00 EA 60` | `66` len 1: `00` | Media setup. Bytes 2..6 = the PC's UDP port (u32 BE, 0xEA60 = 60000). `02 02` unknown |
| 3 | `67` len 0 | `67` len 1: `00` | Starts sending audio (first UDP packet arrives ~250 ms later) |
| — | `69` len 0, every 500 ms | (no reply) | Keepalive |
| — | TCP FIN | TCP FIN | Disconnect |

`00` in the replies = success (assumption).

## Audio (UDP)

One datagram every 20 ms. 11-byte header:

| Offset | Size | Value | Meaning |
|---|---|---|---|
| 0 | 1 | `04` | type |
| 1 | 1 | `00` | (possibly the high byte of the length) |
| 2 | 2 | u16 BE | length of the rest of the datagram (total − 4) |
| 4 | 2 | u16 BE | sequence number, starts at 0 |
| 6 | 4 | u32 BE | timestamp in ms (phone clock) |
| 10 | 1 | `05` | unknown (constant) |
| 11 | rest | — | Opus packet |

Opus: TOC `0xF8` in every packet = CELT fullband, 20 ms frame, mono, 1 frame per packet.
48 kHz, ~128 bytes per packet (~51 kbit/s, VBR). No encryption.

## Tool

`tools/pcap2opus` converts the UDP payloads (exported with TShark) into a playable `.opus` file.

```
tshark -r capture.pcapng -Y udp -T fields -e data.data > packets.txt
pcap2opus packets.txt output.opus
```

## Network discovery

The app **does not announce itself** on the network: with the app on Start and no client
connected, the iPhone sent no packets at all in 90 s (no mDNS/Bonjour, broadcast or multicast).
Capture `captures/discovery_02.pcapng`, 2026-11-29.

That is why `mic` searches actively (`src/discover.rs`): it connects to the control port of every
address in the PC's /24 networks and only accepts hosts that answer the hello (`65`) with a `65`
message. Port 8125 is also StatsD's default port, so checking the reply is necessary.

## Open questions

- Meaning of `02 02` (message 66), `00 04` (reply to 65) and the `05` byte in UDP.
- Whether there is a "stop" message (`68`?) before the FIN.
- Behavior with the phone's screen locked.
