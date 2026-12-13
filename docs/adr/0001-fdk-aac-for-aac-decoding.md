# Statically link Fraunhofer FDK-AAC for AAC decoding

We wrap Fraunhofer FDK-AAC behind a Symphonia `Decoder` implementation (`src/audio/aac.rs`) instead of relying on Symphonia's pure-Rust AAC decoder, while keeping Symphonia for MP3, Ogg/Vorbis, FLAC, ALAC, and PCM. Many internet radio stations broadcast HE-AAC v1 (SBR) and HE-AAC v2 (Parametric Stereo), which pure-Rust Symphonia does not fully decode, and static linking preserves the single-binary zero-runtime-dependency goal.

## Considered Options

- **Pure-Rust Symphonia AAC**: zero C++ build dependency, but fails or plays at half-rate/mono on HE-AAC v1/v2 radio streams.
- **Shelling out to `ffmpeg` or `mpv`**: broad codec coverage, but breaks the standalone zero-external-dependency promise.

## Consequences

- Building from source requires a C++ compiler (`clang++`, `g++`, or MSVC Build Tools).
- Windows GNU/MinGW builds require the `-D__LP64__` `CFLAGS` workaround in `.cargo/config.toml` for upstream `fdk-aac-sys`.
