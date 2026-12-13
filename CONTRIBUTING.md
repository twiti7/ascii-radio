# Contributing to ASCII Radio

## Prerequisites

- **Rust toolchain**: `stable` with `rustfmt` and `clippy`.
- **C++ compiler**: required to statically compile vendored `fdk-aac` (`clang++`, `g++`, or Visual Studio C++ Build Tools).
- **Linux**: install `pkg-config` and `libasound2-dev`.
- **Windows GNU/MinGW (`stable-x86_64-pc-windows-gnu`)**: [`.cargo/config.toml`](.cargo/config.toml) sets `CFLAGS_x86_64_pc_windows_gnu = "-D__LP64__"` to work around an upstream `fdk-aac-sys` macro collision; link with LLVM-MinGW (`clang` + `lld`):

  ```powershell
  $env:RUSTFLAGS = "-C link-self-contained=yes -C linker=clang -C link-arg=-fuse-ld=lld"
  cargo test --locked
  ```

## Verification Before Opening a PR

Run the same gates enforced by [`.github/workflows/ci.yml`](.github/workflows/ci.yml):

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

For audio/stream changes, run headless smoke checks without launching the TUI:

```bash
cargo run -- --audio-info
cargo run -- --probe https://stream.radio357.pl/
cargo run -- --check-stations
```

### Test Layout

- [`tests/audio_tests.rs`](tests/audio_tests.rs) — FFT/VU analyzer, playlist/HLS/ICY/MPEG-TS demuxing, FDK-AAC decoder, `SincResampler`, `AudioRing`/`VisRing`/`OutputWatchdog`, `PlayerHandle`
- [`tests/stations_tests.rs`](tests/stations_tests.rs) — `stations.json` roundtrips, settings defaults/migration, URL derivation, path resolution
- [`tests/ui_tests.rs`](tests/ui_tests.rs) — bitmap banner rendering, diacritic normalization, UTF-8 marquee slicing

## Documentation & Domain Language

- Use canonical terms from [`GLOSSARY.md`](GLOSSARY.md) in code, tests, issues, and docs.
- Read [`docs/architecture.md`](docs/architecture.md) and [`AGENTS.md`](AGENTS.md) before changing audio/UI threading or persistence invariants.
- Record new architectural decisions in [`docs/adr/`](docs/adr/) only when a choice is hard to reverse, surprising without context, and involves a real trade-off.

## Release Process

1. Bump `version` in [`Cargo.toml`](Cargo.toml), refresh `Cargo.lock` (`cargo check`), and move entries in [`CHANGELOG.md`](CHANGELOG.md) from `[Unreleased]` to the new version section.
2. Create and push an annotated or lightweight tag `vX.Y.Z`:
   - [`.github/workflows/release.yml`](.github/workflows/release.yml) builds release archives for `x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc` (signed via SignPath when configured), `aarch64-apple-darwin`, and `x86_64-apple-darwin`.
   - Publishes the GitHub Release with `SHA256SUMS.txt` and `ascii-radio.rb`, and updates the Homebrew tap (`twiti7/homebrew-tap` when `HOMEBREW_TAP_TOKEN` is set).
3. Update the WinGet manifest (`twiti7.ascii-radio` in `microsoft/winget-pkgs`) using `winget-scripts\winget-aktualizuj.bat X.Y.Z` — see [`winget-scripts/README.md`](winget-scripts/README.md).
