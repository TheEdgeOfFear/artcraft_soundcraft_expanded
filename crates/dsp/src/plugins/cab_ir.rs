//! Built-in Dual-IR Guitar Cabinet Loader (`cab_ir`).
//!
//! Blends up to two custom `.wav` guitar cabinet impulse responses (Cab A & Cab B) with phase
//! inversion, micro-delay phase alignment (0–5 ms), high-pass/low-pass filters, and a built-in
//! synthesized 4x12 metal cab default IR so it sounds like a mic'd cab out of the box.

use crate::biquad::{Biquad, FilterType};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Taper, Unit, db_to_gain};
use std::f32::consts::PI;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

const MAX_IR_TAPS: usize = 2048;
const MAX_DELAY_SAMPLES: usize = 512;

static PARAMS: [ParamInfo; 6] = [
    ParamInfo { id: "blend", name: "Cab A/B Blend", min: 0.0, max: 100.0, default: 0.0, unit: Unit::Percent, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "phase_b", name: "Cab B Phase Invert", min: 0.0, max: 1.0, default: 0.0, unit: Unit::Toggle, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "delay_b_ms", name: "Cab B Delay", min: 0.0, max: 5.0, default: 0.0, unit: Unit::Ms, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "hpf_hz", name: "High-Pass", min: 20.0, max: 300.0, default: 80.0, unit: Unit::Hz, taper: Taper::Log, choices: &[] },
    ParamInfo { id: "lpf_hz", name: "Low-Pass", min: 2500.0, max: 20000.0, default: 9500.0, unit: Unit::Hz, taper: Taper::Log, choices: &[] },
    ParamInfo { id: "output_db", name: "Output", min: -24.0, max: 24.0, default: 0.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
];

pub static CAB_IR_INFO: PluginInfo = PluginInfo {
    id: "cab_ir",
    name: "Guitar Cab IR Loader (Dual)",
    short_name: "CabIR",
    category: Category::Harmonic,
    params: &PARAMS,
    is_instrument: false,
    audiosuite: true,
};

#[derive(Debug, Clone)]
pub struct CabIrData {
    pub name: String,
    pub taps: Vec<f32>,
}

impl CabIrData {
    pub fn from_samples(name: &str, samples: &[f32]) -> Option<Arc<Self>> {
        let len = samples.len().min(MAX_IR_TAPS);
        if len == 0 {
            return None;
        }
        let mut taps = samples.get(..len)?.to_vec();
        let energy: f32 = taps.iter().map(|x| x * x).sum::<f32>().sqrt();
        if energy.is_finite() && energy > 1e-6 {
            let norm = (0.85 / energy).min(6.0);
            for x in &mut taps {
                *x = if x.is_finite() { *x * norm } else { 0.0 };
            }
        }
        Some(Arc::new(Self { name: name.to_string(), taps }))
    }

    /// Synthesizes a realistic 4x12 vintage-style closed-back metal guitar cabinet impulse response.
    pub fn default_4x12(sr: f32) -> Arc<Self> {
        let n = 512usize;
        let mut taps = vec![0.0f32; n];
        let mut lpf1 = Biquad::default();
        let mut lpf2 = Biquad::default();
        let mut hpf = Biquad::default();
        let mut res_lo = Biquad::default();
        let mut res_mid = Biquad::default();
        let mut notch = Biquad::default();
        lpf1.set(FilterType::LowPass, 4800.0, 0.9, 0.0, sr);
        lpf2.set(FilterType::LowPass, 5400.0, 0.707, 0.0, sr);
        hpf.set(FilterType::HighPass, 82.0, 0.85, 0.0, sr);
        res_lo.set(FilterType::Peak, 115.0, 2.0, 4.5, sr);
        res_mid.set(FilterType::Peak, 1850.0, 1.5, 3.0, sr);
        notch.set(FilterType::Peak, 4100.0, 3.5, -5.0, sr);
        for (i, dst) in taps.iter_mut().enumerate() {
            let mut x = if i == 0 { 1.0 } else { 0.0 };
            // Subtle early cabinet reflections
            if i == 17 {
                x += 0.14;
            } else if i == 31 {
                x -= 0.09;
            } else if i == 53 {
                x += 0.05;
            }
            let y =
                notch.process_sample(res_mid.process_sample(res_lo.process_sample(hpf.process_sample(lpf2.process_sample(lpf1.process_sample(x))))));
            let win = 0.5 * (1.0 + (PI * i as f32 / n as f32).cos());
            *dst = y * win;
        }
        Self::from_samples("Built-in 4x12 Metal Cab", &taps).unwrap_or_else(|| Arc::new(Self { name: "Default".into(), taps: vec![1.0] }))
    }
}

static CAB_GEN: AtomicU64 = AtomicU64::new(0);
static GLOBAL_CABS: OnceLock<Mutex<[Option<Arc<CabIrData>>; 2]>> = OnceLock::new();

pub fn set_global_ir(slot: usize, ir: Option<Arc<CabIrData>>) {
    if slot >= 2 {
        return;
    }
    let lock = GLOBAL_CABS.get_or_init(|| Mutex::new([None, None]));
    lock.lock().unwrap_or_else(PoisonError::into_inner)[slot] = ir;
    CAB_GEN.fetch_add(1, Ordering::Release);
}

pub fn current_ir_names() -> [Option<String>; 2] {
    let lock = GLOBAL_CABS.get_or_init(|| Mutex::new([None, None]));
    let g = lock.lock().unwrap_or_else(PoisonError::into_inner);
    [g[0].as_ref().map(|x| x.name.clone()), g[1].as_ref().map(|x| x.name.clone())]
}

pub fn try_global_irs() -> Option<[Option<Arc<CabIrData>>; 2]> {
    let lock = GLOBAL_CABS.get_or_init(|| Mutex::new([None, None]));
    lock.try_lock().ok().map(|g| g.clone())
}

struct CabChannel {
    ring: Vec<f32>,
    pos: usize,
    hpf: Biquad,
    lpf: Biquad,
}

impl CabChannel {
    fn new() -> Self {
        Self { ring: vec![0.0; MAX_IR_TAPS + MAX_DELAY_SAMPLES], pos: 0, hpf: Biquad::default(), lpf: Biquad::default() }
    }
    fn reset(&mut self) {
        self.ring.fill(0.0);
        self.pos = 0;
        self.hpf.reset();
        self.lpf.reset();
    }
}

pub struct CabIr {
    sr: f32,
    blend: f32,
    phase_b: bool,
    delay_b_ms: f32,
    hpf_hz: f32,
    lpf_hz: f32,
    output_db: f32,
    cab_gen: u64,
    ir_a: Arc<CabIrData>,
    ir_b: Option<Arc<CabIrData>>,
    channels: Vec<CabChannel>,
}

impl CabIr {
    pub fn new() -> Self {
        Self {
            sr: 48_000.0,
            blend: 0.0,
            phase_b: false,
            delay_b_ms: 0.0,
            hpf_hz: 80.0,
            lpf_hz: 9500.0,
            output_db: 0.0,
            cab_gen: u64::MAX,
            ir_a: CabIrData::default_4x12(48_000.0),
            ir_b: None,
            channels: Vec::new(),
        }
    }

    fn update_filters(&mut self) {
        for ch in &mut self.channels {
            ch.hpf.set(FilterType::HighPass, self.hpf_hz, 0.707, 0.0, self.sr);
            ch.lpf.set(FilterType::LowPass, self.lpf_hz, 0.707, 0.0, self.sr);
        }
    }

    fn sync_irs(&mut self) {
        let g = CAB_GEN.load(Ordering::Acquire);
        if g == self.cab_gen {
            return;
        }
        let Some([a, b]) = try_global_irs() else { return };
        self.cab_gen = g;
        self.ir_a = a.unwrap_or_else(|| CabIrData::default_4x12(self.sr));
        self.ir_b = b;
    }
}

impl Default for CabIr {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CabIr {
    fn info(&self) -> &'static PluginInfo {
        &CAB_IR_INFO
    }

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.sr = if sample_rate.is_finite() && sample_rate > 0.0 { sample_rate } else { 48_000.0 };
        self.channels = (0..channels.clamp(1, 2)).map(|_| CabChannel::new()).collect();
        self.cab_gen = u64::MAX;
        self.sync_irs();
        self.update_filters();
    }

    fn reset(&mut self) {
        for ch in &mut self.channels {
            ch.reset();
        }
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        let Some(pi) = CAB_IR_INFO.param(id) else { return false };
        let v = pi.clamp(value);
        match id {
            "blend" => self.blend = v,
            "phase_b" => self.phase_b = v >= 0.5,
            "delay_b_ms" => self.delay_b_ms = v,
            "hpf_hz" => self.hpf_hz = v,
            "lpf_hz" => self.lpf_hz = v,
            "output_db" => self.output_db = v,
            _ => return false,
        }
        self.update_filters();
        true
    }

    fn param(&self, id: &str) -> Option<f32> {
        Some(match id {
            "blend" => self.blend,
            "phase_b" => {
                if self.phase_b {
                    1.0
                } else {
                    0.0
                }
            }
            "delay_b_ms" => self.delay_b_ms,
            "hpf_hz" => self.hpf_hz,
            "lpf_hz" => self.lpf_hz,
            "output_db" => self.output_db,
            _ => return None,
        })
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        self.sync_irs();
        let out_gain = db_to_gain(self.output_db);
        let mix_b = if self.ir_b.is_some() { (self.blend / 100.0).clamp(0.0, 1.0) } else { 0.0 };
        let mix_a = 1.0 - mix_b;
        let sign_b = if self.phase_b { -1.0 } else { 1.0 };
        let delay_b = ((self.delay_b_ms * 0.001 * self.sr).round() as usize).min(MAX_DELAY_SAMPLES - 1);
        let taps_a = &self.ir_a.taps;
        let taps_b = self.ir_b.as_ref().map(|b| b.taps.as_slice());

        for (c, ch) in self.channels.iter_mut().enumerate() {
            let Some(buf) = io.get_mut(c) else { continue };
            let rlen = ch.ring.len();
            for sample in buf.iter_mut().take(frames) {
                let x = if sample.is_finite() { *sample } else { 0.0 };
                let p = ch.pos % rlen;
                ch.ring[p] = x;

                let mut acc_a = 0.0f32;
                for (k, &h) in taps_a.iter().enumerate() {
                    let idx = (p + rlen - k) % rlen;
                    acc_a += ch.ring[idx] * h;
                }
                let mut y = acc_a * mix_a;
                if let Some(tb) = taps_b
                    && mix_b > 1e-4
                {
                    let mut acc_b = 0.0f32;
                    for (k, &h) in tb.iter().enumerate() {
                        let idx = (p + rlen - (k + delay_b)) % rlen;
                        acc_b += ch.ring[idx] * h;
                    }
                    y += acc_b * mix_b * sign_b;
                }
                ch.pos = (p + 1) % rlen;
                y = ch.lpf.process_sample(ch.hpf.process_sample(y)) * out_gain;
                *sample = if y.is_finite() { y } else { 0.0 };
            }
        }
    }
}
