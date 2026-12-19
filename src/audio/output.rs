pub use crate::audio::eq::perceptual_gain;
use crate::audio::eq::{sanitize_bands, GraphicEq, EQ_BAND_COUNT};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, SampleRate, Stream, StreamConfig, SupportedStreamConfig};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct AudioDeviceInfo {
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
    pub sample_format: String,
    pub format_label: String,
}

/// Circular audio buffer sized for ~1.5 seconds of interleaved stereo f32 audio,
/// with ~180 ms startup pre-buffering so playback starts without crackles.
pub struct AudioRing {
    buf: Vec<f32>,
    read_pos: usize,
    write_pos: usize,
    len: usize,
    prebuffer_samples: usize,
    primed: bool,
}

impl AudioRing {
    pub fn new(capacity_samples: usize, prebuffer_samples: usize) -> Self {
        let cap = capacity_samples.max(4096);
        Self {
            buf: vec![0.0; cap],
            read_pos: 0,
            write_pos: 0,
            len: 0,
            prebuffer_samples: prebuffer_samples.min(cap / 2),
            primed: false,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.read_pos = 0;
        self.write_pos = 0;
        self.len = 0;
        self.primed = false;
    }

    pub fn reset_for_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(8000) as usize;
        let cap = (sr * 2 * 3 / 2).max(4096);
        let prebuffer = ((sr * 2 * 18) / 100).min(cap / 2);
        if self.buf.len() != cap {
            self.buf = vec![0.0; cap];
        }
        self.prebuffer_samples = prebuffer;
        self.clear();
    }

    #[inline]
    pub fn free(&self) -> usize {
        self.buf.len() - self.len
    }

    pub fn push_slice(&mut self, samples: &[f32]) -> usize {
        let count = samples.len().min(self.free());
        if count == 0 {
            return 0;
        }
        let cap = self.buf.len();
        let first = count.min(cap - self.write_pos);
        self.buf[self.write_pos..self.write_pos + first].copy_from_slice(&samples[..first]);
        let second = count - first;
        if second > 0 {
            self.buf[..second].copy_from_slice(&samples[first..count]);
        }
        self.write_pos = (self.write_pos + count) % cap;
        self.len += count;
        if !self.primed && self.len >= self.prebuffer_samples {
            self.primed = true;
        }
        count
    }

    pub fn pop_slice(&mut self, out: &mut [f32]) -> usize {
        if !self.primed {
            return 0;
        }
        let count = out.len().min(self.len);
        if count == 0 {
            return 0;
        }
        let cap = self.buf.len();
        let first = count.min(cap - self.read_pos);
        out[..first].copy_from_slice(&self.buf[self.read_pos..self.read_pos + first]);
        let second = count - first;
        if second > 0 {
            out[first..count].copy_from_slice(&self.buf[..second]);
        }
        self.read_pos = (self.read_pos + count) % cap;
        self.len -= count;
        count
    }
}

/// Circular stereo buffer populated inside the CPAL playback callback via `try_lock()`
/// so visualization always reflects audible output and never blocks the audio thread.
pub struct VisRing {
    buf: Vec<f32>,
    write_pos: usize,
}

impl VisRing {
    pub fn new(frames: usize) -> Self {
        Self {
            buf: vec![0.0; frames * 2],
            write_pos: 0,
        }
    }

    pub fn clear(&mut self) {
        self.buf.fill(0.0);
        self.write_pos = 0;
    }

    /// Push interleaved stereo samples (overwriting oldest samples).
    pub fn push_stereo(&mut self, samples: &[f32]) {
        let cap = self.buf.len();
        if cap == 0 || samples.is_empty() {
            return;
        }
        if samples.len() >= cap {
            let tail = &samples[samples.len() - cap..];
            self.buf.copy_from_slice(tail);
            self.write_pos = 0;
            return;
        }
        let first = samples.len().min(cap - self.write_pos);
        self.buf[self.write_pos..self.write_pos + first].copy_from_slice(&samples[..first]);
        let second = samples.len() - first;
        if second > 0 {
            self.buf[..second].copy_from_slice(&samples[first..]);
        }
        self.write_pos = (self.write_pos + samples.len()) % cap;
    }

