//! Behringer X-Touch One (0808-AAG) and Mackie Control Universal (MCU) integration.
//!
//! Connects automatically out of the box when an X-Touch One / MCU MIDI port is present, maps all
//! physical controls (motorized fader, fader touch, V-Pot pan, Rec/Solo/Mute/Select, Bank/Channel
//! track navigation, Master toggle, transport, jog wheel, automation modes, Undo/Save/Marker) to
//! SoundCraft commands, and sends live motorized fader, LED, meter, LCD scribble strip and
//! 7-segment display feedback back to the unit.

use crate::SoundApp;
use crate::theme::Tokens;
use egui::RichText;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{AutomationMode, TrackId, TrackKind};
use soundcraft_playback::mcu::{McuEvent, McuFeedback, McuPacket, McuSurface, format_scribble, mcu_button_name};

fn default_empty_json_obj() -> String {
    "{}".to_string()
}

/// Kind of MIDI message that triggers a custom control-surface command binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MidiTriggerKind {
    /// MIDI Note On (`0x90..=0x9F`) with velocity > 0.
    Note,
    /// MIDI Control Change (`0xB0..=0xBF`) with value > 0.
    Cc,
    /// MIDI Program Change (`0xC0..=0xCF`, common on foot controllers like Morningstar MC6).
    ProgramChange,
}

/// Which MIDI source port class a custom binding listens to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MidiTriggerSource {
    /// Matches both the MCU Control Surface port and any standard MIDI input device.
    #[default]
    Any,
    /// Matches only the MCU / Behringer X-Touch One control surface port.
    ControlSurface,
    /// Matches only standard MIDI input devices (e.g., Morningstar MC6MK2, keyboards, pads).
    MidiInput,
}

/// User-defined mapping from a hardware MIDI button/switch to any SoundCraft command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlSurfaceBinding {
    /// Human-readable trigger label (e.g., `"MCU F1"` or `"MIDI CC 20"`).
    pub label: String,
    #[serde(default)]
    pub source: MidiTriggerSource,
    pub kind: MidiTriggerKind,
    /// MIDI channel `1..=16` (`0` = any channel).
    pub channel: u8,
    /// Note number, CC number, or Program Change number (`0..=127`).
    pub number: u8,
    /// SoundCraft command ID (e.g., `"transport.rtz"`, `"markers.add"`, `"edit.undo"`).
    pub command_id: String,
    /// JSON object parameters passed to the command (e.g., `"{}"`).
    #[serde(default = "default_empty_json_obj")]
    pub params_json: String,
}

impl ControlSurfaceBinding {
    /// Whether this binding matches an incoming MIDI trigger from `incoming_source`.
    pub fn matches(&self, incoming_source: MidiTriggerSource, kind: MidiTriggerKind, channel: u8, number: u8) -> bool {
        let source_ok = self.source == MidiTriggerSource::Any || self.source == incoming_source;
        let ch_ok = self.channel == 0 || self.channel == channel;
        source_ok && self.kind == kind && ch_ok && self.number == number
    }

    /// Short summary of the bound MIDI trigger for UI display.
    pub fn trigger_summary(&self) -> String {
        let kind_str = match self.kind {
            MidiTriggerKind::Note => format!("Note {}", self.number),
            MidiTriggerKind::Cc => format!("CC {}", self.number),
            MidiTriggerKind::ProgramChange => format!("PC {}", self.number),
        };
        let ch_str = if self.channel == 0 { "Any Ch".to_string() } else { format!("Ch {}", self.channel) };
        if self.label.is_empty() { format!("{ch_str} {kind_str}") } else { format!("{} ({ch_str} {kind_str})", self.label) }
    }
}

