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
use serde_json::json;
use soundcraft_model::{AutomationMode, TrackId, TrackKind};
use soundcraft_playback::mcu::{McuEvent, McuFeedback, McuSurface, format_scribble};

/// Runtime state of the MCU / Behringer X-Touch One bridge.
pub struct ControlSurfaceState {
    surface: McuSurface,
    events: Vec<McuEvent>,
    master_mode: bool,
    fader_touched: bool,
    zoom_mode: bool,
    scrub_mode: bool,
    last_scan: f64,
    needs_sync: bool,
}

impl Default for ControlSurfaceState {
    fn default() -> Self {
        Self {
            surface: McuSurface::new(),
            events: Vec::with_capacity(64),
            master_mode: false,
            fader_touched: false,
            zoom_mode: false,
            scrub_mode: false,
            last_scan: -10.0,
            needs_sync: true,
        }
    }
}

/// Polls the connected MCU surface once per frame, dispatches incoming hardware events, and pushes
/// updated LEDs, motorized fader position, scribble strip and timecode back to the hardware.
pub(crate) fn step(app: &mut SoundApp) {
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

    let mut events = std::mem::take(&mut app.control_surface.events);
    events.clear();
    app.control_surface.surface.drain(&mut events);
    for ev in events.iter().copied() {
        dispatch_event(app, ev);
    }
    app.control_surface.events = events;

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
        McuEvent::Nudge => {}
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
}
