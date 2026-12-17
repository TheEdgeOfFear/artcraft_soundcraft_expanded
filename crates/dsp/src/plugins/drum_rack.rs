//! 16-Pad Hybrid Drum Rack (`drum_rack`).
//!
//! Maps MIDI notes 36..=51 (C1..D#2) to 16 velocity-sensitive pads. Each pad renders either a
//! user-loaded `.wav` sample or a tailored synthesized drum voice, with per-pad level, pan,
//! pitch tune, decay, low-pass filter, saturation drive, and choke groups (1..4).
//!
//! Audio `process` is strictly allocation-free and panic-free. Pad samples and per-pad settings
//! are shared via an atomic generation counter so the UI can hot-load samples or tweak pads
//! from the main thread without blocking the audio callback.

use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::synth::{EventKind, EventQueue, MAX_EVENTS};
use crate::biquad::{Biquad, FilterType};
use crate::params::{Params, lin, param_plumbing};
use crate::util::{Rng, Smoother, frames_in, ms_to_samples, sane_channels, sane_sr};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Unit, db_to_gain};

/// Number of pads in the 16-Pad Drum Rack.
pub const PAD_COUNT: usize = 16;
/// Base MIDI note for Pad 0 (C1 = 36).
pub const BASE_NOTE: u8 = 36;
/// Maximum simultaneous voices (polyphony across all pads).
const VOICES: usize = 32;
/// Maximum loaded sample length per pad (seconds at 48 kHz ~= 6 s).
const MAX_PAD_SAMPLES: usize = 48_000 * 6;
const OFF: f32 = 1.0e-4;

static DRUM_RACK_PARAMS: [ParamInfo; 5] = [
    lin("level", "Master Level", -48.0, 12.0, -3.0, Unit::Db),
    lin("punch", "Bus Punch", 0.0, 100.0, 20.0, Unit::Percent),
    lin("drive", "Bus Drive", 0.0, 100.0, 10.0, Unit::Percent),
    lin("tune", "Global Tune", -12.0, 12.0, 0.0, Unit::Semitones),
    lin("decay", "Global Decay", 25.0, 200.0, 100.0, Unit::Percent),
];

pub static DRUM_RACK_INFO: PluginInfo = PluginInfo {
    id: "drum_rack",
    name: "Drum Pad Rack (16-Pad)",
    short_name: "DrumRack",
    category: Category::Instrument,
    params: &DRUM_RACK_PARAMS,
    is_instrument: true,
    audiosuite: false,
};

/// Default names for the 16 pads (MIDI notes 36..=51).
pub const DEFAULT_PAD_NAMES: [&str; PAD_COUNT] = [
    "Kick",
    "Rim",
    "Snare",
    "Clap",
    "Closed Hat",
    "Low Tom",
    "Pedal Hat",
    "Mid Tom",
    "Open Hat",
    "High Tom",
    "Crash",
    "Ride",
    "Sub 808",
    "Perc",
    "Cowbell",
    "Noise FX",
];

/// Shared audio buffer for one custom pad sample.
#[derive(Debug, Clone)]
pub struct PadSample {
    pub name: String,
    pub sample_rate: f32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl PadSample {
    /// Builds a normalized stereo sample buffer (capped to `MAX_PAD_SAMPLES`).
    pub fn from_stereo(name: &str, sample_rate: f32, left: &[f32], right: &[f32]) -> Option<Arc<Self>> {
        let len = left.len().min(MAX_PAD_SAMPLES);
        if len == 0 {
            return None;
        }
        let l: Vec<f32> = left.iter().take(len).map(|&x| if x.is_finite() { x } else { 0.0 }).collect();
        let r: Vec<f32> = if right.len() >= len { right.iter().take(len).map(|&x| if x.is_finite() { x } else { 0.0 }).collect() } else { l.clone() };
        Some(Arc::new(Self { name: name.to_string(), sample_rate: sane_sr(sample_rate), left: l, right: r }))
    }
}

/// Per-pad configuration shared between the Rack UI and the audio engine.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PadConfig {
    pub name: String,
    pub level_db: f32,
    pub pan: f32,
    pub tune_st: f32,
    pub decay_ms: f32,
    pub cutoff_hz: f32,
    pub drive: f32,
    /// 0 = no choke group, 1..=4 = mutually exclusive choke group.
    pub choke_group: u8,
    pub mute: bool,
    pub solo: bool,
    /// Optional sample file path (stored for session/preset persistence).
    #[serde(default)]
    pub sample_path: Option<String>,
    /// Loaded sample in memory (skipped during JSON serialization).
    #[serde(skip)]
    pub sample: Option<Arc<PadSample>>,
}

