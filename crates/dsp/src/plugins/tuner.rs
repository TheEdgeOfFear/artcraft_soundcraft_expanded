//! Extended-Range Chromatic Guitar & Bass Tuner (`tuner`).
//!
//! Uses a zero-allocation YIN fundamental pitch estimator down to 28 Hz so 7- and 8-string
//! extended-range guitars (Drop A, Drop G, F#0, E0) and 5-string basses lock accurately.
//! Publishes the latest reading to a lock-free atomic snapshot for the UI tuner display.

use crate::{Category, ParamInfo, Plugin, PluginInfo, Taper, Unit};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const BUF_LEN: usize = 4096;
const HALF_LEN: usize = BUF_LEN / 2;
const HOP_SAMPLES: usize = 1024;
const MIN_HZ: f32 = 27.5;
const MAX_HZ: f32 = 1400.0;

static PARAMS: [ParamInfo; 2] = [
    ParamInfo { id: "ref_hz", name: "Reference A4", min: 430.0, max: 450.0, default: 440.0, unit: Unit::Hz, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "mute", name: "Mute Output", min: 0.0, max: 1.0, default: 0.0, unit: Unit::Toggle, taper: Taper::Linear, choices: &[] },
];

pub static TUNER_INFO: PluginInfo = PluginInfo {
    id: "tuner",
    name: "Chromatic Tuner (Extended Range)",
    short_name: "Tuner",
    category: Category::Other,
    params: &PARAMS,
    is_instrument: false,
    audiosuite: false,
};

/// Live readout snapshot published by the tuner plugin.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TunerReading {
    pub hz: f32,
    pub midi_note: i32,
    pub cents: f32,
    pub active: bool,
    pub generation: u64,
}

static LAST_HZ_BITS: AtomicU32 = AtomicU32::new(0);
static LAST_CENTS_BITS: AtomicU32 = AtomicU32::new(0);
static LAST_MIDI: AtomicU32 = AtomicU32::new(0);
static LAST_GEN: AtomicU64 = AtomicU64::new(0);

/// Returns the most recent chromatic tuner reading from any active `tuner` insert.
pub fn current_reading() -> TunerReading {
    let gen_id = LAST_GEN.load(Ordering::Acquire);
    let hz = f32::from_bits(LAST_HZ_BITS.load(Ordering::Relaxed));
    let cents = f32::from_bits(LAST_CENTS_BITS.load(Ordering::Relaxed));
    let midi_bits = LAST_MIDI.load(Ordering::Relaxed);
    let active = hz > 0.0 && midi_bits > 0;
    TunerReading { hz, midi_note: (midi_bits as i32) - 1, cents, active, generation: gen_id }
}

/// Formats a MIDI note number as e.g. `"A1"`, `"E2"`, `"F#0"`.
pub fn note_name(midi: i32) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let idx = midi.rem_euclid(12) as usize;
    let octave = midi.div_euclid(12) - 1;
    let name = NAMES.get(idx).copied().unwrap_or("?");
    format!("{name}{octave}")
}

fn publish_reading(hz: f32, ref_hz: f32) {
    if !hz.is_finite() || hz < MIN_HZ || hz > MAX_HZ {
        LAST_HZ_BITS.store(0.0_f32.to_bits(), Ordering::Relaxed);
        LAST_CENTS_BITS.store(0.0_f32.to_bits(), Ordering::Relaxed);
        LAST_MIDI.store(0, Ordering::Relaxed);
        LAST_GEN.fetch_add(1, Ordering::Release);
        return;
    }
    let exact_midi = 69.0 + 12.0 * (hz / ref_hz.max(400.0)).log2();
    let nearest = exact_midi.round();
    let cents = ((exact_midi - nearest) * 100.0).clamp(-50.0, 50.0);
    let midi_u32 = (nearest as i32 + 1).max(1) as u32;
    LAST_HZ_BITS.store(hz.to_bits(), Ordering::Relaxed);
    LAST_CENTS_BITS.store(cents.to_bits(), Ordering::Relaxed);
    LAST_MIDI.store(midi_u32, Ordering::Relaxed);
    LAST_GEN.fetch_add(1, Ordering::Release);
}

