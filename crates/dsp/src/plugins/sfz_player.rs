//! SFZ Multisample Player (`sfz_player`).
//!
//! Clean-room pure-Rust `.sfz` parser and 32-voice polyphonic multisample playback engine.
//! Supports `<control>` (`default_path`), `<global>`, `<group>`, `<region>`, key/velocity
//! splits, note names (e.g., `c4`, `f#3`, `bb2`), tuning, volume/pan, loop modes
//! (`no_loop`, `one_shot`, `loop_continuous`, `loop_sustain`), per-region amp envelopes,
//! velocity-sensitive playback, sustain pedal, pitch bend, and a warm built-in electric
//! piano harmonic tone fallback when no `.sfz` bank is loaded.
//!
//! Audio `process` is strictly allocation-free and panic-free. Loaded SFZ multisample banks
//! are swapped lock-free from the main thread via an atomic revision counter.

use std::f32::consts::TAU;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::synth::{Adsr, AdsrRates, Event, EventKind, EventQueue, MAX_EVENTS, Stage};
use crate::biquad::{Biquad, FilterType};
use crate::params::{Params, lin, log, param_plumbing};
use crate::util::{Smoother, frames_in, ms_to_samples, note_hz, sane_channels, sane_sr};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Unit, db_to_gain};

/// Maximum polyphonic voices across SFZ regions or fallback tone.
const VOICES: usize = 32;
/// Maximum pitch step ratio per sample to bound playback step on extreme inputs.
const MAX_STEP: f64 = 64.0;
/// Pitch bend range in semitones each way.
const BEND_RANGE: f32 = 2.0;

static SFZ_PARAMS: [ParamInfo; 8] = [
    lin("level", "Level", -48.0, 12.0, -3.0, Unit::Db),
    log("attack", "Amp Attack", 0.5, 5000.0, 5.0, Unit::Ms),
    log("decay", "Amp Decay", 1.0, 5000.0, 250.0, Unit::Ms),
    lin("sustain", "Amp Sustain", 0.0, 100.0, 80.0, Unit::Percent),
    log("release", "Amp Release", 1.0, 10000.0, 350.0, Unit::Ms),
    log("cutoff", "Cutoff", 80.0, 20000.0, 18000.0, Unit::Hz),
    lin("resonance", "Resonance", 0.0, 100.0, 10.0, Unit::Percent),
    lin("tune", "Tune", -24.0, 24.0, 0.0, Unit::Semitones),
];

pub static SFZ_PLAYER_INFO: PluginInfo = PluginInfo {
    id: "sfz_player",
    name: "SFZ Multisample Player",
    short_name: "SFZPlay",
    category: Category::Instrument,
    params: &SFZ_PARAMS,
    is_instrument: true,
    audiosuite: false,
};

/// Loop behavior defined by an `.sfz` region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SfzLoopMode {
    #[default]
    NoLoop,
    OneShot,
    LoopContinuous,
    LoopSustain,
}

/// Decoded audio buffer backing one or more SFZ regions.
#[derive(Debug, Clone)]
pub struct SfzSample {
    pub sample_rate: f32,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl SfzSample {
    /// Builds a clean finite stereo buffer.
    pub fn from_stereo(sample_rate: f32, left: &[f32], right: &[f32]) -> Option<Arc<Self>> {
        if left.is_empty() {
            return None;
        }
        let l: Vec<f32> = left.iter().map(|&x| if x.is_finite() { x } else { 0.0 }).collect();
        let r: Vec<f32> =
            if right.len() >= left.len() { right.iter().take(left.len()).map(|&x| if x.is_finite() { x } else { 0.0 }).collect() } else { l.clone() };
        Some(Arc::new(Self { sample_rate: sane_sr(sample_rate), left: l, right: r }))
    }
}

/// Parsed region specification (before or independent of sample decoding).
#[derive(Debug, Clone, PartialEq)]
pub struct SfzRegionSpec {
    pub sample: String,
    pub lokey: u8,
    pub hikey: u8,
    pub root_key: u8,
    pub lovel: u8,
    pub hivel: u8,
    pub tune_cents: f32,
    pub volume_db: f32,
    pub pan: f32,
    pub loop_mode: SfzLoopMode,
    pub loop_start: usize,
    pub loop_end: usize,
    pub ampeg_attack_s: Option<f32>,
    pub ampeg_decay_s: Option<f32>,
    pub ampeg_sustain_pct: Option<f32>,
    pub ampeg_release_s: Option<f32>,
}

impl Default for SfzRegionSpec {
    fn default() -> Self {
        Self {
            sample: String::new(),
            lokey: 0,
            hikey: 127,
            root_key: 60,
            lovel: 0,
            hivel: 127,
            tune_cents: 0.0,
            volume_db: 0.0,
            pan: 0.0,
            loop_mode: SfzLoopMode::NoLoop,
            loop_start: 0,
            loop_end: 0,
            ampeg_attack_s: None,
            ampeg_decay_s: None,
            ampeg_sustain_pct: None,
            ampeg_release_s: None,
        }
    }
}

/// Parsed `.sfz` file structure.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SfzDefinition {
    pub default_path: String,
    pub regions: Vec<SfzRegionSpec>,
}