    /// Copy the latest `out.len()` interleaved stereo samples in chronological order.
    pub fn copy_latest(&self, out: &mut [f32]) {
        let cap = self.buf.len();
        let n = out.len().min(cap);
        if n == 0 {
            return;
        }
        let start = (self.write_pos + cap - n) % cap;
        let first = n.min(cap - start);
        out[..first].copy_from_slice(&self.buf[start..start + first]);
        let second = n - first;
        if second > 0 {
            out[first..n].copy_from_slice(&self.buf[..second]);
        }
    }
}

#[derive(Clone)]
pub struct AudioSink {
    sample_rate: Arc<AtomicU32>,
    output_format_label: Arc<Mutex<String>>,
    output_device_name: Arc<Mutex<String>>,
    ring: Arc<Mutex<AudioRing>>,
    vis_ring: Arc<Mutex<VisRing>>,
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    active_session: Arc<AtomicU64>,
    device_available: Arc<AtomicBool>,
    stream_error: Arc<AtomicBool>,
    callback_ticks: Arc<AtomicU64>,
    underruns: Arc<AtomicU64>,
    reconnects: Arc<AtomicU64>,
    pub(super) hls: Arc<super::hls::HlsCounters>,
    audio_generation: Arc<AtomicU64>,
    eq_bands_bits: Arc<[AtomicU32; EQ_BAND_COUNT]>,
    eq_loudness: Arc<AtomicBool>,
    prepared_eq: Arc<Mutex<GraphicEq>>,
    eq_generation: Arc<AtomicU64>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AudioDiagnostics {
    pub buffered_percent: Option<usize>,
    pub underruns: u64,
    pub reconnects: u64,
    pub hls_retries: u64,
    pub hls_skipped: u64,
}

impl AudioSink {
    pub fn diagnostics(&self) -> AudioDiagnostics {
        AudioDiagnostics {
            buffered_percent: self
                .ring
                .try_lock()
                .ok()
                .map(|ring| ring.len() * 100 / ring.capacity()),
            underruns: self.underruns.load(Ordering::Relaxed),
            reconnects: self.reconnects.load(Ordering::Relaxed),
            hls_retries: self.hls.retries.load(Ordering::Relaxed),
            hls_skipped: self.hls.skipped.load(Ordering::Relaxed),
        }
    }

    pub(super) fn record_reconnect(&self) {
        self.reconnects.fetch_add(1, Ordering::Relaxed);
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate.load(Ordering::Acquire)
    }

    pub fn output_format_label(&self) -> String {
        self.output_format_label
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "HEADLESS".to_string())
    }

