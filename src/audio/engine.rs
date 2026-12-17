use crate::audio::eq::EqConfig;
use crate::audio::hls::{
    is_fmp4_playlist, resolve_hls_media, run_fmp4_hls_loop, sleep_cancelable,
    start_continuous_hls_feeder, ContinuousHlsFeed,
};
use crate::audio::icy::{open_icy_stream, IcyDemuxReader};
use crate::audio::output::{AudioOutput, AudioSink, OutputWatchdog, RecoveryAction, VisRing};
use crate::audio::playlist::{resolve_stream_source, ResolvedSource};
use crate::audio::resampler::SincResampler;
use crate::stations::Station;
use std::io::{self, Cursor, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use symphonia::core::audio::{SampleBuffer, SignalSpec};
use symphonia::core::codecs::{
    CodecType, DecoderOptions, CODEC_TYPE_AAC, CODEC_TYPE_ALAC, CODEC_TYPE_FLAC, CODEC_TYPE_MP1,
    CODEC_TYPE_MP2, CODEC_TYPE_MP3, CODEC_TYPE_NULL, CODEC_TYPE_VORBIS,
};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSourceStream, ReadOnlySource};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Stopped,
    Buffering,
    Playing,
    Paused,
    Reconnecting,
    #[allow(dead_code)]
    Error,
}

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    StateChanged(PlaybackState),
    Metadata {
        icy_genre: Option<String>,
        icy_br: Option<u32>,
    },
    TrackTitle(String),
    AudioInfo {
        codec: String,
        sample_rate: u32,
        channels: u16,
    },
    BitrateUpdate(u32),
    StationNameDiscovered {
        url: String,
        name: String,
    },
    OutputDeviceChanged {
        sample_rate: u32,
        format_label: String,
        device_name: String,
    },
    Error(String),
}

enum PlayerCommand {
    Play(Station),
    Stop,
    TogglePause,
    SetVolume(f32),
    SetEq(EqConfig),
    SetMute(bool),
    Shutdown,
}

struct TaggedEvent {
    session_id: Option<u64>,
    event: PlayerEvent,
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub icy_name: Option<String>,
    pub track_title: Option<String>,
    pub bitrate_kbps: Option<u32>,
    pub protocol: String,
}

pub struct PlayerHandle {
    cmd_tx: mpsc::Sender<PlayerCommand>,
    event_rx: mpsc::Receiver<TaggedEvent>,
    sink: Arc<AudioSink>,
    vis_ring: Arc<Mutex<VisRing>>,
    volume: Arc<Mutex<f32>>,
    muted: Arc<AtomicBool>,
}

impl Default for PlayerHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl PlayerHandle {
    pub fn new() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<PlayerCommand>();
        let (event_tx, event_rx) = mpsc::channel::<TaggedEvent>();
        let (init_tx, init_rx) = mpsc::sync_channel::<Arc<AudioSink>>(1);

