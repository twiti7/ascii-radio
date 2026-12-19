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
| `src/app.rs` | Main TUI event loop, filtering, settings persistence, adaptive frame pacing |
| `src/app/input.rs` | Keyboard, mouse and paste events, form editing, filtering controls and modal transitions |
| `src/stations.rs` | **Station** and **Preferences** serialization (`stations.json`), URL-based name/format derivation, atomic `StationStore::save`, path resolution (`resolve_default_stations_path`) |

### Audio & Streaming (`src/audio/`)

| File | Responsibility |
|---|---|
| `src/audio/mod.rs` | Audio module exports |
| `src/audio/engine.rs` | `PlayerHandle`, coordinator thread, **Playback Session** lifecycle, **Live Pause**, `TaggedEvent` session filtering |
| `src/audio/engine/align.rs` | Initial sync for streams joined mid-frame, preferring consecutive MP3 or ADTS headers |
| `src/audio/engine/probe.rs` | Headless `probe_stream_url` for `--probe` and `--check-stations` |
| `src/audio/eq.rs` | `GraphicEq`, `EqConfig`, `EqPreset`: 7-band (`63 Hz`–`16 kHz`) `f64` cascaded stereo biquad EQ + dynamic volume-aware Loudness contour (`200 Hz` / `4.2 kHz`), independent playback volume, and bit-exact bypass |
| `src/audio/output.rs` | `AudioOutput` (`cpal::Stream`), `AudioSink`, `AudioRing`, `VisRing`, `AudioDiagnostics`, non-blocking `fill_audio_callback` (non-blocking 20 ms EQ and Loudness crossfade, perceptual gain, stereo-linked `PeakLimiter` with 25 ms hold / 180 ms release, `soft_limit`, TPDF dither) |
| `src/audio/output/watchdog.rs` | `OutputWatchdog`, stall and wake detection, device retry backoff |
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
| `src/ui/mod.rs` | Layout geometry, station list, now-playing header, modals (add/edit/delete/equalizer/help), Loudness indicators, toast notifications, save errors, optional audio diagnostics |
| `src/ui/visualizer.rs` | Six **Visualizer Modes** (`SpectrumBars`, `StereoVu`, `MirrorBars`, `RetroLed`, `WaveformMiniVu`, `EcoMinimal`) |
| `src/ui/theme.rs` | Five color palettes (`CyberNeon`, `RetroAmber`, `MatrixGreen`, `Synthwave`, `ClassicMono`) with `--ascii` border support |
| `src/ui/font.rs` | Three bitmap banner fonts (`Block`, `ClassicAscii`, `Compact`), Polish/accented character normalization, UTF-8 safe marquee scrolling |

### Integration Tests (`tests/`)

Automated UI and playback tests use `PlayerHandle::headless()`. It runs the coordinator, decoder and visualization path without opening an audio device, including on play, resume and reconnect. Normal playback still retries unavailable devices. Hardware tests and the manual performance measurement use real output.

| File | Coverage |
|---|---|
| `tests/audio_tests.rs` | FFT/decay analysis, HLS/ID3v2/playlist parsing, ICY demuxing, MPEG-TS demuxing, FDK-AAC/Symphonia registries, `SincResampler`, `GraphicEq`/Loudness/`PeakLimiter`, `AudioRing`/`VisRing`/`OutputWatchdog`, `PlayerHandle` lifecycle |
| `tests/network_tests.rs` | Local HTTP, redirects, ICY truncation and recovery, live HLS updates, session cancellation, CLI exit codes |
| `tests/stations_tests.rs` | Failed replacement, concurrent writers, object/array JSON roundtrips, settings defaults/migration, URL name/format derivation, portable vs OS config path resolution |
| `tests/ui_tests.rs` | Big-text bitmap rendering, Polish diacritics normalization, UTF-8 safe marquee slicing |

## Station Store and diagnostics

Station mutations and preference changes operate on a copy. The writer creates an exclusive temporary file beside the destination, writes and syncs the JSON, closes the file, then renames it over the destination. Only a successful rename commits the snapshot in memory. Concurrent writers publish complete snapshots without merging them. Failed writes and replacements trigger best-effort cleanup of the temporary file.

A Probe tries up to 12 packets to collect three non-empty decoded frames for HE-AAC detection. It needs at least one to report success. The latest `StreamTitle` observed during those reads takes precedence over a playlist title. Playlist MIME types such as `audio/x-scpls` are handled before the generic audio check. HLS markers distinguish HLS from plain M3U8. Relative segment URLs use the final playlist URL after redirects. A Probe can try up to three segment URLs if downloads fail.

## Concurrency & Threading Model