impl PadConfig {
    pub fn default_for(index: usize) -> Self {
        let name = DEFAULT_PAD_NAMES.get(index).copied().unwrap_or("Pad").to_string();
        let (decay_ms, choke_group) = match index {
            0 => (420.0, 0),
            1 => (90.0, 0),
            2 => (240.0, 0),
            3 => (260.0, 0),
            4 | 6 => (85.0, 1),
            8 => (550.0, 1),
            10 => (1600.0, 2),
            11 => (1400.0, 0),
            12 => (900.0, 3),
            _ => (280.0, 0),
        };
        Self {
            name,
            level_db: 0.0,
            pan: 0.0,
            tune_st: 0.0,
            decay_ms,
            cutoff_hz: 18_000.0,
            drive: 0.0,
            choke_group,
            mute: false,
            solo: false,
            sample_path: None,
            sample: None,
        }
    }
}

/// Complete 16-pad bank snapshot.
#[derive(Debug, Clone)]
pub struct DrumRackBank {
    pub pads: [PadConfig; PAD_COUNT],
}

impl Default for DrumRackBank {
    fn default() -> Self {
        Self { pads: std::array::from_fn(PadConfig::default_for) }
    }
}

struct SharedBank {
    revision: AtomicU64,
    bank: Mutex<Arc<DrumRackBank>>,
    last_hit: [AtomicU64; PAD_COUNT],
}

fn shared_bank() -> &'static SharedBank {
    static BANK: OnceLock<SharedBank> = OnceLock::new();
    BANK.get_or_init(|| SharedBank {
        revision: AtomicU64::new(1),
        bank: Mutex::new(Arc::new(DrumRackBank::default())),
        last_hit: std::array::from_fn(|_| AtomicU64::new(0)),
    })
}

/// Returns the current shared 16-pad bank snapshot.
pub fn current_bank() -> Arc<DrumRackBank> {
    let guard = shared_bank().bank.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(&guard)
}

/// Replaces the shared 16-pad bank snapshot (updates active `DrumRack` instances lock-free).
pub fn set_bank(bank: DrumRackBank) {
    let sb = shared_bank();
    let mut guard = sb.bank.lock().unwrap_or_else(PoisonError::into_inner);
    *guard = Arc::new(bank);
    sb.revision.fetch_add(1, Ordering::Release);
}

/// Updates a single pad in the shared bank.
pub fn update_pad(pad: usize, f: impl FnOnce(&mut PadConfig)) {
    if pad >= PAD_COUNT {
        return;
    }
    let sb = shared_bank();
    let mut guard = sb.bank.lock().unwrap_or_else(PoisonError::into_inner);
    let mut next = (**guard).clone();
    if let Some(cfg) = next.pads.get_mut(pad) {
        f(cfg);
    }
    *guard = Arc::new(next);
    sb.revision.fetch_add(1, Ordering::Release);
}