        thread::spawn(move || {
            // Keep `AudioOutput` (and its `!Send` cpal::Stream) pinned to this coordinator thread
            let mut output = AudioOutput::new();
            let sink = output.sink();
            let _ = init_tx.send(Arc::clone(&sink));

            let mut active_cancel: Option<Arc<AtomicBool>> = None;
            let mut active_station: Option<Station> = None;
            let mut watchdog = OutputWatchdog::new(
                SystemTime::now(),
                sink.is_device_available(),
                sink.callback_ticks(),
            );
            let mut last_health_check = Instant::now();

            let start_session = |station: Station, active_cancel: &mut Option<Arc<AtomicBool>>| {
                if let Some(c) = active_cancel.take() {
                    c.store(true, Ordering::Release);
                }
                let session_id = sink.start_new_session();
                sink.clear_buffer();
                sink.set_paused(false);

                let cancel = Arc::new(AtomicBool::new(false));
                *active_cancel = Some(Arc::clone(&cancel));
                let sink_clone = Arc::clone(&sink);
                let tx_clone = event_tx.clone();
                // Detach thread so switching stations is instantaneous even if a remote host hangs
                thread::spawn(move || {
                    run_station_session(station, sink_clone, tx_clone, session_id, cancel);
                });
            };

            let try_reopen = |output: &mut AudioOutput, watchdog: &mut OutputWatchdog| {
                let ok = output.reopen().is_ok();
                watchdog.record_reopen_result(ok, sink.callback_ticks());
                if ok {
                    let _ = event_tx.send(TaggedEvent {
                        session_id: None,
                        event: PlayerEvent::OutputDeviceChanged {
                            sample_rate: sink.sample_rate(),
                            format_label: sink.output_format_label(),
                            device_name: sink.output_device_name(),
                        },
                    });
                }
            };

            loop {
                match cmd_rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(cmd) => match cmd {
                        PlayerCommand::Play(station) => {
                            if !sink.is_device_available() || sink.has_stream_error() {
                                try_reopen(&mut output, &mut watchdog);
                            }
                            active_station = Some(station.clone());
                            start_session(station, &mut active_cancel);
                        }
                        PlayerCommand::Stop => {
                            active_station = None;
                            if let Some(c) = active_cancel.take() {
                                c.store(true, Ordering::Release);
                            }
                            sink.start_new_session();
                            sink.clear_buffer();
                            sink.set_paused(false);
                            let _ = event_tx.send(TaggedEvent {
                                session_id: None,
                                event: PlayerEvent::StateChanged(PlaybackState::Stopped),
                            });
                        }
                        PlayerCommand::TogglePause => {
                            if active_station.is_none() {
                                sink.set_paused(false);
                            } else {
                                let next = !sink.is_paused();
                                if next {
                                    sink.set_paused(true);
                                    if let Some(c) = active_cancel.take() {
                                        c.store(true, Ordering::Release);
                                    }
                                    sink.start_new_session();
                                    sink.clear_buffer();
                                    let _ = event_tx.send(TaggedEvent {
                                        session_id: None,
                                        event: PlayerEvent::StateChanged(PlaybackState::Paused),
                                    });
                                } else {
                                    if !sink.is_device_available() || sink.has_stream_error() {
                                        try_reopen(&mut output, &mut watchdog);
                                    }
                                    if let Some(st) = active_station.clone() {
                                        start_session(st, &mut active_cancel);
                                    }
                                }
                            }
                        }
                        PlayerCommand::SetEq(eq) => sink.set_eq(eq.active_bands(), eq.loudness),
                        PlayerCommand::SetVolume(v) => {
                            sink.set_volume(v);
                        }
                        PlayerCommand::SetMute(m) => {
                            sink.set_muted(m);
                        }
                        PlayerCommand::Shutdown => {
                            if let Some(c) = active_cancel.take() {
                                c.store(true, Ordering::Release);
                            }
                            sink.start_new_session();
                            sink.clear_buffer();
                            break;
                        }
                    },
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }

                if last_health_check.elapsed() >= Duration::from_millis(250) {
                    last_health_check = Instant::now();
                    let playback_active = active_station.is_some() && !sink.is_paused();
                    match watchdog.poll(
                        SystemTime::now(),
                        sink.is_device_available(),
                        sink.has_stream_error(),
                        sink.callback_ticks(),
                        playback_active,
                    ) {
                        RecoveryAction::None => {}
                        RecoveryAction::ReopenAudio => {
                            try_reopen(&mut output, &mut watchdog);
                        }
                        RecoveryAction::SystemWakeRecover => {
                            try_reopen(&mut output, &mut watchdog);
                            if !sink.is_paused() {
                                if let Some(st) = active_station.clone() {
                                    start_session(st, &mut active_cancel);
                                }
                            }
                        }
                    }
                }
            }
            drop(output);
        });

        let sink = init_rx
            .recv()
            .unwrap_or_else(|_| AudioOutput::headless_fallback().sink());
        let vis_ring = Arc::clone(sink.vis_ring());
        let initial_vol = sink.volume();
        let volume_cache = Arc::new(Mutex::new(initial_vol));
        let muted_cache = Arc::new(AtomicBool::new(false));

        Self {
            cmd_tx,
            event_rx,
            sink,
            vis_ring,
            volume: volume_cache,
            muted: muted_cache,
        }
    }

    pub fn play(&self, station: Station) {
        let _ = self.cmd_tx.send(PlayerCommand::Play(station));
    }

    pub fn stop(&self) {
        let _ = self.cmd_tx.send(PlayerCommand::Stop);
    }

    pub fn toggle_pause(&self) {
        let _ = self.cmd_tx.send(PlayerCommand::TogglePause);
    }

    pub fn set_volume(&self, v: f32) {
        let clamped = v.clamp(0.0, 1.5);
        if let Ok(mut guard) = self.volume.lock() {
            *guard = clamped;
        }
        let _ = self.cmd_tx.send(PlayerCommand::SetVolume(clamped));
    }

    pub fn adjust_volume(&self, delta: f32) {
        let cur = self.volume();
        self.set_volume(cur + delta);
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
        let _ = self.cmd_tx.send(PlayerCommand::SetMute(muted));
    }

    pub fn toggle_mute(&self) {
        let next = !self.muted.load(Ordering::Relaxed);
        self.set_muted(next);
    }

    #[cfg(test)]
    pub(crate) fn sink_loudness(&self) -> bool {
        self.sink.is_eq_loudness()
    }

    pub fn set_eq(&self, eq: EqConfig) {
        let _ = self.cmd_tx.send(PlayerCommand::SetEq(eq));
    }

    pub fn volume(&self) -> f32 {
        self.volume.lock().map(|g| *g).unwrap_or(1.0)
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn device_sample_rate(&self) -> u32 {
        self.sink.sample_rate()
    }

    pub fn output_format_label(&self) -> String {
        self.sink.output_format_label()
    }

    pub fn output_device_name(&self) -> String {
        self.sink.output_device_name()
    }

    pub fn vis_ring(&self) -> &Arc<Mutex<VisRing>> {
        &self.vis_ring
    }

    pub fn try_recv_event(&self) -> Option<PlayerEvent> {
        loop {
            match self.event_rx.try_recv() {
                Ok(TaggedEvent {
                    session_id: Some(sid),
                    event,
                }) => {
                    if sid == self.sink.active_session() {
                        return Some(event);
                    }
                }
                Ok(TaggedEvent {
                    session_id: None,
                    event,
                }) => return Some(event),
                Err(_) => return None,
            }
        }
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.send(PlayerCommand::Shutdown);
    }
}

