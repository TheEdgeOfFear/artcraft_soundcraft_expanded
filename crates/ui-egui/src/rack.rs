//! Modular Rack & Beat Workstation for SoundCraft ASIO Edition V1.2.
//!
//! Combines four tightly integrated production views that work seamlessly with built-in DSP,
//! hosted VST3, hosted CLAP, and the built-in Open-Source Plugin Portal:
//! 1. Device Rack & 32-Macro Controls (with `.scrack.json` presets & Portal quick-add)
//! 2. Polyrhythmic Step Sequencer, 16-Pad Drum Rack & MIDI Generators
//! 3. Parallel Chains, Rack Modulators (LFO / Env Follower / Step Mod) & Rear-Panel Patchbay
//! 4. Quantized Clip & Scene Launcher Grid + Retrospective MIDI Capture

mod clip_launcher;
mod core_library;
mod device_rack;
mod parallel_mod;
mod step_sequencer;

use crate::SoundApp;
use crate::theme::{Tokens, bold};
use egui::{Color32, RichText, Ui, vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_dsp::PluginInfo;
use soundcraft_model::{TrackId, TrackKind};
use std::collections::BTreeMap;

/// Active tab inside the Rack & Beat Workstation window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RackTab {
    #[default]
    DeviceRack,
    StepSequencer,
    ParallelAndPatchbay,
    ClipLauncher,
}

impl RackTab {
    const ALL: [Self; 4] = [Self::DeviceRack, Self::StepSequencer, Self::ParallelAndPatchbay, Self::ClipLauncher];

    const fn label(self) -> &'static str {
        match self {
            Self::DeviceRack => "Device Rack & Macros",
            Self::StepSequencer => "Step Sequencer & 16-Pad",
            Self::ParallelAndPatchbay => "Parallel, Mod & Patchbay",
            Self::ClipLauncher => "Clip Launcher & Capture",
        }
    }
}

/// Identifies a device slot on a track (`Instrument` or Insert `0..9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RackSlotRef {
    Instrument,
    Insert(usize),
}

impl RackSlotRef {
    pub fn to_cmd_value(self) -> Value {
        match self {
            Self::Instrument => json!("instrument"),
            Self::Insert(i) => json!(i),
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Instrument => "INST".into(),
            Self::Insert(i) => format!("FX {}", (b'A' + (i as u8).min(9)) as char),
        }
    }
}

/// One parameter target controlled by a Rack Macro knob or switch.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MacroMapping {
    pub track_id: u64,
    pub slot: RackSlotRef,
    pub param_id: String,
    pub param_name: String,
    pub min: f32,
    pub max: f32,
    pub invert: bool,
}

/// One of 32 Rack Macro controls (dial or on/off switch).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MacroControl {
    pub name: String,
    /// Normalized 0.0..=1.0 control value.
    pub value: f32,
    /// Switch mode snaps to 0.0 or 1.0 instead of continuous dial travel.
    pub is_switch: bool,
    /// Optional MIDI CC number (0..=127) for external controller mapping.
    pub midi_cc: Option<u8>,
    pub mappings: Vec<MacroMapping>,
}