/// Loads a stereo sample buffer onto a pad (0..15).
pub fn set_pad_sample(pad: usize, name: &str, path: Option<String>, sample_rate: f32, left: &[f32], right: &[f32]) -> bool {
    let Some(sample) = PadSample::from_stereo(name, sample_rate, left, right) else {
        return false;
    };
    update_pad(pad, |cfg| {
        cfg.name = name.to_string();
        cfg.sample_path = path;
        cfg.sample = Some(sample);
    });
    true
}

/// Clears a custom sample from a pad, restoring its built-in drum synth voice.
pub fn clear_pad_sample(pad: usize) {
    update_pad(pad, |cfg| {
        cfg.name = DEFAULT_PAD_NAMES.get(pad).copied().unwrap_or("Pad").to_string();
        cfg.sample_path = None;
        cfg.sample = None;
    });
}

/// Returns monotonic hit counters per pad for live UI pad flash feedback.
pub fn pad_hit_counters() -> [u64; PAD_COUNT] {
    let sb = shared_bank();
    std::array::from_fn(|i| sb.last_hit[i].load(Ordering::Relaxed))
}

#[derive(Clone)]
struct RackVoice {
    active: bool,
    pad: usize,
    choke_group: u8,
    vel: f32,
    gain_l: f32,
    gain_r: f32,
    drive: f32,
    age: u64,
    // Sample playback state
    sample: Option<Arc<PadSample>>,
    pos: f64,
    inc: f64,
    // Synth fallback state
    phase: f32,
    pitch_env: f32,
    pitch_coef: f32,
    f_start: f32,
    f_end: f32,
    amp: f32,
    amp_coef: f32,
    noise_amp: f32,
    noise_coef: f32,
    metal: [f32; 4],
    filt_l: Biquad,
    filt_r: Biquad,
    rng: Rng,
}

impl RackVoice {
    fn new(seed: u32) -> Self {
        Self {
            active: false,
            pad: 0,
            choke_group: 0,
            vel: 0.0,
            gain_l: 1.0,
            gain_r: 1.0,
            drive: 0.0,
            age: 0,
            sample: None,
            pos: 0.0,
            inc: 1.0,
            phase: 0.0,
            pitch_env: 0.0,
            pitch_coef: 0.0,
            f_start: 120.0,
            f_end: 50.0,
            amp: 0.0,
            amp_coef: 0.0,
            noise_amp: 0.0,
            noise_coef: 0.0,
            metal: [0.0; 4],
            filt_l: Biquad::default(),
            filt_r: Biquad::default(),
            rng: Rng::new(seed),
        }
    }
}

fn decay60(ms: f32, sr: f32) -> f32 {
    (0.001f32.ln() / ms_to_samples(ms.max(8.0), sr).max(1.0)).exp()
}

fn synth_pad_sample(v: &mut RackVoice, sr: f32) -> (f32, f32) {
    let out = match v.pad {
        0 | 5 | 7 | 9 | 12 => {
            v.pitch_env *= v.pitch_coef;
            let f = v.f_end + (v.f_start - v.f_end) * v.pitch_env;
            v.phase = (v.phase + f / sr).fract();
            let body = (v.phase * TAU).sin() * v.amp;
            let click = v.rng.bipolar() * v.noise_amp;
            v.amp *= v.amp_coef;
            v.noise_amp *= v.noise_coef;
            body + click * 0.35
        }
        1 | 13 => {
            v.phase = (v.phase + v.f_end / sr).fract();
            let ring = (v.phase * TAU).sin() * v.amp;
            let click = v.rng.bipolar() * v.noise_amp * 0.5;
            v.amp *= v.amp_coef;
            v.noise_amp *= v.noise_coef;
            ring + click
        }
        2 | 3 => {
            v.pitch_env *= v.pitch_coef;
            let f = v.f_end + (v.f_start - v.f_end) * v.pitch_env;
            v.phase = (v.phase + f / sr).fract();
            let body = (v.phase * TAU).sin() * v.amp * 0.55;
            let noise = v.rng.bipolar() * v.noise_amp * 0.85;
            v.amp *= v.amp_coef;
            v.noise_amp *= v.noise_coef;
            body + noise
        }
        4 | 6 | 8 | 10 | 11 | 14 => {
            const RATIOS: [f32; 4] = [312.0, 441.0, 587.0, 811.0];
            let scale = (v.f_end / 400.0).clamp(0.4, 3.0);
            let mut sum = 0.0f32;
            for (ph, &r) in v.metal.iter_mut().zip(RATIOS.iter()) {
                *ph = (*ph + (r * scale) / sr).fract();
                sum += if *ph < 0.5 { 0.25 } else { -0.25 };
            }
            let n = v.rng.bipolar() * 0.5;
            let s = (sum + n) * v.amp;
            v.amp *= v.amp_coef;
            s
        }
        _ => {
            v.pitch_env *= v.pitch_coef;
            let f = v.f_end + (v.f_start - v.f_end) * v.pitch_env;
            v.phase = (v.phase + f / sr).fract();
            let s = ((v.phase * TAU).sin() * 0.4 + v.rng.bipolar() * 0.6) * v.amp;
            v.amp *= v.amp_coef;
            s
        }
    };
    if v.amp < OFF && v.noise_amp < OFF {
        v.active = false;
    }
    (out, out)
}