impl Drop for PlayerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn build_http_agent() -> ureq::Agent {
    let builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(12))
        .timeout_write(Duration::from_secs(8))
        .redirects(5);

    #[cfg(windows)]
    let builder = match ureq::native_tls::TlsConnector::new() {
        Ok(tls) => builder.tls_connector(Arc::new(tls)),
        Err(_) => builder,
    };

    builder.build()
}

#[inline]
fn send_if_active(
    tx: &mpsc::Sender<TaggedEvent>,
    cancel: &AtomicBool,
    session_id: u64,
    event: PlayerEvent,
) {
    if !cancel.load(Ordering::Acquire) {
        let _ = tx.send(TaggedEvent {
            session_id: Some(session_id),
            event,
        });
    }
}

fn run_station_session(
    station: Station,
    output: Arc<AudioSink>,
    event_tx: mpsc::Sender<TaggedEvent>,
    session_id: u64,
    cancel: Arc<AtomicBool>,
) {
    let mut backoff_secs = 1_u64;
    let mut ever_connected = false;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return;
        }

        let agent = build_http_agent();

        send_if_active(
            &event_tx,
            &cancel,
            session_id,
            PlayerEvent::StateChanged(if ever_connected {
                PlaybackState::Reconnecting
            } else {
                PlaybackState::Buffering
            }),
        );

        let session_start = Instant::now();
        let res = play_once(&agent, &station, &output, &event_tx, session_id, &cancel);

        if cancel.load(Ordering::Relaxed) {
            return;
        }

        output.clear_buffer_for_session(session_id);

        match res {
            Ok(()) => {
                // Stream ended cleanly (rare for live radio); reconnect gently
                ever_connected = true;
                backoff_secs = 1;
            }
            Err(err) => {
                send_if_active(&event_tx, &cancel, session_id, PlayerEvent::Error(err));
                if session_start.elapsed() > Duration::from_secs(20) {
                    backoff_secs = 1;
                    ever_connected = true;
                }
            }
        }

        send_if_active(
            &event_tx,
            &cancel,
            session_id,
            PlayerEvent::StateChanged(PlaybackState::Reconnecting),
        );
        sleep_cancelable(Duration::from_secs(backoff_secs), &cancel);
        backoff_secs = (backoff_secs * 2).min(8);
    }
}