/// Curated quick-pick commands shown at the top of the assignment dropdown.
const PRESET_COMMANDS: &[(&str, &str)] = &[
    ("Home / Return to Zero", "transport.rtz"),
    ("Go to End", "transport.go_to_end"),
    ("Play / Stop", "transport.toggle"),
    ("Play", "transport.play"),
    ("Stop", "transport.stop"),
    ("Record", "transport.record"),
    ("Pause", "transport.pause"),
    ("Half-Speed Playback", "transport.half_speed"),
    ("Loop Playback", "options.loop_playback"),
    ("Click / Metronome", "options.click"),
    ("Undo", "edit.undo"),
    ("Redo", "edit.redo"),
    ("Save Session", "file.save"),
    ("Add Marker", "markers.add"),
    ("Go to Next Marker", "markers.next"),
    ("Go to Previous Marker", "markers.previous"),
    ("Separate / Split Clip", "edit.separate"),
    ("Zoom In", "view.zoom_in"),
    ("Zoom Out", "view.zoom_out"),
    ("Mute Selected Track", "mix.mute"),
    ("Solo Selected Track", "mix.solo"),
    ("Record Arm Selected Track", "mix.record_arm"),
    ("New Audio Track", "track.new"),
];

/// Runtime state of the MCU / Behringer X-Touch One bridge and custom MIDI Learn mapper.
pub struct ControlSurfaceState {
    surface: McuSurface,
    packets: Vec<McuPacket>,
    master_mode: bool,
    fader_touched: bool,
    zoom_mode: bool,
    scrub_mode: bool,
    last_scan: f64,
    needs_sync: bool,
    /// Binding row currently waiting for a hardware MIDI button press.
    learn_index: Option<usize>,
    /// Last seen event counter from `app.midi_inputs` so standard MIDI controllers can trigger bindings.
    last_midi_count: Option<u32>,
    /// Search filter inside the command picker dropdown.
    cmd_filter: String,
    /// Row index whose raw command ID / JSON params editor is expanded.
    editing_params: Option<usize>,
}

impl Default for ControlSurfaceState {
    fn default() -> Self {
        Self {
            surface: McuSurface::new(),
            packets: Vec::with_capacity(64),
            master_mode: false,
            fader_touched: false,
            zoom_mode: false,
            scrub_mode: false,
            last_scan: -10.0,
            needs_sync: true,
            learn_index: None,
            last_midi_count: None,
            cmd_filter: String::new(),
            editing_params: None,
        }
    }
}

/// Extracts a momentary button trigger `(kind, channel 1..=16, number 0..=127)` from raw MIDI bytes.
/// When `is_mcu` is true, skips fader touch notes (`0x68`/`0x70`) and MCU relative encoders
/// (`CC 0x10` V-Pot, `CC 0x3C`/`0x58` Jog) so normal fader/knob use never hijacks button bindings.
fn extract_trigger(raw: [u8; 3], is_mcu: bool) -> Option<(MidiTriggerKind, u8, u8)> {
    let status = raw[0];
    let hi = status & 0xF0;
    let ch = (status & 0x0F) + 1;
    let d1 = raw[1] & 0x7F;
    let d2 = raw[2] & 0x7F;
    match hi {
        0x90 if d2 > 0 => {
            if is_mcu && (d1 == 0x68 || d1 == 0x70) {
                return None;
            }
            Some((MidiTriggerKind::Note, ch, d1))
        }
        0xB0 if d2 > 0 => {
            if is_mcu && matches!(d1, 0x10 | 0x3C | 0x58) {
                return None;
            }
            Some((MidiTriggerKind::Cc, ch, d1))
        }
        0xC0 => Some((MidiTriggerKind::ProgramChange, ch, d1)),
        _ => None,
    }
}

/// Executes a custom control-surface binding through the SoundCraft command registry.
fn run_binding(app: &mut SoundApp, binding: &ControlSurfaceBinding) {
    let id = binding.command_id.trim();
    if id.is_empty() {
        return;
    }
    let params: Value =
        if binding.params_json.trim().is_empty() { json!({}) } else { serde_json::from_str(&binding.params_json).unwrap_or_else(|_| json!({})) };
    let _ = app.run(id, params);
}

