use crate::audio::output::VisRing;
use rustfft::{num_complex::Complex, Fft, FftPlanner};
use std::f32::consts::PI;
use std::sync::{Arc, Mutex};

pub const FFT_SIZE: usize = 1024;
const MAX_BARS: usize = 64;
const WAVE_POINTS: usize = 128;

pub struct AudioAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    fft_scratch: Vec<Complex<f32>>,
    hann_window: Vec<f32>,
    fft_buf: Vec<Complex<f32>>,
    bin_map_key: (u32, usize),
    bin_map: Vec<(usize, usize, f32)>,
    raw_stereo: Vec<f32>,

    pub bars: Vec<f32>,
    pub bar_peaks: Vec<f32>,
    bar_peak_hold: Vec<f32>,

    pub vu_left: f32,
    /// Smoothed linear RMS for the two analog needles.
    pub analog_rms: [f32; 2],
    pub vu_right: f32,
    pub peak_left: f32,
    pub peak_right: f32,
    peak_left_hold: f32,
    peak_right_hold: f32,

    pub db_left: f32,
    pub db_right: f32,

    pub waveform: Vec<f32>,
    sample_rate: u32,
}

impl AudioAnalyzer {
    pub fn new(sample_rate: u32) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let scratch_len = fft.get_inplace_scratch_len();

