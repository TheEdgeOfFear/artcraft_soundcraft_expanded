//! Phase Alignment & Low-End Mono Tightener (`phase_align`).
//!
//! Essential for multi-mic'd guitar cabs, DI + Amp bass blending, and multi-mic drum kits:
//! provides sub-sample fractional delay (0–20 ms), independent L/R polarity flip, Mid/Side width,
//! a low-end mono-maker crossover (20–300 Hz), and a lock-free stereo correlation readout.

use crate::biquad::{Biquad, FilterType};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Taper, Unit};
use std::sync::atomic::{AtomicU32, Ordering};

const MAX_DELAY_MS: f32 = 20.0;
const MAX_DELAY_SAMPLES: usize = 4096;

static PARAMS: [ParamInfo; 5] = [
    ParamInfo { id: "delay_ms", name: "Phase Delay", min: 0.0, max: MAX_DELAY_MS, default: 0.0, unit: Unit::Ms, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "invert_l", name: "Invert Left", min: 0.0, max: 1.0, default: 0.0, unit: Unit::Toggle, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "invert_r", name: "Invert Right", min: 0.0, max: 1.0, default: 0.0, unit: Unit::Toggle, taper: Taper::Linear, choices: &[] },
    ParamInfo {
        id: "width_pct",
        name: "Stereo Width",
        min: 0.0,
        max: 200.0,
        default: 100.0,
        unit: Unit::Percent,
        taper: Taper::Linear,
        choices: &[],
    },
    ParamInfo { id: "mono_below_hz", name: "Mono Bass Below", min: 20.0, max: 300.0, default: 20.0, unit: Unit::Hz, taper: Taper::Log, choices: &[] },
];

pub static PHASE_ALIGN_INFO: PluginInfo = PluginInfo {
    id: "phase_align",
    name: "Phase Align & Low-End Tightener",
    short_name: "PhAlign",
    category: Category::Other,
    params: &PARAMS,
    is_instrument: false,
    audiosuite: true,
};

static LAST_CORRELATION: AtomicU32 = AtomicU32::new(0x3F80_0000); // 1.0_f32

/// Returns the most recent L/R stereo phase correlation in `-1.0..=1.0`.
pub fn current_correlation() -> f32 {
    f32::from_bits(LAST_CORRELATION.load(Ordering::Relaxed)).clamp(-1.0, 1.0)
}

pub struct PhaseAlign {
    params: [f32; 5],
    sr: f32,
    delay_buf: Vec<Vec<f32>>,
    write_pos: usize,
    side_hpf: Biquad,
    corr_ll: f32,
    corr_rr: f32,
    corr_lr: f32,
}

impl PhaseAlign {
    pub fn new() -> Self {
        let mut params = [0.0; 5];
        for (i, p) in PARAMS.iter().enumerate() {
            params[i] = p.default;
        }
        Self {
            params,
            sr: 48_000.0,
            delay_buf: vec![vec![0.0; MAX_DELAY_SAMPLES]; 2],
            write_pos: 0,
            side_hpf: Biquad::default(),
            corr_ll: 0.0,
            corr_rr: 0.0,
            corr_lr: 0.0,
        }
    }

    fn update_filter(&mut self) {
        let hz = self.params[4].clamp(20.0, 300.0);
        self.side_hpf.set(FilterType::HighPass, hz, 0.707, 0.0, self.sr);
    }
}

