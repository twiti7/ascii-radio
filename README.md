# ASCII Radio

A fast, lightweight, cross-platform terminal radio stream player written in pure **Rust** (Windows / Linux / macOS) — zero external dependencies like `ffmpeg` or `mpv` required.

## Features

- **Supported Formats & Protocols**:
  - **MP3 / MP2 / MP1**, **AAC / ADTS (AAC-LC, HE-AAC v1 SBR, HE-AAC v2 PS via statically linked Fraunhofer FDK-AAC)**, **Ogg/Vorbis**, **FLAC**, **WAV / PCM** — no external DLLs or `ffmpeg` runtime needed
  - **Shoutcast / Icecast** (including legacy `ICY 200 OK` servers and live `StreamTitle` ICY metadata updates)
  - **HLS (`.m3u8`)** — master/media variant selection, continuous `.aac`/`.mp3`/MPEG-TS (`.ts`) segments, and `fMP4` (`.m4s`)
  - **Playlists**: `.pls`, `.m3u`, `.xspf`
- **JSON Station List & Quick Paste** (`stations.json`):
  - Add new streams by pasting a URL (`a`, `p` from clipboard, or `Ctrl+V` directly in the terminal)
  - Edit (`e`), delete (`d`), toggle favorites (`*`), and live search/filter (`/`)
  - Automatic format detection and station name derivation (from `icy-name` or the URL) when leaving Name blank
- **6 Audio Visualizer / VU Meter Modes** (`v`):
  1. `SPECTRUM BARS` — vertical FFT frequency analyzer with falling peak-hold caps
  2. `STEREO VU METER` — classic dual L/R horizontal and vertical dB meters
  3. `MIRROR SPECTRUM` — symmetrical FFT spectrum expanding from a center axis
  4. `RETRO LED EQ` — vintage segmented LED equalizer bars
  5. `WAVE + MINI VU` — high-resolution Braille (or 7-bit ASCII) oscilloscope + compact L/R meters
  6. `ECO MINIMAL` — ultra-low-CPU mode (disables FFT, drops render rate to ~6–7 FPS)
- **3 ASCII / Block Font Styles** (`f`): `BLOCK`, `ASCII` (7-bit), and `COMPACT`
- **5 Color Themes** (`t`): `Cyber Neon`, `Retro Amber`, `Matrix Green`, `Synthwave`, and `Classic Mono`
- **Persistent Preferences**: automatically remembers your last played station, volume, mute state, color theme, visualizer mode, and font style in `stations.json`
- **Low CPU & Memory Footprint**: single ~3 MB stripped binary, no heavy async runtime, adaptive frame pacing (~4 FPS when stopped/idle)

---

## Installation

### macOS / Linux (Homebrew)

```bash
brew install twiti7/tap/ascii-radio
```

If you download the `.tar.gz` archive manually from [GitHub Releases](https://github.com/twiti7/ascii-radio/releases) via a browser on macOS and Gatekeeper blocks execution, remove the quarantine attribute before running:

```bash
xattr -d com.apple.quarantine ./ascii-radio
```

### Windows (GitHub Releases)

Download the Windows `.zip` archive from [GitHub Releases](https://github.com/twiti7/ascii-radio/releases), extract it, and run `ascii-radio.exe`. If Windows SmartScreen warns on a browser-downloaded archive, click **More info → Run anyway** or unblock the file in PowerShell:

```powershell
Unblock-File .\ascii-radio.exe
```

---

## Quick Start

Run the release binary on Windows:

```powershell
cd ascii-radio
.\target\release\ascii-radio.exe
```

### CLI Options

```text
ascii-radio [OPTIONS] [STREAM_URL]

  --stations <path>   Load/save stations JSON from a custom path (default: stations.json)
  --url <url>         Add/select and immediately play the given stream URL
  --ascii             Pure 7-bit ASCII borders, fonts, and VU meters
  --eco               Start in low-CPU Eco VU meter mode
  --probe <url>       Headless probe & decode check for a single stream URL
  --check-stations    Probe all stations in stations.json and print a status table
  --audio-info        Inspect default sound card output format & resampler settings
  -h, --help          Show help message
```

---

## Keyboard & Mouse Controls

| Key / Action | Description |
|---|---|
| `↑` / `↓`, `j` / `k`, Mouse Wheel | Select station |
| `Enter` or Double-Click | Play selected station |
| `Space` / `s` | Pause-Resume / Stop |
| `+` / `-` or `←` / `→` | Volume up / down (`m` = Mute) |
| `a` | Add a new station (paste URL) |
| `p` or `Ctrl+V` on main screen | Quick paste stream URL from clipboard and add |
| `e` / `d` | Edit / Delete selected station |
| `*` | Toggle favorite |
| `c` | Cycle country filter (`ALL` / country) |
| `/` | Live search / filter stations |
| `v` | Cycle VU meter / audio visualizer mode (1–6) |
| `t` | Cycle color theme (1–5) |
| `f` | Cycle banner font (`BLOCK` / `ASCII` / `COMPACT`) |
| `?` | Help overlay |
| `q` / `Ctrl+C` | Quit |

---

## `stations.json` Format

Both an object with optional `"settings"` and `"stations"`, as well as a plain `[...]` station array, are supported:

```json
{
  "settings": {
    "theme": "CyberNeon",
    "visualizer": "SpectrumBars",
    "font": "Block",
    "volume": 1.0,
    "muted": false,
    "last_station_url": "https://stream.radio357.pl/"
  },
  "stations": [
    {
      "name": "Radio 357",
      "url": "https://stream.radio357.pl/",
      "country": "Poland",
      "genre": "Eclectic",
      "format": "MP3",
      "favorite": true
    }
  ]
}
```

---

## Building from Source

Requires a Rust toolchain and a C++ compiler (`clang++`, `g++`, or MSVC Build Tools) to statically compile the vendored `fdk-aac` decoder.

On Linux, macOS, or Windows (MSVC):

```bash
cargo build --release
```

On Windows with `stable-x86_64-pc-windows-gnu` and LLVM-MinGW (`clang` + `lld`):

```powershell
$env:RUSTFLAGS = "-C link-self-contained=yes -C linker=clang -C link-arg=-fuse-ld=lld"
cargo build --release
```

---

## Code Signing Policy

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

### Team Roles

- **Committers, Reviewers, and Approvers**: Piotr (`@twiti7`)

### Privacy Policy

`ascii-radio` does not collect, store, or transmit any telemetry, analytics, or personal data. Network connections are made only to the radio stream and playlist URLs selected or added by the user. Station lists and player preferences are stored locally on the user's machine in `stations.json`.

---

## License

Licensed under the [MIT License](LICENSE).