    pub fn output_device_name(&self) -> String {
        self.output_device_name
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "No audio device".to_string())
    }

    pub fn is_device_available(&self) -> bool {
        self.device_available.load(Ordering::Acquire)
    }

    pub fn has_stream_error(&self) -> bool {
        self.stream_error.load(Ordering::Acquire)
    }

    pub fn callback_ticks(&self) -> u64 {
        self.callback_ticks.load(Ordering::Acquire)
    }

    pub fn audio_generation(&self) -> u64 {
        self.audio_generation.load(Ordering::Acquire)
    }

    pub fn vis_ring(&self) -> &Arc<Mutex<VisRing>> {
        &self.vis_ring
    }

    pub fn start_new_session(&self) -> u64 {
        self.active_session.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn active_session(&self) -> u64 {
        self.active_session.load(Ordering::Acquire)
    }

    pub fn clear_buffer(&self) {
        if let Ok(mut ring) = self.ring.lock() {
            ring.clear();
        }
        if let Ok(mut vis) = self.vis_ring.lock() {
            vis.clear();
        }
    }

    pub fn clear_buffer_for_session(&self, session_id: u64) {
        if let Ok(mut ring) = self.ring.lock() {
            if self.active_session.load(Ordering::Acquire) != session_id {
                return;
            }
            ring.clear();
        }
        if let Ok(mut vis) = self.vis_ring.lock() {
            if self.active_session.load(Ordering::Acquire) != session_id {
                return;
            }
            vis.clear();
        }
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, vol: f32) {
        let clamped = vol.clamp(0.0, 1.5);
        if self.volume_bits.swap(clamped.to_bits(), Ordering::Relaxed) != clamped.to_bits() {
            let mut next = self.prepared_eq.lock().unwrap().clone();
            next.set_loudness_volume(clamped);
            self.publish_eq(next);
        }
    }

    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn set_eq_bands(&self, bands: [f32; EQ_BAND_COUNT]) {
        let clean = sanitize_bands(bands);
        for (slot, val) in self.eq_bands_bits.iter().zip(clean.iter()) {
            slot.store(val.to_bits(), Ordering::Relaxed);
        }
        self.prepare_eq();
    }

    pub fn set_eq(&self, bands: [f32; EQ_BAND_COUNT], loudness: bool) {
        let clean = sanitize_bands(bands);
        for (slot, val) in self.eq_bands_bits.iter().zip(clean.iter()) {
            slot.store(val.to_bits(), Ordering::Relaxed);
        }
        self.eq_loudness.store(loudness, Ordering::Relaxed);
        self.prepare_eq();
    }

    fn prepare_eq(&self) {
        let next = GraphicEq::prepared(
            self.sample_rate(),
            self.eq_bands(),
            self.is_eq_loudness(),
            self.volume(),
        );
        self.publish_eq(next);
    }

    fn publish_eq(&self, next: GraphicEq) {
        let mut prepared = self.prepared_eq.lock().unwrap();
        *prepared = next;
        self.eq_generation.fetch_add(1, Ordering::Release);
    }

    pub fn is_eq_loudness(&self) -> bool {
        self.eq_loudness.load(Ordering::Relaxed)
    }

    pub fn eq_bands(&self) -> [f32; EQ_BAND_COUNT] {
        let mut out = [0.0_f32; EQ_BAND_COUNT];
        for (dst, slot) in out.iter_mut().zip(self.eq_bands_bits.iter()) {
            *dst = f32::from_bits(slot.load(Ordering::Relaxed));
        }
        out
    }

    /// Push interleaved stereo `f32` samples at `self.sample_rate` only if `session_id` is still active.
    /// Blocks briefly when the ring buffer is full, waking early on `cancel` or session supersession.
    pub fn push_samples_for_session(
        &self,
        stereo_samples: &[f32],
        session_id: u64,
        cancel: &AtomicBool,
    ) {
        self.push_at_rate(stereo_samples, self.sample_rate(), session_id, cancel);
    }

    pub(super) fn push_at_rate(
        &self,
        mut stereo_samples: &[f32],
        sample_rate: u32,
        session_id: u64,
        cancel: &AtomicBool,
    ) {
        while !stereo_samples.is_empty()
            && !cancel.load(Ordering::Relaxed)
            && self.active_session.load(Ordering::Acquire) == session_id
        {
            if !self.is_device_available() {
                if let Ok(mut vis) = self.vis_ring.try_lock() {
                    if self.active_session() != session_id || cancel.load(Ordering::Acquire) {
                        return;
                    }
                    vis.push_stereo(stereo_samples);
                }
                return;
            }

            let (written, mostly_full) = {
                if let Ok(mut ring) = self.ring.lock() {
                    // Output may have changed while decoding or waiting for space.
                    if self.active_session() != session_id || self.sample_rate() != sample_rate {
                        return;
                    }
                    let w = ring.push_slice(stereo_samples);
                    let mf = ring.len() * 4 >= ring.capacity() * 3;
                    (w, mf)
                } else {
                    (0, false)
                }
            };
            stereo_samples = &stereo_samples[written..];
            if !stereo_samples.is_empty() {
                let sleep_ms = if mostly_full { 24 } else { 8 };
                thread::sleep(Duration::from_millis(sleep_ms));
            }
        }
    }
}

pub struct AudioOutput {
    sink: Arc<AudioSink>,
    stream: Option<(Stream, Device)>,
    stream_id: Arc<AtomicU64>,
}

impl Default for AudioOutput {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioOutput {
    /// Open the default CPAL audio output device using the highest-precision sample format
    /// matching the OS mixer's native sample rate and channel count.
    pub fn new() -> Self {
        let mut out = Self::headless_fallback();
        let _ = out.reopen();
        out
    }

    pub fn sink(&self) -> Arc<AudioSink> {
        Arc::clone(&self.sink)
    }

