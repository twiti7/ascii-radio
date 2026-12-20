# ASCII Radio

A fast, lightweight, cross-platform terminal radio stream player written in pure **Rust** (Windows / Linux / macOS) — zero external dependencies like `ffmpeg` or `mpv` required.

## Features

- **Supported Formats & Protocols**:
  - **MP3 / MP2 / MP1**, **AAC / ADTS (AAC-LC, HE-AAC v1 SBR, HE-AAC v2 PS via statically linked Fraunhofer FDK-AAC)**, **Ogg/Vorbis**, **FLAC**, **WAV / PCM** — no external DLLs or `ffmpeg` runtime needed
  - **Shoutcast / Icecast** (including legacy `ICY 200 OK` servers and live `StreamTitle` ICY metadata updates)
  - **HLS (`.m3u8`)** — master/media variant selection, continuous `.aac`/`.mp3`/MPEG-TS (`.ts`) segments, and `fMP4` (`.m4s`)
  - **Playlists**: `.pls`, `.m3u`, plain `.m3u8`, `.xspf`
- **JSON Station List & Quick Paste** (`stations.json`):
  - Add new streams by pasting a URL (`a`, `p` from clipboard, or `Ctrl+V` directly in the terminal)
  - Edit (`e`), delete (`d`), toggle favorites (`*`), and live search/filter (`/`)
  - Automatic format detection and station name derivation (from `icy-name` or the URL) when leaving Name blank
- **7 Audio Visualizer / VU Meter Modes** (`v`):
  1. `SPECTRUM BARS` — vertical FFT frequency analyzer with falling peak-hold caps
  2. `STEREO VU METER` — classic dual L/R horizontal and vertical dB meters
  3. `ANALOG VU` — dual moving needles with smoothed RMS levels, a dBFS scale and an ASCII fallback
  4. `MIRROR SPECTRUM` — symmetrical FFT spectrum expanding from a center axis
  5. `RETRO LED EQ` — vintage segmented LED equalizer bars
  6. `WAVE + MINI VU` — high-resolution Braille (or 7-bit ASCII) oscilloscope + compact L/R meters
  7. `ECO MINIMAL` — ultra-low-CPU mode (disables FFT, drops render rate to ~6–7 FPS)
- **3 ASCII / Block Font Styles** (`f`): `BLOCK`, `ASCII` (7-bit), and `COMPACT`
- **7-Band Graphic Equalizer (`g`) & Loudness (`l`)**: live `63 Hz` – `16 kHz` (`-12` to `+12 dB`) `f64` biquad EQ with presets (`Flat`, `Bass Boost`, `Vocal / Radio`, `Warm`, `Bright`, `Late Night`), persistent `Custom` tuning, toggleable dynamic volume-aware Loudness contour, and stereo peak limiting
- **5 Color Themes** (`t`): `Cyber Neon`, `Retro Amber`, `Matrix Green`, `Synthwave`, and `Classic Mono`
- **Persistent Preferences**: automatically remembers your last played station, volume, mute state, EQ preset/custom bands/loudness, color theme, visualizer mode, and font style in `stations.json`
- **Low CPU & Memory Footprint**: single ~3 MB stripped binary, no heavy async runtime, adaptive frame pacing and event-driven redraws when idle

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

### Windows (WinGet)

```powershell
winget install twiti7.ascii-radio
```

To update to the latest version:

```powershell
winget upgrade twiti7.ascii-radio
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

  --stations <path>   Load/save stations JSON from a custom path (default: beside exe or OS config dir)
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
| `b` | Open [Radio Browser](https://www.radio-browser.info/) |
| `i` | Show or hide audio diagnostics in the footer |
| `v` | Cycle VU meter / audio visualizer mode (1–7) |
| `g` | Open 7-band Graphic Equalizer (`←/→` band, `↑/↓` dB, `p` preset, `l` loud, `0` zero, `r` flat) |
| `l` | Toggle dynamic Loudness contour (bass/treble compensation) |
| `t` | Cycle color theme (1–5) |
| `f` | Cycle banner font (`BLOCK` / `ASCII` / `COMPACT`) |
| `?` | Help overlay |
| `q` / `Ctrl+C` | Quit |

---

## Radio Browser

Press `b` to load popular stations from the public [Radio Browser API](https://docs.radio-browser.info/). Search terms and filters go to the catalog when submitted. No API key is required.

Use Tab to move between name, country, genre, quality and results. Type a country name, two-letter code or genre, or use Left/Right for suggestions. Choose a minimum bitrate or FLAC with Left/Right. Press Enter to search, then use Up/Down and PgUp/PgDn to browse.

In results, Enter previews the selected station. Press `a` to save it or `*` to save as a favorite. Saving the current preview keeps it playing. Esc restores the previous playback state after an unsaved preview. Press `/` to edit the search or F2 to toggle the last 50 previews from this session.

## Audio diagnostics

On Windows and macOS, the player checks the system default output about once a second during playback and again on play or resume. Switching outputs may briefly interrupt audio while the new device buffers. The station stays connected. On Windows 11, press `Win+Ctrl+V` to choose an output.

Press `i` to see how full the playback buffer is. A dash means the buffer was busy when the UI tried to read it. **Underruns** counts output callbacks that ran short of samples after initial buffering. **Reconnects** counts automatic stream retries. Both counters cover the current app run and reset when you quit.

Use `--probe <url>` to check one stream without opening an audio device. Success requires at least one decoded audio frame. The title field shows ICY metadata when available, with a playlist title as a fallback. Run `--check-stations` to check the whole list. A failed station gives the command exit code `1`.

## `stations.json` Format

By default, `ascii-radio` uses `stations.json` next to the executable in portable mode (excluding managed package directories like WinGet or Homebrew), and otherwise stores it in your OS config directory (`%APPDATA%\ascii-radio\stations.json` on Windows, `~/Library/Application Support/ascii-radio/stations.json` on macOS, `~/.config/ascii-radio/stations.json` on Linux) so your stations and settings survive `winget upgrade` and `brew upgrade`.

A failed save leaves the previous file and station list intact. The form or footer shows the error. Unsaved preferences stay active and the player retries after three seconds and on exit. When multiple instances save the same file, the last successful save wins.

Both an object with optional `"settings"` and `"stations"`, as well as a plain `[...]` station array, are supported:

```json
{
  "settings": {
    "theme": "CyberNeon",
    "visualizer": "SpectrumBars",
    "font": "Block",
    "volume": 1.0,
    "muted": false,
    "last_station_url": "https://stream.radio357.pl/",
    "eq": {
      "preset": "Flat",
      "custom_bands": [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
      "loudness": false
    }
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

## Publishing to WinGet

The repository includes ready-to-use WinGet manifests and helper batch scripts for publishing and updating the `twiti7.ascii-radio` package in `microsoft/winget-pkgs` under `winget-scripts/`:

- `winget-scripts/manifests/t/twiti7/ascii-radio/<version>/` — multi-file WinGet manifests (`version`, `installer`, and `defaultLocale`) targeting the Windows release archive (`NestedInstallerType: portable`, command alias `ascii-radio`).
- `winget-scripts\winget-nowy-pakiet.bat` — validates the prepared manifest with `winget validate` and submits the initial Pull Request to `microsoft/winget-pkgs` using `wingetcreate submit`.
- `winget-scripts\winget-aktualizuj.bat` — automates subsequent version upgrades after a new `vX.Y.Z` GitHub Release is published (and once the initial package PR has been merged into `microsoft/winget-pkgs`). Run it directly or pass the version number:

  ```bat
  winget-scripts\winget-aktualizuj.bat 0.1.4
  ```

  The script downloads `ascii-radio-<version>-x86_64-pc-windows-msvc.zip`, computes its `SHA256` hash, writes the updated manifest under `winget-scripts\manifests\`, and submits a new Pull Request.

Both scripts automatically install `Microsoft.WingetCreate` via `winget` if it is not already present. To test a local manifest before submitting a Pull Request:

```powershell
winget settings --enable LocalManifestFiles
winget validate --manifest "winget-scripts\manifests\t\twiti7\ascii-radio\0.1.2"
winget install --manifest "winget-scripts\manifests\t\twiti7\ascii-radio\0.1.2"
```

---

## Code Signing Policy

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

### Team Roles

- **Committers, Reviewers, and Approvers**: Piotr (`@twiti7`)

### Privacy Policy

`ascii-radio` does not collect, store, or transmit any telemetry, analytics, or personal data. Network connections are made only to the radio stream and playlist URLs selected or added by the user. Station lists and player preferences are stored locally on the user's machine in `stations.json`.

---

## Documentation

- [Performance measurements](docs/performance.md) — callback timing, CPU and memory checks
- [Architecture Overview](docs/architecture.md) — module map, threading model, and audio/UI data flow
- [Domain Glossary](GLOSSARY.md) — canonical project terminology
- [Architecture Decision Records](docs/adr/) — key design choices and trade-offs
- [Contributing & Releases](CONTRIBUTING.md) — build prerequisites, CI checks, and release process
- [Changelog](CHANGELOG.md) — version history

---

## License

Licensed under the [MIT License](LICENSE).
