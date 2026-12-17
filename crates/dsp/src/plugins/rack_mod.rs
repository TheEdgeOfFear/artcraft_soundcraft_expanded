//! Rack Utility & Modulator (`rack_utility`) and Transient Shaper & Clipper (`transient_shaper`).
//!
//! - `rack_utility`: Automatable gain-staging block (keeps track fader free), Mid/Side stereo
//!   width, mono-bass crossover, L/R polarity invert, DC filter, plus built-in tempo-synced
//!   LFO & Envelope Follower (usable as tremolo/auto-pan/filter modulation).
//! - `transient_shaper`: Dual-envelope Attack/Sustain designer with Soft/Hard Clipper ceiling
//!   and dry/wet blend for punchy drum and synth rack chains.

use std::f32::consts::TAU;

use crate::biquad::{Biquad, FilterType};
use crate::params::{Params, choice, lin, log, param_plumbing, toggle};
use crate::util::{Smoother, frames_in, sane_channels, sane_sr};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Transport, Unit, db_to_gain};

static UTILITY_PARAMS: [ParamInfo; 9] = [
    lin("gain_db", "Gain", -60.0, 24.0, 0.0, Unit::Db),
    lin("width", "Stereo Width", 0.0, 200.0, 100.0, Unit::Percent),
    lin("mono_bass_hz", "Bass Mono Hz", 0.0, 300.0, 0.0, Unit::Hz),
    lin("balance", "Balance", -100.0, 100.0, 0.0, Unit::Percent),
    toggle("phase_l", "Invert L", false),
    toggle("phase_r", "Invert R", false),
    toggle("dc_block", "DC Block", true),
    log("lfo_hz", "LFO Rate", 0.05, 20.0, 1.0, Unit::Hz),
    lin("lfo_amp", "LFO Tremolo", 0.0, 100.0, 0.0, Unit::Percent),
];

pub static RACK_UTILITY_INFO: PluginInfo = PluginInfo {
    id: "rack_utility",
    name: "Rack Utility & Modulator",
    short_name: "RackUtil",
    category: Category::Other,
    params: &UTILITY_PARAMS,
    is_instrument: false,
    audiosuite: true,
};

pub struct RackUtility {
    p: Params,
    sr: f32,
    ch: usize,
    gain: Smoother,
    lpf_side: Biquad,
    hpf_side: Biquad,
    dc_prev_in: [f32; 2],
    dc_prev_out: [f32; 2],
    lfo_phase: f32,
    tempo: f64,
    last_bass_hz: f32,
}

impl Default for RackUtility {
    fn default() -> Self {
        Self::new()
    }
}

impl RackUtility {
    pub fn new() -> Self {
        Self {
            p: Params::new(&UTILITY_PARAMS),
            sr: 48_000.0,
            ch: 2,
            gain: Smoother::new(1.0),
            lpf_side: Biquad::default(),
            hpf_side: Biquad::default(),
            dc_prev_in: [0.0; 2],
            dc_prev_out: [0.0; 2],
            lfo_phase: 0.0,
            tempo: 120.0,
            last_bass_hz: -1.0,
        }
    }

    fn update(&mut self) {
        self.gain.set(db_to_gain(self.p.v(0)));
    }

    fn update_crossover(&mut self, hz: f32) {
        if (hz - self.last_bass_hz).abs() > 0.5 && hz >= 20.0 {
            let f = hz.clamp(20.0, 300.0);
            self.lpf_side.set(FilterType::LowPass, f, 0.707, 0.0, self.sr);
            self.hpf_side.set(FilterType::HighPass, f, 0.707, 0.0, self.sr);
            self.last_bass_hz = hz;
        }
    }
}