impl MacroControl {
    fn new(index: usize) -> Self {
        Self { name: format!("Macro {}", index + 1), value: 0.5, is_switch: false, midi_cc: None, mappings: Vec::new() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModSourceKind {
    LfoSine,
    LfoTriangle,
    LfoSaw,
    LfoSquare,
    LfoSampleHold,
    EnvFollower,
    StepMod,
}

impl ModSourceKind {
    pub const ALL: [Self; 7] =
        [Self::LfoSine, Self::LfoTriangle, Self::LfoSaw, Self::LfoSquare, Self::LfoSampleHold, Self::EnvFollower, Self::StepMod];

    pub const fn label(self) -> &'static str {
        match self {
            Self::LfoSine => "LFO Sine",
            Self::LfoTriangle => "LFO Tri",
            Self::LfoSaw => "LFO Saw",
            Self::LfoSquare => "LFO Square",
            Self::LfoSampleHold => "LFO S&H",
            Self::EnvFollower => "Env Follower",
            Self::StepMod => "8-Step Mod",
        }
    }
}

/// Real-time Rack Modulator driving any Stock / VST3 / CLAP parameter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModulatorSlot {
    pub name: String,
    pub enabled: bool,
    pub kind: ModSourceKind,
    pub sync_tempo: bool,
    /// Rate in Hz (when unsynced) or cycles per bar (when synced: 0.25, 0.5, 1, 2, 4, 8).
    pub rate: f32,
    pub depth: f32,
    pub offset: f32,
    pub steps: [f32; 8],
    pub target: Option<MacroMapping>,
    #[serde(skip)]
    pub phase: f32,
    #[serde(skip)]
    pub last_out: f32,
    #[serde(skip)]
    pub sh_val: f32,
}

impl ModulatorSlot {
    fn new(idx: usize) -> Self {
        Self {
            name: format!("Mod {}", idx + 1),
            enabled: false,
            kind: match idx {
                0 => ModSourceKind::LfoSine,
                1 => ModSourceKind::EnvFollower,
                2 => ModSourceKind::StepMod,
                _ => ModSourceKind::LfoTriangle,
            },
            sync_tempo: true,
            rate: 1.0,
            depth: 0.35,
            offset: 0.5,
            steps: [0.2, 0.5, 0.8, 1.0, 0.7, 0.4, 0.9, 0.3],
            target: None,
            phase: 0.0,
            last_out: 0.5,
            sh_val: 0.5,
        }
    }
}

/// One cell in a Step Sequencer lane.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct StepCell {
    pub on: bool,
    pub vel: u8,
    pub chance: f32,
    pub ratchet: u8,
    pub micro: f32,
    pub gate: f32,
    pub pitch_off: i8,
}

impl Default for StepCell {
    fn default() -> Self {
        Self { on: false, vel: 105, chance: 1.0, ratchet: 1, micro: 0.0, gate: 0.8, pitch_off: 0 }
    }
}

/// One rhythmic lane in the Polyrhythmic Step Sequencer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepLane {
    pub name: String,
    pub note: u8,
    pub length: usize,
    pub rate_div: String,
    pub direction: String,
    pub mute: bool,
    pub solo: bool,
    pub euclid_hits: usize,
    pub euclid_rot: usize,
    pub steps: Vec<StepCell>,
}

impl StepLane {
    fn new(name: &str, note: u8, hits: &[usize]) -> Self {
        let mut steps = vec![StepCell::default(); 32];
        for &h in hits {
            if let Some(st) = steps.get_mut(h) {
                st.on = true;
                st.vel = if h % 4 == 0 { 118 } else { 96 };
            }
        }
        Self {
            name: name.to_string(),
            note,
            length: 16,
            rate_div: "1/16".into(),
            direction: "forward".into(),
            mute: false,
            solo: false,
            euclid_hits: hits.len().max(1),
            euclid_rot: 0,
            steps,
        }
    }
}

/// Follow action executed by a Clip Launcher slot after `bars` loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FollowAction {
    Loop,
    Next,
    Prev,
    Random,
    Stop,
}

impl FollowAction {
    pub const ALL: [Self; 5] = [Self::Loop, Self::Next, Self::Prev, Self::Random, Self::Stop];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Loop => "Loop",
            Self::Next => "Next",
            Self::Prev => "Prev",
            Self::Random => "Random",
            Self::Stop => "Stop",
        }
    }
}

/// Launch quantization for Clip & Scene Launcher triggers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LaunchQuant {
    Free,
    Quarter,
    Half,
    #[default]
    OneBar,
    TwoBars,
}

