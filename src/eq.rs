use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

pub const EQ_BANDS: usize = 10;
pub const EQ_FREQS: [f32; EQ_BANDS] = [
    32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
pub const EQ_LABELS: [&str; EQ_BANDS] = [
    "32", "64", "125", "250", "500", "1K", "2K", "4K", "8K", "16K",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EqSettings {
    pub enabled: bool,
    pub preamp_db: f32,
    pub gains_db: [f32; EQ_BANDS],
    pub preset: String,
}

impl Default for EqSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            preamp_db: 0.0,
            gains_db: [0.0; EQ_BANDS],
            preset: "Flat".to_string(),
        }
    }
}

pub struct EqPreset {
    pub name: &'static str,
    pub preamp_db: f32,
    pub gains_db: [f32; EQ_BANDS],
}

pub const EQ_PRESETS: &[EqPreset] = &[
    EqPreset {
        name: "Flat",
        preamp_db: 0.0,
        gains_db: [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    },
    EqPreset {
        name: "Rock / Metal",
        preamp_db: -1.5,
        gains_db: [4.0, 3.2, 1.5, -1.0, -1.5, 0.5, 2.5, 3.8, 4.2, 3.0],
    },
    EqPreset {
        name: "Bass Boost",
        preamp_db: -2.5,
        gains_db: [6.0, 5.2, 3.5, 1.5, 0.0, 0.0, 0.0, 0.5, 1.0, 1.0],
    },
    EqPreset {
        name: "Shoegaze / Air",
        preamp_db: -1.0,
        gains_db: [2.0, 1.5, 0.5, -0.5, 1.0, 2.2, 2.8, 3.5, 4.5, 5.0],
    },
    EqPreset {
        name: "Vocal Focus",
        preamp_db: -1.0,
        gains_db: [-1.5, -1.0, 0.0, 1.5, 3.2, 3.8, 2.8, 1.2, 0.5, 0.0],
    },
    EqPreset {
        name: "Late Night",
        preamp_db: -1.0,
        gains_db: [3.0, 2.2, 1.0, 0.0, -0.5, -0.5, 0.5, -1.0, -2.0, -2.5],
    },
];

#[derive(Clone, Copy)]
struct BiquadCoeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct BiquadState {
    z1: f32,
    z2: f32,
}

impl BiquadState {
    #[inline]
    fn process(&mut self, x: f32, c: &BiquadCoeffs) -> f32 {
        // Direct Form II Transposed — numerically rock-solid for real-time audio
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }
}

pub struct EqProcessor {
    enabled: bool,
    preamp_lin: f32,
    sample_rate: f32,
    coeffs: [BiquadCoeffs; EQ_BANDS],
    active: [bool; EQ_BANDS],
    // Up to 2 stereo channels (more channels pass through safely)
    states: [[BiquadState; EQ_BANDS]; 2],
}

impl EqProcessor {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            enabled: false,
            preamp_lin: 1.0,
            sample_rate: sample_rate.max(8000) as f32,
            coeffs: [BiquadCoeffs::default(); EQ_BANDS],
            active: [false; EQ_BANDS],
            states: [[BiquadState::default(); EQ_BANDS]; 2],
        }
    }

    pub fn set_sample_rate(&mut self, sr: u32, settings: &EqSettings) {
        let sr_f = sr.max(8000) as f32;
        if (sr_f - self.sample_rate).abs() > 1.0 {
            self.sample_rate = sr_f;
            self.reset_states();
            self.update(settings);
        }
    }

    pub fn reset_states(&mut self) {
        self.states = [[BiquadState::default(); EQ_BANDS]; 2];
    }

    pub fn update(&mut self, s: &EqSettings) {
        self.enabled = s.enabled;
        self.preamp_lin = db_to_lin(s.preamp_db.clamp(-12.0, 12.0));
        let sr = self.sample_rate;

        for i in 0..EQ_BANDS {
            let gain = s.gains_db[i].clamp(-12.0, 12.0);
            if gain.abs() < 0.05 {
                self.active[i] = false;
                self.coeffs[i] = BiquadCoeffs::default();
            } else {
                self.active[i] = true;
                let freq = EQ_FREQS[i].min(sr * 0.45);
                self.coeffs[i] = if i == 0 {
                    low_shelf(sr, freq, 0.707, gain)
                } else if i == EQ_BANDS - 1 {
                    high_shelf(sr, freq, 0.707, gain)
                } else {
                    peaking_eq(sr, freq, 1.41, gain)
                };
            }
        }
    }

    #[inline]
    pub fn process_sample(&mut self, channel: usize, x: f32) -> f32 {
        if !self.enabled {
            return x;
        }
        let ch = channel.min(1);
        let mut v = x * self.preamp_lin;
        for band in 0..EQ_BANDS {
            if self.active[band] {
                v = self.states[ch][band].process(v, &self.coeffs[band]);
            }
        }
        // Transparent soft-limiter above 0.92 so heavy bass boosts never harsh-clip
        if v.abs() > 0.92 {
            let sign = v.signum();
            let excess = v.abs() - 0.92;
            sign * (0.92 + 0.08 * (excess / 0.08).tanh())
        } else {
            v
        }
    }
}

fn db_to_lin(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

fn peaking_eq(sr: f32, freq: f32, q: f32, gain_db: f32) -> BiquadCoeffs {
    let a = 10.0f32.powf(gain_db / 40.0);
    let w0 = 2.0 * PI * freq / sr;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / (2.0 * q);

    let b0 = 1.0 + alpha * a;
    let b1 = -2.0 * cos_w0;
    let b2 = 1.0 - alpha * a;
    let a0 = 1.0 + alpha / a;
    let a1 = -2.0 * cos_w0;
    let a2 = 1.0 - alpha / a;

    BiquadCoeffs {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

fn low_shelf(sr: f32, freq: f32, slope: f32, gain_db: f32) -> BiquadCoeffs {
    let a = 10.0f32.powf(gain_db / 40.0);
    let w0 = 2.0 * PI * freq / sr;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / 2.0 * ((a + 1.0 / a) * (1.0 / slope - 1.0) + 2.0).max(0.01).sqrt();
    let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

    let b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
    let b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
    let b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
    let a0 = (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
    let a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
    let a2 = (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

    BiquadCoeffs {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

fn high_shelf(sr: f32, freq: f32, slope: f32, gain_db: f32) -> BiquadCoeffs {
    let a = 10.0f32.powf(gain_db / 40.0);
    let w0 = 2.0 * PI * freq / sr;
    let cos_w0 = w0.cos();
    let alpha = w0.sin() / 2.0 * ((a + 1.0 / a) * (1.0 / slope - 1.0) + 2.0).max(0.01).sqrt();
    let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;

    let b0 = a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha);
    let b1 = -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0);
    let b2 = a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha);
    let a0 = (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha;
    let a1 = 2.0 * ((a - 1.0) - (a + 1.0) * cos_w0);
    let a2 = (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha;

    BiquadCoeffs {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}