    pub fn headless_fallback() -> Self {
        let sample_rate = 44_100;
        let ring = Arc::new(Mutex::new(AudioRing::new(
            sample_rate as usize * 3,
            (sample_rate as usize * 2 * 18) / 100,
        )));
        let vis_ring = Arc::new(Mutex::new(VisRing::new(2048)));
        Self {
            sink: Arc::new(AudioSink {
                sample_rate: Arc::new(AtomicU32::new(sample_rate)),
                output_format_label: Arc::new(Mutex::new("HEADLESS".to_string())),
                output_device_name: Arc::new(Mutex::new("No audio device".to_string())),
                ring,
                vis_ring,
                volume_bits: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
                muted: Arc::new(AtomicBool::new(false)),
                paused: Arc::new(AtomicBool::new(false)),
                active_session: Arc::new(AtomicU64::new(0)),
                device_available: Arc::new(AtomicBool::new(false)),
                stream_error: Arc::new(AtomicBool::new(false)),
                callback_ticks: Arc::new(AtomicU64::new(0)),
                underruns: Arc::new(AtomicU64::new(0)),
                reconnects: Arc::new(AtomicU64::new(0)),
                hls: Arc::default(),
                audio_generation: Arc::new(AtomicU64::new(0)),
                eq_bands_bits: Arc::new(std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits()))),
                eq_loudness: Arc::new(AtomicBool::new(false)),
                prepared_eq: Arc::new(Mutex::new(GraphicEq::new(sample_rate))),
                eq_generation: Arc::new(AtomicU64::new(1)),
            }),
            stream: None,
            stream_id: Arc::new(AtomicU64::new(0)),
        }
    }

    /// A healthy stream can keep playing on the old endpoint indefinitely.
    /// Compare the native IDs even when both devices have the same display name.
    #[cfg(any(windows, target_os = "macos"))]
    pub(super) fn default_device_changed(&self) -> bool {
        #[cfg(target_os = "macos")]
        use cpal::platform::DeviceInner::CoreAudio as Native;
        #[cfg(windows)]
        use cpal::platform::DeviceInner::Wasapi as Native;

        let Some((_, active)) = &self.stream else {
            return false;
        };
        // Keep working audio during a transient gap in device enumeration.
        let Some(default) = cpal::default_host().default_output_device() else {
            return false;
        };
        matches!((active.as_inner(), default.as_inner()), (Native(a), Native(b)) if a != b)
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    pub(super) fn default_device_changed(&self) -> bool {
        false
    }

    /// Drop any existing CPAL stream and reopen the current default output device.
    pub fn reopen(&mut self) -> Result<(), String> {
        self.reopen_on(default_output_device())
    }

    fn reopen_on(&mut self, device: Result<Device, String>) -> Result<(), String> {
        let next_id = self.stream_id.fetch_add(1, Ordering::SeqCst) + 1;
        // Drop the old stream first so the previous backend thread exits before opening the new device.
        self.stream = None;
        self.sink.stream_error.store(false, Ordering::SeqCst);

        match device.and_then(|device| {
            let stream = Self::build_and_start_stream(
                &device,
                &self.sink,
                Arc::clone(&self.stream_id),
                next_id,
            )?;
            Ok((stream, device))
        }) {
            Ok(stream) => {
                self.stream = Some(stream);
                self.sink.device_available.store(true, Ordering::Release);
                self.sink.audio_generation.fetch_add(1, Ordering::AcqRel);
                Ok(())
            }
            Err(err) => {
                self.sink.device_available.store(false, Ordering::Release);
                self.sink.clear_buffer();
                Err(err)
            }
        }
    }

    fn build_and_start_stream(
        device: &Device,
        sink: &Arc<AudioSink>,
        stream_id_ref: Arc<AtomicU64>,
        my_stream_id: u64,
    ) -> Result<Stream, String> {
        let chosen = select_best_output_config(device)?;
        let device_name = device
            .name()
            .unwrap_or_else(|_| "Default Output Device".to_string());
        let sample_format = chosen.sample_format();
        let config: StreamConfig = chosen.into();
        let sample_rate = config.sample_rate.0.max(8000);
        let channels = config.channels.max(1);
        let fmt_name = sample_format_label(sample_format);
        let output_format_label = format!(
            "{:.1}kHz {} {}ch",
            sample_rate as f32 / 1000.0,
            fmt_name,
            channels
        );

        if let Ok(mut ring) = sink.ring.lock() {
            ring.reset_for_sample_rate(sample_rate);
            sink.sample_rate.store(sample_rate, Ordering::Release);
        }
        if let Ok(mut vis) = sink.vis_ring.lock() {
            vis.clear();
        }
        if let Ok(mut label) = sink.output_format_label.lock() {
            *label = output_format_label;
        }
        if let Ok(mut name) = sink.output_device_name.lock() {
            *name = device_name;
        }

        sink.prepare_eq();
        let callback_sink = Arc::clone(sink);
        let err_flag = Arc::clone(&sink.stream_error);
        let err_fn = move |_err| {
            if stream_id_ref.load(Ordering::Acquire) == my_stream_id {
                err_flag.store(true, Ordering::Release);
            }
        };

        let mut cb_state = CallbackState::new(sample_rate);
        if sink.is_muted() || sink.is_paused() {
            cb_state.mute_gain = 0.0;
        }

        let stream = match sample_format {
            SampleFormat::F32 => device.build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    fill_audio_callback(
                        data,
                        channels as usize,
                        &callback_sink,
                        &mut cb_state,
                        |s, _| s,
                    );
                },
                err_fn,
                None,
            ),
            SampleFormat::F64 => device.build_output_stream(
                &config,
                move |data: &mut [f64], _| {
                    fill_audio_callback(
                        data,
                        channels as usize,
                        &callback_sink,
                        &mut cb_state,
                        |s, _| s as f64,
                    );
                },
                err_fn,
                None,
            ),
            SampleFormat::I32 => device.build_output_stream(
                &config,
                move |data: &mut [i32], _| {
                    fill_audio_callback(
                        data,
                        channels as usize,
                        &callback_sink,
                        &mut cb_state,
                        |s, _| (s.clamp(-1.0, 1.0) as f64 * i32::MAX as f64) as i32,
                    );
                },
                err_fn,
                None,
            ),
            SampleFormat::I16 => device.build_output_stream(
                &config,
                move |data: &mut [i16], _| {
                    fill_audio_callback(
                        data,
                        channels as usize,
                        &callback_sink,
                        &mut cb_state,
                        |s, rng| {
                            // Lightweight TPDF dither (+/- 1 LSB) for 16-bit PCM transparency
                            let dither = rng.tpdf_lsb() / 32768.0;
                            let dithered = (s + dither).clamp(-1.0, 1.0);
                            (dithered * i16::MAX as f32).round() as i16
                        },
                    );
                },
                err_fn,
                None,
            ),
            SampleFormat::U32 => device.build_output_stream(
                &config,
                move |data: &mut [u32], _| {
                    fill_audio_callback(
                        data,
                        channels as usize,
                        &callback_sink,
                        &mut cb_state,
                        |s, _| ((s.clamp(-1.0, 1.0) as f64 * 0.5 + 0.5) * u32::MAX as f64) as u32,
                    );
                },
                err_fn,
                None,
            ),
            SampleFormat::U16 => device.build_output_stream(
                &config,
                move |data: &mut [u16], _| {
                    fill_audio_callback(
                        data,
                        channels as usize,
                        &callback_sink,
                        &mut cb_state,
                        |s, rng| {
                            let dither = rng.tpdf_lsb() / 32768.0;
                            let dithered = (s + dither).clamp(-1.0, 1.0);
                            ((dithered * 0.5 + 0.5) * u16::MAX as f32).round() as u16
                        },
                    );
                },
                err_fn,
                None,
            ),
            other => {
                return Err(format!("Unsupported output sample format: {other:?}"));
            }
        }
        .map_err(|e| format!("Failed to build output stream: {e}"))?;

        stream
            .play()
            .map_err(|e| format!("Failed to start output stream: {e}"))?;

        Ok(stream)
    }
}