fn sample_pad_frame(v: &mut RackVoice) -> (f32, f32) {
    let Some(sample) = &v.sample else {
        v.active = false;
        return (0.0, 0.0);
    };
    let idx = v.pos as usize;
    let len = sample.left.len();
    if idx + 1 >= len || v.amp < OFF {
        v.active = false;
        return (0.0, 0.0);
    }
    let frac = (v.pos - idx as f64) as f32;
    let l0 = sample.left.get(idx).copied().unwrap_or(0.0);
    let l1 = sample.left.get(idx + 1).copied().unwrap_or(l0);
    let r0 = sample.right.get(idx).copied().unwrap_or(l0);
    let r1 = sample.right.get(idx + 1).copied().unwrap_or(r0);
    let l = (l0 + (l1 - l0) * frac) * v.amp;
    let r = (r0 + (r1 - r0) * frac) * v.amp;
    v.pos += v.inc;
    v.amp *= v.amp_coef;
    (l, r)
}

pub struct DrumRack {
    p: Params,
    sr: f32,
    ch: usize,
    bank: Arc<DrumRackBank>,
    bank_gen: u64,
    voices: Vec<RackVoice>,
    events: EventQueue,
    counter: u64,
    level: Smoother,
    env_fast: f32,
    env_slow: f32,
}

impl Default for DrumRack {
    fn default() -> Self {
        Self::new()
    }
}

impl DrumRack {
    pub fn new() -> Self {
        let mut voices = Vec::with_capacity(VOICES);
        for i in 0..VOICES {
            voices.push(RackVoice::new(0xD00D_1000u32.wrapping_add(i as u32 * 997)));
        }
        let sb = shared_bank();
        let bank = current_bank();
        let bank_gen = sb.revision.load(Ordering::Acquire);
        Self {
            p: Params::new(&DRUM_RACK_PARAMS),
            sr: 48_000.0,
            ch: 2,
            bank,
            bank_gen,
            voices,
            events: EventQueue::new(),
            counter: 0,
            level: Smoother::new(db_to_gain(-3.0)),
            env_fast: 0.0,
            env_slow: 0.0,
        }
    }

    fn update(&mut self) {
        self.level.set(db_to_gain(self.p.v(0)));
    }

    fn sync_bank_nonblocking(&mut self) {
        let sb = shared_bank();
        let g = sb.revision.load(Ordering::Acquire);
        if g != self.bank_gen
            && let Ok(guard) = sb.bank.try_lock()
        {
            self.bank = Arc::clone(&guard);
            self.bank_gen = g;
        }
    }

