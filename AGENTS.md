# ASCII Radio

Cross-platform terminal radio player in Rust (`symphonia` + statically linked `fdk-aac`, `cpal`, `ratatui`, `ureq`).

## Build, test, and verification

- **CI gates** (run before pushing):
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets --locked -- -D warnings`
  - `cargo test --locked`
- **C++ toolchain required**: building compiles vendored `fdk-aac` statically (`clang++`, `g++`, or MSVC Build Tools). On Linux, install `pkg-config` and `libasound2-dev`.
- **Windows GNU/MinGW gotcha**: `.cargo/config.toml` sets `CFLAGS_x86_64_pc_windows_gnu = "-D__LP64__"` to work around an upstream `fdk-aac-sys` `fMax(SHORT)` redefinition; link with `RUSTFLAGS="-C link-self-contained=yes -C linker=clang -C link-arg=-fuse-ld=lld"`.
- **Headless verification**: use `--probe <url>`, `--check-stations`, and `--audio-info` to verify stream decoding and audio output without starting the TUI.

## Architecture invariants

- **Coordinator thread owns audio output**: `AudioOutput` (`cpal::Stream` is `!Send`) stays pinned to the coordinator thread in `src/audio/engine.rs`.
- **Non-blocking audio callback**: the CPAL output callback in `src/audio/output.rs` reads `AudioRing` and writes `VisRing` via `try_lock()` only—never block or allocate on the audio thread.
- **Session cancellation & Live Pause**: station switches and pause cancel the active worker via `AtomicBool` and advance the session ID so stale events/samples are discarded; resume starts a fresh **Playback Session** at the live edge (see `docs/adr/0003-live-pause-reconnects-live.md`).
- **Sleep/wake recovery**: `OutputWatchdog` (`src/audio/output.rs`) watches callback ticks, stream errors, and `SystemTime` jumps to reopen the audio device and restart playback after OS sleep/wake.
- **Station Store persistence**: `StationStore::save` writes atomically via temp file + rename (with Windows overwrite fallback). Default path resolution skips portable mode inside managed package directories (`WinGet`, Homebrew `Cellar`, Nix store) so upgrades preserve `stations.json` (see `docs/adr/0004-stations-path-resolution.md`).
- **Module map & pipeline**: read `docs/architecture.md` when tracing the audio pipeline, threading model, or module boundaries.
- **Build & releases**: read `CONTRIBUTING.md` when changing build configuration, CI gates, or release workflows.

## Agent skills

### Issue tracker

Issues and specs are tracked in GitHub Issues (`twiti7/ascii-radio`) via the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Five canonical triage roles mapped 1:1 (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context layout (`GLOSSARY.md` and `docs/adr/` at repo root). Read before naming domain concepts or making architectural changes. See `docs/agents/domain.md`.