mod watchdog;
pub use watchdog::{OutputWatchdog, RecoveryAction};

pub fn inspect_default_audio_output() -> Result<AudioDeviceInfo, String> {
    let device = default_output_device()?;
    let chosen = select_best_output_config(&device)?;
    let device_name = device
        .name()
        .unwrap_or_else(|_| "Default Output Device".to_string());
    let sample_format = chosen.sample_format();
    let sample_rate = chosen.sample_rate().0;
    let channels = chosen.channels();
    let fmt_str = sample_format_label(sample_format).to_string();
    let format_label = format!(
        "{:.1}kHz {} {}ch",
        sample_rate as f32 / 1000.0,
        fmt_str,
        channels
    );
    Ok(AudioDeviceInfo {
        device_name,
        sample_rate,
        channels,
        sample_format: fmt_str,
        format_label,
    })
}

fn default_output_device() -> Result<Device, String> {
    cpal::default_host()
        .default_output_device()
        .ok_or_else(|| "No default audio output device found".to_string())
}

fn select_best_output_config(device: &Device) -> Result<SupportedStreamConfig, String> {
    let default_cfg = device
        .default_output_config()
        .map_err(|e| format!("Failed to get default output config: {e}"))?;

    let target_rate = default_cfg.sample_rate();
    let target_channels = default_cfg.channels();

    let best = device.supported_output_configs().ok().and_then(|configs| {
        configs
            .filter(|range| {
                range.channels() == target_channels
                    && range.min_sample_rate() <= target_rate
                    && range.max_sample_rate() >= target_rate
                    && format_rank(range.sample_format()) > 0
            })
            .max_by_key(|range| format_rank(range.sample_format()))
            .map(|range| range.with_sample_rate(SampleRate(target_rate.0)))
    });

    let chosen = match best {
        Some(cfg)
            if format_rank(cfg.sample_format()) >= format_rank(default_cfg.sample_format()) =>
        {
            cfg
        }
        _ => default_cfg,
    };

    Ok(chosen)
}