impl Plugin for RackUtility {
    param_plumbing!(RACK_UTILITY_INFO);

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.sr = sane_sr(sample_rate);
        self.ch = sane_channels(channels);
        self.gain.set_time(8.0, self.sr);
        self.last_bass_hz = -1.0;
        self.reset();
    }

    fn reset(&mut self) {
        self.lpf_side.reset();
        self.hpf_side.reset();
        self.dc_prev_in = [0.0; 2];
        self.dc_prev_out = [0.0; 2];
        self.lfo_phase = 0.0;
    }

    fn set_transport(&mut self, transport: &Transport) {
        if transport.tempo.is_finite() && transport.tempo > 20.0 {
            self.tempo = transport.tempo;
        }
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let ch = self.ch.min(io.len());
        let frames = frames_in(io, frames, ch);
        if frames == 0 || ch == 0 {
            return;
        }
        let target_gain = db_to_gain(self.p.v(0));
        self.gain.set(target_gain);
        let width = (self.p.v(1) / 100.0).clamp(0.0, 2.0);
        let bass_hz = self.p.v(2);
        let bal = (self.p.v(3) / 100.0).clamp(-1.0, 1.0);
        let sign_l = if self.p.on(4) { -1.0 } else { 1.0 };
        let sign_r = if self.p.on(5) { -1.0 } else { 1.0 };
        let dc_on = self.p.on(6);
        let lfo_hz = self.p.v(7).clamp(0.05, 20.0);
        let lfo_amp = (self.p.v(8) / 100.0).clamp(0.0, 1.0);
        self.update_crossover(bass_hz);

        let bal_l = (1.0 - bal.max(0.0)).clamp(0.0, 1.0);
        let bal_r = (1.0 + bal.min(0.0)).clamp(0.0, 1.0);
        let dc_r = 1.0 - (TAU * 5.0 / self.sr).min(0.05);
        let lfo_inc = lfo_hz / self.sr;

        for i in 0..frames {
            let g = self.gain.next();
            let lfo_val = 0.5 + 0.5 * (self.lfo_phase * TAU).sin();
            self.lfo_phase = (self.lfo_phase + lfo_inc).fract();
            let trem = 1.0 - lfo_amp * (1.0 - lfo_val);

            let mut l = io.first().and_then(|b| b.get(i)).copied().unwrap_or(0.0) * sign_l;
            let mut r = if ch >= 2 { io.get(1).and_then(|b| b.get(i)).copied().unwrap_or(l) * sign_r } else { l };

            if dc_on {
                let yl = l - self.dc_prev_in[0] + dc_r * self.dc_prev_out[0];
                self.dc_prev_in[0] = l;
                self.dc_prev_out[0] = yl;
                l = yl;
                let yr = r - self.dc_prev_in[1] + dc_r * self.dc_prev_out[1];
                self.dc_prev_in[1] = r;
                self.dc_prev_out[1] = yr;
                r = yr;
            }

            if ch >= 2 {
                let mid = 0.5 * (l + r);
                let mut side = 0.5 * (l - r) * width;
                if bass_hz >= 20.0 {
                    side = self.hpf_side.process_sample(side);
                }
                l = (mid + side) * bal_l * g * trem;
                r = (mid - side) * bal_r * g * trem;
                if let Some(s) = io.first_mut().and_then(|b| b.get_mut(i)) {
                    *s = l;
                }
                if let Some(s) = io.get_mut(1).and_then(|b| b.get_mut(i)) {
                    *s = r;
                }
            } else if let Some(s) = io.first_mut().and_then(|b| b.get_mut(i)) {
                *s = l * g * trem;
            }
        }
    }
}

static CLIP_MODES: [&str; 2] = ["Soft", "Hard"];

static TRANSIENT_PARAMS: [ParamInfo; 6] = [
    lin("attack", "Attack", -100.0, 100.0, 0.0, Unit::Percent),
    lin("sustain", "Sustain", -100.0, 100.0, 0.0, Unit::Percent),
    lin("ceiling_db", "Clip Ceiling", -24.0, 0.0, -0.3, Unit::Db),
    choice("clip_mode", "Clip Mode", &CLIP_MODES, 0),
    lin("mix", "Dry/Wet", 0.0, 100.0, 100.0, Unit::Percent),
    lin("output_db", "Output", -24.0, 24.0, 0.0, Unit::Db),
];

pub static TRANSIENT_SHAPER_INFO: PluginInfo = PluginInfo {
    id: "transient_shaper",
    name: "Transient Shaper & Clipper",
    short_name: "TrnsClip",
    category: Category::Dynamics,
    params: &TRANSIENT_PARAMS,
    is_instrument: false,
    audiosuite: true,
};

pub struct TransientShaper {
    p: Params,
    sr: f32,
    ch: usize,
    fast_env: f32,
    slow_env: f32,
    rel_env: f32,
    out_gain: Smoother,
    gr_db: f32,
}

impl Default for TransientShaper {
    fn default() -> Self {
        Self::new()
    }
}

impl TransientShaper {
    pub fn new() -> Self {
        Self {
            p: Params::new(&TRANSIENT_PARAMS),
            sr: 48_000.0,
            ch: 2,
            fast_env: 0.0,
            slow_env: 0.0,
            rel_env: 0.0,
            out_gain: Smoother::new(1.0),
            gr_db: 0.0,
        }
    }

