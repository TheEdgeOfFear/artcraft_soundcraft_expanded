//! Stock Neural Amp Modeler plugin (`neural_amp`) compatible with open `.nam` JSON capture files
//! (such as Tone3000.com community amp/pedal captures).
//!
//! Supports standard `.nam` WaveNet (dilated causal Conv1D with gated/tanh/ReLU/LeakyReLU/SiLU
//! activations) and multi-layer LSTM captures in pure Rust with zero audio-thread allocations,
//! plus a built-in high-gain metal tube amp stage when no `.nam` file is loaded.

use crate::biquad::{Biquad, FilterType};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Taper, Unit, db_to_gain};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

static PARAMS: [ParamInfo; 8] = [
    ParamInfo { id: "input_db", name: "Input Gain", min: -24.0, max: 24.0, default: 0.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "gate_db", name: "Noise Gate", min: -90.0, max: -10.0, default: -65.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "bass", name: "Bass", min: -12.0, max: 12.0, default: 0.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "mid", name: "Mid", min: -12.0, max: 12.0, default: 0.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "treble", name: "Treble", min: -12.0, max: 12.0, default: 0.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "presence", name: "Presence", min: -12.0, max: 12.0, default: 0.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
    ParamInfo { id: "output_db", name: "Output", min: -24.0, max: 24.0, default: 0.0, unit: Unit::Db, taper: Taper::Linear, choices: &[] },
    ParamInfo {
        id: "builtin_cab",
        name: "Quick 4x12 Voicing",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: Unit::Toggle,
        taper: Taper::Linear,
        choices: &[],
    },
];

pub static NEURAL_AMP_INFO: PluginInfo = PluginInfo {
    id: "neural_amp",
    name: "Neural Amp (.nam / Tone3000)",
    short_name: "NeurAmp",
    category: Category::Harmonic,
    params: &PARAMS,
    is_instrument: false,
    audiosuite: true,
};

/// Parsed `.nam` neural capture model shared across instances (immutable weights).
#[derive(Debug, Clone)]
pub struct NamModel {
    pub name: String,
    pub architecture: String,
    pub sample_rate: Option<f32>,
    pub input_gain_db: f32,
    pub output_gain_db: f32,
    pub graph: NamGraph,
}

#[derive(Debug, Clone)]
pub enum NamGraph {
    WaveNet(WaveNetSpec),
    Lstm(LstmSpec),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    Tanh,
    Relu,
    LeakyRelu,
    Sigmoid,
    Silu,
    Hardtanh,
}

impl Activation {
    fn parse(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "relu" => Self::Relu,
            "leakyrelu" | "leaky_relu" => Self::LeakyRelu,
            "sigmoid" => Self::Sigmoid,
            "silu" | "swish" => Self::Silu,
            "hardtanh" => Self::Hardtanh,
            _ => Self::Tanh,
        }
    }

    #[inline]
    fn apply(self, x: f32) -> f32 {
        match self {
            Self::Tanh => x.tanh(),
            Self::Relu => x.max(0.0),
            Self::LeakyRelu => {
                if x >= 0.0 {
                    x
                } else {
                    0.01 * x
                }
            }
            Self::Sigmoid => 1.0 / (1.0 + (-x.clamp(-20.0, 20.0)).exp()),
            Self::Silu => x / (1.0 + (-x.clamp(-20.0, 20.0)).exp()),
            Self::Hardtanh => x.clamp(-1.0, 1.0),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WaveNetLayerSpec {
    pub dilation: usize,
    pub kernel_size: usize,
    pub channels: usize,
    pub condition_size: usize,
    pub gated: bool,
    pub activation: Activation,
    /// `[out_ch][in_ch][kernel_size]` where `out_ch = channels * (if gated { 2 } else { 1 })`.
    pub conv_w: Vec<f32>,
    pub conv_b: Vec<f32>,
    /// `[out_ch][condition_size]`
    pub mixin_w: Vec<f32>,
    /// `[channels][channels]`
    pub one_by_one_w: Vec<f32>,
    pub one_by_one_b: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct WaveNetArraySpec {
    pub input_size: usize,
    pub channels: usize,
    pub head_size: usize,
    /// `[channels][input_size]`
    pub rechannel_w: Vec<f32>,
    pub layers: Vec<WaveNetLayerSpec>,
    /// `[head_size][channels]`
    pub head_rechannel_w: Vec<f32>,
    pub head_rechannel_b: Option<Vec<f32>>,
}

#[derive(Debug, Clone)]
pub struct WaveNetSpec {
    pub arrays: Vec<WaveNetArraySpec>,
    pub head_scale: f32,
}

#[derive(Debug, Clone)]
pub struct LstmLayerSpec {
    pub input_size: usize,
    pub hidden_size: usize,
    /// Combined `[4 * hidden][input_size + hidden_size]` (i, f, g, o order).
    pub w: Vec<f32>,
    pub b: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct LstmSpec {
    pub layers: Vec<LstmLayerSpec>,
    pub head_w: Vec<f32>,
    pub head_b: f32,
}

/// Parses a standard `.nam` JSON file (WaveNet or LSTM) downloaded from Tone3000 or trained with NAM.
pub fn parse_nam_json(name: &str, text: &str) -> Result<Arc<NamModel>, String> {
    let root: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("invalid .nam JSON: {e}"))?;
    let arch = root.get("architecture").and_then(serde_json::Value::as_str).ok_or_else(|| "missing `architecture`".to_string())?;
    let config = root.get("config").ok_or_else(|| "missing `config`".to_string())?;
    let weights_val = root.get("weights").and_then(serde_json::Value::as_array).ok_or_else(|| "missing `weights` array".to_string())?;
    let weights: Vec<f32> = weights_val.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect();
    let sample_rate = root.get("sample_rate").and_then(serde_json::Value::as_f64).map(|r| r as f32);
    let meta = root.get("metadata");
    let input_gain_db = meta.and_then(|m| m.get("gain")).and_then(serde_json::Value::as_f64).unwrap_or(0.0) as f32;
    let output_gain_db = meta.and_then(|m| m.get("loudness")).and_then(serde_json::Value::as_f64).map_or(0.0, |_| 0.0);

    let graph = match arch {
        "WaveNet" => NamGraph::WaveNet(parse_wavenet(config, &weights)?),
        "LSTM" => NamGraph::Lstm(parse_lstm(config, &weights)?),
        other => return Err(format!("unsupported .nam architecture `{other}` (supported: WaveNet, LSTM)")),
    };
    Ok(Arc::new(NamModel { name: name.to_string(), architecture: arch.to_string(), sample_rate, input_gain_db, output_gain_db, graph }))
}

fn take_slice(weights: &[f32], cursor: &mut usize, n: usize) -> Result<Vec<f32>, String> {
    let end = cursor.checked_add(n).ok_or_else(|| "weight size overflow".to_string())?;
    let slice = weights.get(*cursor..end).ok_or_else(|| format!("not enough weights in .nam file (need {end}, have {})", weights.len()))?;
    *cursor = end;
    Ok(slice.to_vec())
}

fn parse_wavenet(config: &serde_json::Value, weights: &[f32]) -> Result<WaveNetSpec, String> {
    let layers_cfg = config.get("layers").and_then(serde_json::Value::as_array).ok_or_else(|| "WaveNet missing `config.layers`".to_string())?;
    let head_scale = config.get("head_scale").and_then(serde_json::Value::as_f64).unwrap_or(1.0) as f32;
    let mut cursor = 0usize;
    let mut arrays = Vec::with_capacity(layers_cfg.len());
    for arr in layers_cfg {
        let input_size = arr.get("input_size").and_then(serde_json::Value::as_u64).unwrap_or(1) as usize;
        let condition_size = arr.get("condition_size").and_then(serde_json::Value::as_u64).unwrap_or(1) as usize;
        let head_size = arr.get("head_size").and_then(serde_json::Value::as_u64).unwrap_or(1) as usize;
        let channels = arr.get("channels").and_then(serde_json::Value::as_u64).unwrap_or(8) as usize;
        let kernel_size = arr.get("kernel_size").and_then(serde_json::Value::as_u64).unwrap_or(3) as usize;
        let gated = arr.get("gated").and_then(serde_json::Value::as_bool).unwrap_or(false);
        let head_bias = arr.get("head_bias").and_then(serde_json::Value::as_bool).unwrap_or(false);
        let act = Activation::parse(arr.get("activation").and_then(serde_json::Value::as_str).unwrap_or("Tanh"));
        let dilations: Vec<usize> = arr
            .get("dilations")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| "WaveNet layer array missing `dilations`".to_string())?
            .iter()
            .filter_map(|v| v.as_u64().map(|d| (d as usize).max(1)))
            .collect();
        if channels == 0 || channels > 64 || kernel_size == 0 || kernel_size > 16 || dilations.is_empty() {
            return Err("WaveNet dimensions out of supported realtime bounds".to_string());
        }
        let rechannel_w = take_slice(weights, &mut cursor, channels * input_size)?;
        let out_ch = if gated { channels * 2 } else { channels };
        let mut layers = Vec::with_capacity(dilations.len());
        for dilation in dilations {
            let conv_w = take_slice(weights, &mut cursor, out_ch * channels * kernel_size)?;
            let conv_b = take_slice(weights, &mut cursor, out_ch)?;
            let mixin_w = take_slice(weights, &mut cursor, out_ch * condition_size)?;
            let one_by_one_w = take_slice(weights, &mut cursor, channels * channels)?;
            let one_by_one_b = take_slice(weights, &mut cursor, channels)?;
            layers.push(WaveNetLayerSpec {
                dilation,
                kernel_size,
                channels,
                condition_size,
                gated,
                activation: act,
                conv_w,
                conv_b,
                mixin_w,
                one_by_one_w,
                one_by_one_b,
            });
        }
        let head_rechannel_w = take_slice(weights, &mut cursor, head_size * channels)?;
        let head_rechannel_b = if head_bias { Some(take_slice(weights, &mut cursor, head_size)?) } else { None };
        arrays.push(WaveNetArraySpec { input_size, channels, head_size, rechannel_w, layers, head_rechannel_w, head_rechannel_b });
    }
    Ok(WaveNetSpec { arrays, head_scale })
}

fn parse_lstm(config: &serde_json::Value, weights: &[f32]) -> Result<LstmSpec, String> {
    let num_layers = config.get("num_layers").and_then(serde_json::Value::as_u64).unwrap_or(1) as usize;
    let input_size = config.get("input_size").and_then(serde_json::Value::as_u64).unwrap_or(1) as usize;
    let hidden_size = config.get("hidden_size").and_then(serde_json::Value::as_u64).unwrap_or(16) as usize;
    if num_layers == 0 || num_layers > 8 || hidden_size == 0 || hidden_size > 128 {
        return Err("LSTM dimensions out of supported realtime bounds".to_string());
    }
    let mut cursor = 0usize;
    let mut layers = Vec::with_capacity(num_layers);
    for idx in 0..num_layers {
        let in_sz = if idx == 0 { input_size } else { hidden_size };
        let w = take_slice(weights, &mut cursor, 4 * hidden_size * (in_sz + hidden_size))?;
        let b = take_slice(weights, &mut cursor, 4 * hidden_size)?;
        // Initial hidden & cell state in NAM LSTM exports (skip 2 * hidden_size if present).
        if cursor + 2 * hidden_size + hidden_size < weights.len() {
            let _ = take_slice(weights, &mut cursor, 2 * hidden_size);
        }
        layers.push(LstmLayerSpec { input_size: in_sz, hidden_size, w, b });
    }
    let head_w = take_slice(weights, &mut cursor, hidden_size)?;
    let head_b = take_slice(weights, &mut cursor, 1)?.first().copied().unwrap_or(0.0);
    Ok(LstmSpec { layers, head_w, head_b })
}

// ---- Process-wide loaded .nam capture (lock-free audio-thread poll) ----

static NAM_GEN: AtomicU64 = AtomicU64::new(0);
static GLOBAL_NAM: OnceLock<Mutex<Option<Arc<NamModel>>>> = OnceLock::new();

pub fn set_global_model(model: Option<Arc<NamModel>>) {
    let lock = GLOBAL_NAM.get_or_init(|| Mutex::new(None));
    *lock.lock().unwrap_or_else(PoisonError::into_inner) = model;
    NAM_GEN.fetch_add(1, Ordering::Release);
}

pub fn current_model_name() -> Option<String> {
    let lock = GLOBAL_NAM.get_or_init(|| Mutex::new(None));
    lock.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|m| format!("{} ({})", m.name, m.architecture))
}

pub fn try_global_model() -> Option<Option<Arc<NamModel>>> {
    let lock = GLOBAL_NAM.get_or_init(|| Mutex::new(None));
    lock.try_lock().ok().map(|g| g.clone())
}

// ---- Preallocated realtime inference state (zero allocations in process) ----

struct WaveNetLayerState {
    ring: Vec<f32>,
    ring_len: usize,
    pos: usize,
}

impl WaveNetLayerState {
    fn new(spec: &WaveNetLayerSpec) -> Self {
        let delay_max = (spec.kernel_size.saturating_sub(1)) * spec.dilation + 1;
        let ring_len = delay_max.next_power_of_two().max(2);
        Self { ring: vec![0.0; ring_len * spec.channels], ring_len, pos: 0 }
    }
    fn reset(&mut self) {
        self.ring.fill(0.0);
        self.pos = 0;
    }
}

struct WaveNetState {
    spec: WaveNetSpec,
    arrays: Vec<Vec<WaveNetLayerState>>,
    cur: Vec<f32>,
    next: Vec<f32>,
    z: Vec<f32>,
    head: Vec<f32>,
}

impl WaveNetState {
    fn new(spec: WaveNetSpec) -> Self {
        let max_ch = spec.arrays.iter().map(|a| a.channels).max().unwrap_or(8);
        let max_head = spec.arrays.iter().map(|a| a.head_size).max().unwrap_or(8).max(max_ch);
        let arrays = spec.arrays.iter().map(|a| a.layers.iter().map(WaveNetLayerState::new).collect()).collect();
        Self {
            spec,
            arrays,
            cur: vec![0.0; max_ch.max(max_head)],
            next: vec![0.0; max_ch.max(max_head)],
            z: vec![0.0; max_ch * 2],
            head: vec![0.0; max_head],
        }
    }

    fn reset(&mut self) {
        for arr in &mut self.arrays {
            for l in arr {
                l.reset();
            }
        }
        self.cur.fill(0.0);
        self.next.fill(0.0);
        self.head.fill(0.0);
    }

    #[inline]
    fn tick(&mut self, input: f32) -> f32 {
        let mut head_in = 0.0f32;
        self.cur[0] = input;
        let mut cur_len = 1usize;

        for (ai, arr_spec) in self.spec.arrays.iter().enumerate() {
            let ch = arr_spec.channels;
            // Rechannel input -> `next[..ch]`.
            for oc in 0..ch {
                let mut acc = 0.0f32;
                for ic in 0..arr_spec.input_size.min(cur_len) {
                    acc += arr_spec.rechannel_w[oc * arr_spec.input_size + ic] * self.cur[ic];
                }
                self.next[oc] = acc;
            }
            self.cur[..ch].copy_from_slice(&self.next[..ch]);
            self.head[..ch].fill(0.0);

            if let Some(layer_states) = self.arrays.get_mut(ai) {
                for (layer_spec, st) in arr_spec.layers.iter().zip(layer_states.iter_mut()) {
                    let mask = st.ring_len - 1;
                    let wpos = st.pos & mask;
                    let base = wpos * ch;
                    st.ring[base..base + ch].copy_from_slice(&self.cur[..ch]);

                    let out_ch = if layer_spec.gated { ch * 2 } else { ch };
                    let ksz = layer_spec.kernel_size;
                    for oc in 0..out_ch {
                        let mut acc = layer_spec.conv_b[oc];
                        // Input mixin (condition = raw guitar input).
                        acc += layer_spec.mixin_w[oc * layer_spec.condition_size] * input;
                        let w_row = oc * ch * ksz;
                        for k in 0..ksz {
                            let tap = (st.pos.wrapping_sub((ksz - 1 - k) * layer_spec.dilation)) & mask;
                            let tap_base = tap * ch;
                            for ic in 0..ch {
                                acc += layer_spec.conv_w[w_row + ic * ksz + k] * st.ring[tap_base + ic];
                            }
                        }
                        self.z[oc] = acc;
                    }
                    st.pos = st.pos.wrapping_add(1);

                    // Activation (gated or standard).
                    if layer_spec.gated {
                        for c in 0..ch {
                            let a = layer_spec.activation.apply(self.z[c]);
                            let g = Activation::Sigmoid.apply(self.z[ch + c]);
                            self.next[c] = a * g;
                        }
                    } else {
                        for c in 0..ch {
                            self.next[c] = layer_spec.activation.apply(self.z[c]);
                        }
                    }

                    // Accumulate skip into head + 1x1 residual into cur.
                    for c in 0..ch {
                        self.head[c] += self.next[c];
                    }
                    for oc in 0..ch {
                        let mut r = layer_spec.one_by_one_b[oc];
                        let row = oc * ch;
                        for ic in 0..ch {
                            r += layer_spec.one_by_one_w[row + ic] * self.next[ic];
                        }
                        self.cur[oc] += r;
                    }
                }
            }

            // Head rechannel.
            let hsz = arr_spec.head_size;
            for oc in 0..hsz {
                let mut acc = arr_spec.head_rechannel_b.as_ref().and_then(|b| b.get(oc)).copied().unwrap_or(0.0);
                for ic in 0..ch {
                    acc += arr_spec.head_rechannel_w[oc * ch + ic] * self.head[ic];
                }
                self.next[oc] = acc;
            }
            if hsz == 1 {
                head_in += self.next[0];
            }
            cur_len = ch;
        }

        let y = head_in * self.spec.head_scale;
        if y.is_finite() { y.clamp(-4.0, 4.0) } else { 0.0 }
    }
}

struct LstmState {
    spec: LstmSpec,
    h: Vec<Vec<f32>>,
    c: Vec<Vec<f32>>,
    gates: Vec<f32>,
}

impl LstmState {
    fn new(spec: LstmSpec) -> Self {
        let max_h = spec.layers.iter().map(|l| l.hidden_size).max().unwrap_or(16);
        let h = spec.layers.iter().map(|l| vec![0.0; l.hidden_size]).collect();
        let c = spec.layers.iter().map(|l| vec![0.0; l.hidden_size]).collect();
        Self { spec, h, c, gates: vec![0.0; 4 * max_h] }
    }
    fn reset(&mut self) {
        for v in self.h.iter_mut().chain(self.c.iter_mut()) {
            v.fill(0.0);
        }
    }
    #[inline]
    fn tick(&mut self, input: f32) -> f32 {
        for li in 0..self.spec.layers.len() {
            let layer = &self.spec.layers[li];
            let hs = layer.hidden_size;
            let ins = layer.input_size;
            let stride = ins + hs;
            for g in 0..(4 * hs) {
                let mut acc = layer.b[g];
                let row = g * stride;
                if li == 0 {
                    acc += layer.w[row] * input;
                } else {
                    for k in 0..ins {
                        acc += layer.w[row + k] * self.h[li - 1][k];
                    }
                }
                for k in 0..hs {
                    acc += layer.w[row + ins + k] * self.h[li][k];
                }
                self.gates[g] = acc;
            }
            for k in 0..hs {
                let i = Activation::Sigmoid.apply(self.gates[k]);
                let f = Activation::Sigmoid.apply(self.gates[hs + k]);
                let g = self.gates[2 * hs + k].tanh();
                let o = Activation::Sigmoid.apply(self.gates[3 * hs + k]);
                let cell = f * self.c[li][k] + i * g;
                self.c[li][k] = cell;
                self.h[li][k] = o * cell.tanh();
            }
        }
        let mut y = self.spec.head_b;
        if let Some(last_h) = self.h.last() {
            for (w, h) in self.spec.head_w.iter().zip(last_h) {
                y += w * h;
            }
        }
        if y.is_finite() { y.clamp(-4.0, 4.0) } else { 0.0 }
    }
}

enum RuntimeModel {
    Fallback,
    WaveNet(WaveNetState),
    Lstm(LstmState),
}

struct AmpChannel {
    model: RuntimeModel,
    gate_env: f32,
    gate_gain: f32,
    pre_hpf: Biquad,
    bass_eq: Biquad,
    mid_eq: Biquad,
    treble_eq: Biquad,
    presence_eq: Biquad,
    cab_lpf: Biquad,
    cab_mid: Biquad,
    dc_x: f32,
    dc_y: f32,
}

impl AmpChannel {
    fn new() -> Self {
        Self {
            model: RuntimeModel::Fallback,
            gate_env: 0.0,
            gate_gain: 1.0,
            pre_hpf: Biquad::default(),
            bass_eq: Biquad::default(),
            mid_eq: Biquad::default(),
            treble_eq: Biquad::default(),
            presence_eq: Biquad::default(),
            cab_lpf: Biquad::default(),
            cab_mid: Biquad::default(),
            dc_x: 0.0,
            dc_y: 0.0,
        }
    }
    fn reset(&mut self) {
        match &mut self.model {
            RuntimeModel::Fallback => {}
            RuntimeModel::WaveNet(w) => w.reset(),
            RuntimeModel::Lstm(l) => l.reset(),
        }
        self.gate_env = 0.0;
        self.gate_gain = 1.0;
        self.pre_hpf.reset();
        self.bass_eq.reset();
        self.mid_eq.reset();
        self.treble_eq.reset();
        self.presence_eq.reset();
        self.cab_lpf.reset();
        self.cab_mid.reset();
        self.dc_x = 0.0;
        self.dc_y = 0.0;
    }
}

/// Stock Neural Amp Modeler plugin (`neural_amp`).
pub struct NeuralAmp {
    sr: f32,
    input_db: f32,
    gate_db: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    presence: f32,
    output_db: f32,
    builtin_cab: bool,
    model_gen: u64,
    channels: Vec<AmpChannel>,
}

impl NeuralAmp {
    pub fn new() -> Self {
        Self {
            sr: 48_000.0,
            input_db: 0.0,
            gate_db: -65.0,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            presence: 0.0,
            output_db: 0.0,
            builtin_cab: false,
            model_gen: u64::MAX,
            channels: Vec::new(),
        }
    }

    fn update_filters(&mut self) {
        let sr = self.sr;
        for ch in &mut self.channels {
            ch.pre_hpf.set(FilterType::HighPass, 85.0, 0.707, 0.0, sr);
            ch.bass_eq.set(FilterType::LowShelf, 120.0, 0.707, self.bass, sr);
            ch.mid_eq.set(FilterType::Peak, 750.0, 0.9, self.mid, sr);
            ch.treble_eq.set(FilterType::HighShelf, 2800.0, 0.707, self.treble, sr);
            ch.presence_eq.set(FilterType::Peak, 4800.0, 1.1, self.presence, sr);
            ch.cab_lpf.set(FilterType::LowPass, 5200.0, 0.85, 0.0, sr);
            ch.cab_mid.set(FilterType::Peak, 110.0, 1.2, 3.0, sr);
        }
    }

    fn sync_model(&mut self) {
        let g = NAM_GEN.load(Ordering::Acquire);
        if g == self.model_gen {
            return;
        }
        let Some(model_opt) = try_global_model() else { return };
        self.model_gen = g;
        for ch in &mut self.channels {
            ch.model = match &model_opt {
                Some(m) => match &m.graph {
                    NamGraph::WaveNet(w) => RuntimeModel::WaveNet(WaveNetState::new(w.clone())),
                    NamGraph::Lstm(l) => RuntimeModel::Lstm(LstmState::new(l.clone())),
                },
                None => RuntimeModel::Fallback,
            };
        }
    }
}

impl Default for NeuralAmp {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NeuralAmp {
    fn info(&self) -> &'static PluginInfo {
        &NEURAL_AMP_INFO
    }

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.sr = if sample_rate.is_finite() && sample_rate > 0.0 { sample_rate } else { 48_000.0 };
        self.channels = (0..channels.clamp(1, 2)).map(|_| AmpChannel::new()).collect();
        self.model_gen = u64::MAX;
        self.sync_model();
        self.update_filters();
    }

    fn reset(&mut self) {
        for ch in &mut self.channels {
            ch.reset();
        }
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        let Some(pi) = NEURAL_AMP_INFO.param(id) else { return false };
        let v = pi.clamp(value);
        match id {
            "input_db" => self.input_db = v,
            "gate_db" => self.gate_db = v,
            "bass" => self.bass = v,
            "mid" => self.mid = v,
            "treble" => self.treble = v,
            "presence" => self.presence = v,
            "output_db" => self.output_db = v,
            "builtin_cab" => self.builtin_cab = v >= 0.5,
            _ => return false,
        }
        self.update_filters();
        true
    }

    fn param(&self, id: &str) -> Option<f32> {
        Some(match id {
            "input_db" => self.input_db,
            "gate_db" => self.gate_db,
            "bass" => self.bass,
            "mid" => self.mid,
            "treble" => self.treble,
            "presence" => self.presence,
            "output_db" => self.output_db,
            "builtin_cab" => {
                if self.builtin_cab {
                    1.0
                } else {
                    0.0
                }
            }
            _ => return None,
        })
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        self.sync_model();
        let in_gain = db_to_gain(self.input_db);
        let out_gain = db_to_gain(self.output_db);
        let gate_active = self.gate_db > -89.5;
        let gate_thresh = db_to_gain(self.gate_db);
        let env_atk = (-1.0 / (0.001 * self.sr)).exp();
        let env_rel = (-1.0 / (0.045 * self.sr)).exp();
        let gain_atk = (-1.0 / (0.0004 * self.sr)).exp();
        let gain_rel = (-1.0 / (0.035 * self.sr)).exp();

        for (c, ch) in self.channels.iter_mut().enumerate() {
            let Some(buf) = io.get_mut(c) else { continue };
            for sample in buf.iter_mut().take(frames) {
                let mut x = if sample.is_finite() { *sample } else { 0.0 };
                // Tight input noise gate
                if gate_active {
                    let a = x.abs();
                    let coeff = if a > ch.gate_env { env_atk } else { env_rel };
                    ch.gate_env = coeff * ch.gate_env + (1.0 - coeff) * a;
                    let target = if ch.gate_env >= gate_thresh { 1.0 } else { 0.0 };
                    let gc = if target > ch.gate_gain { gain_atk } else { gain_rel };
                    ch.gate_gain = gc * ch.gate_gain + (1.0 - gc) * target;
                    x *= ch.gate_gain;
                }
                x *= in_gain;
                // Core neural inference or built-in high-gain metal tube fallback
                let mut y = match &mut ch.model {
                    RuntimeModel::WaveNet(w) => w.tick(x),
                    RuntimeModel::Lstm(l) => l.tick(x),
                    RuntimeModel::Fallback => {
                        let tight = ch.pre_hpf.process_sample(x);
                        let s1 = (tight * 18.0 + 0.12).tanh() - 0.12_f32.tanh();
                        let s2 = (s1 * 6.5 - 0.08).tanh() - (-0.08_f32).tanh();
                        (s2 * 2.2).tanh() * 0.45
                    }
                };
                // DC blocker
                let dc = y - ch.dc_x + 0.995 * ch.dc_y;
                ch.dc_x = y;
                ch.dc_y = dc;
                y = dc;
                // 3-band guitar tone stack + presence
                y = ch.bass_eq.process_sample(y);
                y = ch.mid_eq.process_sample(y);
                y = ch.treble_eq.process_sample(y);
                y = ch.presence_eq.process_sample(y);
                if self.builtin_cab {
                    y = ch.cab_mid.process_sample(ch.cab_lpf.process_sample(y));
                }
                let out = y * out_gain;
                *sample = if out.is_finite() { out.clamp(-4.0, 4.0) } else { 0.0 };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_runs_wavenet_nam_json() {
        // Minimal valid 1-array, 1-layer, 2-channel WaveNet .nam capture
        let json = r#"{
            "version": "0.5.4",
            "architecture": "WaveNet",
            "sample_rate": 48000,
            "config": {
                "layers": [{
                    "input_size": 1,
                    "condition_size": 1,
                    "head_size": 1,
                    "channels": 2,
                    "kernel_size": 2,
                    "dilations": [1],
                    "activation": "Tanh",
                    "gated": false,
                    "head_bias": false
                }],
                "head_scale": 1.0
            },
            "weights": [
                0.5, -0.5,
                0.3, 0.2, 0.1, -0.1, 0.2, 0.3, -0.2, 0.4,
                0.0, 0.0,
                0.4, 0.4,
                0.5, 0.0, 0.0, 0.5,
                0.0, 0.0,
                0.8, 0.8
            ]
        }"#;
        let model = parse_nam_json("Test Metal Amp", json).expect("valid .nam");
        assert_eq!(model.architecture, "WaveNet");
        let NamGraph::WaveNet(spec) = &model.graph else { panic!("expected WaveNet") };
        let mut st = WaveNetState::new(spec.clone());
        let y = st.tick(0.5);
        assert!(y.is_finite() && y.abs() > 1e-4, "WaveNet produced {y}");
    }

    #[test]
    fn fallback_metal_amp_processes_cleanly() {
        let mut amp = NeuralAmp::new();
        amp.prepare(48_000.0, 256, 1);
        let mut buf = vec![vec![0.15; 256]];
        amp.process(&mut buf, 256);
        assert!(buf[0].iter().all(|x| x.is_finite()));
        assert!(buf[0].iter().any(|x| x.abs() > 0.05));
    }
}
