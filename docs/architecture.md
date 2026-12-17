# Architecture Overview

`ascii-radio` is a single-crate cross-platform terminal radio player written in Rust. It combines synchronous HTTP streaming and playlist/HLS handling on standard OS threads, audio decoding via Symphonia and a statically linked Fraunhofer FDK-AAC wrapper, a non-blocking CPAL output pipeline, and an adaptive-rate `ratatui` TUI.

## Data Flow

```mermaid
flowchart LR
    Store["StationStore (stations.json)"] <-->|"Load / Save"| App["App (src/app.rs, TUI Thread)"]
    App -->|"PlayerCommand (mpsc)"| Coord["Coordinator Thread (src/audio/engine.rs)"]
    Coord -->|"TaggedEvent (mpsc)"| App
    Coord -->|"Owns (!Send)"| Output["AudioOutput + OutputWatchdog"]
    Coord -.->|"Spawn / Cancel (AtomicBool + session_id)"| Worker["Playback Session Worker"]

    subgraph Stream["Playback Session Pipeline"]
        Worker -->|"resolve_stream_source"| Source["Playlist / Source Resolution"]
        Source -->|"Direct / ICY"| Icy["open_icy_stream + IcyDemuxReader"]
        Source -->|"HLS .m3u8"| Hls["HLS Feeder / fMP4 Loop + MpegTsAudioDemuxer"]
        Icy --> Decode["Symphonia + FdkAacDecoder"]
        Hls --> Decode
        Decode --> Resample["SincResampler (32-tap Kaiser)"]
        Resample -->|"Push stereo f32"| AudioRing["AudioRing (~1.5s ring)"]
    end

    subgraph Realtime["OS Audio Callback (Non-blocking)"]
        AudioRing -->|"try_lock() pop_slice"| Callback["fill_audio_callback"]
        Callback -->|"EQ, Loudness, PeakLimiter, soft_limit, dither"| Device["OS Sound Device (CPAL)"]
        Callback -->|"try_lock() push_stereo"| VisRing["VisRing"]
    end

    VisRing -->|"try_lock() copy_latest"| Analyzer["AudioAnalyzer (FFT + VU)"]
    Analyzer -->|"Render"| UI["UI (ui/mod.rs, visualizer, theme, font)"]
    App --> UI
```

## Module Map

### Core & Persistence

| File | Responsibility |
|---|---|
| `src/main.rs` | CLI parsing (`--stations`, `--url`, `--ascii`, `--eco`, `--probe`, `--check-stations`, `--audio-info`), headless diagnostic entrypoints, terminal setup/restore, panic hook |
| `src/lib.rs` | Library crate exports (`app`, `audio`, `stations`, `ui`) shared with integration tests |
| `src/app.rs` | Main TUI event loop, keyboard/mouse/paste handling, filtering/search, 400 ms debounced settings persistence, adaptive frame pacing |
| `src/stations.rs` | **Station** and **Preferences** serialization (`stations.json`), URL-based name/format derivation, atomic `StationStore::save`, path resolution (`resolve_default_stations_path`) |

### Audio & Streaming (`src/audio/`)

| File | Responsibility |
|---|---|
| `src/audio/mod.rs` | Audio module exports |
| `src/audio/engine.rs` | `PlayerHandle`, coordinator thread, **Playback Session** lifecycle, **Live Pause**, `TaggedEvent` session filtering, headless `probe_stream_url` |
| `src/audio/eq.rs` | `GraphicEq`, `EqConfig`, `EqPreset`: 7-band (`63 Hz`–`16 kHz`) `f64` cascaded stereo biquad EQ + dynamic volume-aware Loudness contour (`200 Hz` / `4.2 kHz`), independent playback volume, and bit-exact bypass |
| `src/audio/output.rs` | `AudioOutput` (`cpal::Stream`), `AudioSink`, `AudioRing`, `VisRing`, `OutputWatchdog`, non-blocking `fill_audio_callback` (non-blocking 20 ms EQ and Loudness crossfade, perceptual gain, stereo-linked `PeakLimiter` with 25 ms hold / 180 ms release, `soft_limit`, TPDF dither) |
| `src/audio/playlist.rs` | **Source Resolution** across `.pls`, `.m3u`, `.m3u8`, and `.xspf` (up to 3 nested hops) |
| `src/audio/icy.rs` | `open_icy_stream` (`ureq` + raw `TcpStream` HTTP/1.0 fallback for legacy Shoutcast v1 `ICY 200 OK`) and `IcyDemuxReader` (`icy-metaint` metadata stripping & `StreamTitle` updates) |
| `src/audio/hls.rs` | HLS master variant selection (`select_hls_variant`), media playlist parsing, continuous `BytePipe` feeder (stripping leading ID3v2 headers), and fMP4 HLS loop |
| `src/audio/mpegts.rs` | `MpegTsAudioDemuxer` extracting elementary audio (ADTS AAC, MPEG-1/2 Audio, LATM) from 188-byte TS packets |
| `src/audio/aac.rs` | `FdkAacDecoder` wrapping statically linked Fraunhofer FDK-AAC (AAC-LC, HE-AAC v1 SBR, HE-AAC v2 PS) behind Symphonia's `Decoder` trait |
| `src/audio/resampler.rs` | `SincResampler`: 32-tap Kaiser windowed-sinc resampler with 256-phase linear interpolation, 32-frame overlap history, and bit-exact stereo passthrough |
| `src/audio/analyzer.rs` | `AudioAnalyzer`: 1024-point Hann-windowed `rustfft` spectrum bands, stereo VU/dB/peak-hold meters, waveform extraction, and idle decay |