fn format_rank(fmt: SampleFormat) -> u8 {
    match fmt {
        SampleFormat::F32 => 6,
        SampleFormat::F64 => 5,
        SampleFormat::I32 => 4,
        SampleFormat::I16 => 3,
        SampleFormat::U32 => 2,
        SampleFormat::U16 => 1,
        _ => 0,
    }
}

fn sample_format_label(fmt: SampleFormat) -> &'static str {
    match fmt {
        SampleFormat::F32 => "F32",
        SampleFormat::F64 => "F64",
        SampleFormat::I32 => "I32",
        SampleFormat::I16 => "I16",
        SampleFormat::U32 => "U32",
        SampleFormat::U16 => "U16",
        _ => "PCM",
    }
}

/// Bit-exact passthrough inside `[-0.96, 0.96]`, smoothly soft-knee limited inside `(-1.0, 1.0)`
/// so boosted volume (`>100%`) never hard-clips.
#[inline]
pub fn soft_limit(x: f32) -> f32 {
    const KNEE: f32 = 0.96;
    let abs = x.abs();
    if abs <= KNEE {
        x
    } else {
        let excess = (abs - KNEE) / (1.0 - KNEE);
        let limited = KNEE + (1.0 - KNEE) * excess.tanh();
        x.signum() * limited.min(0.999_9)
    }
}

/// Zero-allocation stereo-linked peak limiter with instant attack, 25 ms hold, and ~180 ms release.
/// Reduces gain cleanly above 0.94 so transient peaks do not hit `soft_limit` waveshaping and
/// sustained low-frequency bass notes hold steady without inter-cycle gain ripple.
pub struct PeakLimiter {
    gain: f32,
    release_coeff: f32,
    hold_samples: u32,
    hold_remaining: u32,
}

impl PeakLimiter {
    const LIMITER_CEILING: f32 = 0.94;

    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8000);
        let tau_samples = (sr as f32 * 0.180).max(1.0);
        let release_coeff = 1.0 - (-1.0 / tau_samples).exp();
        Self {
            gain: 1.0,
            release_coeff,
            hold_samples: (sr / 40).max(1),
            hold_remaining: 0,
        }
    }

    #[inline]
    pub fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
        let peak = l.abs().max(r.abs());
        let target = if peak > Self::LIMITER_CEILING {
            Self::LIMITER_CEILING / peak
        } else {
            1.0
        };
        if target < self.gain {
            self.gain = target;
            self.hold_remaining = self.hold_samples;
        } else if self.gain < 1.0 && peak * self.gain >= Self::LIMITER_CEILING * 0.98 {
            self.hold_remaining = self.hold_samples;
        } else if self.hold_remaining > 0 {
            self.hold_remaining -= 1;
        } else if self.gain < 1.0 {
            self.gain += (target - self.gain) * self.release_coeff;
            if (1.0 - self.gain) < 1e-5 {
                self.gain = 1.0;
            }
        }
        (l * self.gain, r * self.gain)
    }
}