1. **Main / TUI thread (`src/main.rs`, `src/app.rs`)**:
   - Owns terminal state (raw mode, alternate screen, mouse capture, bracketed paste) and attempts cleanup on exit, panic and partial setup failure.
   - Drains `TaggedEvent` messages from `PlayerHandle`, updates `AudioAnalyzer` from `VisRing`, renders via `ratatui`, and flushes UI **Preferences** to `StationStore` after a 400 ms debounce for repeated adjustments. Failed preference writes are retried after three seconds and on exit.
   - Adaptive polling timeout keeps CPU low: `33 ms` during active playback (~30 FPS), `140 ms` in `EcoMinimal` **Visualizer Mode** (~7 FPS), `60 ms` while buffering/reconnecting or decaying meters, and `250 ms` when idle.

2. **Coordinator thread (`src/audio/engine.rs`)**:
   - Owns `AudioOutput` (because `cpal::Stream` is `!Send`) and polls `cmd_rx` with a 250 ms timeout.
   - Manages **Playback Session** transitions: switching stations or triggering **Live Pause** sets the previous worker's `AtomicBool` cancel flag, advances `session_id`, clears `AudioRing`, and detaches the old thread so UI control stays instant even on a stalled socket.
   - Polls `OutputWatchdog` every 250 ms to detect `SystemTime` jumps (sleep/hibernation), CPAL stream errors, or stalled `callback_ticks`, emitting `ReopenAudio` or `SystemWakeRecover` (reopen device + start fresh **Playback Session**).
   - On Windows and macOS, compares the active WASAPI or CoreAudio device with the system default on play, resume and about once per second during active playback. A change reopens only the output. The worker keeps the Playback Session, updates the resampler and discards samples prepared at the old rate. A temporary failure to query the default leaves a working stream alone.

   - Publishes volume and EQ filters in one snapshot. EQ and Loudness boosts can exceed full scale internally. Only actual peaks above 0.94 after volume trigger stereo gain reduction. Loudness declines from +12/+7 dB at 20% to +9/+5.5 dB at 100% and +7/+4.5 dB at 150%. The callback completes each 20 ms crossfade before accepting another snapshot.

3. **Playback Session worker & HLS feeder (`src/audio/engine.rs`, `src/audio/hls.rs`)**:
   - Worker resolves playlists, connects to **ICY Stream** or HLS, decodes packets to `f32`, resamples to device rate, and pushes to `AudioRing`.
   - Continuous ADTS/MP3/MPEG-TS HLS streams spawn a feeder thread writing into a bounded `BytePipe` while the worker reads and decodes from the read half.

   - Both HLS paths use the same segment loop. Playback attempts each media segment or fMP4 initialization file up to three times within a 12 s budget, with a 5 s per-request timeout and cancellable waits of 150 and 400 ms. Connection failures, interrupted reads and HTTP 408, 429, 500, 502, 503 and 504 qualify for retries. HTTP 404 qualifies only for the newest live media segment. A blocking request can finish after cancellation. Its result is discarded.
   - A failed media segment advances the sequence cursor. Five consecutive failures, a failed final segment on a completed playlist, or an unavailable initialization file end the attempt. The session worker handles reconnection. A lower final sequence number resets the cursor. An unchanged live playlist stalls after three target durations (10 to 120 s), measured from the last successful delivery with a monotonic clock. The loop checks for new data on the final poll before reporting a stall.
   - Readers check one extra byte to detect oversized responses. The limits are 512 KiB for ordinary playlists, 1 MiB for HLS playlists and 8 MiB per media or initialization file. Source resolution identifies HLS from the playlist body.

4. **Real-time CPAL audio callback (`fill_audio_callback` in `src/audio/output.rs`)**:
   - Runs on the OS audio thread without blocking or heap allocation. A single stack `[f32; 4096]` scratch buffer processes up to 2048 stereo frames at a time. Filter, limiter, dither and transition state continue across chunks. Each device callback increments the watchdog tick once.
   - Accesses `AudioRing` and `VisRing` exclusively via `try_lock()`, picks up 7-band EQ and Loudness updates via a generation counter and `try_lock()` on a coordinator-prepared `GraphicEq` snapshot, applies 64-frame fades on loss and return of input before EQ, smooths mute and pause separately (~12 ms time constant), uses one 20 ms ramp for EQ and perceptual volume (`vol^2` for `0.0..=1.0`, linear boost up to `1.5`), tracks peaks with stereo-linked `PeakLimiter` (25 ms hold / 180 ms release) ahead of `soft_limit` above `0.96`, and applies TPDF dither when outputting 16-bit PCM. The callback preserves filter history during gain-only ramps and mixes two independently scaled paths when coefficients change.

With `i` enabled, the UI samples `AudioRing` occupancy via `try_lock()` and reads cumulative atomic counters. One underrun is counted per callback that reads too few samples from a primed ring. Pauses, initial buffering and failed lock attempts do not increment the counter. Reconnects count automatic retries after backoff within an active Playback Session. HLS retries count additional media and initialization requests. HLS skipped counts media segments discarded after download failures.

## Related Documentation

- [Performance measurements](performance.md)
- [GLOSSARY.md](../GLOSSARY.md) — canonical domain vocabulary
- [docs/adr/](adr/) — architectural trade-offs (FDK-AAC static linking, OS threads over async runtime, **Live Pause**, `stations.json` path resolution, custom sinc resampler)