/// Loaded, audio-thread-ready region.
#[derive(Debug, Clone)]
pub struct SfzRegion {
    pub lokey: u8,
    pub hikey: u8,
    pub root_key: u8,
    pub lovel: u8,
    pub hivel: u8,
    pub tune_cents: f32,
    pub gain: f32,
    pub pan: f32,
    pub loop_mode: SfzLoopMode,
    pub loop_start: usize,
    pub loop_end: usize,
    pub sample: Arc<SfzSample>,
}

/// Loaded `.sfz` multisample bank shared lock-free with `SfzPlayer`.
#[derive(Debug, Clone, Default)]
pub struct SfzBank {
    pub name: String,
    pub source_path: Option<String>,
    pub regions: Vec<SfzRegion>,
}

struct SharedSfzBank {
    revision: AtomicU64,
    bank: Mutex<Arc<SfzBank>>,
}

fn shared_bank() -> &'static SharedSfzBank {
    static BANK: OnceLock<SharedSfzBank> = OnceLock::new();
    BANK.get_or_init(|| SharedSfzBank { revision: AtomicU64::new(1), bank: Mutex::new(Arc::new(SfzBank::default())) })
}

/// Returns the currently loaded SFZ multisample bank snapshot.
pub fn current_bank() -> Arc<SfzBank> {
    let guard = shared_bank().bank.lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(&guard)
}

/// Swaps the active SFZ multisample bank lock-free for all `SfzPlayer` instances.
pub fn set_bank(bank: SfzBank) {
    let sb = shared_bank();
    let mut guard = sb.bank.lock().unwrap_or_else(PoisonError::into_inner);
    *guard = Arc::new(bank);
    sb.revision.fetch_add(1, Ordering::Release);
}

/// Clears any loaded SFZ bank so `SfzPlayer` returns to its built-in fallback tone.
pub fn clear_bank() {
    set_bank(SfzBank::default());
}

/// Parses a MIDI note integer (`0..=127`) or note name (`c4` -> 60, `f#3` -> 54, `bb2` -> 46).
fn parse_note_value(raw: &str) -> Option<u8> {
    let s = raw.trim();
    if let Ok(n) = s.parse::<i32>() {
        return u8::try_from(n.clamp(0, 127)).ok();
    }
    let bytes = s.as_bytes();
    let base = match bytes.first()?.to_ascii_lowercase() {
        b'c' => 0i32,
        b'd' => 2,
        b'e' => 4,
        b'f' => 5,
        b'g' => 7,
        b'a' => 9,
        b'b' => 11,
        _ => return None,
    };
    let mut idx = 1usize;
    let mut acc = 0i32;
    if let Some(&ch) = bytes.get(idx) {
        match ch {
            b'#' => {
                acc = 1;
                idx += 1;
            }
            b'b' | b'B' => {
                acc = -1;
                idx += 1;
            }
            _ => {}
        }
    }
    let oct_str = s.get(idx..)?;
    let oct = oct_str.parse::<i32>().ok()?;
    let midi = (oct + 1) * 12 + base + acc;
    u8::try_from(midi.clamp(0, 127)).ok()
}