/// Captures a learned MIDI trigger into `app.ui.control_surface_bindings[idx]`.
fn apply_learned_trigger(app: &mut SoundApp, idx: usize, source: MidiTriggerSource, raw: [u8; 3], kind: MidiTriggerKind, ch: u8, num: u8) {
    let label = if source == MidiTriggerSource::ControlSurface {
        mcu_button_name(raw[0], raw[1]).map(str::to_string).unwrap_or_else(|| match kind {
            MidiTriggerKind::Note => format!("MCU Note {num}"),
            MidiTriggerKind::Cc => format!("MCU CC {num}"),
            MidiTriggerKind::ProgramChange => format!("MCU PC {num}"),
        })
    } else {
        match kind {
            MidiTriggerKind::Note => format!("MIDI Note {num}"),
            MidiTriggerKind::Cc => format!("MIDI CC {num}"),
            MidiTriggerKind::ProgramChange => format!("MIDI PC {num}"),
        }
    };
    if let Some(b) = app.ui.control_surface_bindings.get_mut(idx) {
        b.label = label;
        b.source = source;
        b.kind = kind;
        b.channel = ch;
        b.number = num;
        app.ui.status = format!("Assigned {} -> {}", b.trigger_summary(), b.command_id);
    }
    app.control_surface.learn_index = None;
}

/// Handles a raw MIDI button trigger from either the MCU port or a standard MIDI input device.
/// Returns `true` if MIDI Learn or at least one custom binding consumed the trigger.
fn handle_custom_trigger(app: &mut SoundApp, source: MidiTriggerSource, raw: [u8; 3]) -> bool {
    let is_mcu = source == MidiTriggerSource::ControlSurface;
    let Some((kind, ch, num)) = extract_trigger(raw, is_mcu) else { return false };
    if let Some(idx) = app.control_surface.learn_index {
        apply_learned_trigger(app, idx, source, raw, kind, ch, num);
        return true;
    }
    let matched: Vec<ControlSurfaceBinding> = app.ui.control_surface_bindings.iter().filter(|b| b.matches(source, kind, ch, num)).cloned().collect();
    if matched.is_empty() {
        return false;
    }
    for binding in &matched {
        run_binding(app, binding);
    }
    true
}

/// Polls the connected MCU surface and standard MIDI inputs once per frame, dispatches custom
/// button bindings and standard MCU events, and pushes updated feedback back to the hardware.
pub(crate) fn step(app: &mut SoundApp) {
    // Poll standard MIDI input devices (e.g. Morningstar MC6MK2, keyboards, foot switches) for
    // MIDI Learn and custom bindings even when no MCU surface is connected.
    if let Some(midi_in) = &app.midi_inputs {
        let (count, last) = midi_in.feed().activity();
        match app.control_surface.last_midi_count {
            None => app.control_surface.last_midi_count = Some(count),
            Some(prev) if prev != count => {
                app.control_surface.last_midi_count = Some(count);
                if let Some(ev) = last {
                    let _ = handle_custom_trigger(app, MidiTriggerSource::MidiInput, [ev.status, ev.data1, ev.data2]);
                }
            }
            Some(_) => {}
        }
    }

    let want_auto = app.ui.control_surface_auto;
    let has_manual = app.ui.control_surface_in.is_some() || app.ui.control_surface_out.is_some();
    if !want_auto && !has_manual {
        if app.control_surface.surface.is_connected() {
            app.control_surface.surface.disconnect();
        }
        return;
    }

    // Periodically scan for newly plugged-in X-Touch One hardware (every 3 seconds when disconnected).
    let scan_due =
        app.control_surface.needs_sync || (!app.control_surface.surface.is_connected() && app.uptime - app.control_surface.last_scan >= 3.0);
    if scan_due {
        app.control_surface.last_scan = app.uptime;
        app.control_surface.needs_sync = false;
        let want_in = app.ui.control_surface_in.clone();
        let want_out = app.ui.control_surface_out.clone();
        app.control_surface.surface.sync_ports(want_auto, want_in.as_deref(), want_out.as_deref());
    }

    if !app.control_surface.surface.is_connected() {
        return;
    }

    let mut packets = std::mem::take(&mut app.control_surface.packets);
    packets.clear();
    app.control_surface.surface.drain_packets(&mut packets);
    for pkt in packets.iter().copied() {
        if handle_custom_trigger(app, MidiTriggerSource::ControlSurface, pkt.raw) {
            continue;
        }
        if let Some(ev) = pkt.event {
            dispatch_event(app, ev);
        }
    }
    app.control_surface.packets = packets;

    let fb = build_feedback(app);
    app.control_surface.surface.send_feedback(&fb);
}