fn play_once(
    agent: &ureq::Agent,
    station: &Station,
    output: &AudioSink,
    event_tx: &mpsc::Sender<TaggedEvent>,
    session_id: u64,
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    let resolved = resolve_stream_source(agent, &station.url)?;
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    let bytes_counter = Arc::new(AtomicU64::new(0));

    match resolved {
        ResolvedSource::DirectStream { url, title_hint } => {
            if let Some(t) = title_hint {
                send_if_active(event_tx, cancel, session_id, PlayerEvent::TrackTitle(t));
            }

            let icy = open_icy_stream(agent, &url, cancel)?;
            if let Some(name) = &icy.headers.name {
                send_if_active(
                    event_tx,
                    cancel,
                    session_id,
                    PlayerEvent::StationNameDiscovered {
                        url: station.url.clone(),
                        name: name.clone(),
                    },
                );
            }
            send_if_active(
                event_tx,
                cancel,
                session_id,
                PlayerEvent::Metadata {
                    icy_genre: icy.headers.genre.clone(),
                    icy_br: icy.headers.bitrate_kbps,
                },
            );

            let hint = hint_from_mime_and_url(icy.headers.content_type.as_deref(), &icy.final_url);
            let tx_title = event_tx.clone();
            let cancel_title = Arc::clone(cancel);
            let demux = IcyDemuxReader::new(
                icy.reader,
                icy.headers.metaint,
                Arc::clone(cancel),
                Some(Arc::clone(&bytes_counter)),
                move |title| {
                    send_if_active(
                        &tx_title,
                        &cancel_title,
                        session_id,
                        PlayerEvent::TrackTitle(title),
                    );
                },
            );

            let aligned = SyncAlignReader::new(demux);
            decode_continuous_stream(
                Box::new(aligned),
                hint,
                output,
                event_tx,
                session_id,
                cancel,
                &bytes_counter,
            )
        }
        ResolvedSource::HlsPlaylist { url, content } => {
            let (media_url, playlist) = resolve_hls_media(agent, &url, &content, cancel)?;
            if is_fmp4_playlist(&playlist) {
                let mut resampler = SincResampler::new(output.sample_rate());
                let mut reported_info: Option<(String, u32, u16)> = None;
                let tx_title = event_tx.clone();
                let cancel_title = Arc::clone(cancel);
                let mut last_br_check = Instant::now();
                let mut last_bytes = 0_u64;

                run_fmp4_hls_loop(
                    agent,
                    &media_url,
                    playlist,
                    cancel,
                    &bytes_counter,
                    move |title| {
                        send_if_active(
                            &tx_title,
                            &cancel_title,
                            session_id,
                            PlayerEvent::TrackTitle(title),
                        );
                    },
                    |chunk| {
                        if cancel.load(Ordering::Relaxed) {
                            return Ok(());
                        }
                        let mut hint = Hint::new();
                        hint.with_extension("mp4");
                        let source = ReadOnlySource::new(Cursor::new(chunk));
                        let mss = MediaSourceStream::new(Box::new(source), Default::default());
                        let probed = crate::audio::aac::get_probe_registry()
                            .format(
                                &hint,
                                mss,
                                &FormatOptions::default(),
                                &MetadataOptions::default(),
                            )
                            .map_err(|e| format!("fMP4 probe failed: {e}"))?;

                        let mut format = probed.format;
                        let track = format
                            .tracks()
                            .iter()
                            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
                            .ok_or_else(|| "No audio track in HLS fMP4 segment".to_string())?
                            .clone();

                        let core_sr = track.codec_params.sample_rate.unwrap_or(0);
                        if reported_info.is_none() {
                            let sr = core_sr.max(8000);
                            let ch = track
                                .codec_params
                                .channels
                                .map(|c| c.count() as u16)
                                .unwrap_or(2);
                            let init_codec =
                                format!("{} (HLS)", codec_label(track.codec_params.codec));
                            send_if_active(
                                event_tx,
                                cancel,
                                session_id,
                                PlayerEvent::AudioInfo {
                                    codec: init_codec.clone(),
                                    sample_rate: sr,
                                    channels: ch,
                                },
                            );
                            send_if_active(
                                event_tx,
                                cancel,
                                session_id,
                                PlayerEvent::StateChanged(if output.is_paused() {
                                    PlaybackState::Paused
                                } else {
                                    PlaybackState::Playing
                                }),
                            );
                            reported_info = Some((init_codec, sr, ch));
                        }

                        let mut decoder = crate::audio::aac::get_codec_registry()
                            .make(&track.codec_params, &DecoderOptions::default())
                            .map_err(|e| format!("Decoder init failed: {e}"))?;
                        let mut sample_buf: Option<SampleBuffer<f32>> = None;
                        let mut last_spec: Option<SignalSpec> = None;

                        loop {
                            if cancel.load(Ordering::Relaxed) {
                                return Ok(());
                            }
                            let packet = match format.next_packet() {
                                Ok(p) => p,
                                Err(SymphoniaError::IoError(ref e))
                                    if e.kind() == io::ErrorKind::UnexpectedEof =>
                                {
                                    break;
                                }
                                Err(SymphoniaError::ResetRequired) => {
                                    decoder.reset();
                                    continue;
                                }
                                Err(_) => break,
                            };
                            if packet.track_id() != track.id {
                                continue;
                            }
                            if let Ok(decoded) = decoder.decode(&packet) {
                                if let Some((actual_sr, actual_ch)) = push_decoded_to_output(
                                    decoded,
                                    &mut sample_buf,
                                    &mut last_spec,
                                    &mut resampler,
                                    output,
                                    session_id,
                                    cancel,
                                ) {
                                    let actual_codec = effective_codec_label(
                                        track.codec_params.codec,
                                        core_sr,
                                        actual_sr,
                                        " (HLS)",
                                    );
                                    let next_info = (actual_codec.clone(), actual_sr, actual_ch);
                                    if reported_info.as_ref() != Some(&next_info) {
                                        reported_info = Some(next_info);
                                        send_if_active(
                                            event_tx,
                                            cancel,
                                            session_id,
                                            PlayerEvent::AudioInfo {
                                                codec: actual_codec,
                                                sample_rate: actual_sr,
                                                channels: actual_ch,
                                            },
                                        );
                                    }
                                }
                            }
                        }

                        if last_br_check.elapsed() >= Duration::from_secs(3) {
                            let cur = bytes_counter.load(Ordering::Relaxed);
                            let delta = cur.saturating_sub(last_bytes);
                            let secs = last_br_check.elapsed().as_secs_f64();
                            if secs > 0.0 && delta > 0 {
                                let kbps = ((delta as f64 * 8.0) / secs / 1000.0).round() as u32;
                                send_if_active(
                                    event_tx,
                                    cancel,
                                    session_id,
                                    PlayerEvent::BitrateUpdate(kbps),
                                );
                            }
                            last_bytes = cur;
                            last_br_check = Instant::now();
                        }

                        Ok(())
                    },
                )
            } else {
                let tx_title = event_tx.clone();
                let cancel_title = Arc::clone(cancel);
                let ContinuousHlsFeed {
                    reader,
                    hint_ext,
                    stop,
                    feeder_handle,
                } = start_continuous_hls_feeder(
                    agent.clone(),
                    media_url,
                    playlist,
                    Arc::clone(cancel),
                    Arc::clone(&bytes_counter),
                    move |title| {
                        send_if_active(
                            &tx_title,
                            &cancel_title,
                            session_id,
                            PlayerEvent::TrackTitle(title),
                        );
                    },
                );
                let mut hint = Hint::new();
                if let Some(ext) = hint_ext {
                    hint.with_extension(&ext);
                }
                let aligned = SyncAlignReader::new(reader);
                let res = decode_continuous_stream(
                    Box::new(aligned),
                    hint,
                    output,
                    event_tx,
                    session_id,
                    cancel,
                    &bytes_counter,
                );
                stop.store(true, Ordering::Relaxed);
                let _ = feeder_handle.join();
                res
            }
        }
    }
}

