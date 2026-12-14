use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

pub const EQ_BAND_COUNT: usize = 7;
pub const EQ_FREQUENCIES_HZ: [f32; EQ_BAND_COUNT] =
    [63.0, 160.0, 400.0, 1000.0, 2500.0, 6300.0, 16000.0];
pub const EQ_BAND_LABELS: [&str; EQ_BAND_COUNT] =
    ["63Hz", "160", "400", "1k", "2.5k", "6.3k", "16k"];
pub const EQ_MIN_DB: f32 = -12.0;
pub const EQ_MAX_DB: f32 = 12.0;

// Place shelf midpoints between the outer sliders and their neighbors so 63 Hz
// and 10–16 kHz sit cleanly inside the shelf passbands rather than at half-gain.
const LOW_SHELF_HZ: f64 = 100.0;
const HIGH_SHELF_HZ: f64 = 10_000.0;
const PEAKING_Q: f64 = 0.85;
const HEADROOM_MARGIN_DB: f64 = 0.0;

const RESPONSE_PROBE_HZ: [f64; 24] = [
    25.0, 35.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0, 500.0, 630.0,
    800.0, 1000.0, 1600.0, 2500.0, 4000.0, 6300.0, 8500.0, 10000.0, 12500.0, 16000.0,
];

// Car-radio / Hi-Fi loudness contour (Fletcher-Munson compensation)
const LOUDNESS_LOW_SHELF_HZ: f64 = 110.0;
const LOUDNESS_HIGH_SHELF_HZ: f64 = 8_500.0;
const LOUDNESS_SHELF_SLOPE: f64 = 0.85;
const LOUDNESS_LOW_MIN_DB: f64 = 6.0;
const LOUDNESS_LOW_MAX_DB: f64 = 10.0;
const LOUDNESS_HIGH_MIN_DB: f64 = 3.5;
const LOUDNESS_HIGH_MAX_DB: f64 = 5.5;