/// Returns the track currently controlled by the X-Touch One's channel strip: the Master fader
/// when Master mode is active, otherwise the first selected track (or the first mixable track).
fn active_track_id(app: &SoundApp) -> Option<TrackId> {
    let s = app.engine.session();
    if app.control_surface.master_mode
        && let Some(m) = s.tracks.iter().find(|t| t.kind == TrackKind::Master)
    {
        return Some(m.id);
    }
    s.edit
        .selected_tracks
        .iter()
        .copied()
        .find(|id| s.track(*id).is_some_and(|t| t.kind != TrackKind::Video))
        .or_else(|| s.tracks.iter().find(|t| t.kind != TrackKind::Video).map(|t| t.id))
}

/// Selects a track relative to the currently selected track (`delta` = ±1 for Channel, ±8 for Bank).
fn step_track(app: &mut SoundApp, delta: isize) {
    let ids: Vec<TrackId> = app.engine.session().tracks.iter().filter(|t| t.kind != TrackKind::Video).map(|t| t.id).collect();
    if ids.is_empty() {
        return;
    }
    let cur = active_track_id(app).and_then(|id| ids.iter().position(|x| *x == id)).unwrap_or(0);
    let next = (cur as isize + delta).clamp(0, ids.len().saturating_sub(1) as isize) as usize;
    if let Some(&target) = ids.get(next) {
        app.control_surface.master_mode = false;
        let _ = app.run("track.select", json!({"tracks": [target.0]}));
        app.edit_scroll_into_view = Some(target);
        app.mix_scroll_into_view = Some(target);
    }
}

fn dispatch_event(app: &mut SoundApp, ev: McuEvent) {
    match ev {
        McuEvent::FaderTouch(down) => {
            app.control_surface.fader_touched = down;
            if !down {
                app.engine.end_merge();
            }
        }
        McuEvent::FaderDb(db) => {
            if let Some(id) = active_track_id(app) {
                let _ = app.engine.execute_merged("mix.volume", &json!({"track": id.0, "db": db}), &format!("mcu-fader:{}", id.0));
            }
        }
        McuEvent::VPot(steps) => {
            if let Some(id) = active_track_id(app) {
                let cur = app.engine.session().track(id).and_then(|t| t.mixer.pan.first().copied()).unwrap_or(0.0);
                let next = (cur + f32::from(steps) * 0.04).clamp(-1.0, 1.0);
                let _ = app.engine.execute_merged("mix.pan", &json!({"track": id.0, "pan": next, "index": 0}), &format!("mcu-pan:{}", id.0));
            }
        }
        McuEvent::VPotPress => {
            if let Some(id) = active_track_id(app) {
                let _ = app.run("mix.pan", json!({"track": id.0, "pan": 0.0, "index": 0}));
            }
        }
        McuEvent::RecArm => {
            if let Some(id) = active_track_id(app) {
                let _ = app.run("mix.record_arm", json!({"tracks": [id.0]}));
            }
        }
        McuEvent::Solo => {
            if let Some(id) = active_track_id(app) {
                let _ = app.run("mix.solo", json!({"tracks": [id.0]}));
            }
        }
        McuEvent::Mute => {
            if let Some(id) = active_track_id(app) {
                let _ = app.run("mix.mute", json!({"tracks": [id.0]}));
            }
        }
        McuEvent::Select => {
            if let Some(id) = active_track_id(app) {
                app.edit_scroll_into_view = Some(id);
                app.mix_scroll_into_view = Some(id);
            }
        }
        McuEvent::MasterToggle => {
            app.control_surface.master_mode = !app.control_surface.master_mode;
        }
        McuEvent::ChannelLeft => step_track(app, -1),
        McuEvent::ChannelRight => step_track(app, 1),
        McuEvent::BankLeft => step_track(app, -8),
        McuEvent::BankRight => step_track(app, 8),
        McuEvent::Play => {
            let _ = app.run("transport.play", json!({}));
        }
        McuEvent::Stop => {
            let _ = app.run("transport.stop", json!({}));
        }
        McuEvent::Record => {
            let _ = app.run("transport.record", json!({}));
        }
        McuEvent::Rewind => {
            let _ = app.run("transport.rewind", json!({}));
        }
        McuEvent::FastForward => {
            let _ = app.run("transport.fast_forward", json!({}));
        }
        McuEvent::Cycle => {
            let _ = app.run("options.loop_playback", json!({}));
        }
        McuEvent::Click => {
            let _ = app.run("options.click", json!({}));
        }
        McuEvent::Undo => {
            let _ = app.run("edit.undo", json!({}));
        }
        McuEvent::Save => {
            let _ = app.run("file.save", json!({}));
        }
        McuEvent::Marker => {
            let _ = app.run("markers.add", json!({}));
        }
        McuEvent::Read => set_auto_mode(app, "read"),
        McuEvent::Write => set_auto_mode(app, "write"),
        McuEvent::Touch => set_auto_mode(app, "touch"),
        McuEvent::Latch => set_auto_mode(app, "latch"),
        McuEvent::Zoom => {
            app.control_surface.zoom_mode = !app.control_surface.zoom_mode;
        }
        McuEvent::Scrub => {
            app.control_surface.scrub_mode = !app.control_surface.scrub_mode;
        }
        McuEvent::Jog(steps) => {
            let sr = app.engine.session().sample_rate.as_f64();
            // Coarse: 0.25 s per detent; Scrub mode: fine 0.02 s per detent.
            let step_samples = (sr * if app.control_surface.scrub_mode { 0.02 } else { 0.25 }) as i64;
            let pos = app.position().saturating_add(i64::from(steps).saturating_mul(step_samples)).max(0);
            let _ = app.run("transport.locate", json!({"samples": pos}));
        }
        McuEvent::Up => step_track(app, -1),
        McuEvent::Down => step_track(app, 1),
        McuEvent::Left => {
            if app.control_surface.zoom_mode {
                let _ = app.run("view.zoom_out", json!({}));
            } else {
                let _ = app.run("transport.rewind", json!({}));
            }
        }
        McuEvent::Right => {
            if app.control_surface.zoom_mode {
                let _ = app.run("view.zoom_in", json!({}));
            } else {
                let _ = app.run("transport.fast_forward", json!({}));
            }
        }
        McuEvent::Nudge | McuEvent::FnKey(_) => {}
    }
}