fn decode_continuous_stream(
    reader: Box<dyn Read + Send>,
    hint: Hint,
    output: &AudioSink,
    event_tx: &mpsc::Sender<TaggedEvent>,
    session_id: u64,
    cancel: &Arc<AtomicBool>,
    bytes_counter: &AtomicU64,
) -> Result<(), String> {
    // Record initial probe bytes lazily on-demand so if the hinted probe fails we can rewind and re-probe without hint
    let shared = SharedPreloadReader::new(reader, 24 * 1024);

    let mss = MediaSourceStream::new(
        Box::new(ReadOnlySource::new(shared.clone())),
        Default::default(),
    );
    let probed = match crate::audio::aac::get_probe_registry().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    ) {
        Ok(p) => {
            shared.finish_recording();
            p
        }
        Err(first_err) => {
            shared.rewind_preload();
            let mss_retry = MediaSourceStream::new(
                Box::new(ReadOnlySource::new(shared.clone())),
                Default::default(),
            );
            let p = crate::audio::aac::get_probe_registry()
                .format(
                    &Hint::new(),
                    mss_retry,
                    &FormatOptions::default(),
                    &MetadataOptions::default(),
                )
                .map_err(|second_err| {
                    format!("Unsupported or unreadable stream format ({first_err} / {second_err})")
                })?;
            shared.finish_recording();
            p
        }
    };
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| "No supported audio track found in stream".to_string())?
        .clone();

    let track_id = track.id;
    let core_sr = track.codec_params.sample_rate.unwrap_or(0);
    let sample_rate = if core_sr > 0 { core_sr } else { 44_100 };
    let channels = track
        .codec_params
        .channels
        .map(|c| c.count() as u16)
        .unwrap_or(2);
    let codec_name = codec_label(track.codec_params.codec).to_string();
    let mut reported_info = (codec_name.clone(), sample_rate, channels);

    send_if_active(
        event_tx,
        cancel,
        session_id,
        PlayerEvent::AudioInfo {
            codec: codec_name,
            sample_rate,
            channels,
        },
    );
    send_if_active(
        event_tx,
        cancel,
        session_id,
        PlayerEvent::StateChanged(if output.is_paused() {
            PlaybackState::Paused
        } else {
            PlaybackState::Playing
        }),
    );

    let mut decoder = crate::audio::aac::get_codec_registry()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("Failed to create audio decoder: {e}"))?;

    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut last_spec: Option<SignalSpec> = None;
    let mut resampler = SincResampler::new(output.sample_rate());
    let mut consecutive_decode_errors = 0_u32;
    let mut last_br_check = Instant::now();
    let mut last_bytes = bytes_counter.load(Ordering::Relaxed);

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }

        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(ref e))
                if e.kind() == io::ErrorKind::UnexpectedEof
                    || e.kind() == io::ErrorKind::Interrupted =>
            {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                return Err("Stream connection ended".to_string());
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(e) => return Err(format!("Demux error: {e}")),
        };

        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(decoded) => {
                consecutive_decode_errors = 0;
                if let Some((actual_sr, actual_ch)) = push_decoded_to_output(
                    decoded,
                    &mut sample_buf,
                    &mut last_spec,
                    &mut resampler,
                    output,
                    session_id,
                    cancel,
                ) {
                    let actual_codec =
                        effective_codec_label(track.codec_params.codec, core_sr, actual_sr, "");
                    let next_info = (actual_codec.clone(), actual_sr, actual_ch);
                    if reported_info != next_info {
                        reported_info = next_info;
                        send_if_active(
                            event_tx,
                            cancel,
                            session_id,
                            PlayerEvent::AudioInfo {
                                codec: actual_codec,
                                sample_rate: actual_sr,
                                channels: actual_ch,
                            },
                        );
                    }
                }
            }
            Err(SymphoniaError::DecodeError(_)) => {
                consecutive_decode_errors += 1;
                if consecutive_decode_errors > 50 {
                    return Err("Too many consecutive audio decode errors".to_string());
                }
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
            }
            Err(e) => return Err(format!("Decode fatal error: {e}")),
        }

        if last_br_check.elapsed() >= Duration::from_secs(2) {
            let cur = bytes_counter.load(Ordering::Relaxed);
            let delta = cur.saturating_sub(last_bytes);
            let secs = last_br_check.elapsed().as_secs_f64();
            if secs > 0.0 && delta > 0 {
                let kbps = ((delta as f64 * 8.0) / secs / 1000.0).round() as u32;
                send_if_active(
                    event_tx,
                    cancel,
                    session_id,
                    PlayerEvent::BitrateUpdate(kbps),
                );
            }
            last_bytes = cur;
            last_br_check = Instant::now();
        }
    }
}

