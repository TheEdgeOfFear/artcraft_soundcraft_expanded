//! High-Gain Tight Metal Noise Gate (`metal_gate`) with external DI Sidechain Key support.
//!
//! Designed for tight djent / heavy metal palm-muted staccato gating: sub-millisecond attack
//! (down to 0.05 ms), hysteresis to stop chattering during note decay, range attenuation, and
//! external sidechain keying so a post-amp gate can trigger off the clean guitar DI bus.

use crate::{Category, ParamInfo, Plugin, PluginInfo, Taper, Unit, db_to_gain};

static PARAMS: [ParamInfo; 8] = [
    ParamInfo { id: "thresh_db", name: "Threshold", min: -90.0, max: -5.0, default: -46.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "hysteresis_db", name: "Hysteresis", min: 0.0, max: 18.0, default: 4.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "attack_ms", name: "Attack", min: 0.05, max: 20.0, default: 0.2, unit: Unit::Ms, taper: Taper::Log, choices: &[] },
    ParamInfo { id: "hold_ms", name: "Hold", min: 0.0, max: 200.0, default: 12.0, unit: Unit::Ms, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "release_ms", name: "Release", min: 5.0, max: 500.0, default: 40.0, unit: Unit::Ms, taper: Taper::Log, choices: &[] },
    ParamInfo { id: "range_db", name: "Range", min: -90.0, max: 0.0, default: -80.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "sidechain", name: "External Key", min: 0.0, max: 1.0, default: 0.0, unit: Unit::Toggle, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "key_listen", name: "Key Listen", min: 0.0, max: 1.0, default: 0.0, unit: Unit::Toggle, taper: Taper::Linear, choices: &[] },
];

pub static METAL_GATE_INFO: PluginInfo = PluginInfo {
    id: "metal_gate",
    name: "Tight Metal Gate (Sidechain)",
    short_name: "MtlGate",
    category: Category::Dynamics,
    params: &PARAMS,
    is_instrument: false,
    audiosuite: true,
};

pub struct MetalGate {
    params: [f32; 8],
    sr: f32,
    env: f32,
    gain: f32,
    is_open: bool,
    hold_left: usize,
    sc_mono: Vec<f32>,
    sc_len: usize,
}

impl MetalGate {
    pub fn new() -> Self {
        let mut params = [0.0; 8];
        for (i, p) in PARAMS.iter().enumerate() {
            params[i] = p.default;
        }
        Self { params, sr: 48_000.0, env: 0.0, gain: 0.0, is_open: false, hold_left: 0, sc_mono: Vec::new(), sc_len: 0 }
    }
}

impl Default for MetalGate {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for MetalGate {
    fn info(&self) -> &'static PluginInfo {
        &METAL_GATE_INFO
    }

    fn prepare(&mut self, sample_rate: f32, max_block: usize, _channels: usize) {
        self.sr = if sample_rate.is_finite() && sample_rate > 0.0 { sample_rate } else { 48_000.0 };
        self.sc_mono.resize(max_block.max(2048), 0.0);
        self.reset();
    }

    fn reset(&mut self) {
        self.env = 0.0;
        self.gain = db_to_gain(self.params[5]);
        self.is_open = false;
        self.hold_left = 0;
        self.sc_len = 0;
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        let Some(idx) = PARAMS.iter().position(|p| p.id == id) else { return false };
        if let (Some(slot), Some(info)) = (self.params.get_mut(idx), PARAMS.get(idx)) {
            *slot = info.clamp(value);
            return true;
        }
        false
    }

    fn param(&self, id: &str) -> Option<f32> {
        let idx = PARAMS.iter().position(|p| p.id == id)?;
        self.params.get(idx).copied()
    }