### Terminal UI (`src/ui/`)

| File | Responsibility |
|---|---|
| `src/ui/mod.rs` | Layout geometry, station list, now-playing header, modals (add/edit/delete/equalizer/help), Loudness indicators, toast notifications, mouse hit-testing |
| `src/ui/visualizer.rs` | Six **Visualizer Modes** (`SpectrumBars`, `StereoVu`, `MirrorBars`, `RetroLed`, `WaveformMiniVu`, `EcoMinimal`) |
| `src/ui/theme.rs` | Five color palettes (`CyberNeon`, `RetroAmber`, `MatrixGreen`, `Synthwave`, `ClassicMono`) with `--ascii` border support |
| `src/ui/font.rs` | Three bitmap banner fonts (`Block`, `ClassicAscii`, `Compact`), Polish/accented character normalization, UTF-8 safe marquee scrolling |

### Integration Tests (`tests/`)

| File | Coverage |
|---|---|
| `tests/audio_tests.rs` | FFT/decay analysis, HLS/ID3v2/playlist parsing, ICY demuxing, MPEG-TS demuxing, FDK-AAC/Symphonia registries, `SincResampler`, `GraphicEq`/Loudness/`PeakLimiter`, `AudioRing`/`VisRing`/`OutputWatchdog`, `PlayerHandle` lifecycle |
| `tests/stations_tests.rs` | Object/array JSON roundtrips, settings defaults/migration, URL name/format derivation, portable vs OS config path resolution |
| `tests/ui_tests.rs` | Big-text bitmap rendering, Polish diacritics normalization, UTF-8 safe marquee slicing |

## Concurrency & Threading Model

1. **Main / TUI thread (`src/main.rs`, `src/app.rs`)**:
   - Owns terminal state (raw mode, alternate screen, mouse capture, bracketed paste) with a panic hook guaranteeing cleanup on crash.
   - Drains `TaggedEvent` messages from `PlayerHandle`, updates `AudioAnalyzer` from `VisRing`, renders via `ratatui`, and flushes UI **Preferences** to `StationStore` after a 400 ms debounce.
   - Adaptive polling timeout keeps CPU low: `33 ms` during active playback (~30 FPS), `140 ms` in `EcoMinimal` **Visualizer Mode** (~7 FPS), `60 ms` while buffering/reconnecting or decaying meters, and `250 ms` when idle.

2. **Coordinator thread (`src/audio/engine.rs`)**:
   - Owns `AudioOutput` (because `cpal::Stream` is `!Send`) and polls `cmd_rx` with a 250 ms timeout.
   - Manages **Playback Session** transitions: switching stations or triggering **Live Pause** sets the previous worker's `AtomicBool` cancel flag, advances `session_id`, clears `AudioRing`, and detaches the old thread so UI control stays instant even on a stalled socket.
   - Polls `OutputWatchdog` every 250 ms to detect `SystemTime` jumps (sleep/hibernation), CPAL stream errors, or stalled `callback_ticks`, emitting `ReopenAudio` or `SystemWakeRecover` (reopen device + start fresh **Playback Session**).

   - Publishes volume and EQ filters in one snapshot. EQ and Loudness boosts can exceed full scale internally. Only actual peaks above 0.94 after volume trigger stereo gain reduction. Loudness declines from +12/+7 dB at 20% to +9/+5.5 dB at 100% and +7/+4.5 dB at 150%. The callback completes each 20 ms crossfade before accepting another snapshot.

3. **Playback Session worker & HLS feeder (`src/audio/engine.rs`, `src/audio/hls.rs`)**:
   - Worker resolves playlists, connects to **ICY Stream** or HLS, decodes packets to `f32`, resamples to device rate, and pushes to `AudioRing`.
   - Continuous ADTS/MP3/MPEG-TS HLS streams spawn a feeder thread writing into a bounded `BytePipe` while the worker reads and decodes from the read half.

4. **Real-time CPAL audio callback (`fill_audio_callback` in `src/audio/output.rs`)**:
   - Runs on the OS audio thread without blocking or heap allocation for typical buffer sizes (uses a stack `[f32; 4096]` scratch buffer up to 2048 stereo frames).
   - Accesses `AudioRing` and `VisRing` exclusively via `try_lock()`, picks up 7-band EQ and Loudness updates via a generation counter and `try_lock()` on a coordinator-prepared `GraphicEq` snapshot, applies a 64-frame fade-out on underrun/pause, smooths mute and pause separately (~12 ms time constant), uses one 20 ms ramp for EQ and perceptual volume (`vol^2` for `0.0..=1.0`, linear boost up to `1.5`), tracks peaks with stereo-linked `PeakLimiter` (25 ms hold / 180 ms release) ahead of `soft_limit` above `0.96`, and applies TPDF dither when outputting 16-bit PCM. The callback preserves filter history during gain-only ramps and mixes two independently scaled paths when coefficients change.

## Related Documentation

- [GLOSSARY.md](../GLOSSARY.md) — canonical domain vocabulary
- [docs/adr/](adr/) — architectural trade-offs (FDK-AAC static linking, OS threads over async runtime, **Live Pause**, `stations.json` path resolution, custom sinc resampler)