fn set_auto_mode(app: &mut SoundApp, mode: &str) {
    if let Some(id) = active_track_id(app) {
        let _ = app.run("mix.automation_mode", json!({"tracks": [id.0], "mode": mode}));
    }
}

fn build_feedback(app: &SoundApp) -> McuFeedback {
    let s = app.engine.session();
    let tid = active_track_id(app);
    let track = tid.and_then(|id| s.track(id));
    let (volume_db, pan, rec_arm, solo, mute, auto_mode, name) = match track {
        Some(t) => (
            t.mixer.volume_db,
            t.mixer.pan.first().copied().unwrap_or(0.0),
            t.mixer.record_arm,
            t.mixer.solo,
            t.mixer.mute,
            t.mixer.automation_mode,
            t.name.as_str(),
        ),
        None => (0.0, 0.0, false, false, false, AutomationMode::Read, "Master"),
    };
    let meter_peak =
        tid.and_then(|id| app.meters.get(&id)).map_or(app.main_meter.level[0].max(app.main_meter.level[1]), |m| m.level[0].max(m.level[1]));

    let bottom_str = if volume_db <= -140.0 { "-inf dB".to_string() } else { format!("{volume_db:+5.1}dB") };

    // Format Bars | Beats | Ticks into the 10-digit 7-segment display: "BBB BB TTT".
    let pos = app.position().max(0);
    let tick = s.tempo.samples_to_ticks(pos, s.sample_rate).max(0);
    let tpq = soundcraft_time::TICKS_PER_QUARTER.max(1);
    let total_beats = tick / tpq;
    let sub = tick % tpq;
    let bar = (total_beats / 4 + 1).min(999);
    let beat = (total_beats % 4 + 1).min(99);
    let tc_str = format!("{bar:>3}{beat:>2}{sub:>5}");
    let mut timecode = *b"          ";
    for (dst, b) in timecode.iter_mut().zip(tc_str.as_bytes()) {
        *dst = *b;
    }

    McuFeedback {
        volume_db,
        pan,
        meter_peak,
        fader_touched: app.control_surface.fader_touched,
        rec_arm,
        solo,
        mute,
        selected: track.is_some(),
        master_mode: app.control_surface.master_mode,
        playing: app.engine.transport.playing,
        stopped: !app.engine.transport.playing,
        recording: app.engine.transport.recording,
        loop_on: s.edit.loop_playback,
        click_on: s.edit.click,
        auto_read: auto_mode == AutomationMode::Read,
        auto_write: auto_mode == AutomationMode::Write,
        auto_touch: auto_mode == AutomationMode::Touch,
        auto_latch: auto_mode == AutomationMode::Latch,
        zoom_mode: app.control_surface.zoom_mode,
        scrub_mode: app.control_surface.scrub_mode,
        scribble_top: format_scribble(name),
        scribble_bottom: format_scribble(&bottom_str),
        timecode,
    }
}