/// Runs YIN pitch detection on a contiguous mono buffer of length `BUF_LEN`.
fn yin_detect(samples: &[f32], diff: &mut [f32], cmnd: &mut [f32], sr: f32) -> Option<f32> {
    if samples.len() < BUF_LEN || diff.len() < HALF_LEN || cmnd.len() < HALF_LEN || sr <= 0.0 {
        return None;
    }
    let rms_sq: f32 = samples.iter().map(|&s| s * s).sum::<f32>() / (BUF_LEN as f32);
    if rms_sq < 1e-6 {
        return None;
    }

    let min_tau = ((sr / MAX_HZ).floor() as usize).clamp(4, HALF_LEN - 2);
    let max_tau = ((sr / MIN_HZ).ceil() as usize).clamp(min_tau + 1, HALF_LEN - 1);

    for v in diff.iter_mut().take(max_tau + 1) {
        *v = 0.0;
    }
    for tau in min_tau..=max_tau {
        let mut sum = 0.0_f32;
        for i in 0..HALF_LEN {
            let a = samples.get(i).copied().unwrap_or(0.0);
            let b = samples.get(i + tau).copied().unwrap_or(0.0);
            let d = a - b;
            sum += d * d;
        }
        if let Some(slot) = diff.get_mut(tau) {
            *slot = sum;
        }
    }

    // Cumulative mean normalized difference
    let mut running = 0.0_f32;
    if let Some(c0) = cmnd.first_mut() {
        *c0 = 1.0;
    }
    for tau in 1..=max_tau {
        let d = diff.get(tau).copied().unwrap_or(0.0);
        running += d;
        let val = if running > 1e-12 && tau >= min_tau { d * (tau as f32) / running } else { 1.0 };
        if let Some(slot) = cmnd.get_mut(tau) {
            *slot = val;
        }
    }

    // First local minimum below threshold (0.15)
    let threshold = 0.15_f32;
    let mut best_tau = None;
    let mut tau = min_tau;
    while tau < max_tau {
        let cur = cmnd.get(tau).copied().unwrap_or(1.0);
        if cur < threshold {
            while tau < max_tau && cmnd.get(tau + 1).copied().unwrap_or(1.0) < cmnd.get(tau).copied().unwrap_or(1.0) {
                tau += 1;
            }
            best_tau = Some(tau);
            break;
        }
        tau += 1;
    }

    // Fallback: global minimum if below 0.28
    let tau_est = match best_tau {
        Some(t) => t,
        None => {
            let mut min_val = 0.28_f32;
            let mut idx = 0usize;
            for t in min_tau..=max_tau {
                let v = cmnd.get(t).copied().unwrap_or(1.0);
                if v < min_val {
                    min_val = v;
                    idx = t;
                }
            }
            if idx == 0 {
                return None;
            }
            idx
        }
    };

    // Parabolic interpolation around tau_est
    let better_tau = if tau_est > min_tau && tau_est < max_tau {
        let s0 = cmnd.get(tau_est - 1).copied().unwrap_or(1.0);
        let s1 = cmnd.get(tau_est).copied().unwrap_or(1.0);
        let s2 = cmnd.get(tau_est + 1).copied().unwrap_or(1.0);
        let denom = 2.0 * (2.0 * s1 - s2 - s0);
        if denom.abs() > 1e-9 { (tau_est as f32) + (s2 - s0) / denom } else { tau_est as f32 }
    } else {
        tau_est as f32
    };

    if better_tau > 0.0 {
        let hz = sr / better_tau;
        if (MIN_HZ..=MAX_HZ).contains(&hz) {
            return Some(hz);
        }
    }
    None
}

pub struct ChromaticTuner {
    params: [f32; 2],
    sr: f32,
    ring: Vec<f32>,
    ring_pos: usize,
    since_hop: usize,
    work: Vec<f32>,
    diff: Vec<f32>,
    cmnd: Vec<f32>,
    smooth_hz: f32,
}