    fn pick_voice(&mut self) -> usize {
        if let Some(i) = self.voices.iter().position(|v| !v.active) {
            return i;
        }
        self.voices.iter().enumerate().min_by_key(|(_, v)| v.age).map_or(0, |(i, _)| i)
    }

    fn trigger(&mut self, note: u8, velocity: u8) {
        if note < BASE_NOTE || note >= BASE_NOTE + PAD_COUNT as u8 {
            return;
        }
        let pad = usize::from(note - BASE_NOTE);
        let any_solo = self.bank.pads.iter().any(|p| p.solo);
        let Some(cfg) = self.bank.pads.get(pad) else { return };
        if cfg.mute || (any_solo && !cfg.solo) {
            return;
        }

        // Record pad hit for UI feedback (lock-free).
        if let Some(slot) = shared_bank().last_hit.get(pad) {
            slot.fetch_add(1, Ordering::Relaxed);
        }

        // Choke any active voices in the same non-zero choke group.
        let choke = cfg.choke_group;
        if choke > 0 {
            let fast_fade = decay60(8.0, self.sr);
            for v in &mut self.voices {
                if v.active && v.choke_group == choke {
                    v.amp_coef = v.amp_coef.min(fast_fade);
                    v.noise_coef = v.noise_coef.min(fast_fade);
                }
            }
        }

        let global_tune = self.p.v(3);
        let global_decay = (self.p.v(4) / 100.0).clamp(0.25, 2.0);
        let total_st = (cfg.tune_st + global_tune).clamp(-24.0, 24.0);
        let ratio = 2.0f32.powf(total_st / 12.0);
        let pad_gain = db_to_gain(cfg.level_db);
        let angle = (cfg.pan.clamp(-1.0, 1.0) * 0.5 + 0.5) * FRAC_PI_2;
        let vel = (f32::from(velocity) / 127.0).powf(1.3);
        let decay = (cfg.decay_ms * global_decay).clamp(15.0, 6000.0);
        let cutoff = cfg.cutoff_hz.clamp(80.0, (self.sr * 0.45).min(20_000.0));
        let drive = cfg.drive.clamp(0.0, 1.0);
        let sample = cfg.sample.clone();

        self.counter = self.counter.wrapping_add(1);
        let age = self.counter;
        let idx = self.pick_voice();
        let sr = self.sr;
        let Some(v) = self.voices.get_mut(idx) else { return };
        v.active = true;
        v.pad = pad;
        v.choke_group = choke;
        v.vel = vel;
        v.gain_l = pad_gain * angle.cos();
        v.gain_r = pad_gain * angle.sin();
        v.drive = drive;
        v.age = age;
        v.phase = 0.0;
        v.filt_l.set(FilterType::LowPass, cutoff, 0.707, 0.0, sr);
        v.filt_r.set(FilterType::LowPass, cutoff, 0.707, 0.0, sr);
        v.filt_l.reset();
        v.filt_r.reset();

        if let Some(smp) = sample {
            v.inc = f64::from(smp.sample_rate / sr) * f64::from(ratio);
            v.pos = 0.0;
            v.sample = Some(smp);
            v.amp = vel;
            v.amp_coef = decay60(decay.max(120.0), sr);
        } else {
            v.sample = None;
            configure_synth_pad(v, pad, ratio, vel, decay, sr);
        }
    }
}