impl LaunchQuant {
    pub const ALL: [Self; 5] = [Self::Free, Self::Quarter, Self::Half, Self::OneBar, Self::TwoBars];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Quarter => "1/4",
            Self::Half => "1/2",
            Self::OneBar => "1 Bar",
            Self::TwoBars => "2 Bars",
        }
    }

    pub const fn beats(self) -> f64 {
        match self {
            Self::Free => 0.0,
            Self::Quarter => 1.0,
            Self::Half => 2.0,
            Self::OneBar => 4.0,
            Self::TwoBars => 8.0,
        }
    }
}

/// One cell in the Tracks x Scenes Clip Launcher Grid.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LauncherClip {
    pub name: String,
    pub filled: bool,
    pub color: [u8; 3],
    pub length_bars: u8,
    pub follow: FollowAction,
    pub follow_bars: u8,
    /// Snapshot of MIDI notes (pitch, vel, start_ticks, length_ticks) for live audition + timeline commit.
    pub notes: Vec<(u8, u8, i64, i64)>,
}

impl Default for LauncherClip {
    fn default() -> Self {
        Self {
            name: String::new(),
            filled: false,
            color: [68, 128, 180],
            length_bars: 1,
            follow: FollowAction::Loop,
            follow_bars: 2,
            notes: Vec::new(),
        }
    }
}

/// Recorded clip launch entry for committing a live Clip Launcher jam to the Edit Timeline.
#[derive(Debug, Clone)]
pub struct RecordedLaunch {
    pub track_id: u64,
    pub name: String,
    pub start_bars: i64,
    pub length_bars: i64,
    pub notes: Vec<(u8, u8, i64, i64)>,
}

/// Per-track parallel chain key/velocity zone metadata.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ChainZone {
    pub key_lo: u8,
    pub key_hi: u8,
    pub vel_lo: u8,
    pub vel_hi: u8,
}

impl Default for ChainZone {
    fn default() -> Self {
        Self { key_lo: 0, key_hi: 127, vel_lo: 1, vel_hi: 127 }
    }
}

/// Complete persistent state for the Rack & Beat Workstation.
pub struct RackWorkstationState {
    pub open: bool,
    pub active_tab: RackTab,
    pub locked_track: Option<TrackId>,
    pub status: String,

    // Phase 1: Device Rack & 32 Macros
    pub macros: Vec<MacroControl>,
    pub macro_bank: usize, // 0 = 1..16, 1 = 17..32
    pub mapping_macro: Option<usize>,
    pub show_add_device: bool,
    pub add_device_search: String,
    pub add_device_source: usize, // 0 = Stock, 1 = VST3/CLAP, 2 = Portal
    pub add_device_for_instrument: bool,
    pub missing_portal_plugins: Vec<String>,
    pub preset_name: String,
    pub show_core_library: bool,
    pub core_lib_search: String,
    pub core_lib_category: String,

    // Phase 2: Step Sequencer & 16-Pad Drum Rack
    pub lanes: Vec<StepLane>,
    pub selected_lane: usize,
    pub selected_step: usize,
    pub selected_pad: usize,
    pub slice_equal_mode: bool,
    pub slice_auto_pattern: bool,
    pub groove_template: usize,
    pub seq_running: bool,
    pub seq_sync_transport: bool,
    pub seq_bars: i64,
    pub seq_swing: f32,
    pub seq_phase_beats: f64,
    pub seq_last_step_idx: i64,
    pub seq_active_step: usize,
    pub seq_held_notes: Vec<(u8, f64)>,
    pub pad_flash: [f32; 16],
    pub pad_last_hits: [u64; 16],
    pub gen_root: i64,
    pub gen_scale: String,
    pub gen_bars: i64,
    pub gen_euclid_hits: i64,
    pub gen_euclid_steps: i64,

    // Phase 3: Parallel Chains & Modulators
    pub modulators: Vec<ModulatorSlot>,
    pub parallel_rack_name: String,
    pub chain_zones: BTreeMap<u64, ChainZone>,