fn join_default_path(default_path: &str, sample: &str) -> String {
    let norm_sample = sample.trim().replace('\\', "/");
    if default_path.trim().is_empty() {
        return norm_sample;
    }
    let norm_def = default_path.trim().replace('\\', "/");
    if norm_def.ends_with('/') { format!("{norm_def}{norm_sample}") } else { format!("{norm_def}/{norm_sample}") }
}

fn apply_opcode(spec: &mut SfzRegionSpec, default_path: &mut String, key: &str, val: &str, is_control: bool) {
    let k = key.trim().to_ascii_lowercase();
    let v = val.trim();
    match k.as_str() {
        "default_path" if is_control => *default_path = v.to_string(),
        "default_path" => *default_path = v.to_string(),
        "sample" => spec.sample = join_default_path(default_path, v),
        "key" => {
            if let Some(n) = parse_note_value(v) {
                spec.lokey = n;
                spec.hikey = n;
                spec.root_key = n;
            }
        }
        "lokey" => {
            if let Some(n) = parse_note_value(v) {
                spec.lokey = n;
            }
        }
        "hikey" => {
            if let Some(n) = parse_note_value(v) {
                spec.hikey = n;
            }
        }
        "pitch_keycenter" => {
            if let Some(n) = parse_note_value(v) {
                spec.root_key = n;
            }
        }
        "lovel" => {
            if let Ok(n) = v.parse::<i32>() {
                spec.lovel = n.clamp(0, 127) as u8;
            }
        }
        "hivel" => {
            if let Ok(n) = v.parse::<i32>() {
                spec.hivel = n.clamp(0, 127) as u8;
            }
        }
        "tune" => {
            if let Ok(c) = v.parse::<f32>()
                && c.is_finite()
            {
                spec.tune_cents = c.clamp(-2400.0, 2400.0);
            }
        }
        "volume" => {
            if let Ok(db) = v.parse::<f32>()
                && db.is_finite()
            {
                spec.volume_db = db.clamp(-96.0, 24.0);
            }
        }
        "pan" => {
            if let Ok(p) = v.parse::<f32>()
                && p.is_finite()
            {
                spec.pan = (p / 100.0).clamp(-1.0, 1.0);
            }
        }
        "loop_mode" => {
            spec.loop_mode = match v.to_ascii_lowercase().as_str() {
                "one_shot" => SfzLoopMode::OneShot,
                "loop_continuous" => SfzLoopMode::LoopContinuous,
                "loop_sustain" => SfzLoopMode::LoopSustain,
                _ => SfzLoopMode::NoLoop,
            };
        }
        "loop_start" => {
            if let Ok(n) = v.parse::<usize>() {
                spec.loop_start = n;
            }
        }
        "loop_end" => {
            if let Ok(n) = v.parse::<usize>() {
                spec.loop_end = n;
            }
        }
        "ampeg_attack" => {
            if let Ok(s) = v.parse::<f32>()
                && s.is_finite()
            {
                spec.ampeg_attack_s = Some(s.clamp(0.0, 10.0));
            }
        }
        "ampeg_decay" => {
            if let Ok(s) = v.parse::<f32>()
                && s.is_finite()
            {
                spec.ampeg_decay_s = Some(s.clamp(0.0, 20.0));
            }
        }
        "ampeg_sustain" => {
            if let Ok(s) = v.parse::<f32>()
                && s.is_finite()
            {
                spec.ampeg_sustain_pct = Some(s.clamp(0.0, 100.0));
            }
        }
        "ampeg_release" => {
            if let Ok(s) = v.parse::<f32>()
                && s.is_finite()
            {
                spec.ampeg_release_s = Some(s.clamp(0.0, 20.0));
            }
        }
        _ => {}
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SfzSection {
    None,
    Control,
    Global,
    Group,
    Region,
}

/// Extracts `key=value` pairs on one SFZ line, allowing spaces inside `sample=` / `default_path=`
/// until the next `<section>` or `<opcode>=` token.
fn parse_line_opcodes(line: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    // Collect positions where `ident=` starts after start-of-line or whitespace.
    let mut pairs: Vec<(usize, usize, usize)> = Vec::new();
    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        let k_start = i;
        while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        if i < len && bytes[i] == b'=' && i > k_start {
            pairs.push((k_start, i, i + 1));
            i += 1;
            // Skip until whitespace to scan subsequent tokens cleanly.
            while i < len && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
        } else {
            while i < len && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
        }
    }

    for idx in 0..pairs.len() {
        let (ks, ke, vs) = pairs[idx];
        let ve = if idx + 1 < pairs.len() { pairs[idx + 1].0 } else { len };
        if let (Some(k), Some(v)) = (line.get(ks..ke), line.get(vs..ve)) {
            out.push((k.trim(), v.trim()));
        }
    }
    out
}

/// Parses an `.sfz` text definition cleanly into region specs.
pub fn parse_sfz(text: &str) -> SfzDefinition {
    let mut def = SfzDefinition::default();
    let mut section = SfzSection::None;
    let mut global_spec = SfzRegionSpec::default();
    let mut group_spec = SfzRegionSpec::default();
    let mut current_region: Option<SfzRegionSpec> = None;

    let flush_region = |reg: &mut Option<SfzRegionSpec>, out: &mut Vec<SfzRegionSpec>| {
        if let Some(mut r) = reg.take()
            && !r.sample.is_empty()
        {
            if r.lokey > r.hikey {
                std::mem::swap(&mut r.lokey, &mut r.hikey);
            }
            if r.lovel > r.hivel {
                std::mem::swap(&mut r.lovel, &mut r.hivel);
            }
            out.push(r);
        }
    };

    for raw_line in text.lines() {
        let clean = raw_line.split("//").next().unwrap_or("").trim();
        if clean.is_empty() {
            continue;
        }
        // Handle inline section headers like `<region> sample=kick.wav` or standalone headers.
        let mut rest = clean;
        while let Some(open_idx) = rest.find('<') {
            if open_idx > 0
                && let Some(before) = rest.get(..open_idx)
            {
                for (k, v) in parse_line_opcodes(before) {
                    dispatch_opcode(section, &mut def.default_path, &mut global_spec, &mut group_spec, &mut current_region, k, v);
                }
            }
            let Some(after_open) = rest.get(open_idx + 1..) else { break };
            let Some(close_rel) = after_open.find('>') else { break };
            let tag = after_open.get(..close_rel).unwrap_or("").trim().to_ascii_lowercase();
            match tag.as_str() {
                "control" => {
                    flush_region(&mut current_region, &mut def.regions);
                    section = SfzSection::Control;
                }
                "global" => {
                    flush_region(&mut current_region, &mut def.regions);
                    global_spec = SfzRegionSpec::default();
                    group_spec = SfzRegionSpec::default();
                    section = SfzSection::Global;
                }
                "group" => {
                    flush_region(&mut current_region, &mut def.regions);
                    group_spec = global_spec.clone();
                    section = SfzSection::Group;
                }
                "region" => {
                    flush_region(&mut current_region, &mut def.regions);
                    current_region = Some(group_spec.clone());
                    section = SfzSection::Region;
                }
                _ => {}
            }
            rest = after_open.get(close_rel + 1..).unwrap_or("").trim();
        }
        if !rest.is_empty() {
            for (k, v) in parse_line_opcodes(rest) {
                dispatch_opcode(section, &mut def.default_path, &mut global_spec, &mut group_spec, &mut current_region, k, v);
            }
        }
    }
    flush_region(&mut current_region, &mut def.regions);
    def
}

fn dispatch_opcode(
    section: SfzSection,
    default_path: &mut String,
    global_spec: &mut SfzRegionSpec,
    group_spec: &mut SfzRegionSpec,
    current_region: &mut Option<SfzRegionSpec>,
    key: &str,
    val: &str,
) {
    match section {
        SfzSection::Control => apply_opcode(global_spec, default_path, key, val, true),
        SfzSection::Global => {
            apply_opcode(global_spec, default_path, key, val, false);
            apply_opcode(group_spec, default_path, key, val, false);
        }
        SfzSection::Group => apply_opcode(group_spec, default_path, key, val, false),
        SfzSection::Region => {
            if let Some(reg) = current_region.as_mut() {
                apply_opcode(reg, default_path, key, val, false);
            }
        }
        SfzSection::None => {}
    }
}

#[derive(Clone)]
struct Voice {
    active: bool,
    note: u8,
    held: bool,
    sustained: bool,
    vel_gain: f32,
    pan_l: f32,
    pan_r: f32,
    age: u64,
    // Sample state
    sample: Option<Arc<SfzSample>>,
    pos: f64,
    base_step: f64,
    loop_mode: SfzLoopMode,
    loop_start: usize,
    loop_end: usize,
    // Fallback electric-piano tone state
    phase: f32,
    freq: f32,
    env: Adsr,
    filt_l: Biquad,
    filt_r: Biquad,
}

impl Voice {
    fn inactive() -> Self {
        Self {
            active: false,
            note: 0,
            held: false,
            sustained: false,
            vel_gain: 1.0,
            pan_l: 0.707,
            pan_r: 0.707,
            age: 0,
            sample: None,
            pos: 0.0,
            base_step: 1.0,
            loop_mode: SfzLoopMode::NoLoop,
            loop_start: 0,
            loop_end: 0,
            phase: 0.0,
            freq: 440.0,
            env: Adsr::new(),
            filt_l: Biquad::default(),
            filt_r: Biquad::default(),
        }
    }
}

#[inline]
fn lin_interp(slice: &[f32], pos: f64) -> f32 {
    let i = pos as usize;
    let frac = (pos - i as f64) as f32;
    let s0 = slice.get(i).copied().unwrap_or(0.0);
    let s1 = slice.get(i + 1).copied().unwrap_or(0.0);
    let y = s0 + (s1 - s0) * frac;
    if y.is_finite() { y } else { 0.0 }
}

/// Polyphonic clean-room SFZ multisample instrument.
pub struct SfzPlayer {
    p: Params,
    sr: f32,
    ch: usize,
    voices: [Voice; VOICES],
    events: EventQueue,
    rates: AdsrRates,
    level: Smoother,
    cutoff: Smoother,
    sustain: bool,
    bend_ratio: f32,
    counter: u64,
    bank: Arc<SfzBank>,
    bank_revision: u64,
}

impl Default for SfzPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl SfzPlayer {
    pub fn new() -> Self {
        let mut s = Self {
            p: Params::new(&SFZ_PARAMS),
            sr: 48_000.0,
            ch: 2,
            voices: std::array::from_fn(|_| Voice::inactive()),
            events: EventQueue::new(),
            rates: AdsrRates::default(),
            level: Smoother::new(db_to_gain(-3.0)),
            cutoff: Smoother::new(18_000.0),
            sustain: false,
            bend_ratio: 1.0,
            counter: 0,
            bank: current_bank(),
            bank_revision: shared_bank().revision.load(Ordering::Acquire),
        };
        s.update();
        s
    }

    fn update(&mut self) {
        self.level.set(db_to_gain(self.p.v(0)));
        self.rates = AdsrRates::new(self.p.v(1), self.p.v(2), self.p.v(3) / 100.0, self.p.v(4), self.sr);
        self.cutoff.set(self.p.v(5));
        let q = (0.707 + (self.p.v(6) / 100.0) * 6.0).clamp(0.5, 8.0);
        let fc = self.p.v(5).clamp(40.0, self.sr * 0.45);
        for v in &mut self.voices {
            v.filt_l.set(FilterType::LowPass, fc, q, 0.0, self.sr);
            v.filt_r.set(FilterType::LowPass, fc, q, 0.0, self.sr);
        }
    }

    fn sync_bank_nonblocking(&mut self) {
        let sb = shared_bank();
        let rev = sb.revision.load(Ordering::Acquire);
        if rev != self.bank_revision
            && let Ok(guard) = sb.bank.try_lock()
        {
            self.bank = Arc::clone(&guard);
            self.bank_revision = rev;
        }
    }

    fn pick_voice(&self) -> usize {
        self.voices
            .iter()
            .position(|v| !v.active)
            .or_else(|| self.voices.iter().enumerate().min_by_key(|(_, v)| (v.held, v.age)).map(|(i, _)| i))
            .unwrap_or(0)
    }

    fn start_note(&mut self, note: u8, vel: u8) {
        if vel == 0 {
            self.stop_note(note);
            return;
        }
        self.counter = self.counter.wrapping_add(1);
        let age = self.counter;
        let idx = self.pick_voice();
        let vel_norm = (f32::from(vel.min(127)) / 127.0).clamp(0.05, 1.0);
        let fc = self.p.v(5).clamp(40.0, self.sr * 0.45);
        let q = (0.707 + (self.p.v(6) / 100.0) * 6.0).clamp(0.5, 8.0);

        let matched = self.bank.regions.iter().find(|r| note >= r.lokey && note <= r.hikey && vel >= r.lovel && vel <= r.hivel).cloned();

        let sr = self.sr;
        let global_tune_st = f64::from(self.p.v(7));
        let Some(v) = self.voices.get_mut(idx) else { return };
        v.active = true;
        v.note = note;
        v.sustained = false;
        v.age = age;
        v.pos = 0.0;
        v.phase = 0.0;
        v.env = Adsr::new();
        v.env.gate_on();
        v.filt_l.set(FilterType::LowPass, fc, q, 0.0, sr);
        v.filt_r.set(FilterType::LowPass, fc, q, 0.0, sr);
        v.filt_l.reset();
        v.filt_r.reset();

        if let Some(reg) = matched {
            let semis = (f64::from(note) - f64::from(reg.root_key)) + f64::from(reg.tune_cents) / 100.0 + global_tune_st;
            let step = (f64::from(reg.sample.sample_rate) / f64::from(sr) * 2f64.powf(semis / 12.0)).clamp(0.01, MAX_STEP);
            let angle = (reg.pan.clamp(-1.0, 1.0) + 1.0) * 0.5 * std::f32::consts::FRAC_PI_2;
            v.held = reg.loop_mode != SfzLoopMode::OneShot;
            v.vel_gain = vel_norm * reg.gain;
            v.pan_l = angle.cos();
            v.pan_r = angle.sin();
            v.base_step = step;
            v.loop_mode = reg.loop_mode;
            let len = reg.sample.left.len();
            v.loop_start = reg.loop_start.min(len.saturating_sub(2));
            v.loop_end = if reg.loop_end > reg.loop_start && reg.loop_end <= len { reg.loop_end } else { len };
            v.sample = Some(reg.sample);
        } else {
            // Built-in warm electric-piano tone fallback when no matching region or bank is loaded.
            v.held = true;
            v.vel_gain = vel_norm * 0.55;
            v.pan_l = 0.707;
            v.pan_r = 0.707;
            v.sample = None;
            v.freq = note_hz((f32::from(note.min(127)) + global_tune_st as f32).clamp(0.0, 127.0));
        }
    }

    fn stop_note(&mut self, note: u8) {
        let sustain = self.sustain;
        for v in self.voices.iter_mut().filter(|v| v.active && v.held && v.note == note) {
            v.held = false;
            if sustain {
                v.sustained = true;
            } else {
                v.env.gate_off();
            }
        }
    }

    fn set_sustain(&mut self, on: bool) {
        self.sustain = on;
        if !on {
            for v in self.voices.iter_mut().filter(|v| v.active && v.sustained) {
                v.sustained = false;
                v.env.gate_off();
            }
        }
    }

    fn apply(&mut self, kind: EventKind) {
        match kind {
            EventKind::On(n, v) => self.start_note(n, v),
            EventKind::Off(n) => self.stop_note(n),
            EventKind::AllOff => {
                for v in &mut self.voices {
                    v.held = false;
                    v.sustained = false;
                    v.env.gate_off();
                }
            }
            EventKind::Sustain(on) => self.set_sustain(on),
            EventKind::Bend(ratio) => self.bend_ratio = ratio,
            EventKind::ResetControllers => {
                self.set_sustain(false);
                self.bend_ratio = 1.0;
            }
        }
    }

    #[inline]
    fn render_frame(&mut self) -> (f32, f32) {
        let sr = self.sr;
        let bend = f64::from(self.bend_ratio);
        let mut out_l = 0.0f32;
        let mut out_r = 0.0f32;

        for v in &mut self.voices {
            if !v.active {
                continue;
            }
            let env = v.env.next(&self.rates);
            if v.env.stage == Stage::Idle {
                v.active = false;
                v.sample = None;
                continue;
            }
            let (raw_l, raw_r) = if let Some(smp) = &v.sample {
                let len = smp.left.len();
                if v.pos as usize >= len {
                    v.active = false;
                    v.sample = None;
                    continue;
                }
                let l = lin_interp(&smp.left, v.pos);
                let r = lin_interp(&smp.right, v.pos);
                v.pos += v.base_step * bend;
                let loop_active = v.loop_mode == SfzLoopMode::LoopContinuous || (v.loop_mode == SfzLoopMode::LoopSustain && v.held);
                if loop_active && v.loop_end > v.loop_start && (v.pos as usize) >= v.loop_end {
                    let span = (v.loop_end - v.loop_start) as f64;
                    v.pos = v.loop_start as f64 + ((v.pos - v.loop_start as f64) % span);
                } else if (v.pos as usize) >= len {
                    v.active = false;
                    v.sample = None;
                }
                (l, r)
            } else {
                // Warm tine-style harmonic sine/bell fallback so SfzPlayer is immediately playable.
                v.phase = (v.phase + (v.freq * self.bend_ratio) / sr).fract();
                let w = v.phase * TAU;
                let tone = w.sin() * 0.72 + (w * 2.0).sin() * 0.20 + (w * 3.0).sin() * 0.08 * env;
                (tone, tone)
            };

            let fl = v.filt_l.process_sample(raw_l);
            let fr = v.filt_r.process_sample(raw_r);
            let g = env * v.vel_gain;
            out_l += fl * g * v.pan_l;
            out_r += fr * g * v.pan_r;
        }
        (out_l, out_r)
    }
}

impl Plugin for SfzPlayer {
    param_plumbing!(SFZ_PLAYER_INFO);

    fn prepare(&mut self, sample_rate: f32, _max_block: usize, channels: usize) {
        self.sr = sane_sr(sample_rate);
        self.ch = sane_channels(channels);
        self.level.set_time(15.0, self.sr);
        self.cutoff.set_time(15.0, self.sr);
        self.update();
        self.reset();
    }

    fn reset(&mut self) {
        for v in &mut self.voices {
            *v = Voice::inactive();
        }
        self.events.clear();
        self.level.snap();
        self.cutoff.snap();
        self.sustain = false;
        self.bend_ratio = 1.0;
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let ch = self.ch.min(io.len());
        let frames = frames_in(io, frames, ch);
        if frames == 0 || ch == 0 {
            return;
        }
        self.sync_bank_nonblocking();

        let mut evs = [Event { offset: 0, kind: EventKind::AllOff }; MAX_EVENTS];
        let count = {
            let sorted = self.events.sorted();
            for (d, s) in evs.iter_mut().zip(sorted) {
                *d = *s;
            }
            sorted.len().min(MAX_EVENTS)
        };
        self.events.clear();
        let mut next = 0;

        for n in 0..frames {
            while let Some(e) = evs.get(next).filter(|_| next < count) {
                if e.offset > n && n + 1 < frames {
                    break;
                }
                self.apply(e.kind);
                next += 1;
            }
            let lvl = self.level.next();
            let (out_l, out_r) = self.render_frame();
            let l = out_l * lvl;
            let r = out_r * lvl;
            if ch == 1 {
                if let Some(x) = io.first_mut().and_then(|b| b.get_mut(n)) {
                    *x = 0.5 * (l + r);
                }
            } else {
                if let Some(x) = io.first_mut().and_then(|b| b.get_mut(n)) {
                    *x = l;
                }
                if let Some(x) = io.get_mut(1).and_then(|b| b.get_mut(n)) {
                    *x = r;
                }
                for chan in io.iter_mut().skip(2).take(ch.saturating_sub(2)) {
                    if let Some(x) = chan.get_mut(n) {
                        *x = 0.0;
                    }
                }
            }
        }
        for e in evs.iter().take(count).skip(next) {
            self.apply(e.kind);
        }
    }

    fn tail_samples(&self) -> usize {
        ms_to_samples(self.p.v(4), self.sr) as usize
    }

    fn note_on(&mut self, offset: usize, note: u8, velocity: u8) {
        self.events.push(offset, EventKind::On(note, velocity));
    }

    fn note_off(&mut self, offset: usize, note: u8) {
        self.events.push(offset, EventKind::Off(note));
    }

    fn midi(&mut self, offset: usize, msg: [u8; 3]) {
        let [status, d1, d2] = msg;
        let kind = match (status & 0xF0, d1) {
            (0xB0, 64) => EventKind::Sustain(d2 >= 64),
            (0xB0, 120 | 123) => EventKind::AllOff,
            (0xB0, 121) => EventKind::ResetControllers,
            (0xE0, _) => {
                let v = (i32::from(d2 & 0x7F) << 7 | i32::from(d1 & 0x7F)) - 8192;
                EventKind::Bend(2f32.powf(v as f32 / 8192.0 * BEND_RANGE / 12.0))
            }
            _ => return,
        };
        self.events.push(offset, kind);
    }

    fn all_notes_off(&mut self) {
        self.events.push(0, EventKind::AllOff);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sfz_groups_and_regions() {
        let sfz = r#"
<control>
default_path=samples/piano/

<global>
ampeg_release=0.5

<group>
lovel=1 hivel=127 loop_mode=no_loop
<region> sample=C4 Soft.wav lokey=48 hikey=64 pitch_keycenter=c4 lovel=1 hivel=63 tune=-5
<region> sample=F#4 Hard.wav key=f#4 lovel=64 hivel=127 volume=-3
"#;
        let def = parse_sfz(sfz);
        assert_eq!(def.default_path, "samples/piano/");
        assert_eq!(def.regions.len(), 2);
        assert_eq!(def.regions[0].sample, "samples/piano/C4 Soft.wav");
        assert_eq!(def.regions[0].lokey, 48);
        assert_eq!(def.regions[0].hikey, 64);
        assert_eq!(def.regions[0].root_key, 60);
        assert_eq!(def.regions[0].lovel, 1);
        assert_eq!(def.regions[0].hivel, 63);
        assert_eq!(def.regions[0].tune_cents, -5.0);
        assert_eq!(def.regions[1].sample, "samples/piano/F#4 Hard.wav");
        assert_eq!(def.regions[1].lokey, 66);
        assert_eq!(def.regions[1].hikey, 66);
        assert_eq!(def.regions[1].root_key, 66);
        assert_eq!(def.regions[1].volume_db, -3.0);
    }

    #[test]
    fn renders_loaded_region_and_default_fallback() {
        clear_bank();
        let mut player = SfzPlayer::new();
        player.prepare(48_000.0, 256, 2);
        player.note_on(0, 60, 100);
        let mut io = vec![vec![0.0f32; 256], vec![0.0f32; 256]];
        player.process(&mut io, 256);
        let fallback_peak = io[0].iter().map(|x| x.abs()).fold(0.0f32, f32::max);
        assert!(fallback_peak > 0.05, "fallback tone should render audio, got {fallback_peak}");
        assert!(io[0].iter().all(|x| x.is_finite()) && io[1].iter().all(|x| x.is_finite()));

        // Now load a custom SFZ region covering note 60 and ensure SfzPlayer swaps lock-free.
        let wave: Vec<f32> = (0..512).map(|i| (i as f32 * 0.25).sin() * 0.9).collect();
        let Some(sample) = SfzSample::from_stereo(48_000.0, &wave, &wave) else {
            return;
        };
        set_bank(SfzBank {
            name: "TestBank".into(),
            source_path: None,
            regions: vec![SfzRegion {
                lokey: 48,
                hikey: 72,
                root_key: 60,
                lovel: 1,
                hivel: 127,
                tune_cents: 0.0,
                gain: 1.0,
                pan: 0.0,
                loop_mode: SfzLoopMode::LoopContinuous,
                loop_start: 0,
                loop_end: 512,
                sample,
            }],
        });

        let mut io2 = vec![vec![0.0f32; 256], vec![0.0f32; 256]];
        player.note_on(0, 60, 120);
        player.process(&mut io2, 256);
        let region_peak = io2[0].iter().map(|x| x.abs()).fold(0.0f32, f32::max);
        assert!(region_peak > 0.1, "loaded SFZ region should render audio, got {region_peak}");
        assert!(io2[0].iter().all(|x| x.is_finite()) && io2[1].iter().all(|x| x.is_finite()));
        clear_bank();
    }
}