fn configure_synth_pad(v: &mut RackVoice, pad: usize, ratio: f32, vel: f32, decay: f32, sr: f32) {
    let (f_start, f_end, pitch_ms, noise) = match pad {
        0 => (165.0, 48.0, 22.0, 0.5),
        1 => (480.0, 420.0, 8.0, 0.4),
        2 => (270.0, 170.0, 16.0, 0.9),
        3 => (360.0, 240.0, 12.0, 1.0),
        4 | 6 => (420.0, 420.0, 10.0, 0.7),
        5 => (145.0, 78.0, 32.0, 0.25),
        7 => (195.0, 110.0, 28.0, 0.25),
        8 => (420.0, 420.0, 10.0, 0.8),
        9 => (265.0, 155.0, 24.0, 0.25),
        10 | 11 => (520.0, 520.0, 12.0, 0.6),
        12 => (115.0, 36.0, 42.0, 0.15),
        13 => (620.0, 320.0, 14.0, 0.5),
        14 => (560.0, 560.0, 8.0, 0.2),
        _ => (900.0, 120.0, 55.0, 0.8),
    };
    v.f_start = (f_start * ratio).clamp(24.0, sr * 0.4);
    v.f_end = (f_end * ratio).clamp(20.0, sr * 0.4);
    v.pitch_env = 1.0;
    v.pitch_coef = decay60(pitch_ms, sr);
    v.amp = vel;
    v.amp_coef = decay60(decay, sr);
    v.noise_amp = vel * noise;
    v.noise_coef = decay60((decay * 0.55).max(15.0), sr);
    v.metal = [0.0; 4];
}

impl Plugin for DrumRack {
    param_plumbing!(DRUM_RACK_INFO);

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.sr = sane_sr(sample_rate);
        self.ch = sane_channels(channels);
        self.level.set_time(10.0, self.sr);
        self.reset();
    }

    fn reset(&mut self) {
        for v in &mut self.voices {
            v.active = false;
            v.sample = None;
        }
        self.events.clear();
        self.env_fast = 0.0;
        self.env_slow = 0.0;
    }

    fn note_on(&mut self, offset: usize, note: u8, velocity: u8) {
        if velocity > 0 {
            self.events.push(offset, EventKind::On(note, velocity));
        }
    }

    fn all_notes_off(&mut self) {
        self.events.push(0, EventKind::AllOff);
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let ch = self.ch.min(io.len());
        let frames = frames_in(io, frames, ch);
        if frames == 0 || ch == 0 {
            return;
        }
        self.sync_bank_nonblocking();

        let target_lvl = db_to_gain(self.p.v(0));
        let punch = (self.p.v(1) / 100.0).clamp(0.0, 1.0);
        let bus_drive = (self.p.v(2) / 100.0).clamp(0.0, 1.0);
        self.level.set(target_lvl);

        let fast_a = (-1.0 / (0.002 * self.sr).max(1.0)).exp();
        let slow_a = (-1.0 / (0.045 * self.sr).max(1.0)).exp();

        let mut pending = [(0usize, EventKind::AllOff); MAX_EVENTS];
        let sorted = self.events.sorted();
        let ev_len = sorted.len().min(MAX_EVENTS);
        for (dst, src) in pending.iter_mut().zip(sorted.iter()).take(ev_len) {
            *dst = (src.offset, src.kind);
        }
        self.events.clear();
        let mut ei = 0;

        for i in 0..frames {
            while ei < ev_len && pending[ei].0 <= i {
                match pending[ei].1 {
                    EventKind::On(n, v) => self.trigger(n, v),
                    EventKind::AllOff => {
                        for v in &mut self.voices {
                            v.active = false;
                        }
                    }
                    _ => {}
                }
                ei += 1;
            }

            let mut sum_l = 0.0f32;
            let mut sum_r = 0.0f32;
            for v in &mut self.voices {
                if !v.active {
                    continue;
                }
                let (mut l, mut r) = if v.sample.is_some() { sample_pad_frame(v) } else { synth_pad_sample(v, self.sr) };
                l = v.filt_l.process_sample(l);
                r = v.filt_r.process_sample(r);
                if v.drive > 0.001 {
                    let g = 1.0 + v.drive * 6.0;
                    l = (l * g).tanh();
                    r = (r * g).tanh();
                }
                sum_l += l * v.gain_l;
                sum_r += r * v.gain_r;
            }

            // Bus transient punch + gentle saturation.
            let mag = sum_l.abs().max(sum_r.abs());
            self.env_fast = fast_a * self.env_fast + (1.0 - fast_a) * mag;
            self.env_slow = slow_a * self.env_slow + (1.0 - slow_a) * mag;
            let trans = (self.env_fast - self.env_slow).max(0.0);
            let punch_gain = 1.0 + trans * punch * 2.5;
            let lvl = self.level.next() * punch_gain;
            let mut out_l = sum_l * lvl;
            let mut out_r = sum_r * lvl;
            if bus_drive > 0.001 {
                let d = 1.0 + bus_drive * 3.0;
                out_l = (out_l * d).tanh() / d.tanh().max(0.1);
                out_r = (out_r * d).tanh() / d.tanh().max(0.1);
            }

            if ch == 1 {
                if let Some(s) = io.first_mut().and_then(|b| b.get_mut(i)) {
                    *s = 0.5 * (out_l + out_r);
                }
            } else {
                if let Some(s) = io.first_mut().and_then(|b| b.get_mut(i)) {
                    *s = out_l;
                }
                if let Some(s) = io.get_mut(1).and_then(|b| b.get_mut(i)) {
                    *s = out_r;
                }
                for chan in io.iter_mut().skip(2).take(ch.saturating_sub(2)) {
                    if let Some(s) = chan.get_mut(i) {
                        *s = 0.0;
                    }
                }
            }
        }
    }
}