/// Renders the Control Surface (Behringer X-Touch One / MCU) section in Preferences › MIDI.
pub(crate) fn preferences(app: &mut SoundApp, ui: &mut egui::Ui) {
    let t = Tokens::current();
    let status = app.control_surface.surface.status();

    let mut auto = app.ui.control_surface_auto;
    if ui
        .checkbox(&mut auto, crate::localization::text("Auto-connect Behringer X-Touch One / MCU"))
        .on_hover_text(crate::localization::text("Automatically connect when an X-Touch One (in MC mode) or Mackie Control device is detected"))
        .changed()
    {
        app.ui.control_surface_auto = auto;
        app.control_surface.needs_sync = true;
    }

    let state_text = match (&status.connected_in, &status.connected_out) {
        (Some(i), Some(o)) if i == o => format!("Connected: {i} (In + Out)"),
        (Some(i), Some(o)) => format!("Connected: In = {i}, Out = {o}"),
        (Some(i), None) => format!("Connected (In only): {i}"),
        (None, Some(o)) => format!("Connected (Out only): {o}"),
        (None, None) => "Not connected (set X-Touch One to MC mode over USB)".to_string(),
    };
    let color = if status.connected_in.is_some() || status.connected_out.is_some() { t.meter_green } else { t.text_dim };
    ui.label(RichText::new(state_text).small().color(color));
    ui.add_space(4.0);

    let in_label = app.ui.control_surface_in.as_deref().unwrap_or("Auto (X-Touch One / MCU)");
    egui::ComboBox::from_id_salt("mcu_in_port").selected_text(in_label).show_ui(ui, |ui| {
        if ui.selectable_label(app.ui.control_surface_in.is_none(), "Auto (X-Touch One / MCU)").clicked() {
            app.ui.control_surface_in = None;
            app.control_surface.needs_sync = true;
        }
        for p in &status.available_in {
            if ui.selectable_label(app.ui.control_surface_in.as_deref() == Some(p.as_str()), p).clicked() {
                app.ui.control_surface_in = Some(p.clone());
                app.control_surface.needs_sync = true;
            }
        }
    });

    let out_label = app.ui.control_surface_out.as_deref().unwrap_or("Auto (X-Touch One / MCU)");
    egui::ComboBox::from_id_salt("mcu_out_port").selected_text(out_label).show_ui(ui, |ui| {
        if ui.selectable_label(app.ui.control_surface_out.is_none(), "Auto (X-Touch One / MCU)").clicked() {
            app.ui.control_surface_out = None;
            app.control_surface.needs_sync = true;
        }
        for p in &status.available_out {
            if ui.selectable_label(app.ui.control_surface_out.as_deref() == Some(p.as_str()), p).clicked() {
                app.ui.control_surface_out = Some(p.clone());
                app.control_surface.needs_sync = true;
            }
        }
    });

    ui.add_space(4.0);
    if ui.button(crate::localization::text("Rescan Control Surfaces")).clicked() {
        app.control_surface.needs_sync = true;
    }

    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);
    custom_bindings_ui(app, ui);
}

