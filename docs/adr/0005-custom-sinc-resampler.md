# Implement a custom 32-tap Kaiser windowed-sinc resampler

We maintain a self-contained 32-tap Kaiser windowed-sinc resampler with 256-phase linear interpolation (`src/audio/resampler.rs`) rather than pulling in an external resampling crate. Radio streams arrive in variable-sized decoded packets whose sample rates often match the host audio device, so a small built-in resampler gives bit-exact stereo passthrough when rates match, click-free 32-frame overlap across packet boundaries, and a ~32 KB coefficient table with zero added dependencies.

## Considered Options

- **`rubato` or `samplerate`**: mature resampling libraries, but add dependency weight or native C bindings (`libsamplerate`) and require extra chunk-size buffering around variable Symphonia packet sizes.
- **Linear interpolation**: trivial to write, but introduces audible aliasing artifacts when converting 24 kHz / 44.1 kHz radio streams to 48 kHz devices.
