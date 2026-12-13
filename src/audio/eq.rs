use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

pub const EQ_BAND_COUNT: usize = 7;
pub const EQ_FREQUENCIES_HZ: [f32; EQ_BAND_COUNT] =
    [63.0, 160.0, 400.0, 1000.0, 2500.0, 6300.0, 16000.0];
pub const EQ_BAND_LABELS: [&str; EQ_BAND_COUNT] =
    ["63Hz", "160", "400", "1k", "2.5k", "6.3k", "16k"];
pub const EQ_MIN_DB: f32 = -12.0;
pub const EQ_MAX_DB: f32 = 12.0;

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
            Self::BassBoost => Some([5.0, 4.0, 1.5, 0.0, 0.0, 0.5, 1.0]),
            Self::VocalRadio => Some([-2.0, -1.0, 2.0, 4.0, 3.0, 1.0, -1.0]),
            Self::Warm => Some([3.0, 2.5, 1.0, 0.0, -1.0, -2.0, -2.5]),
            Self::Bright => Some([-1.0, 0.0, 0.0, 1.0, 2.5, 4.0, 4.5]),
            Self::LateNight => Some([3.5, 2.0, -0.5, 1.0, 1.5, 2.5, 3.0]),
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
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            preset: EqPreset::Flat,
            custom_bands: [0.0; EQ_BAND_COUNT],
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
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1_l: f32,
    z2_l: f32,
    z1_r: f32,
    z2_r: f32,
}

impl StereoBiquad {
    fn unity() -> Self {
        Self {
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
        self.b0 = 1.0;
        self.b1 = 0.0;
        self.b2 = 0.0;
        self.a1 = 0.0;
        self.a2 = 0.0;
    }

    fn reset_state(&mut self) {
        self.z1_l = 0.0;
        self.z2_l = 0.0;
        self.z1_r = 0.0;
        self.z2_r = 0.0;
    }

    fn set_coeffs(&mut self, b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) {
        self.b0 = (b0 / a0) as f32;
        self.b1 = (b1 / a0) as f32;
        self.b2 = (b2 / a0) as f32;
        self.a1 = (a1 / a0) as f32;
        self.a2 = (a2 / a0) as f32;
    }

    #[inline]
    fn process_frame(&mut self, l: f32, r: f32) -> (f32, f32) {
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
/// with gentle auto-headroom preamp and bit-exact bypass when flat.
pub struct GraphicEq {
    sample_rate: u32,
    bands: [f32; EQ_BAND_COUNT],
    filters: [StereoBiquad; EQ_BAND_COUNT],
    preamp_gain: f32,
    bypass: bool,
}

impl GraphicEq {
    pub fn new(sample_rate: u32) -> Self {
        let mut eq = Self {
            sample_rate: sample_rate.max(8000),
            bands: [0.0; EQ_BAND_COUNT],
            filters: [StereoBiquad::unity(); EQ_BAND_COUNT],
            preamp_gain: 1.0,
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
            self.reset_state();
            self.recompute_coeffs();
        }
    }

    pub fn reset_state(&mut self) {
        for f in &mut self.filters {
            f.reset_state();
        }
    }

    pub fn is_bypass(&self) -> bool {
        self.bypass
    }

    pub fn set_bands(&mut self, bands: [f32; EQ_BAND_COUNT]) {
        let clean = sanitize_bands(bands);
        if self.bands != clean {
            self.bands = clean;
            self.recompute_coeffs();
        }
    }

    pub fn process_stereo(&mut self, stereo: &mut [f32]) {
        if self.bypass || stereo.len() < 2 {
            return;
        }
        let frames = stereo.len() / 2;
        let preamp = self.preamp_gain;
        for f in 0..frames {
            let idx = f * 2;
            let mut l = stereo[idx] * preamp;
            let mut r = stereo[idx + 1] * preamp;
            for filter in &mut self.filters {
                (l, r) = filter.process_frame(l, r);
            }
            stereo[idx] = l;
            stereo[idx + 1] = r;
        }
    }

    fn recompute_coeffs(&mut self) {
        if self.bands.iter().all(|g| g.abs() < 0.05) {
            self.bypass = true;
            self.preamp_gain = 1.0;
            for f in &mut self.filters {
                f.set_unity_coeffs();
            }
            return;
        }

        self.bypass = false;
        let max_boost = self.bands.iter().copied().fold(0.0_f32, f32::max);
        let preamp_db = -(max_boost * 0.5).min(6.0);
        self.preamp_gain = 10.0_f32.powf(preamp_db / 20.0);

        let fs = self.sample_rate as f64;
        for (i, &freq_f32) in EQ_FREQUENCIES_HZ.iter().enumerate() {
            let gain_db = self.bands[i];
            let freq = freq_f32 as f64;
            if gain_db.abs() < 0.05 || freq >= 0.45 * fs {
                self.filters[i].set_unity_coeffs();
                continue;
            }

            let a = 10.0_f64.powf((gain_db as f64) / 40.0);
            let w0 = 2.0 * PI * freq / fs;
            let cos_w0 = w0.cos();
            let sin_w0 = w0.sin();

            if i == 0 {
                // Low-shelf (S = 1.0)
                let s = 1.0_f64;
                let alpha =
                    (sin_w0 * 0.5) * (((a + 1.0 / a) * (1.0 / s - 1.0) + 2.0).max(0.0)).sqrt();
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
                let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
                let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
                let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
                let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
                let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
                self.filters[i].set_coeffs(b0, b1, b2, a0, a1, a2);
            } else if i == EQ_BAND_COUNT - 1 {
                // High-shelf (S = 1.0)
                let s = 1.0_f64;
                let alpha =
                    (sin_w0 * 0.5) * (((a + 1.0 / a) * (1.0 / s - 1.0) + 2.0).max(0.0)).sqrt();
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
                let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
                let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
                let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
                let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
                let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;
                self.filters[i].set_coeffs(b0, b1, b2, a0, a1, a2);
            } else {
                // Peaking EQ (Q = 1.1)
                let q = 1.1_f64;
                let alpha = sin_w0 / (2.0 * q);
                let b0 = 1.0 + alpha * a;
                let b1 = -2.0 * cos_w0;
                let b2 = 1.0 - alpha * a;
                let a0 = 1.0 + alpha / a;
                let a1 = -2.0 * cos_w0;
                let a2 = 1.0 - alpha / a;
                self.filters[i].set_coeffs(b0, b1, b2, a0, a1, a2);
            }
        }
    }
}