struct Xorshift32(u32);

impl Xorshift32 {
    #[inline]
    fn next_unit(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x as f32) / (u32::MAX as f32)
    }

    #[inline]
    fn tpdf_lsb(&mut self) -> f32 {
        self.next_unit() - self.next_unit()
    }
}

struct CallbackState {
    mute_gain: f32,
    mute_coeff: f32,
    input: InputFade,
    rng: Xorshift32,
    eq: GraphicEq,
    incoming: Option<GraphicEq>,
    gain: f64,
    next_gain: f64,
    fade_frame: u32,
    eq_generation: u64,
    limiter: PeakLimiter,
}

impl CallbackState {
    fn process_eq(
        &mut self,
        samples: &mut [f32],
        prepared: &Mutex<GraphicEq>,
        generation: &AtomicU64,
    ) {
        // Finish each ramp before picking up the latest settings. A busy
        // publisher simply defers the update to the next buffer.
        if self.fade_frame == 0 && generation.load(Ordering::Acquire) != self.eq_generation {
            if let Ok(next) = prepared.try_lock() {
                self.next_gain = next.playback_gain();
                if self.eq_generation == 0 {
                    self.eq = next.clone();
                    self.gain = self.next_gain;
                } else if !self.eq.same_filters(&next) {
                    self.incoming = Some(next.clone());
                }
                self.eq_generation = generation.load(Ordering::Relaxed);
            }
        }
        // Never start playback with the default unity gain if the initial
        // snapshot (which may specify silence) is still being published.
        if self.eq_generation == 0 {
            samples.fill(0.);
            return;
        }
        let duration = self.eq.sample_rate() / 50;
        let mut frames = samples.as_chunks_mut::<2>().0;
        if self.incoming.is_some() || self.gain != self.next_gain {
            let count = frames.len().min((duration - self.fade_frame) as usize);
            let (ramp, tail) = frames.split_at_mut(count);
            for pair in ramp {
                self.fade_frame += 1;
                let t = f64::from(self.fade_frame) / f64::from(duration);
                let mix = t * t * (3. - 2. * t);
                let (l, r) = self.eq.frame(pair[0], pair[1]);
                // Crossfade complete paths. For level-only changes both
                // endpoints share a single, continuously running filter.
                let (nl, nr) = if let Some(next) = self.incoming.as_mut() {
                    next.frame(pair[0], pair[1])
                } else {
                    (l, r)
                };
                let old = self.gain * (1. - mix);
                let new = self.next_gain * mix;
                pair[0] = (l * old + nl * new) as f32;
                pair[1] = (r * old + nr * new) as f32;
            }
            if self.fade_frame == duration {
                if let Some(next) = self.incoming.take() {
                    self.eq = next;
                }
                self.gain = self.next_gain;
                self.fade_frame = 0;
            }
            frames = tail;
        }
        if self.eq.is_bypass() && self.gain == 1. {
            return;
        }
        for pair in frames {
            let (l, r) = self.eq.frame(pair[0], pair[1]);
            pair[0] = (l * self.gain) as f32;
            pair[1] = (r * self.gain) as f32;
        }
    }

    fn new(sample_rate: u32) -> Self {
        // ~12 ms exponential smoothing time constant
        let tau_samples = (sample_rate.max(8000) as f32 * 0.012).max(1.0);
        let mute_coeff = 1.0 - (-1.0 / tau_samples).exp();
        Self {
            mute_gain: 1.0,
            mute_coeff,
            input: InputFade::default(),
            rng: Xorshift32(0x1357_9BDF),
            eq: GraphicEq::new(sample_rate),
            incoming: None,
            gain: 1.,
            next_gain: 1.,
            fade_frame: 0,
            eq_generation: 0,
            limiter: PeakLimiter::new(sample_rate),
        }
    }
}

// Keep the fade entirely upstream of EQ, volume and limiting. Both ramps
// survive arbitrary splits between callbacks and scratch buffer boundaries.
#[derive(Default)]
struct InputFade {
    last: [f32; 2],
    start: [f32; 2],
    missing: bool,
    remaining: usize,
}