    // Phase 4: Clip & Scene Launcher + Retrospective Capture
    pub scenes: usize,
    pub scene_names: Vec<String>,
    pub clips: BTreeMap<(u64, usize), LauncherClip>,
    pub active_scene_per_track: BTreeMap<u64, usize>,
    pub queued_scene_per_track: BTreeMap<u64, usize>,
    pub launch_quant: LaunchQuant,
    pub launcher_running: bool,
    pub launcher_record_to_arr: bool,
    pub launcher_beat: f64,
    pub launcher_last_tick_in_bar: i64,
    pub launcher_bar_count: i64,
    pub recorded_launches: Vec<RecordedLaunch>,
    pub retro_quantize: bool,
}

impl Default for RackWorkstationState {
    fn default() -> Self {
        let macros = (0..32).map(MacroControl::new).collect();
        let modulators = (0..4).map(ModulatorSlot::new).collect();
        let lanes = vec![
            StepLane::new("Kick", 36, &[0, 4, 8, 12]),
            StepLane::new("Snare", 38, &[4, 12]),
            StepLane::new("Closed Hat", 42, &[0, 2, 4, 6, 8, 10, 12, 14]),
            StepLane::new("Open Hat", 46, &[14]),
            StepLane::new("Clap", 39, &[4, 12]),
            StepLane::new("Sub 808", 48, &[0, 6, 10]),
        ];
        let scene_names = (1..=8).map(|i| format!("Scene {i}")).collect();
        Self {
            open: false,
            active_tab: RackTab::DeviceRack,
            locked_track: None,
            status: String::new(),
            macros,
            macro_bank: 0,
            mapping_macro: None,
            show_add_device: false,
            add_device_search: String::new(),
            add_device_source: 0,
            add_device_for_instrument: false,
            missing_portal_plugins: Vec::new(),
            preset_name: "My Rack".into(),
            show_core_library: false,
            core_lib_search: String::new(),
            core_lib_category: "All".into(),
            lanes,
            selected_lane: 0,
            selected_step: 0,
            selected_pad: 0,
            slice_equal_mode: false,
            slice_auto_pattern: true,
            groove_template: 0,
            seq_running: false,
            seq_sync_transport: true,
            seq_bars: 1,
            seq_swing: 0.0,
            seq_phase_beats: 0.0,
            seq_last_step_idx: -1,
            seq_active_step: 0,
            seq_held_notes: Vec::new(),
            pad_flash: [0.0; 16],
            pad_last_hits: [0; 16],
            gen_root: 60,
            gen_scale: "minor".into(),
            gen_bars: 2,
            gen_euclid_hits: 5,
            gen_euclid_steps: 16,
            modulators,
            parallel_rack_name: "Rack Split".into(),
            chain_zones: BTreeMap::new(),
            scenes: 8,
            scene_names,
            clips: BTreeMap::new(),
            active_scene_per_track: BTreeMap::new(),
            queued_scene_per_track: BTreeMap::new(),
            launch_quant: LaunchQuant::OneBar,
            launcher_running: false,
            launcher_record_to_arr: false,
            launcher_beat: 0.0,
            launcher_last_tick_in_bar: -1,
            launcher_bar_count: 0,
            recorded_launches: Vec::new(),
            retro_quantize: true,
        }
    }
}

/// Looks up `PluginInfo` for any built-in, CLAP, VST3, or AU plugin id.
pub(crate) fn lookup_plugin_info(id: &str) -> Option<&'static PluginInfo> {
    soundcraft_dsp::plugin_info(id)
        .or_else(|| soundcraft_clap_host::plugin_info(id))
        .or_else(|| soundcraft_vst3_host::plugin_info(id))
        .or_else(|| soundcraft_au_host::plugin_info(id))
}