impl Default for PhaseAlign {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for PhaseAlign {
    fn info(&self) -> &'static PluginInfo {
        &PHASE_ALIGN_INFO
    }

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.sr = if sample_rate.is_finite() && sample_rate > 0.0 { sample_rate } else { 48_000.0 };
        let chs = channels.max(2);
        self.delay_buf = vec![vec![0.0; MAX_DELAY_SAMPLES]; chs];
        self.reset();
    }

    fn reset(&mut self) {
        for ch in &mut self.delay_buf {
            ch.fill(0.0);
        }
        self.write_pos = 0;
        self.side_hpf.reset();
        self.update_filter();
        self.corr_ll = 0.0;
        self.corr_rr = 0.0;
        self.corr_lr = 0.0;
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        let Some(idx) = PARAMS.iter().position(|p| p.id == id) else { return false };
        if let (Some(slot), Some(info)) = (self.params.get_mut(idx), PARAMS.get(idx)) {
            *slot = info.clamp(value);
            if idx == 4 {
                self.update_filter();
            }
            return true;
        }
        false
    }

    fn param(&self, id: &str) -> Option<f32> {
        let idx = PARAMS.iter().position(|p| p.id == id)?;
        self.params.get(idx).copied()
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        if io.is_empty() || frames == 0 {
            return;
        }
        let delay_samples = (self.params[0] * 0.001 * self.sr).clamp(0.0, (MAX_DELAY_SAMPLES - 3) as f32);
        let d_int = delay_samples.floor() as usize;
        let frac = delay_samples - (d_int as f32);
        let sign_l = if self.params[1] >= 0.5 { -1.0_f32 } else { 1.0_f32 };
        let sign_r = if self.params[2] >= 0.5 { -1.0_f32 } else { 1.0_f32 };
        let width = self.params[3] * 0.01;
        let mono_bass = self.params[4] > 21.0;
        let corr_alpha = (-1.0 / (0.15 * self.sr)).exp();

        let ch_count = io.len().min(self.delay_buf.len());
        let stereo = ch_count >= 2;

        for i in 0..frames {
            let wp = self.write_pos;
            let rp0 = (wp + MAX_DELAY_SAMPLES - d_int) % MAX_DELAY_SAMPLES;
            let rp1 = (rp0 + MAX_DELAY_SAMPLES - 1) % MAX_DELAY_SAMPLES;

            for c in 0..ch_count {
                let x = io.get(c).and_then(|v| v.get(i)).copied().unwrap_or(0.0);
                if let Some(buf) = self.delay_buf.get_mut(c) {
                    if let Some(w) = buf.get_mut(wp) {
                        *w = x;
                    }
                    let y0 = buf.get(rp0).copied().unwrap_or(0.0);
                    let y1 = buf.get(rp1).copied().unwrap_or(0.0);
                    let delayed = if delay_samples > 0.0001 { y0 + (y1 - y0) * frac } else { x };
                    let pol = match c {
                        0 => sign_l,
                        1 => sign_r,
                        _ => 1.0,
                    };
                    if let Some(dst) = io.get_mut(c).and_then(|v| v.get_mut(i)) {
                        *dst = delayed * pol;
                    }
                }
            }

            if stereo {
                let l = io.first().and_then(|v| v.get(i)).copied().unwrap_or(0.0);
                let r = io.get(1).and_then(|v| v.get(i)).copied().unwrap_or(0.0);
                let mid = 0.5 * (l + r);
                let mut side = 0.5 * (l - r) * width;
                if mono_bass {
                    side = self.side_hpf.process_sample(side);
                }
                let out_l = mid + side;
                let out_r = mid - side;
                if let Some(dst) = io.first_mut().and_then(|v| v.get_mut(i)) {
                    *dst = out_l;
                }
                if let Some(dst) = io.get_mut(1).and_then(|v| v.get_mut(i)) {
                    *dst = out_r;
                }
                self.corr_ll = corr_alpha * self.corr_ll + (1.0 - corr_alpha) * out_l * out_l;
                self.corr_rr = corr_alpha * self.corr_rr + (1.0 - corr_alpha) * out_r * out_r;
                self.corr_lr = corr_alpha * self.corr_lr + (1.0 - corr_alpha) * out_l * out_r;
            }
            self.write_pos = (wp + 1) % MAX_DELAY_SAMPLES;
        }

        if stereo {
            let denom = (self.corr_ll * self.corr_rr).sqrt();
            let corr = if denom > 1e-12 { (self.corr_lr / denom).clamp(-1.0, 1.0) } else { 1.0 };
            LAST_CORRELATION.store(corr.to_bits(), Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invert_right_flips_correlation_negative() {
        let mut p = PhaseAlign::new();
        p.prepare(48_000.0, 256, 2);
        p.set_param("invert_r", 1.0);
        let mut io = vec![vec![0.5_f32; 256], vec![0.5_f32; 256]];
        for _ in 0..8 {
            let (left, right) = io.split_at_mut(1);
            for (i, (l, r)) in left[0].iter_mut().zip(right[0].iter_mut()).enumerate().take(256) {
                let s = (i as f32 * 0.1).sin();
                *l = s;
                *r = s;
            }
            p.process(&mut io, 256);
        }
        assert!(current_correlation() < -0.9, "expected negative correlation, got {}", current_correlation());
    }
}
