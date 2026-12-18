# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- Press `i` to display buffer fill, underruns and automatic reconnects.
- Added local HTTP, ICY, HLS, Station Store and TUI regression tests, callback allocation checks and a [repeatable performance measurement](docs/performance.md).

### Fixed

- Follow the system default output on Windows and macOS even when the previous device is still connected and working.
- Commit station edits and preferences only after replacing the JSON file successfully. Report save errors, retry preferences and retain valid selection indices on failure.
- Require decoded audio for successful probes, report ICY track titles, and distinguish PLS and plain M3U8 from direct audio and HLS.
- Prefer consistent frame boundaries when joining MP3 and AAC streams. Resolve HLS segment paths after redirects and skip unavailable initial segments during probes.
- Process large device buffers without heap allocation and fade raw input across underruns and resumption without applying gain twice.
- Attempt terminal cleanup after partial initialization failures.

## [0.1.4] - 2026-12-14

### Added

- Toggleable car-radio / Hi-Fi **Loudness** contour (`l` on the main screen or inside the EQ modal) with dynamic volume-aware Fletcher–Munson bass (`110 Hz`) and treble (`8.5 kHz`) shelving filters, header/footer/modal status indicators, and persistent `eq.loudness` state in `stations.json`.
- Zero-allocation stereo-linked `PeakLimiter` (`0.94` ceiling, instant attack, `25 ms` hold, `180 ms` release) ahead of `soft_limit` in `fill_audio_callback` to eliminate low-frequency bass clipping and inter-cycle gain ripple on hot broadcast streams.
- Regression tests for high-sample-rate (`192 kHz` / `384 kHz`) EQ precision, Loudness contour & volume scaling, and `>50 dB` SNR non-clipping bass output (`tests/audio_tests.rs`).

### Changed

- Optimize **Playback Session** startup with lazy on-demand probe recording in `SharedPreloadReader`, direct zero-alloc buffer rendering in **Visualizer Modes**, preallocated FFT scratch + cached frequency bin mapping, O(N) MPEG-TS demuxing, slice-based HLS `BytePipe` reads, bounds-check-free `SincResampler` convolution, adaptive decoder sleep when `AudioRing` is mostly full, and zero-redraw idle TUI polling.
- Upgrade the 7-band Graphic Equalizer (`src/audio/eq.rs`) to `f64` biquads, place outer low/high shelf crossover midpoints at `100 Hz` and `10 kHz` so `63 Hz` and `10–16 kHz` sit cleanly in passbands, widen peaking `Q` to `0.85`, retune EQ presets for clearer tonal separation, and compute exact transfer-function peak headroom (`StereoBiquad::magnitude_sq`) aware of app volume headroom.

## [0.1.3] - 2026-12-13

### Added

- WinGet package manifests (`0.1.2`) and helper automation scripts in `winget-scripts/`.
- 7-band Graphic Equalizer (`63 Hz`–`16 kHz`, `-12..+12 dB`) with presets (`Flat`, `Bass Boost`, `Vocal / Radio`, `Warm`, `Bright`, `Late Night`), live modal controls (`g`), lock-free audio-thread biquad processing, and persistent `Custom` settings in `stations.json`.
- Project documentation: `AGENTS.md`, `GLOSSARY.md`, `docs/architecture.md`, `docs/adr/`, `docs/agents/`, `CONTRIBUTING.md`, `CHANGELOG.md`, and `.gitattributes`.
- Regression tests for session-scoped buffer clearing, legacy Shoutcast v1 header bounds and CRLF rejection, and `ratatui` `TestBackend` UI rendering across all visualizers, themes, and modals.

### Changed

- Default `stations.json` path resolution now uses the OS per-user config directory and excludes managed package directories (WinGet, Homebrew `Cellar`, Nix store) from portable mode so package upgrades preserve user stations and preferences.
- `PlayerHandle` now reads live device sample rate, format label, and device name directly from `AudioSink` instead of returning startup-cached values.

### Fixed

- Guard session cleanup buffer clearing by `session_id` (`AudioSink::clear_buffer_for_session`) so a terminating worker cannot wipe a newly switched session's audio buffer.
- Harden legacy Shoutcast v1 HTTP fallback (`src/audio/icy.rs`) against URL control-character/CRLF injection and unbounded response headers.
- Remove mutex/condvar `.unwrap()` panics in HLS `BytePipe` and reconnect after repeated consecutive HLS segment download failures (`src/audio/hls.rs`).
- Re-derive the station format badge when editing a station's URL, clear mismatched country filters when saving a station so it remains visible and selected, and clear stale `last_station_url` when deleting a station (`src/app.rs`).

## [0.1.2] - 2026-12-04

### Fixed

- **Live Pause**: pausing now disconnects the active stream session and clears buffered audio so resuming reconnects at the live edge, while filtering stale session events (#3).
- **Sleep/Wake Recovery**: `OutputWatchdog` detects OS sleep/hibernation time jumps, audio device loss, and stream errors to reopen the audio device and restart playback automatically (#1).

## [0.1.1] - 2026-11-30

### Added

- Initial cross-platform terminal radio player (`MP3`/`MP2`/`MP1`, `AAC`/HE-AAC v1 & v2 via statically linked Fraunhofer FDK-AAC, `Ogg/Vorbis`, `FLAC`, `WAV/PCM`).
- Shoutcast/Icecast streaming (including legacy `ICY 200 OK` servers and inline `StreamTitle` metadata), HLS (`.m3u8` master/media, MPEG-TS, fMP4), and `.pls`/`.m3u`/`.xspf` playlist resolution.
- Terminal UI with 6 audio visualizers, 5 color themes, 3 bitmap banner fonts, mouse support, clipboard/terminal URL paste, country filter, live search, and persistent `stations.json`.
- Headless diagnostic flags: `--probe <url>`, `--check-stations`, and `--audio-info`.
- SignPath code signing policy, Windows Authenticode signing in CI releases, and Homebrew tap automation.

[Unreleased]: https://github.com/twiti7/ascii-radio/compare/v0.1.4...HEAD
[0.1.4]: https://github.com/twiti7/ascii-radio/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/twiti7/ascii-radio/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/twiti7/ascii-radio/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/twiti7/ascii-radio/releases/tag/v0.1.1