fn push_decoded_to_output(
    decoded: symphonia::core::audio::AudioBufferRef<'_>,
    sample_buf: &mut Option<SampleBuffer<f32>>,
    last_spec: &mut Option<SignalSpec>,
    resampler: &mut SincResampler,
    output: &AudioSink,
    session_id: u64,
    cancel: &AtomicBool,
) -> Option<(u32, u16)> {
    let spec = *decoded.spec();
    let frames = decoded.frames();
    if frames == 0 {
        return None;
    }
    let ch = spec.channels.count();
    let needed = frames * ch;
    let recreate = match sample_buf {
        Some(sb) => sb.capacity() < needed || *last_spec != Some(spec),
        None => true,
    };
    if recreate {
        *sample_buf = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
        *last_spec = Some(spec);
    }

    let sb = sample_buf.as_mut().unwrap();
    sb.copy_interleaved_ref(decoded);
    let src = sb.samples();
    let target_rate = output.sample_rate();
    if resampler.out_rate() != target_rate {
        resampler.set_out_rate(target_rate);
    }
    let stereo = resampler.convert_to_stereo(src, spec.rate, ch);
    output.push_samples_for_session(stereo, session_id, cancel);
    Some((spec.rate, ch as u16))
}

/// Scans up to 8 KB at the start of raw MP3/ADTS streams for a valid frame sync header (`0xFF 0xE0+`
/// or `ID3` / `OggS` / `fLaC`) so streams joined mid-frame probe cleanly.
struct SyncAlignReader<R: Read> {
    inner: R,
    prefix: Vec<u8>,
    prefix_pos: usize,
    aligned: bool,
}

impl<R: Read> SyncAlignReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            prefix: Vec::new(),
            prefix_pos: 0,
            aligned: false,
        }
    }

    fn align_if_needed(&mut self) -> io::Result<()> {
        if self.aligned {
            return Ok(());
        }
        self.aligned = true;

        let mut probe_buf = vec![0u8; 8192];
        let mut filled = 0;
        while filled < 2048 {
            match self.inner.read(&mut probe_buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(e),
                Err(e) => {
                    if filled == 0 {
                        return Err(e);
                    }
                    break;
                }
            }
        }
        let slice = &probe_buf[..filled];
        if slice.is_empty() {
            return Ok(());
        }

        // Preserve known container magic headers directly
        if slice.starts_with(b"OggS")
            || slice.starts_with(b"fLaC")
            || slice.starts_with(b"RIFF")
            || slice.starts_with(b"ID3")
            || (slice.len() >= 8 && &slice[4..8] == b"ftyp")
        {
            self.prefix = slice.to_vec();
            return Ok(());
        }

        // Scan for ADTS (0xFFFx) or MPEG audio sync (0xFFE0+)
        for i in 0..slice.len().saturating_sub(3) {
            if slice[i] == 0xFF && (slice[i + 1] & 0xE0) == 0xE0 {
                // Verify plausible MPEG/ADTS header (not 0xFF 0xFF padding)
                if slice[i + 1] != 0xFF {
                    self.prefix = slice[i..].to_vec();
                    return Ok(());
                }
            }
        }

        self.prefix = slice.to_vec();
        Ok(())
    }
}

impl<R: Read> Read for SyncAlignReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.align_if_needed()?;
        if self.prefix_pos < self.prefix.len() {
            let n = out.len().min(self.prefix.len() - self.prefix_pos);
            out[..n].copy_from_slice(&self.prefix[self.prefix_pos..self.prefix_pos + n]);
            self.prefix_pos += n;
            return Ok(n);
        }
        self.inner.read(out)
    }
}

/// Records initial probe bytes lazily (up to `limit`) so a failed hinted probe can rewind and retry without pre-buffering upfront.
#[derive(Clone)]
struct SharedPreloadReader {
    inner: Arc<Mutex<PreloadReader>>,
}

struct PreloadReader {
    inner: Box<dyn Read + Send>,
    buf: Vec<u8>,
    pos: usize,
    limit: usize,
    recording: bool,
}

impl SharedPreloadReader {
    fn new(inner: Box<dyn Read + Send>, limit: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(PreloadReader {
                inner,
                buf: Vec::new(),
                pos: 0,
                limit,
                recording: true,
            })),
        }
    }

    fn finish_recording(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.recording = false;
            if guard.pos >= guard.buf.len() {
                guard.buf.clear();
                guard.buf.shrink_to_fit();
                guard.pos = 0;
            }
        }
    }

    fn rewind_preload(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.pos = 0;
            guard.recording = false;
        }
    }
}