/// Resolves the track currently focused in the Rack Workstation.
pub(crate) fn active_track(app: &SoundApp) -> Option<TrackId> {
    let s = app.engine.session();
    if let Some(locked) = app.rack.locked_track
        && s.track(locked).is_some()
    {
        return Some(locked);
    }
    if let Some(&sel) = s.edit.selected_tracks.first()
        && s.track(sel).is_some()
    {
        return Some(sel);
    }
    s.tracks.iter().find(|t| t.kind == TrackKind::Instrument).or_else(|| s.tracks.first()).map(|t| t.id)
}

/// Sends a virtual live MIDI message into the audio engine's `MidiFeed` (and ensures the target track hears it).
pub(crate) fn send_virtual_midi(app: &mut SoundApp, bytes: &[u8]) {
    if let Some(m) = &app.midi_inputs {
        m.feed().inject_virtual(bytes);
    }
}

/// Applies a single Macro's normalized value (0..1) across all its mapped device parameters.
pub(crate) fn apply_macro(app: &mut SoundApp, macro_idx: usize) {
    let Some(m) = app.rack.macros.get(macro_idx).cloned() else { return };
    let v = if m.is_switch { if m.value >= 0.5 { 1.0 } else { 0.0 } } else { m.value.clamp(0.0, 1.0) };
    for map in &m.mappings {
        let t = if map.invert { 1.0 - v } else { v };
        let val = map.min + (map.max - map.min) * t;
        let _ = app.engine.execute(
            "rack.set_param",
            &json!({
                "track": map.track_id,
                "slot": map.slot.to_cmd_value(),
                "param": map.param_id,
                "value": val,
            }),
        );
    }
}

/// Per-frame real-time tick for Step Sequencer playback, Rack Modulators, Pad hit flashes, and Clip Launcher.
pub fn step(app: &mut SoundApp, ctx: &egui::Context, dt: f32) {
    // 1. Decay 16-pad visual hit flashes and poll lock-free audio-thread hit counters.
    let counts = soundcraft_dsp::plugins::drum_rack::pad_hit_counters();
    for (i, &count) in counts.iter().enumerate() {
        if count != app.rack.pad_last_hits[i] {
            app.rack.pad_last_hits[i] = count;
            app.rack.pad_flash[i] = 1.0;
        } else if app.rack.pad_flash[i] > 0.0 {
            app.rack.pad_flash[i] = (app.rack.pad_flash[i] - dt * 5.0).max(0.0);
        }
    }

    let s = app.engine.session();
    let tick_now = s.tempo.samples_to_ticks(app.position(), s.sample_rate);
    let bpm = s.tempo.tempo_at_tick(tick_now).max(20.0);
    let playing = app.is_playing();

    // 2. Step Sequencer real-time playback (standalone or synced to SoundCraft transport).
    step_sequencer::tick_sequencer(app, dt, bpm, playing);

    // 3. Rack Modulators (LFO / Envelope Follower / 8-Step Modulator -> Stock/VST3/CLAP params).
    parallel_mod::tick_modulators(app, dt, bpm);

    // 4. Clip & Scene Launcher clock, quantization & follow actions.
    clip_launcher::tick_launcher(app, dt, bpm, playing);

    if app.rack.open
        && (app.rack.seq_running
            || app.rack.launcher_running
            || app.rack.modulators.iter().any(|m| m.enabled)
            || app.rack.pad_flash.iter().any(|&f| f > 0.0))
    {
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
}

/// Draws the Rack & Beat Workstation floating/dockable window.
pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    if !app.rack.open {
        return;
    }
    let mut open = app.rack.open;
    let t = Tokens::current();
    egui::Window::new(RichText::new(crate::localization::text("Rack & Beat Workstation")).font(bold(13.5)))
        .id(egui::Id::unique("SoundCraftRackWorkstation"))
        .open(&mut open)
        .default_size(vec2(1060.0, 660.0))
        .min_size(vec2(720.0, 420.0))
        .resizable(true)
        .show(ctx, |ui| {
            draw_header(app, ui, &t);
            ui.separator();
            match app.rack.active_tab {
                RackTab::DeviceRack => device_rack::show(app, ui),
                RackTab::StepSequencer => step_sequencer::show(app, ui),
                RackTab::ParallelAndPatchbay => parallel_mod::show(app, ui),
                RackTab::ClipLauncher => clip_launcher::show(app, ui),
            }
        });
    app.rack.open = open;
}

