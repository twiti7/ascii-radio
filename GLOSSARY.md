# ASCII Radio

Domain language for the terminal internet radio player—covering saved stations, live stream playback, health recovery, and terminal visualization.

## Language

### Stations & Persistence

**Station**:
A saved internet radio entry with a name, stream URL, country, genre, format badge, and favorite flag, persisted in the **Station Store**.
_Avoid_: Channel, preset, bookmark

**Station Store**:
The persistent library holding the user's **Stations** and **Preferences**, located either beside the executable in portable mode or in the OS user configuration directory.
_Avoid_: Config file, playlist file, database

**Preferences**:
Saved user settings—color theme, **Visualizer Mode**, banner font style, volume, mute state, equalizer and loudness settings, and last-played **Station**—stored in the **Station Store**.
_Avoid_: Options, profile, app config

### Playback & Streaming

**Playback Session**:
A single listening lifecycle for one **Station**, spanning **Source Resolution**, decoding, and audio output until stopped, switched, paused, or recovered.
_Avoid_: Connection, stream job, worker

**Source Resolution**:
The step of following playlist indirection (PLS, M3U, XSPF, or HLS master variant selection) to obtain a playable audio stream or HLS media playlist.
_Avoid_: URL parsing, probing

**ICY Stream**:
An HTTP, Shoutcast, or Icecast audio stream carrying inline track-title metadata at fixed byte intervals alongside station headers.
_Avoid_: Raw stream, HTTP audio

**Live Pause**:
Pausing a **Playback Session** by disconnecting from the stream and clearing buffered audio so resuming reconnects at the live edge rather than replaying stale audio.
_Avoid_: Buffer pause, suspend

**Output Watchdog**:
The background health monitor that detects stalled audio output, device errors, or host sleep/wake jumps and triggers device reopening and **Playback Session** recovery.
_Avoid_: Retry loop, reconnect timer

**Probe**:
A headless diagnostic run that performs **Source Resolution** and decodes initial audio to verify a **Station** without opening the terminal UI or audio output.
_Avoid_: Ping, health check

### Presentation

**Visualizer Mode**:
One of the six terminal audio visualization styles (`Spectrum Bars`, `Stereo VU Meter`, `Mirror Spectrum`, `Retro LED EQ`, `Wave + Mini VU`, `Eco Minimal`) driven by audible output.
_Avoid_: Meter, graph, view mode

**Eco Mode**:
Low-CPU presentation using the `Eco Minimal` **Visualizer Mode**, omitting frequency-spectrum analysis and lowering the terminal refresh rate.
_Avoid_: Quiet mode, minimal UI