/// Compute dynamic loudness bass/treble boost in dB from player volume (`0.0..=1.5`).
/// Scales from strongest contour at quiet listening (`<=20%`) to a milder contour at `>=100%`.
pub fn loudness_gains_db(volume: f32) -> (f64, f64) {
    let v = if volume.is_finite() {
        volume.clamp(0.2, 1.0) as f64
    } else {
        1.0
    };
    let t = (1.0 - v) / 0.8;
    let low_db = LOUDNESS_LOW_MIN_DB + t * (LOUDNESS_LOW_MAX_DB - LOUDNESS_LOW_MIN_DB);
    let high_db = LOUDNESS_HIGH_MIN_DB + t * (LOUDNESS_HIGH_MAX_DB - LOUDNESS_HIGH_MIN_DB);
    (low_db, high_db)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum EqPreset {
    #[default]
    Flat,
    BassBoost,
    VocalRadio,
    Warm,
    Bright,
    LateNight,
    Custom,
}

impl EqPreset {
    pub fn next(self) -> Self {
        match self {
            Self::Flat => Self::BassBoost,
            Self::BassBoost => Self::VocalRadio,
            Self::VocalRadio => Self::Warm,
            Self::Warm => Self::Bright,
            Self::Bright => Self::LateNight,
            Self::LateNight => Self::Custom,
            Self::Custom => Self::Flat,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Flat => Self::Custom,
            Self::BassBoost => Self::Flat,
            Self::VocalRadio => Self::BassBoost,
            Self::Warm => Self::VocalRadio,
            Self::Bright => Self::Warm,
            Self::LateNight => Self::Bright,
            Self::Custom => Self::LateNight,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::BassBoost => "Bass Boost",
            Self::VocalRadio => "Vocal / Radio",
            Self::Warm => "Warm",
            Self::Bright => "Bright",
            Self::LateNight => "Late Night",
            Self::Custom => "Custom",
        }
    }

    pub fn preset_bands(self) -> Option<[f32; EQ_BAND_COUNT]> {
        match self {
            Self::Flat => Some([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            Self::BassBoost => Some([8.0, 6.0, 2.0, -0.5, 0.0, 1.0, 2.0]),
            Self::VocalRadio => Some([-3.5, -2.0, 2.5, 5.5, 4.5, 1.5, -2.0]),
            Self::Warm => Some([5.0, 4.0, 1.5, 0.0, -2.0, -4.0, -5.0]),
            Self::Bright => Some([-2.0, -1.0, 0.0, 1.5, 4.0, 6.5, 7.0]),
            Self::LateNight => Some([6.0, 3.5, -1.5, 1.5, 2.5, 4.5, 5.5]),
            Self::Custom => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqConfig {
    #[serde(default)]
    pub preset: EqPreset,
    #[serde(default)]
    pub custom_bands: [f32; EQ_BAND_COUNT],
    #[serde(default)]
    pub loudness: bool,
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            preset: EqPreset::Flat,
            custom_bands: [0.0; EQ_BAND_COUNT],
            loudness: false,
        }
    }
}

impl EqConfig {
    pub fn active_bands(&self) -> [f32; EQ_BAND_COUNT] {
        self.preset
            .preset_bands()
            .unwrap_or_else(|| sanitize_bands(self.custom_bands))
    }

    pub fn is_flat(&self) -> bool {
        self.active_bands().iter().all(|g| g.abs() < 0.05)
    }

    pub fn is_bypass(&self) -> bool {
        self.is_flat() && !self.loudness
    }

    pub fn toggle_loudness(&mut self) -> bool {
        self.loudness = !self.loudness;
        self.loudness
    }

    pub fn sanitized(mut self) -> Self {
        self.custom_bands = sanitize_bands(self.custom_bands);
        self
    }

    pub fn adjust_band(&mut self, idx: usize, delta_db: f32) {
        if idx >= EQ_BAND_COUNT {
            return;
        }
        if self.preset != EqPreset::Custom {
            self.custom_bands = self.active_bands();
            self.preset = EqPreset::Custom;
        }
        let next = (self.custom_bands[idx] + delta_db).clamp(EQ_MIN_DB, EQ_MAX_DB);
        self.custom_bands[idx] = if next.abs() < 0.05 { 0.0 } else { next };
    }

    pub fn zero_band(&mut self, idx: usize) {
        if idx >= EQ_BAND_COUNT {
            return;
        }
        if self.preset != EqPreset::Custom {
            self.custom_bands = self.active_bands();
            self.preset = EqPreset::Custom;
        }
        self.custom_bands[idx] = 0.0;
    }

    pub fn reset_flat(&mut self) {
        self.preset = EqPreset::Flat;
    }
}

pub fn sanitize_bands(mut bands: [f32; EQ_BAND_COUNT]) -> [f32; EQ_BAND_COUNT] {
    for b in &mut bands {
        if !b.is_finite() {
            *b = 0.0;
        } else {
            let clamped = b.clamp(EQ_MIN_DB, EQ_MAX_DB);
            *b = if clamped.abs() < 0.05 { 0.0 } else { clamped };
        }
    }
    bands
}

#[derive(Debug, Clone, Copy)]
struct StereoBiquad {
    active: bool,
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1_l: f64,
    z2_l: f64,
    z1_r: f64,
    z2_r: f64,
}

impl StereoBiquad {
    fn unity() -> Self {
        Self {
            active: false,
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1_l: 0.0,
            z2_l: 0.0,
            z1_r: 0.0,
            z2_r: 0.0,
        }
    }

    fn set_unity_coeffs(&mut self) {
        self.active = false;
        self.b0 = 1.0;
        self.b1 = 0.0;
        self.b2 = 0.0;
        self.a1 = 0.0;
        self.a2 = 0.0;
        self.reset_state();
    }

    fn reset_state(&mut self) {
        self.z1_l = 0.0;
        self.z2_l = 0.0;
        self.z1_r = 0.0;
        self.z2_r = 0.0;
    }

    fn set_coeffs(&mut self, b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) {
        self.active = true;
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    fn set_low_shelf(&mut self, fs: f64, freq: f64, gain_db: f64, slope: f64) {
        if gain_db.abs() < 0.05 || freq >= 0.45 * fs {
            self.set_unity_coeffs();
            return;
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / fs;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = (sin_w0 * 0.5) * (((a + 1.0 / a) * (1.0 / slope - 1.0) + 2.0).max(0.0)).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
        let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        self.set_coeffs(b0, b1, b2, a0, a1, a2);
    }

    fn set_high_shelf(&mut self, fs: f64, freq: f64, gain_db: f64, slope: f64) {
        if gain_db.abs() < 0.05 || freq >= 0.45 * fs {
            self.set_unity_coeffs();
            return;
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / fs;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = (sin_w0 * 0.5) * (((a + 1.0 / a) * (1.0 / slope - 1.0) + 2.0).max(0.0)).sqrt();
        let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
        let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
        let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
        let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
        let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
        let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
        let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
        self.set_coeffs(b0, b1, b2, a0, a1, a2);
    }

    fn set_peaking(&mut self, fs: f64, freq: f64, gain_db: f64, q: f64) {
        if gain_db.abs() < 0.05 || freq >= 0.45 * fs {
            self.set_unity_coeffs();
            return;
        }
        let a = 10.0_f64.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq / fs;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * q);
        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;
        self.set_coeffs(b0, b1, b2, a0, a1, a2);
    }

    #[inline]
    fn magnitude_sq(&self, w: f64) -> f64 {
        if !self.active {
            return 1.0;
        }
        let cos1 = w.cos();
        let sin1 = w.sin();
        let cos2 = (2.0 * w).cos();
        let sin2 = (2.0 * w).sin();
        let num_re = self.b0 + self.b1 * cos1 + self.b2 * cos2;
        let num_im = -(self.b1 * sin1 + self.b2 * sin2);
        let den_re = 1.0 + self.a1 * cos1 + self.a2 * cos2;
        let den_im = -(self.a1 * sin1 + self.a2 * sin2);
        let num_sq = num_re * num_re + num_im * num_im;
        let den_sq = (den_re * den_re + den_im * den_im).max(1e-30);
        num_sq / den_sq
    }

    #[inline]
    fn process_frame(&mut self, l: f64, r: f64) -> (f64, f64) {
        if !self.active {
            return (l, r);
        }
        let out_l = self.b0 * l + self.z1_l;
        self.z1_l = self.b1 * l - self.a1 * out_l + self.z2_l;
        self.z2_l = self.b2 * l - self.a2 * out_l;

        let out_r = self.b0 * r + self.z1_r;
        self.z1_r = self.b1 * r - self.a1 * out_r + self.z2_r;
        self.z2_r = self.b2 * r - self.a2 * out_r;

        (out_l, out_r)
    }
}

/// 7-band cascaded stereo biquad graphic equalizer (`63 Hz` .. `16 kHz`)
/// with optional dynamic Loudness contour, gentle auto-headroom preamp, and bit-exact bypass.
pub struct GraphicEq {
    sample_rate: u32,
    bands: [f32; EQ_BAND_COUNT],
    filters: [StereoBiquad; EQ_BAND_COUNT],
    loudness: bool,
    loudness_volume: f32,
    loudness_low: StereoBiquad,
    loudness_high: StereoBiquad,
    target_preamp: f64,
    current_preamp: f64,
    preamp_smooth_coeff: f64,
    bypass: bool,
}

impl GraphicEq {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8000);
        let preamp_smooth_coeff = 1.0 - (-1.0 / (sr as f64 * 0.003)).exp();
        let mut eq = Self {
            sample_rate: sr,
            bands: [0.0; EQ_BAND_COUNT],
            filters: [StereoBiquad::unity(); EQ_BAND_COUNT],
            loudness: false,
            loudness_volume: 1.0,
            loudness_low: StereoBiquad::unity(),
            loudness_high: StereoBiquad::unity(),
            target_preamp: 1.0,
            current_preamp: 1.0,
            preamp_smooth_coeff,
            bypass: true,
        };
        eq.recompute_coeffs();
        eq
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let next = sample_rate.max(8000);
        if self.sample_rate != next {
            self.sample_rate = next;
            self.preamp_smooth_coeff = 1.0 - (-1.0 / (next as f64 * 0.003)).exp();
            self.reset_state();
            self.recompute_coeffs();
        }
    }

    pub fn reset_state(&mut self) {
        for f in &mut self.filters {
            f.reset_state();
        }
        self.loudness_low.reset_state();
        self.loudness_high.reset_state();
    }

    pub fn is_bypass(&self) -> bool {
        self.bypass
    }

    pub fn is_loudness(&self) -> bool {
        self.loudness
    }

    pub fn set_bands(&mut self, bands: [f32; EQ_BAND_COUNT]) {
        let clean = sanitize_bands(bands);
        if self.bands != clean {
            self.bands = clean;
            self.recompute_coeffs();
        }
    }

    pub fn set_loudness(&mut self, enabled: bool) {
        if self.loudness != enabled {
            self.loudness = enabled;
            self.recompute_coeffs();
        }
    }

    pub fn set_loudness_volume(&mut self, volume: f32) {
        let v = if volume.is_finite() {
            volume.clamp(0.0, 1.5)
        } else {
            1.0
        };
        if (self.loudness_volume - v).abs() >= 0.02 {
            self.loudness_volume = v;
            if !self.bypass {
                self.recompute_coeffs();
            }
        }
    }

    pub fn process_stereo(&mut self, stereo: &mut [f32]) {
        if self.bypass || stereo.len() < 2 {
            return;
        }
        let frames = stereo.len() / 2;
        if (self.current_preamp - self.target_preamp).abs() < 1e-6 {
            self.current_preamp = self.target_preamp;
            let preamp = self.current_preamp;
            for f in 0..frames {
                let idx = f * 2;
                let mut l = stereo[idx] as f64 * preamp;
                let mut r = stereo[idx + 1] as f64 * preamp;
                for filter in &mut self.filters {
                    (l, r) = filter.process_frame(l, r);
                }
                (l, r) = self.loudness_low.process_frame(l, r);
                (l, r) = self.loudness_high.process_frame(l, r);
                stereo[idx] = l as f32;
                stereo[idx + 1] = r as f32;
            }
        } else {
            for f in 0..frames {
                self.current_preamp +=
                    (self.target_preamp - self.current_preamp) * self.preamp_smooth_coeff;
                let idx = f * 2;
                let mut l = stereo[idx] as f64 * self.current_preamp;
                let mut r = stereo[idx + 1] as f64 * self.current_preamp;
                for filter in &mut self.filters {
                    (l, r) = filter.process_frame(l, r);
                }
                (l, r) = self.loudness_low.process_frame(l, r);
                (l, r) = self.loudness_high.process_frame(l, r);
                stereo[idx] = l as f32;
                stereo[idx + 1] = r as f32;
            }
            if (self.current_preamp - self.target_preamp).abs() < 1e-6 {
                self.current_preamp = self.target_preamp;
            }
        }
    }

    fn recompute_coeffs(&mut self) {
        let bands_flat = self.bands.iter().all(|g| g.abs() < 0.05);
        if bands_flat && !self.loudness {
            self.bypass = true;
            self.target_preamp = 1.0;
            self.current_preamp = 1.0;
            for f in &mut self.filters {
                f.set_unity_coeffs();
            }
            self.loudness_low.set_unity_coeffs();
            self.loudness_high.set_unity_coeffs();
            return;
        }

        self.bypass = false;
        let (loud_low_db, loud_high_db) = if self.loudness {
            loudness_gains_db(self.loudness_volume)
        } else {
            (0.0, 0.0)
        };

        let fs = self.sample_rate as f64;
        for (i, &freq_f32) in EQ_FREQUENCIES_HZ.iter().enumerate() {
            let gain_db = self.bands[i] as f64;
            if i == 0 {
                self.filters[i].set_low_shelf(fs, LOW_SHELF_HZ, gain_db, 1.0);
            } else if i == EQ_BAND_COUNT - 1 {
                self.filters[i].set_high_shelf(fs, HIGH_SHELF_HZ, gain_db, 1.0);
            } else {
                self.filters[i].set_peaking(fs, freq_f32 as f64, gain_db, PEAKING_Q);
            }
        }

        if self.loudness {
            self.loudness_low.set_low_shelf(
                fs,
                LOUDNESS_LOW_SHELF_HZ,
                loud_low_db,
                LOUDNESS_SHELF_SLOPE,
            );
            self.loudness_high.set_high_shelf(
                fs,
                LOUDNESS_HIGH_SHELF_HZ,
                loud_high_db,
                LOUDNESS_SHELF_SLOPE,
            );
        } else {
            self.loudness_low.set_unity_coeffs();
            self.loudness_high.set_unity_coeffs();
        }

        let mut max_mag_sq = 1.0_f64;
        for &f in &RESPONSE_PROBE_HZ {
            if f >= 0.45 * fs {
                continue;
            }
            let w = 2.0 * PI * f / fs;
            let mut mag_sq = 1.0_f64;
            for filter in &self.filters {
                mag_sq *= filter.magnitude_sq(w);
            }
            mag_sq *= self.loudness_low.magnitude_sq(w);
            mag_sq *= self.loudness_high.magnitude_sq(w);
            if mag_sq > max_mag_sq {
                max_mag_sq = mag_sq;
            }
        }
        let peak_boost_db = 10.0 * max_mag_sq.log10();

        let vol = self.loudness_volume;
        let vol_headroom_db = if vol < 1.0 {
            let lin = (vol * vol).max(1e-4) as f64;
            (-20.0 * lin.log10()).min(24.0)
        } else {
            0.0
        };
        let preamp_db = -(peak_boost_db - HEADROOM_MARGIN_DB - vol_headroom_db).max(0.0);
        self.target_preamp = 10.0_f64.powf(preamp_db / 20.0);
        if self.target_preamp < self.current_preamp {
            // Snap downward immediately so newly boosted biquad gains never produce a startup spike.
            self.current_preamp = self.target_preamp;
        }
    }
}