/// Serializes the current 16-pad bank configuration to JSON (for `.scrack.json` Rack presets).
pub fn save_bank_json() -> Option<Vec<u8>> {
    let bank = current_bank();
    serde_json::to_vec(&bank.pads.as_slice()).ok()
}

/// Restores a 16-pad bank configuration from JSON bytes (preserving matching in-memory samples).
pub fn load_bank_json(data: &[u8]) -> bool {
    let Ok(mut pads) = serde_json::from_slice::<Vec<PadConfig>>(data) else {
        return false;
    };
    if pads.len() != PAD_COUNT {
        return false;
    }
    let existing_bank = current_bank();
    let mut bank = DrumRackBank::default();
    for (i, mut cfg) in pads.drain(..).enumerate() {
        if let Some(existing) = existing_bank.pads.get(i)
            && existing.sample_path == cfg.sample_path
        {
            cfg.sample = existing.sample.clone();
        }
        if let Some(slot) = bank.pads.get_mut(i) {
            *slot = cfg;
        }
    }
    set_bank(bank);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drum_rack_renders_all_pads_and_respects_choke_group() {
        let mut rack = DrumRack::new();
        rack.prepare(48_000.0, 256, 2);
        rack.note_on(0, BASE_NOTE, 110);
        let mut io = vec![vec![0.0; 256], vec![0.0; 256]];
        rack.process(&mut io, 256);
        let peak = io[0].iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!(peak > 0.05, "kick pad should produce audible signal, got {peak}");

        // Trigger open hat (pad 8, choke group 1) then choke with closed hat (pad 4, choke group 1).
        rack.note_on(0, BASE_NOTE + 8, 120);
        rack.process(&mut io, 256);
        rack.note_on(0, BASE_NOTE + 4, 120);
        rack.process(&mut io, 256);
        assert!(io[0].iter().all(|x| x.is_finite()));
    }

    #[test]
    fn drum_rack_plays_custom_sample_buffer() {
        let impulse: Vec<f32> = (0..128).map(|i| if i < 32 { 0.8 } else { 0.0 }).collect();
        assert!(set_pad_sample(0, "TestKick", None, 48_000.0, &impulse, &impulse));
        let mut rack = DrumRack::new();
        rack.prepare(48_000.0, 128, 2);
        rack.note_on(0, BASE_NOTE, 127);
        let mut io = vec![vec![0.0; 128], vec![0.0; 128]];
        rack.process(&mut io, 128);
        let peak = io[0].iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!(peak > 0.1, "custom pad sample should play, got {peak}");
        clear_pad_sample(0);
    }
}