impl InputFade {
    const LENGTH: usize = 64;

    fn apply(&mut self, frames: &mut [[f32; 2]], missing: bool) {
        if frames.is_empty() {
            return;
        }
        if missing != self.missing {
            self.start = self.last;
            self.remaining = Self::LENGTH;
            self.missing = missing;
        }
        let count = frames.len().min(self.remaining);
        let (ramp, tail) = frames.split_at_mut(count);
        for pair in ramp {
            self.remaining -= 1;
            let old = self.remaining as f32 / Self::LENGTH as f32;
            for (sample, start) in pair.iter_mut().zip(self.start) {
                let target = if missing { 0.0 } else { *sample };
                *sample = start * old + target * (1. - old);
            }
        }
        if missing {
            tail.fill([0.; 2]);
        }
        self.last = frames[frames.len() - 1];
    }
}

fn fill_audio_callback<T: Copy>(
    out: &mut [T],
    device_channels: usize,
    sink: &AudioSink,
    state: &mut CallbackState,
    convert: fn(f32, &mut Xorshift32) -> T,
) {
    sink.callback_ticks.fetch_add(1, Ordering::Relaxed);
    let ch = device_channels.max(1);
    let is_paused = sink.is_paused();
    let target_gain = if is_paused || sink.is_muted() { 0. } else { 1. };
    let mut scratch = [0.0_f32; 4096];
    let mut underrun = false;

    for out in out.chunks_mut(ch * (scratch.len() / 2)) {
        let frames = out.len() / ch;
        let stereo_needed = frames * 2;
        let stereo_buf = &mut scratch[..stereo_needed];
        let read = if is_paused {
            0
        } else if let Ok(mut ring) = sink.ring.try_lock() {
            let n = ring.pop_slice(stereo_buf);
            underrun |= ring.primed && n < stereo_needed;
            n
        } else {
            0
        };

        let (valid, missing) = stereo_buf.as_chunks_mut::<2>().0.split_at_mut(read / 2);
        state.input.apply(valid, false);
        state.input.apply(missing, true);
        state.process_eq(stereo_buf, &sink.prepared_eq, &sink.eq_generation);

        // Apply click-free smoothed gain, peak limiting, & transparent soft limiting
        if (state.mute_gain - target_gain).abs() < 1e-5 && (target_gain - 1.0).abs() < 1e-5 {
            state.mute_gain = 1.0;
            for f in 0..frames {
                let idx = f * 2;
                let (l, r) = state
                    .limiter
                    .process_frame(stereo_buf[idx], stereo_buf[idx + 1]);
                stereo_buf[idx] = soft_limit(l);
                stereo_buf[idx + 1] = soft_limit(r);
            }
        } else {
            for f in 0..frames {
                state.mute_gain += (target_gain - state.mute_gain) * state.mute_coeff;
                let idx = f * 2;
                let (l, r) = state.limiter.process_frame(
                    stereo_buf[idx] * state.mute_gain,
                    stereo_buf[idx + 1] * state.mute_gain,
                );
                stereo_buf[idx] = soft_limit(l);
                stereo_buf[idx + 1] = soft_limit(r);
            }
            if (state.mute_gain - target_gain).abs() < 1e-5 {
                state.mute_gain = target_gain;
            }
        }

        if let Ok(mut vis) = sink.vis_ring.try_lock() {
            vis.push_stereo(stereo_buf);
        }

        match ch {
            1 => {
                for i in 0..frames {
                    let mono = 0.5 * (stereo_buf[i * 2] + stereo_buf[i * 2 + 1]);
                    out[i] = convert(mono, &mut state.rng);
                }
            }
            2 => {
                for i in 0..stereo_needed {
                    out[i] = convert(stereo_buf[i], &mut state.rng);
                }
            }
            _ => {
                for i in 0..frames {
                    let l = stereo_buf[i * 2];
                    let r = stereo_buf[i * 2 + 1];
                    let base = i * ch;
                    out[base] = convert(l, &mut state.rng);
                    out[base + 1] = convert(r, &mut state.rng);
                    let zero = convert(0.0, &mut state.rng);
                    for c in 2..ch {
                        out[base + c] = zero;
                    }
                }
            }
        }
    }
    if underrun {
        sink.underruns.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests;