impl Read for SharedPreloadReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| io::Error::other("PreloadReader lock poisoned"))?;
        if guard.pos < guard.buf.len() {
            let n = out.len().min(guard.buf.len() - guard.pos);
            out[..n].copy_from_slice(&guard.buf[guard.pos..guard.pos + n]);
            guard.pos += n;
            if !guard.recording && guard.pos >= guard.buf.len() {
                guard.buf.clear();
                guard.buf.shrink_to_fit();
                guard.pos = 0;
            }
            return Ok(n);
        }
        let n = guard.inner.read(out)?;
        if n > 0 && guard.recording && guard.buf.len() < guard.limit {
            let take = n.min(guard.limit - guard.buf.len());
            guard.buf.extend_from_slice(&out[..take]);
            guard.pos = guard.buf.len();
        }
        Ok(n)
    }
}

fn hint_from_mime_and_url(mime: Option<&str>, url: &str) -> Hint {
    let mut hint = Hint::new();
    if let Some(ct) = mime {
        hint.mime_type(ct);
        match ct {
            "audio/mpeg" | "audio/mp3" => {
                hint.with_extension("mp3");
            }
            "audio/aac" | "audio/aacp" => {
                hint.with_extension("aac");
            }
            "audio/ogg" | "application/ogg" => {
                hint.with_extension("ogg");
            }
            "audio/flac" | "audio/x-flac" => {
                hint.with_extension("flac");
            }
            "audio/mp4" | "audio/x-m4a" => {
                hint.with_extension("mp4");
            }
            _ => {}
        }
    }
    let path_lower = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if path_lower.ends_with(".mp3") {
        hint.with_extension("mp3");
    } else if path_lower.ends_with(".aac") || path_lower.ends_with(".aacp") {
        hint.with_extension("aac");
    } else if path_lower.ends_with(".ogg") || path_lower.ends_with(".oga") {
        hint.with_extension("ogg");
    } else if path_lower.ends_with(".flac") {
        hint.with_extension("flac");
    } else if path_lower.ends_with(".m4a") || path_lower.ends_with(".mp4") {
        hint.with_extension("mp4");
    }
    hint
}

fn codec_label(codec: symphonia::core::codecs::CodecType) -> &'static str {
    match codec {
        CODEC_TYPE_MP3 => "MP3",
        CODEC_TYPE_MP2 => "MP2",
        CODEC_TYPE_MP1 => "MP1",
        CODEC_TYPE_AAC => "AAC",
        CODEC_TYPE_FLAC => "FLAC",
        CODEC_TYPE_VORBIS => "VORBIS",
        CODEC_TYPE_ALAC => "ALAC",
        _ => "PCM",
    }
}

fn effective_codec_label(codec: CodecType, core_sr: u32, decoded_sr: u32, suffix: &str) -> String {
    let base = if codec == CODEC_TYPE_AAC && core_sr > 0 && decoded_sr > core_sr {
        "HE-AAC"
    } else {
        codec_label(codec)
    };
    format!("{base}{suffix}")
}

