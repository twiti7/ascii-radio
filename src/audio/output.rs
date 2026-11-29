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

    pub fn clear(&mut self) {
        self.read_pos = 0;
        self.write_pos = 0;
        self.len = 0;
        self.primed = false;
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
    pub sample_rate: u32,
    pub output_format_label: String,
    pub output_device_name: String,
    ring: Arc<Mutex<AudioRing>>,
    vis_ring: Arc<Mutex<VisRing>>,
    volume_bits: Arc<AtomicU32>,
    muted: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    active_session: Arc<AtomicU64>,
    pub device_available: bool,
}

impl AudioSink {
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn vis_ring(&self) -> &Arc<Mutex<VisRing>> {
        &self.vis_ring
    }

    pub fn start_new_session(&self) -> u64 {
        self.active_session.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn clear_buffer(&self) {
        if let Ok(mut ring) = self.ring.lock() {
            ring.clear();
        }
        if let Ok(mut vis) = self.vis_ring.lock() {
            vis.clear();
        }
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, vol: f32) {
        let clamped = vol.clamp(0.0, 1.5);
        self.volume_bits.store(clamped.to_bits(), Ordering::Relaxed);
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

    /// Push interleaved stereo `f32` samples at `self.sample_rate` only if `session_id` is still active.
    /// Blocks briefly when the ring buffer is full, waking early on `cancel` or session supersession.
    pub fn push_samples_for_session(
        &self,
        mut stereo_samples: &[f32],
        session_id: u64,
        cancel: &AtomicBool,
    ) {
        while !stereo_samples.is_empty()
            && !cancel.load(Ordering::Relaxed)
            && self.active_session.load(Ordering::Acquire) == session_id
        {
            if !self.device_available {
                if let Ok(mut vis) = self.vis_ring.try_lock() {
                    vis.push_stereo(stereo_samples);
                }
                return;
            }

            let written = {
                if let Ok(mut ring) = self.ring.lock() {
                    if self.active_session.load(Ordering::Acquire) != session_id {
                        return;
                    }
                    ring.push_slice(stereo_samples)
                } else {
                    0
                }
            };
            stereo_samples = &stereo_samples[written..];
            if !stereo_samples.is_empty() {
                thread::sleep(Duration::from_millis(8));
            }
        }
    }
}

pub struct AudioOutput {
    sink: Arc<AudioSink>,
    _stream: Option<Stream>,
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
        match Self::try_open_cpal() {
            Ok(out) => out,
            Err(_) => Self::headless_fallback(),
        }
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
                sample_rate,
                output_format_label: "HEADLESS".to_string(),
                output_device_name: "No audio device".to_string(),
                ring,
                vis_ring,
                volume_bits: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
                muted: Arc::new(AtomicBool::new(false)),
                paused: Arc::new(AtomicBool::new(false)),
                active_session: Arc::new(AtomicU64::new(0)),
                device_available: false,
            }),
            _stream: None,
        }
    }

    fn try_open_cpal() -> Result<Self, String> {
        let (device, chosen) = select_best_output_config()?;
        let device_name = device
            .name()
            .unwrap_or_else(|_| "Default Output Device".to_string());
        let sample_format = chosen.sample_format();
        let config: StreamConfig = chosen.into();
        let sample_rate = config.sample_rate.0;
        let channels = config.channels.max(1);
        let fmt_name = sample_format_label(sample_format);
        let output_format_label = format!(
            "{:.1}kHz {} {}ch",
            sample_rate as f32 / 1000.0,
            fmt_name,
            channels
        );

        // ~1.5s stereo ring buffer with ~180 ms startup pre-buffer
        let ring_capacity = (sample_rate as usize) * 2 * 3 / 2;
        let prebuffer_samples = (sample_rate as usize * 2 * 18) / 100;
        let ring = Arc::new(Mutex::new(AudioRing::new(ring_capacity, prebuffer_samples)));
        let vis_ring = Arc::new(Mutex::new(VisRing::new(2048)));
        // Default 1.00 = bit-transparent unity gain
        let volume_bits = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let muted = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));

        let ring_cb = Arc::clone(&ring);
        let vis_cb = Arc::clone(&vis_ring);
        let vol_cb = Arc::clone(&volume_bits);
        let muted_cb = Arc::clone(&muted);
        let paused_cb = Arc::clone(&paused);

        let err_fn = |err| {
            let _ = err;
        };

        let mut cb_state = CallbackState::new(sample_rate);

        let stream = match sample_format {
            SampleFormat::F32 => device.build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    fill_audio_callback(
                        data,
                        channels as usize,
                        &ring_cb,
                        &vis_cb,
                        &vol_cb,
                        &muted_cb,
                        &paused_cb,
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
                        &ring_cb,
                        &vis_cb,
                        &vol_cb,
                        &muted_cb,
                        &paused_cb,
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
                        &ring_cb,
                        &vis_cb,
                        &vol_cb,
                        &muted_cb,
                        &paused_cb,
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
                        &ring_cb,
                        &vis_cb,
                        &vol_cb,
                        &muted_cb,
                        &paused_cb,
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
                        &ring_cb,
                        &vis_cb,
                        &vol_cb,
                        &muted_cb,
                        &paused_cb,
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
                        &ring_cb,
                        &vis_cb,
                        &vol_cb,
                        &muted_cb,
                        &paused_cb,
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

        Ok(Self {
            sink: Arc::new(AudioSink {
                sample_rate,
                output_format_label,
                output_device_name: device_name,
                ring,
                vis_ring,
                volume_bits,
                muted,
                paused,
                active_session: Arc::new(AtomicU64::new(0)),
                device_available: true,
            }),
            _stream: Some(stream),
        })
    }
}

