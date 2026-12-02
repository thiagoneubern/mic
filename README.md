# mic

**English** | [Português](README.pt-BR.md)

A Windows PC client for the **WO Mic** phone app, written in Rust. It replaces the official client:
it receives the phone's audio over the network and feeds it into a virtual microphone that any
program (Discord, OBS, Meet…) can use. Tested with iPhone; Android has not been tested yet.

Independent personal project, not affiliated with WO Mic. The protocol was reverse engineered and
is documented in [docs/womic-protocol.md](docs/womic-protocol.md).

## Download and install

1. Download `mic-setup-<version>.exe` from the
   [Releases](https://github.com/thiagoneubern/mic/releases) page and run it.
2. The installer bundles [VB-CABLE](https://vb-cable.com) (VB-Audio's virtual microphone). If it is
   not on the PC yet, its window opens: click **Install Driver** and restart at the end.
3. The installer has no paid code-signing certificate, so Windows may show "Windows protected your
   PC". Click **More info → Run anyway**.

## How it works

```
Phone (WO Mic app) ──TCP 8125: control──► mic ──► "CABLE Input" ──► "CABLE Output" ◄── Discord, OBS...
                   ──UDP: Opus audio─────►
```

- Control over TCP (handshake and keepalive) and 48 kHz mono Opus audio over UDP, one packet every 20 ms.
- Decoding with libopus (`opus` crate), output through WASAPI (`cpal` crate).
- 60 ms jitter buffer, packet loss concealment, latency limit and automatic reconnection.

## Requirements

- Windows 10/11
- [VB-CABLE](https://vb-audio.com/Cable/) installed (provides the virtual microphone)
- To build: Rust (rustup), Visual Studio Build Tools and [CMake](https://cmake.org/) on the PATH
  (needed to build libopus)

## Build

```powershell
cargo build --release
```

Produces `target\release\micapp.exe` (windowed app) and `target\release\mic.exe` (command line).

## Build the installer

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

Produces `dist\mic-setup-<version>.exe` (and its `.sha256`). Requires
[Inno Setup 7](https://jrsoftware.org/inno-setup) (`winget install --id JRSoftware.InnoSetup.7 -e`),
`cargo-about` (`cargo install cargo-about --locked --features cli`) and the official VB-CABLE
package in `vendor\` (if missing, the script downloads it from the official site and checks its
SHA-256). The version comes from `Cargo.toml`.

## Publish a release

GitHub Actions ([release.yml](.github/workflows/release.yml)) builds the installer automatically:

1. Change `version` in `Cargo.toml` (e.g. `0.5.0`) and commit.
2. Create and push the tag: `git tag v0.5.0` and `git push origin main v0.5.0`.
3. After ~15 minutes a **draft** appears under Releases with the installer attached. Review the
   notes and click **Publish release**.

To only test the build, use **Actions → Release → Run workflow**: the installer becomes available
as an artifact, without creating a release.

## Install from source (development)

```powershell
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

Builds and copies the programs to `%LOCALAPPDATA%\Programs\mic`, with a Start menu shortcut, without
administrator rights. To remove, use `scripts\uninstall.ps1`. Do not use it together with the
official installer.

## Usage

1. On the phone, open WO Mic, choose Wi-Fi and tap **Start**.
2. Open **mic - Phone microphone** from the Start menu (type "mic"), click **Search** (or type the IP
   shown on the phone) and then **Connect**.
3. In the program that will use the microphone, choose **CABLE Output (VB-Audio Virtual Cable)**.

The app follows the Windows language (English or Portuguese); it can be changed in **Advanced**.

In **Advanced**, **Start with Windows** opens mic in the tray when you sign in and connects to the
last phone automatically.

**Enhance voice** (Microphone card) cuts lows below 80 Hz, reduces background noise with
[RNNoise](https://gitlab.xiph.org/xiph/rnnoise) (via `nnnoiseless`), levels the voice at -20 LUFS
(measured with the K-weighting of [ITU-R BS.1770](https://www.itu.int/rec/R-REC-BS.1770)) and holds
peaks at -1 dBFS with a limiter. It adds about 12 ms of latency. **Noise reduction** has three
levels: Light (up to 10 dB), Medium (up to 18 dB) and Strong (no limit, the default); the lower
levels sound more natural in very noisy places.

**Updates:** once a day mic checks this repository's releases. When there is a new version, the
main screen shows a notice with **Update now**: mic downloads the installer, checks the published
SHA-256, opens the installer (Windows asks for administrator permission) and reopens on the new
version, keeping your settings. Checking can be turned off in **Advanced**, and **About** shows the
installed version.

Latency stays stable even in long sessions: mic adjusts the playback speed by up to 0.5%
(inaudible) to compensate for the difference between the phone's clock and the PC's.

The audio devices are only open while the phone is connected, so the PC can sleep while mic waits
in the tray. If the virtual microphone stops working (VB-CABLE disabled or removed), mic shows a
notice and reconnects by itself when it comes back.

Only one copy of the program runs at a time: opening it again just shows the existing window.

Closing the window with X does not quit the program: it stays in the tray (next to the clock).
Click the icon to reopen the window; right-click and choose **Quit** to exit. The icon color shows
the status: gray = disconnected, yellow = connecting, green = connected, red = error.

Settings (IP, volume, ports, output) are stored in `%APPDATA%\mic\mic.toml`. **Advanced** edits the
ports, the audio output and the maximum latency.

### `mic.exe` commands

| Command | What it does |
|---|---|
| `mic` | Connects using `mic.toml` |
| `mic connect [ip] [--port N] [--udp N] [--out NAME] [--max-buffer MS] [--gain DB] [--enhance on\|off] [--noise light\|medium\|strong]` | Connects, overriding values from `mic.toml` |
| `mic find` | Searches the network for the phone running WO Mic |
| `mic check-update [--download]` | Checks the latest version on GitHub (and downloads and verifies the installer, without installing) |
| `mic list` | Lists the output devices |
| `mic tone [s] [--speed F] [--max-buffer MS] [--out NAME]` | Plays 440 Hz; `--speed` simulates the phone's clock drift and shows the buffer |
| `mic probe [s] [input]` | Measures the level of an input (default: CABLE Output) |
| `mic replay <packets.txt> [output] [--enhance [--noise LEVEL]]` | Plays a WO Mic capture exported with TShark (optionally with Enhance voice) |

## Layout

| Path | Contents |
|---|---|
| `src/net.rs` | Control protocol, UDP reception, losses, latency, reconnection |
| `src/protocol.rs` | Audio packet format |
| `src/audio.rs` | Audio output and jitter buffer |
| `src/config.rs` | `mic.toml` |
| `src/discover.rs` | Searches the network for the phone |
| `src/dsp.rs` | Enhance voice: high-pass filter, noise reduction, leveler and limiter |
| `src/autostart.rs` | Start with Windows |
| `src/update.rs` | Checking, downloading and installing updates |
| `src/main.rs` | `mic.exe` |
| `src/bin/micapp.rs` | `micapp.exe` (window and tray) |
| `ui/app.slint` | User interface (Slint, Fluent style) |
| `ui/translations/` | Interface translations (gettext `.po`) |
| `assets/icon/` | App icon and the script that draws it |
| `installer/` | Inno Setup installer and release notes template |
| `scripts/` | Release build, development install and removal |
| `tools/pcap2opus` | Converts a capture into an `.opus` file |
| `docs/` | Protocol specification |

## License

Code under the [MIT](LICENSE) license. Third-party libraries keep their own licenses: the interface
uses [Slint](https://slint.dev) (Royalty-free license, credited in **About**) and the audio uses
[libopus](https://opus-codec.org) (BSD license).