    fn set_sidechain(&mut self, sc: Option<&[Vec<f32>]>, frames: usize) {
        match sc {
            Some(bufs) if !bufs.is_empty() => {
                let n = frames.min(self.sc_mono.len());
                let chs = bufs.len() as f32;
                let inv = 1.0 / chs;
                for i in 0..n {
                    let mut sum = 0.0_f32;
                    for ch in bufs {
                        sum += ch.get(i).copied().unwrap_or(0.0);
                    }
                    if let Some(dst) = self.sc_mono.get_mut(i) {
                        *dst = sum * inv;
                    }
                }
                self.sc_len = n;
            }
            _ => {
                self.sc_len = 0;
            }
        }
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        if io.is_empty() || frames == 0 {
            return;
        }
        let thresh_open = db_to_gain(self.params[0]);
        let thresh_close = db_to_gain(self.params[0] - self.params[1]);
        let att_c = (-1.0 / ((self.params[2] * 0.001 * self.sr).max(1.0))).exp();
        let rel_c = (-1.0 / ((self.params[4] * 0.001 * self.sr).max(1.0))).exp();
        let det_rel = (-1.0 / (0.008 * self.sr)).exp();
        let hold_samples = (self.params[3] * 0.001 * self.sr).round().max(0.0) as usize;
        let floor_gain = db_to_gain(self.params[5]);
        let use_sc = self.params[6] >= 0.5 && self.sc_len >= frames;
        let key_listen = self.params[7] >= 0.5;
        let ch_count = io.len();

        for i in 0..frames {
            let key_sample = if use_sc {
                self.sc_mono.get(i).copied().unwrap_or(0.0)
            } else {
                let mut peak = 0.0_f32;
                for ch in io.iter() {
                    let v = ch.get(i).copied().unwrap_or(0.0);
                    if v.abs() > peak.abs() {
                        peak = v;
                    }
                }
                peak
            };

            let mag = key_sample.abs();
            if mag > self.env {
                self.env = mag;
            } else {
                self.env = det_rel * self.env + (1.0 - det_rel) * mag;
            }

            if self.is_open {
                if self.env >= thresh_close {
                    self.hold_left = hold_samples;
                } else if self.hold_left > 0 {
                    self.hold_left -= 1;
                } else {
                    self.is_open = false;
                }
            } else if self.env >= thresh_open {
                self.is_open = true;
                self.hold_left = hold_samples;
            }

            let target = if self.is_open { 1.0 } else { floor_gain };
            let c = if target > self.gain { att_c } else { rel_c };
            self.gain = c * self.gain + (1.0 - c) * target;

            for ch in io.iter_mut().take(ch_count) {
                if let Some(s) = ch.get_mut(i) {
                    if key_listen {
                        *s = key_sample;
                    } else {
                        *s *= self.gain;
                    }
                }
            }
        }
        // Clear sidechain marker after consuming this block.
        self.sc_len = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_sidechain_key_opens_and_closes_gate() {
        let mut gate = MetalGate::new();
        gate.prepare(48_000.0, 256, 2);
        gate.set_param("thresh_db", -30.0);
        gate.set_param("hold_ms", 0.0);
        gate.set_param("release_ms", 10.0);
        gate.set_param("sidechain", 1.0);

        // Constant amp hiss on main input, silence on sidechain -> gate closes
        let sc_silent = vec![vec![0.0_f32; 256]; 2];
        let mut main = vec![vec![0.25_f32; 256]; 2];
        for _ in 0..10 {
            gate.set_sidechain(Some(&sc_silent), 256);
            gate.process(&mut main, 256);
        }
        let closed_level = main[0][255].abs();
        assert!(closed_level < 0.01, "expected closed gate < 0.01, got {closed_level}");

        // Loud DI guitar transient on sidechain -> gate opens immediately
        let sc_loud = vec![vec![0.5_f32; 256]; 2];
        let mut main2 = vec![vec![0.25_f32; 256]; 2];
        gate.set_sidechain(Some(&sc_loud), 256);
        gate.process(&mut main2, 256);
        let open_level = main2[0][255].abs();
        assert!(open_level > 0.2, "expected open gate > 0.2, got {open_level}");
    }
}