pub fn inspect_default_audio_output() -> Result<AudioDeviceInfo, String> {
    let (device, chosen) = select_best_output_config()?;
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

fn select_best_output_config() -> Result<(Device, SupportedStreamConfig), String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "No default audio output device found".to_string())?;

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

    Ok((device, chosen))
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

/// Perceptual logarithmic/quadratic volume curve:
/// - `0.0` -> `0.0` (silence)
/// - `0.0..=1.0` -> `vol^2` (natural dB scaling; `1.0` = exact `1.0` unity gain)
/// - `1.0..=1.5` -> linear boost up to `+3.5 dB` guarded by `soft_limit`
#[inline]
pub fn perceptual_gain(vol: f32) -> f32 {
    let v = vol.clamp(0.0, 1.5);
    if v <= 0.0 {
        0.0
    } else if v <= 1.0 {
        v * v
    } else {
        v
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
    current_gain: f32,
    gain_coeff: f32,
    last_l: f32,
    last_r: f32,
    rng: Xorshift32,
}

impl CallbackState {
    fn new(sample_rate: u32) -> Self {
        // ~12 ms exponential smoothing time constant
        let tau_samples = (sample_rate.max(8000) as f32 * 0.012).max(1.0);
        let gain_coeff = 1.0 - (-1.0 / tau_samples).exp();
        Self {
            current_gain: 1.0,
            gain_coeff,
            last_l: 0.0,
            last_r: 0.0,
            rng: Xorshift32(0x1357_9BDF),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_audio_callback<T: Copy>(
    out: &mut [T],
    device_channels: usize,
    ring_mutex: &Mutex<AudioRing>,
    vis_mutex: &Mutex<VisRing>,
    volume_bits: &AtomicU32,
    muted: &AtomicBool,
    paused: &AtomicBool,
    state: &mut CallbackState,
    convert: fn(f32, &mut Xorshift32) -> T,
) {
    let ch = device_channels.max(1);
    let frames = out.len() / ch;
    if frames == 0 {
        return;
    }

    // Stack-allocated scratch buffer for typical callback sizes (up to 2048 stereo frames),
    // avoiding heap allocations inside the real-time audio callback.
    let stereo_needed = frames * 2;
    let mut stack_buf = [0.0_f32; 4096];
    let mut heap_buf;
    let stereo_buf: &mut [f32] = if stereo_needed <= stack_buf.len() {
        &mut stack_buf[..stereo_needed]
    } else {
        heap_buf = vec![0.0_f32; stereo_needed];
        &mut heap_buf[..]
    };

    let is_paused = paused.load(Ordering::Relaxed);
    let read_samples = if is_paused {
        0
    } else if let Ok(mut ring) = ring_mutex.try_lock() {
        ring.pop_slice(stereo_buf)
    } else {
        0
    };

    // Smoothly fade out any underrun / pause transition over up to 64 frames to avoid clicks
    if read_samples < stereo_needed {
        let valid_frames = read_samples / 2;
        let (fade_start_l, fade_start_r) = if valid_frames > 0 {
            (
                stereo_buf[(valid_frames - 1) * 2],
                stereo_buf[(valid_frames - 1) * 2 + 1],
            )
        } else {
            (state.last_l, state.last_r)
        };

        let missing_frames = frames - valid_frames;
        let fade_len = missing_frames.min(64);
        for f in 0..fade_len {
            let t = 1.0 - ((f + 1) as f32 / fade_len as f32);
            let idx = (valid_frames + f) * 2;
            stereo_buf[idx] = fade_start_l * t;
            stereo_buf[idx + 1] = fade_start_r * t;
        }
        if valid_frames + fade_len < frames {
            stereo_buf[(valid_frames + fade_len) * 2..].fill(0.0);
        }
    }

    let target_gain = if is_paused || muted.load(Ordering::Relaxed) {
        0.0
    } else {
        perceptual_gain(f32::from_bits(volume_bits.load(Ordering::Relaxed)))
    };

    // Apply click-free smoothed gain & transparent soft limiting
    if (state.current_gain - target_gain).abs() < 1e-5 && (target_gain - 1.0).abs() < 1e-5 {
        state.current_gain = 1.0;
        for s in stereo_buf.iter_mut() {
            *s = soft_limit(*s);
        }
    } else {
        for f in 0..frames {
            state.current_gain += (target_gain - state.current_gain) * state.gain_coeff;
            let idx = f * 2;
            stereo_buf[idx] = soft_limit(stereo_buf[idx] * state.current_gain);
            stereo_buf[idx + 1] = soft_limit(stereo_buf[idx + 1] * state.current_gain);
        }
        if (state.current_gain - target_gain).abs() < 1e-5 {
            state.current_gain = target_gain;
        }
    }

    state.last_l = stereo_buf[stereo_needed - 2];
    state.last_r = stereo_buf[stereo_needed - 1];

    if let Ok(mut vis) = vis_mutex.try_lock() {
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
