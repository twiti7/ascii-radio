# Use standard OS threads and synchronous HTTP instead of an async runtime

We use blocking `ureq` HTTP calls and dedicated `std::thread` workers (`src/audio/engine.rs`, `src/audio/hls.rs`, `src/audio/icy.rs`) rather than introducing `tokio` and `reqwest`. Decoding (`symphonia::Read`) and audio output (`cpal`) are synchronous, and avoiding an async runtime keeps the stripped release binary around ~3 MB with minimal CPU and memory overhead.

## Considered Options

- **`tokio` + `reqwest`**: familiar ecosystem defaults, but adds binary size and forces async-to-blocking bridges around Symphonia's `Read` trait and `cpal`'s `!Send` stream.

## Consequences

- Switching stations detaches the previous session thread after setting its cancellation `AtomicBool`, so UI responsiveness never waits on a hung remote socket.