/// Connect to a stream URL, resolve playlists/HLS/ICY, probe with Symphonia, and decode a few frames
/// to verify end-to-end playability (used by `--probe` and `--check-stations`).
pub fn probe_stream_url(url: &str) -> Result<ProbeResult, String> {
    let agent = build_http_agent();
    let cancel = Arc::new(AtomicBool::new(false));
    let resolved = resolve_stream_source(&agent, url)?;
    let bytes_counter = Arc::new(AtomicU64::new(0));

    match resolved {
        ResolvedSource::DirectStream {
            url: stream_url,
            title_hint,
        } => {
            let icy = open_icy_stream(&agent, &stream_url, &cancel)?;
            let hint = hint_from_mime_and_url(icy.headers.content_type.as_deref(), &icy.final_url);
            let mut found_title = title_hint;
            let demux = IcyDemuxReader::new(
                icy.reader,
                icy.headers.metaint,
                Arc::clone(&cancel),
                Some(Arc::clone(&bytes_counter)),
                |t| {
                    let _ = t;
                },
            );
            let aligned = SyncAlignReader::new(demux);
            let (codec, sr, ch) = probe_and_decode_frames(Box::new(aligned), hint)?;
            if found_title.is_none() {
                found_title = icy.headers.genre.clone();
            }
            Ok(ProbeResult {
                codec,
                sample_rate: sr,
                channels: ch,
                icy_name: icy.headers.name,
                track_title: found_title,
                bitrate_kbps: icy.headers.bitrate_kbps,
                protocol: if icy.headers.metaint.is_some() {
                    "ICY".to_string()
                } else {
                    "HTTP".to_string()
                },
            })
        }
        ResolvedSource::HlsPlaylist {
            url: hls_url,
            content,
        } => {
            let (media_url, playlist) = resolve_hls_media(&agent, &hls_url, &content, &cancel)?;
            let first_seg = playlist
                .segments
                .first()
                .ok_or_else(|| "HLS playlist has no segments".to_string())?
                .clone();

            if is_fmp4_playlist(&playlist) {
                let mut combined = Vec::new();
                if let Some(map_url) = &first_seg.map_url {
                    combined.extend_from_slice(&crate::audio::hls::fetch_bytes(&agent, map_url)?);
                }
                combined
                    .extend_from_slice(&crate::audio::hls::fetch_bytes(&agent, &first_seg.url)?);
                let mut hint = Hint::new();
                hint.with_extension("mp4");
                let (codec, sr, ch) =
                    probe_and_decode_frames(Box::new(Cursor::new(combined)), hint)?;
                Ok(ProbeResult {
                    codec,
                    sample_rate: sr,
                    channels: ch,
                    icy_name: None,
                    track_title: first_seg.title,
                    bitrate_kbps: None,
                    protocol: "HLS-fMP4".to_string(),
                })
            } else {
                let tx_bytes = crate::audio::hls::fetch_bytes(&agent, &first_seg.url)?;
                let path_lower = first_seg
                    .url
                    .split('?')
                    .next()
                    .unwrap_or(&first_seg.url)
                    .to_ascii_lowercase();
                let is_ts = path_lower.ends_with(".ts")
                    || crate::audio::mpegts::looks_like_mpegts(&tx_bytes);
                let clean = if is_ts {
                    let mut demux = crate::audio::mpegts::MpegTsAudioDemuxer::new();
                    let mut out = Vec::new();
                    demux.push(&tx_bytes, &mut out);
                    out
                } else {
                    crate::audio::hls::strip_leading_id3v2(&tx_bytes).to_vec()
                };
                let mut hint = Hint::new();
                if path_lower.ends_with(".mp3") {
                    hint.with_extension("mp3");
                } else if path_lower.ends_with(".aac") {
                    hint.with_extension("aac");
                }
                let _ = media_url;
                let (codec, sr, ch) = probe_and_decode_frames(
                    Box::new(SyncAlignReader::new(Cursor::new(clean))),
                    hint,
                )?;
                Ok(ProbeResult {
                    codec,
                    sample_rate: sr,
                    channels: ch,
                    icy_name: None,
                    track_title: first_seg.title,
                    bitrate_kbps: None,
                    protocol: if is_ts { "HLS-TS" } else { "HLS" }.to_string(),
                })
            }
        }
    }
}

fn probe_and_decode_frames(
    reader: Box<dyn Read + Send>,
    hint: Hint,
) -> Result<(String, u32, u16), String> {
    let shared = SharedPreloadReader::new(reader, 24 * 1024);

    let mss = MediaSourceStream::new(
        Box::new(ReadOnlySource::new(shared.clone())),
        Default::default(),
    );
    let probed = match crate::audio::aac::get_probe_registry().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    ) {
        Ok(p) => {
            shared.finish_recording();
            p
        }
        Err(first_err) => {
            shared.rewind_preload();
            let mss_retry = MediaSourceStream::new(
                Box::new(ReadOnlySource::new(shared.clone())),
                Default::default(),
            );
            let p = crate::audio::aac::get_probe_registry()
                .format(
                    &Hint::new(),
                    mss_retry,
                    &FormatOptions::default(),
                    &MetadataOptions::default(),
                )
                .map_err(|second_err| format!("Probe failed ({first_err} / {second_err})"))?;
            shared.finish_recording();
            p
        }
    };

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| "No audio track".to_string())?
        .clone();

    let core_sr = track.codec_params.sample_rate.unwrap_or(0);
    let mut actual_sr = if core_sr > 0 { core_sr } else { 44_100 };
    let mut actual_ch = track
        .codec_params
        .channels
        .map(|c| c.count() as u16)
        .unwrap_or(2);

    let mut decoder = crate::audio::aac::get_codec_registry()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("Decoder error: {e}"))?;

    // Decode at least 3 non-empty frames so FDK-AAC implicit SBR/PS detection settles
    let mut decoded_frames = 0_usize;
    for _ in 0..12 {
        match format.next_packet() {
            Ok(pkt) if pkt.track_id() == track.id => {
                if let Ok(decoded) = decoder.decode(&pkt) {
                    if decoded.frames() > 0 {
                        let spec = *decoded.spec();
                        actual_sr = spec.rate;
                        actual_ch = spec.channels.count() as u16;
                        decoded_frames += 1;
                        if decoded_frames >= 3 {
                            break;
                        }
                    }
                }
            }
            Ok(_) => continue,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
            }
            Err(e) => {
                if decoded_frames > 0 {
                    break;
                }
                return Err(format!("Packet read error: {e}"));
            }
        }
    }

    let codec = effective_codec_label(track.codec_params.codec, core_sr, actual_sr, "");
    Ok((codec, actual_sr, actual_ch))
}
