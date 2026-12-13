# Live Pause disconnects and reconnects at the live edge

Pausing playback cancels the active **Playback Session**, bumps the session ID, and clears the audio buffer; resuming starts a fresh **Playback Session** for the same **Station** (`src/audio/engine.rs`). Live radio servers drop stalled consumers and buffered audio quickly goes stale, so reconnecting live on resume avoids silent failures and delayed playback.

## Considered Options

- **Mute/freeze output while keeping the HTTP socket open**: causes server-side read timeouts, buffer overflow, or replaying minutes-old audio upon resume.

## Consequences

- Resuming incurs a short buffering phase (including HLS playlist/segment fetch or ICY reconnect) and resets elapsed playback continuity to live broadcast time.