impl ChromaticTuner {
    pub fn new() -> Self {
        Self {
            params: [440.0, 0.0],
            sr: 48_000.0,
            ring: vec![0.0; BUF_LEN],
            ring_pos: 0,
            since_hop: 0,
            work: vec![0.0; BUF_LEN],
            diff: vec![0.0; HALF_LEN],
            cmnd: vec![0.0; HALF_LEN],
            smooth_hz: 0.0,
        }
    }

    fn run_analysis(&mut self) {
        let n = self.ring.len();
        for i in 0..n {
            let idx = (self.ring_pos + i) % n;
            if let (Some(dst), Some(&src)) = (self.work.get_mut(i), self.ring.get(idx)) {
                *dst = src;
            }
        }
        if let Some(hz) = yin_detect(&self.work, &mut self.diff, &mut self.cmnd, self.sr) {
            if self.smooth_hz <= 0.0 || (hz / self.smooth_hz - 1.0).abs() > 0.06 {
                self.smooth_hz = hz;
            } else {
                self.smooth_hz = self.smooth_hz * 0.65 + hz * 0.35;
            }
            publish_reading(self.smooth_hz, self.params[0]);
        } else {
            self.smooth_hz = 0.0;
            publish_reading(0.0, self.params[0]);
        }
    }
}

impl Default for ChromaticTuner {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ChromaticTuner {
    fn info(&self) -> &'static PluginInfo {
        &TUNER_INFO
    }

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, _channels: usize) {
        self.sr = if sample_rate.is_finite() && sample_rate > 0.0 { sample_rate } else { 48_000.0 };
        self.reset();
    }

    fn reset(&mut self) {
        self.ring.fill(0.0);
        self.ring_pos = 0;
        self.since_hop = 0;
        self.smooth_hz = 0.0;
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        let Some(pi) = TUNER_INFO.param(id) else { return false };
        let v = pi.clamp(value);
        match id {
            "ref_hz" => self.params[0] = v,
            "mute" => self.params[1] = v,
            _ => return false,
        }
        true
    }

    fn param(&self, id: &str) -> Option<f32> {
        Some(match id {
            "ref_hz" => self.params[0],
            "mute" => self.params[1],
            _ => return None,
        })
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let mute = self.params[1] >= 0.5;
        let ch_count = io.len();
        if ch_count == 0 {
            return;
        }
        let inv_ch = 1.0 / (ch_count as f32);
        for i in 0..frames {
            let mut mono = 0.0_f32;
            for ch in io.iter() {
                mono += ch.get(i).copied().unwrap_or(0.0);
            }
            mono *= inv_ch;
            if let Some(slot) = self.ring.get_mut(self.ring_pos) {
                *slot = if mono.is_finite() { mono } else { 0.0 };
            }
            self.ring_pos = (self.ring_pos + 1) % BUF_LEN;
            self.since_hop += 1;
            if self.since_hop >= HOP_SAMPLES {
                self.since_hop = 0;
                self.run_analysis();
            }
        }
        if mute {
            for ch in io.iter_mut() {
                for s in ch.iter_mut().take(frames) {
                    *s = 0.0;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn detects_drop_a_and_standard_e_guitar_notes() {
        for &(target_hz, expected_midi) in &[(55.0_f32, 33_i32), (82.4069_f32, 40_i32), (110.0_f32, 45_i32)] {
            let mut tuner = ChromaticTuner::new();
            let sr = 48_000.0_f32;
            tuner.prepare(sr, 512, 1);
            let mut buf = vec![vec![0.0_f32; 512]];
            for block in 0..16 {
                for (i, dst) in buf[0].iter_mut().enumerate().take(512) {
                    let t = (block * 512 + i) as f32 / sr;
                    // Fundamental + 2nd harmonic like a guitar DI string
                    *dst = 0.4 * (TAU * target_hz * t).sin() + 0.15 * (TAU * target_hz * 2.0 * t).sin();
                }
                tuner.process(&mut buf, 512);
            }
            let r = current_reading();
            assert!(r.active, "tuner should lock on {target_hz} Hz");
            assert_eq!(r.midi_note, expected_midi, "expected MIDI {expected_midi} for {target_hz} Hz, got {} ({} Hz)", r.midi_note, r.hz);
            assert!(r.cents.abs() < 6.0, "cents error too large: {}", r.cents);
        }
    }
}