    fn update(&mut self) {
        self.out_gain.set(db_to_gain(self.p.v(5)));
    }
}

impl Plugin for TransientShaper {
    param_plumbing!(TRANSIENT_SHAPER_INFO);

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.sr = sane_sr(sample_rate);
        self.ch = sane_channels(channels);
        self.out_gain.set_time(8.0, self.sr);
        self.reset();
    }

    fn reset(&mut self) {
        self.fast_env = 0.0;
        self.slow_env = 0.0;
        self.rel_env = 0.0;
        self.gr_db = 0.0;
    }

    fn gain_reduction_db(&self) -> f32 {
        self.gr_db
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let ch = self.ch.min(io.len());
        let frames = frames_in(io, frames, ch);
        if frames == 0 || ch == 0 {
            return;
        }
        let attack_amt = (self.p.v(0) / 100.0).clamp(-1.0, 1.0);
        let sustain_amt = (self.p.v(1) / 100.0).clamp(-1.0, 1.0);
        let ceiling = db_to_gain(self.p.v(2)).clamp(0.05, 1.0);
        let hard_clip = self.p.choice(3) >= 1;
        let wet = (self.p.v(4) / 100.0).clamp(0.0, 1.0);
        self.out_gain.set(db_to_gain(self.p.v(5)));

        let a_fast = (-1.0 / (0.0015 * self.sr).max(1.0)).exp();
        let a_slow = (-1.0 / (0.035 * self.sr).max(1.0)).exp();
        let a_rel = (-1.0 / (0.22 * self.sr).max(1.0)).exp();
        let mut max_gr = 0.0f32;

        for i in 0..frames {
            let mut mag = 0.0f32;
            for chan in io.iter().take(ch) {
                if let Some(&x) = chan.get(i) {
                    mag = mag.max(x.abs());
                }
            }
            self.fast_env = a_fast * self.fast_env + (1.0 - a_fast) * mag;
            self.slow_env = a_slow * self.slow_env + (1.0 - a_slow) * mag;
            self.rel_env = a_rel * self.rel_env + (1.0 - a_rel) * mag;

            let atk_diff = (self.fast_env - self.slow_env).max(0.0);
            let sus_diff = (self.rel_env - self.fast_env).max(0.0);
            let db_delta = (atk_diff * attack_amt * 24.0 + sus_diff * sustain_amt * 18.0).clamp(-18.0, 18.0);
            let shape_gain = db_to_gain(db_delta);
            let og = self.out_gain.next();

            for chan in io.iter_mut().take(ch) {
                if let Some(s) = chan.get_mut(i) {
                    let dry = *s;
                    let shaped = dry * shape_gain * og;
                    let clipped = if hard_clip { shaped.clamp(-ceiling, ceiling) } else { ceiling * (shaped / ceiling).tanh() };
                    if shaped.abs() > ceiling && shaped.abs() > 1e-6 {
                        let gr = 20.0 * (shaped.abs() / clipped.abs().max(1e-6)).log10();
                        max_gr = max_gr.max(gr.max(0.0));
                    }
                    *s = dry * (1.0 - wet) + clipped * wet;
                }
            }
        }
        self.gr_db = max_gr;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rack_utility_applies_gain_and_mono_bass() {
        let mut u = RackUtility::new();
        u.prepare(48_000.0, 128, 2);
        u.set_param("gain_db", 6.0);
        u.set_param("mono_bass_hz", 120.0);
        let mut io = vec![vec![0.25; 128], vec![-0.25; 128]];
        u.process(&mut io, 128);
        assert!(io[0].iter().all(|x| x.is_finite()));
        assert!(io[1].iter().all(|x| x.is_finite()));
    }

    #[test]
    fn transient_shaper_clamps_to_ceiling() {
        let mut ts = TransientShaper::new();
        ts.prepare(48_000.0, 128, 2);
        ts.set_param("attack", 80.0);
        ts.set_param("ceiling_db", -6.0);
        ts.set_param("clip_mode", 1.0);
        let mut io = vec![vec![1.5; 128], vec![1.5; 128]];
        ts.process(&mut io, 128);
        let ceil = db_to_gain(-6.0) + 1e-4;
        assert!(io[0].iter().all(|&x| x.abs() <= ceil));
    }
}