        let hann_window = (0..FFT_SIZE)
            .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / (FFT_SIZE - 1) as f32).cos()))
            .collect();

        Self {
            fft,
            fft_scratch: vec![Complex::new(0.0, 0.0); scratch_len],
            hann_window,
            fft_buf: vec![Complex::new(0.0, 0.0); FFT_SIZE],
            bin_map_key: (0, 0),
            bin_map: Vec::with_capacity(MAX_BARS),
            raw_stereo: vec![0.0; FFT_SIZE * 2],
            bars: vec![0.0; MAX_BARS],
            bar_peaks: vec![0.0; MAX_BARS],
            bar_peak_hold: vec![0.0; MAX_BARS],
            vu_left: 0.0,
            analog_rms: [0.0; 2],
            vu_right: 0.0,
            peak_left: 0.0,
            peak_right: 0.0,
            peak_left_hold: 0.0,
            peak_right_hold: 0.0,
            db_left: -60.0,
            db_right: -60.0,
            waveform: vec![0.0; WAVE_POINTS],
            sample_rate: sample_rate.max(8000),
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.max(8000);
    }

    pub fn update(
        &mut self,
        vis_ring: &Mutex<VisRing>,
        active: bool,
        compute_fft: bool,
        num_bars: usize,
        dt_secs: f32,
    ) {
        let dt = dt_secs.clamp(0.001, 0.25);
        let n_bars = num_bars.clamp(4, MAX_BARS);

        if !active {
            self.decay_to_idle(dt);
            return;
        }

        let got_data = if let Ok(vis) = vis_ring.try_lock() {
            vis.copy_latest(&mut self.raw_stereo);
            true
        } else {
            false
        };

        if !got_data {
            self.decay_to_idle(dt);
            return;
        }

        self.process_samples(compute_fft, n_bars, dt);
    }

    /// Analyze a provided slice of interleaved stereo samples directly (useful for tests).
    pub fn process_stereo_slice(
        &mut self,
        stereo: &[f32],
        compute_fft: bool,
        num_bars: usize,
        dt_secs: f32,
    ) {
        let n = stereo.len().min(self.raw_stereo.len());
        self.raw_stereo.fill(0.0);
        let start = self.raw_stereo.len() - n;
        self.raw_stereo[start..].copy_from_slice(&stereo[stereo.len() - n..]);
        self.process_samples(
            compute_fft,
            num_bars.clamp(4, MAX_BARS),
            dt_secs.clamp(0.001, 0.25),
        );
    }

    fn process_samples(&mut self, compute_fft: bool, n_bars: usize, dt: f32) {
        let mut sum_sq_l = 0.0_f32;
        let mut sum_sq_r = 0.0_f32;
        let mut max_l = 0.0_f32;
        let mut max_r = 0.0_f32;

        for i in 0..FFT_SIZE {
            let l = self.raw_stereo[i * 2];
            let r = self.raw_stereo[i * 2 + 1];
            sum_sq_l += l * l;
            sum_sq_r += r * r;
            max_l = max_l.max(l.abs());
            max_r = max_r.max(r.abs());
        }

        let rms_l = (sum_sq_l / FFT_SIZE as f32).sqrt();
        let rms_r = (sum_sq_r / FFT_SIZE as f32).sqrt();
        self.update_needles([rms_l, rms_r], dt);

        // Map -56 dBFS .. 0 dBFS into 0.0 .. 1.0
        let db_l = amp_to_db(rms_l.max(max_l * 0.35));
        let db_r = amp_to_db(rms_r.max(max_r * 0.35));
        self.db_left = self.db_left * 0.65 + db_l * 0.35;
        self.db_right = self.db_right * 0.65 + db_r * 0.35;

        let target_l = db_to_norm(db_l);
        let target_r = db_to_norm(db_r);

        self.vu_left = smooth_meter(self.vu_left, target_l, dt, 22.0, 5.5);
        self.vu_right = smooth_meter(self.vu_right, target_r, dt, 22.0, 5.5);

        let peak_norm_l = db_to_norm(amp_to_db(max_l));
        let peak_norm_r = db_to_norm(amp_to_db(max_r));
        update_peak_hold(
            &mut self.peak_left,
            &mut self.peak_left_hold,
            peak_norm_l,
            dt,
        );
        update_peak_hold(
            &mut self.peak_right,
            &mut self.peak_right_hold,
            peak_norm_r,
            dt,
        );

        // Downsample waveform for oscilloscope mode
        let step = FFT_SIZE / WAVE_POINTS;
        for (i, w) in self.waveform.iter_mut().enumerate() {
            let idx = i * step;
            let mono = 0.5 * (self.raw_stereo[idx * 2] + self.raw_stereo[idx * 2 + 1]);
            *w = (*w * 0.3) + (mono.clamp(-1.0, 1.0) * 0.7);
        }

        if !compute_fft {
            // Decay FFT bars cleanly when in Eco mode
            for i in 0..MAX_BARS {
                self.bars[i] = (self.bars[i] - dt * 2.5).max(0.0);
                self.bar_peaks[i] = (self.bar_peaks[i] - dt * 1.5).max(0.0);
            }
            return;
        }

        // Fill FFT buffer with Hann-windowed mono signal
        for i in 0..FFT_SIZE {
            let mono = 0.5 * (self.raw_stereo[i * 2] + self.raw_stereo[i * 2 + 1]);
            self.fft_buf[i] = Complex::new(mono * self.hann_window[i], 0.0);
        }

        self.fft
            .process_with_scratch(&mut self.fft_buf, &mut self.fft_scratch);

        if self.bin_map_key != (self.sample_rate, n_bars) {
            self.rebuild_bin_map(n_bars);
        }
        let norm_scale = 2.0 / (FFT_SIZE as f32 * 0.5); // Hann coherent gain compensation

        for (b, &(bin_start, bin_end, tilt)) in self.bin_map.iter().enumerate() {
            let mut max_mag = 0.0_f32;
            let mut sum_mag = 0.0_f32;
            for bin in &self.fft_buf[bin_start..bin_end] {
                let mag = bin.norm() * norm_scale;
                max_mag = max_mag.max(mag);
                sum_mag += mag;
            }
            let avg_mag = sum_mag / (bin_end - bin_start) as f32;
            let combined = max_mag * 0.65 + avg_mag * 0.35;

            let db = amp_to_db(combined * tilt);
            let target = db_to_norm(db);

            self.bars[b] = smooth_meter(self.bars[b], target, dt, 26.0, 6.5);
            update_peak_hold(
                &mut self.bar_peaks[b],
                &mut self.bar_peak_hold[b],
                self.bars[b],
                dt,
            );
        }
    }

    fn rebuild_bin_map(&mut self, n_bars: usize) {
        self.bin_map.clear();
        let nyquist = self.sample_rate as f32 * 0.5;
        let max_freq = (nyquist * 0.88).clamp(4000.0, 16000.0);
        let min_freq = 45.0_f32;
        let half_bins = FFT_SIZE / 2;
        let bin_hz = self.sample_rate as f32 / FFT_SIZE as f32;

        for b in 0..n_bars {
            let t0 = b as f32 / n_bars as f32;
            let t1 = (b + 1) as f32 / n_bars as f32;
            let f0 = min_freq * (max_freq / min_freq).powf(t0);
            let f1 = min_freq * (max_freq / min_freq).powf(t1);

            let bin_start = ((f0 / bin_hz).floor() as usize).clamp(1, half_bins - 1);
            let bin_end = ((f1 / bin_hz).ceil() as usize).clamp(bin_start + 1, half_bins);
            // Slight high-frequency tilt (+3 dB/oct equivalent boost) so cymbals/treble stay lively
            let tilt = 1.0 + t0 * 1.4;
            self.bin_map.push((bin_start, bin_end, tilt));
        }
        self.bin_map_key = (self.sample_rate, n_bars);
    }

    fn update_needles(&mut self, levels: [f32; 2], dt: f32) {
        // A step reaches 99% in about 300 ms, independent of frame rate.
        let alpha = 1.0 - (-dt / 0.065).exp();
        for (needle, level) in self.analog_rms.iter_mut().zip(levels) {
            *needle += (level - *needle) * alpha;
            if *needle < 1e-6 {
                *needle = 0.0;
            }
        }
    }

    fn decay_to_idle(&mut self, dt: f32) {
        self.update_needles([0.0; 2], dt);
        let drop = dt * 3.0;
        let peak_drop = dt * 1.6;
        self.vu_left = (self.vu_left - drop).max(0.0);
        self.vu_right = (self.vu_right - drop).max(0.0);
        self.peak_left = (self.peak_left - peak_drop).max(0.0);
        self.peak_right = (self.peak_right - peak_drop).max(0.0);
        self.db_left = (self.db_left - dt * 45.0).max(-60.0);
        self.db_right = (self.db_right - dt * 45.0).max(-60.0);

        for i in 0..MAX_BARS {
            self.bars[i] = (self.bars[i] - drop).max(0.0);
            self.bar_peaks[i] = (self.bar_peaks[i] - peak_drop).max(0.0);
        }
        for w in &mut self.waveform {
            *w *= (1.0 - dt * 8.0).max(0.0);
        }
    }

    pub fn is_idle(&self) -> bool {
        self.vu_left < 0.005
            && self.analog_rms.iter().all(|&v| v < 0.005)
            && self.vu_right < 0.005
            && self.peak_left < 0.005
            && self.peak_right < 0.005
            && self.bars.iter().all(|&b| b < 0.005)
            && self.bar_peaks.iter().all(|&b| b < 0.005)
    }
}

#[inline]
fn amp_to_db(amp: f32) -> f32 {
    if amp <= 1e-6 {
        -60.0
    } else {
        (20.0 * amp.log10()).clamp(-60.0, 0.0)
    }
}

#[inline]
fn db_to_norm(db: f32) -> f32 {
    ((db + 54.0) / 54.0).clamp(0.0, 1.0)
}

#[inline]
fn smooth_meter(current: f32, target: f32, dt: f32, attack: f32, release: f32) -> f32 {
    let rate = if target > current { attack } else { release };
    let alpha = (rate * dt).min(1.0);
    (current + (target - current) * alpha).clamp(0.0, 1.0)
}

#[inline]
fn update_peak_hold(peak: &mut f32, hold: &mut f32, current: f32, dt: f32) {
    if current >= *peak {
        *peak = current;
        *hold = 0.45; // hold 450 ms before falling
    } else if *hold > 0.0 {
        *hold -= dt;
    } else {
        *peak = (*peak - dt * 0.75).max(current).max(0.0);
    }
}