fn draw_header(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    ui.horizontal_wrapped(|ui| {
        for tab in RackTab::ALL {
            let sel = app.rack.active_tab == tab;
            if ui.selectable_label(sel, RichText::new(tab.label()).strong()).clicked() {
                app.rack.active_tab = tab;
            }
        }
        ui.separator();

        // Track focus / lock selector.
        let cur_tid = active_track(app);
        let cur_name = cur_tid.and_then(|id| app.engine.session().track(id).map(|tr| tr.name.clone())).unwrap_or_else(|| "No Track".into());
        let tracks: Vec<(TrackId, String, TrackKind)> = app.engine.session().tracks.iter().map(|tr| (tr.id, tr.name.clone(), tr.kind)).collect();
        egui::ComboBox::from_id_salt("rack_track_picker").selected_text(format!("Track: {cur_name}")).width(160.0).show_ui(ui, |ui| {
            if ui.selectable_label(app.rack.locked_track.is_none(), "Follow Selected Track").clicked() {
                app.rack.locked_track = None;
            }
            ui.separator();
            for (tid, name, kind) in &tracks {
                let is_sel = app.rack.locked_track == Some(*tid);
                if ui.selectable_label(is_sel, format!("{name} ({kind:?})")).clicked() {
                    app.rack.locked_track = Some(*tid);
                }
            }
        });

        if ui.button("+ New Synth Rack").clicked() {
            let _ = app.engine.execute(
                "rack.create_instrument",
                &json!({"name": "Synth Rack", "instrument": "subtractive_synth", "fx": ["saturator", "mod_delay", "rack_utility"]}),
            );
            app.rack.locked_track = app.engine.session().edit.selected_tracks.first().copied();
            app.rack.status = "Created Synth Rack track (SubtractiveSynth -> Saturator -> ModDelay -> RackUtility)".into();
        }
        if ui.button("+ New Drum Rack").clicked() {
            let _ = app.engine.execute(
                "rack.create_instrument",
                &json!({"name": "16-Pad Drum Rack", "instrument": "drum_rack", "fx": ["transient_shaper", "compressor", "rack_utility"]}),
            );
            app.rack.locked_track = app.engine.session().edit.selected_tracks.first().copied();
            app.rack.status = "Created 16-Pad Drum Rack track (DrumRack -> TransientShaper -> Compressor -> RackUtility)".into();
        }

        // Retrospective MIDI Capture quick badge.
        let retro_n = app.midi_inputs.as_ref().map_or(0, |m| m.feed().retrospective_count());
        let retro_lbl = if retro_n > 0 { format!("Capture MIDI ({retro_n})") } else { "Capture MIDI".into() };
        if ui
            .add_enabled(
                retro_n > 0,
                egui::Button::new(RichText::new(retro_lbl).color(if retro_n > 0 { Color32::from_rgb(130, 230, 170) } else { t.text_dim })),
            )
            .on_hover_text("Recover recent MIDI notes played without arming Record")
            .clicked()
        {
            clip_launcher::trigger_retro_capture(app);
        }

        if ui.button("Plugin Portal").on_hover_text("Browse & 1-click install free open-source VST3/CLAP synths, drum machines, and FX").clicked() {
            app.studio_tools.show_utilities = true;
            app.studio_tools.active_tab = crate::studio_tools::UtilityTab::PluginPortal;
        }
    });

    if !app.rack.status.is_empty() {
        ui.label(RichText::new(&app.rack.status).small().color(t.accent));
    }
}