/// Renders the Custom Button / MIDI Learn assignment list inside Preferences › MIDI.
fn custom_bindings_ui(app: &mut SoundApp, ui: &mut egui::Ui) {
    let t = Tokens::current();
    ui.label(RichText::new(crate::localization::text("Custom Button / MIDI Assignments")).strong());
    ui.label(
        RichText::new(crate::localization::text(
            "Assign X-Touch One buttons (F1–F8 or any override) or any MIDI controller (Note / CC / Program Change) to SoundCraft commands.",
        ))
        .small()
        .color(t.text_dim),
    );
    ui.add_space(4.0);

    ui.horizontal_wrapped(|ui| {
        if ui.button(crate::localization::text("+ Add & MIDI Learn")).clicked() {
            app.ui.control_surface_bindings.push(ControlSurfaceBinding {
                label: "Unassigned".to_string(),
                source: MidiTriggerSource::Any,
                kind: MidiTriggerKind::Note,
                channel: 1,
                number: 0x36,
                command_id: "transport.rtz".to_string(),
                params_json: "{}".to_string(),
            });
            app.control_surface.learn_index = Some(app.ui.control_surface_bindings.len() - 1);
        }
        if ui.button(crate::localization::text("+ X-Touch F1 -> Home")).clicked() {
            app.ui.control_surface_bindings.push(ControlSurfaceBinding {
                label: "MCU F1".to_string(),
                source: MidiTriggerSource::ControlSurface,
                kind: MidiTriggerKind::Note,
                channel: 1,
                number: 0x36,
                command_id: "transport.rtz".to_string(),
                params_json: "{}".to_string(),
            });
        }
        if app.control_surface.learn_index.is_some() && ui.button(crate::localization::text("Cancel Learn")).clicked() {
            app.control_surface.learn_index = None;
        }
    });

    if app.control_surface.learn_index.is_some() {
        ui.add_space(2.0);
        ui.label(
            RichText::new(crate::localization::text("Listening… Press any button on your X-Touch One or MIDI controller."))
                .small()
                .color(t.meter_yellow),
        );
    }

    if app.ui.control_surface_bindings.is_empty() {
        return;
    }

    ui.add_space(4.0);
    // Snapshot all registered engine commands once so the dropdown can offer every command.
    let all_commands: Vec<(String, String)> =
        soundcraft_engine::command_specs().iter().map(|spec| (spec.label.to_string(), spec.id.to_string())).collect();

    let mut remove_idx: Option<usize> = None;
    let mut test_binding: Option<ControlSurfaceBinding> = None;
    let count = app.ui.control_surface_bindings.len();

    for idx in 0..count {
        let is_learning = app.control_surface.learn_index == Some(idx);
        let is_editing = app.control_surface.editing_params == Some(idx);
        ui.horizontal_wrapped(|ui| {
            let learn_label = if is_learning { "Listening…" } else { "Learn" };
            let learn_btn =
                if is_learning { egui::Button::new(RichText::new(learn_label).color(t.meter_yellow)) } else { egui::Button::new(learn_label) };
            if ui.add(learn_btn).on_hover_text("Click, then press a button on your X-Touch One or MIDI controller").clicked() {
                app.control_surface.learn_index = if is_learning { None } else { Some(idx) };
            }

            let summary = app.ui.control_surface_bindings[idx].trigger_summary();
            ui.label(RichText::new(summary).small().monospace().color(t.text));

            let cur_cmd_id = app.ui.control_surface_bindings[idx].command_id.clone();
            let cur_display = PRESET_COMMANDS
                .iter()
                .find(|(_, id)| *id == cur_cmd_id)
                .map(|(name, _)| (*name).to_string())
                .or_else(|| all_commands.iter().find(|(_, id)| *id == cur_cmd_id).map(|(name, _)| name.clone()))
                .unwrap_or_else(|| cur_cmd_id.clone());

            egui::ComboBox::from_id_salt(("cs_bind_cmd", idx)).selected_text(cur_display).width(175.0).show_ui(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut app.control_surface.cmd_filter).hint_text("Filter commands…").desired_width(165.0));
                let filter = app.control_surface.cmd_filter.trim().to_ascii_lowercase();
                ui.separator();
                ui.label(RichText::new("Common DAW Commands").small().color(t.text_dim));
                for (name, id) in PRESET_COMMANDS {
                    if !filter.is_empty() && !name.to_ascii_lowercase().contains(&filter) && !id.to_ascii_lowercase().contains(&filter) {
                        continue;
                    }
                    if ui.selectable_label(cur_cmd_id == *id, *name).clicked() {
                        app.ui.control_surface_bindings[idx].command_id = (*id).to_string();
                        app.ui.control_surface_bindings[idx].params_json = "{}".to_string();
                    }
                }
                ui.separator();
                ui.label(RichText::new("All SoundCraft Commands").small().color(t.text_dim));
                for (name, id) in &all_commands {
                    if !filter.is_empty() && !name.to_ascii_lowercase().contains(&filter) && !id.to_ascii_lowercase().contains(&filter) {
                        continue;
                    }
                    let row_text = format!("{name} ({id})");
                    if ui.selectable_label(cur_cmd_id == *id, row_text).clicked() {
                        app.ui.control_surface_bindings[idx].command_id = id.clone();
                        app.ui.control_surface_bindings[idx].params_json = "{}".to_string();
                    }
                }
            });

            if ui.small_button("{}").on_hover_text("Edit command ID & JSON parameters").clicked() {
                app.control_surface.editing_params = if is_editing { None } else { Some(idx) };
            }
            if ui.small_button("Test").on_hover_text("Trigger this command now").clicked() {
                test_binding = Some(app.ui.control_surface_bindings[idx].clone());
            }
            if ui.small_button("×").on_hover_text("Remove assignment").clicked() {
                remove_idx = Some(idx);
            }
        });

        if is_editing {
            ui.indent(("cs_bind_edit", idx), |ui| {
                let b = &mut app.ui.control_surface_bindings[idx];
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Command ID:").small());
                    ui.add(egui::TextEdit::singleline(&mut b.command_id).desired_width(140.0));
                    ui.label(RichText::new("Params:").small());
                    ui.add(egui::TextEdit::singleline(&mut b.params_json).desired_width(120.0));
                });
            });
        }
    }

    if let Some(binding) = test_binding {
        run_binding(app, &binding);
    }
    if let Some(idx) = remove_idx {
        app.ui.control_surface_bindings.remove(idx);
        if app.control_surface.learn_index == Some(idx) {
            app.control_surface.learn_index = None;
        }
        if app.control_surface.editing_params == Some(idx) {
            app.control_surface.editing_params = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ControlSurfaceBinding, MidiTriggerKind, MidiTriggerSource, extract_trigger};

    #[test]
    fn extract_trigger_captures_mcu_f1_and_skips_fader_touch_and_knobs() {
        assert_eq!(extract_trigger([0x90, 0x36, 0x7F], true), Some((MidiTriggerKind::Note, 1, 0x36)));
        assert_eq!(extract_trigger([0x90, 0x36, 0x00], true), None);
        assert_eq!(extract_trigger([0x90, 0x68, 0x7F], true), None);
        assert_eq!(extract_trigger([0xB0, 0x10, 0x01], true), None);
        assert_eq!(extract_trigger([0xB0, 0x3C, 0x01], true), None);
        assert_eq!(extract_trigger([0xB0, 0x14, 0x7F], false), Some((MidiTriggerKind::Cc, 1, 0x14)));
        assert_eq!(extract_trigger([0xC2, 0x05, 0x00], false), Some((MidiTriggerKind::ProgramChange, 3, 0x05)));
    }

    #[test]
    fn custom_binding_matches_source_channel_and_number() {
        let b = ControlSurfaceBinding {
            label: "MCU F1".into(),
            source: MidiTriggerSource::ControlSurface,
            kind: MidiTriggerKind::Note,
            channel: 1,
            number: 0x36,
            command_id: "transport.rtz".into(),
            params_json: "{}".into(),
        };
        assert!(b.matches(MidiTriggerSource::ControlSurface, MidiTriggerKind::Note, 1, 0x36));
        assert!(!b.matches(MidiTriggerSource::MidiInput, MidiTriggerKind::Note, 1, 0x36));
        assert!(!b.matches(MidiTriggerSource::ControlSurface, MidiTriggerKind::Note, 2, 0x36));
    }
}
