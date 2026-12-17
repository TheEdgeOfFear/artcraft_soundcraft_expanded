//! Phase 4: Quantized Clip & Scene Launcher Grid (Session-style Looping with Follow Actions,
//! Record-to-Arrangement) + Always-On Retrospective MIDI Capture.

use super::{FollowAction, LaunchQuant, LauncherClip, RecordedLaunch, active_track, send_virtual_midi};
use crate::SoundApp;
use crate::theme::{Tokens, bold};
use egui::{Color32, Frame, RichText, ScrollArea, Stroke, Ui, vec2};
use serde_json::json;
use soundcraft_model::{ClipContent, TrackId};
use soundcraft_time::TICKS_PER_QUARTER;

const SCENE_COLORS: [[u8; 3]; 8] =
    [[66, 134, 186], [82, 162, 118], [186, 126, 62], [152, 86, 178], [184, 78, 92], [68, 158, 168], [146, 152, 66], [110, 118, 186]];

/// Advances the Clip Launcher clock, fires quantized launches, triggers MIDI notes from active
/// clips, evaluates Follow Actions, and logs live launches when Record-to-Arrangement is armed.
pub fn tick_launcher(app: &mut SoundApp, dt: f32, bpm: f64, _playing: bool) {
    if !app.rack.launcher_running {
        return;
    }
    let beats_per_sec = (bpm / 60.0).max(0.25);
    let prev_beat = app.rack.launcher_beat;
    app.rack.launcher_beat += f64::from(dt) * beats_per_sec;

    let quant_beats = app.rack.launch_quant.beats();
    let crossed_quant = if quant_beats <= 0.0 { true } else { (prev_beat / quant_beats).floor() < (app.rack.launcher_beat / quant_beats).floor() };

    // Promote queued clip launches on the quantization boundary.
    if crossed_quant && !app.rack.queued_scene_per_track.is_empty() {
        let promoted: Vec<(u64, usize)> = app.rack.queued_scene_per_track.iter().map(|(&k, &v)| (k, v)).collect();
        app.rack.queued_scene_per_track.clear();
        for (tid, sc) in promoted {
            app.rack.active_scene_per_track.insert(tid, sc);
            if app.rack.launcher_record_to_arr
                && let Some(clip) = app.rack.clips.get(&(tid, sc)).cloned()
                && clip.filled
            {
                app.rack.recorded_launches.push(RecordedLaunch {
                    track_id: tid,
                    name: clip.name,
                    start_bars: app.rack.launcher_bar_count,
                    length_bars: i64::from(clip.length_bars.max(1)),
                    notes: clip.notes,
                });
            }
        }
    }

    // Evaluate bar boundary for Follow Actions.
    let crossed_bar = (prev_beat / 4.0).floor() < (app.rack.launcher_beat / 4.0).floor();
    if crossed_bar {
        app.rack.launcher_bar_count += 1;
        let bar_num = app.rack.launcher_bar_count;
        let current: Vec<(u64, usize)> = app.rack.active_scene_per_track.iter().map(|(&k, &v)| (k, v)).collect();
        for (tid, sc) in current {
            let Some(clip) = app.rack.clips.get(&(tid, sc)).cloned() else { continue };
            let follow_bars = i64::from(clip.follow_bars.max(1));
            if bar_num % follow_bars != 0 {
                continue;
            }
            match clip.follow {
                FollowAction::Loop => {
                    if app.rack.launcher_record_to_arr && clip.filled {
                        app.rack.recorded_launches.push(RecordedLaunch {
                            track_id: tid,
                            name: clip.name,
                            start_bars: bar_num,
                            length_bars: i64::from(clip.length_bars.max(1)),
                            notes: clip.notes,
                        });
                    }
                }
                FollowAction::Next => {
                    let next = (sc + 1) % app.rack.scenes.max(1);
                    if app.rack.clips.get(&(tid, next)).is_some_and(|c| c.filled) {
                        app.rack.active_scene_per_track.insert(tid, next);
                    }
                }
                FollowAction::Prev => {
                    let prev = if sc == 0 { app.rack.scenes.saturating_sub(1) } else { sc - 1 };
                    if app.rack.clips.get(&(tid, prev)).is_some_and(|c| c.filled) {
                        app.rack.active_scene_per_track.insert(tid, prev);
                    }
                }
                FollowAction::Random => {
                    let filled: Vec<usize> = (0..app.rack.scenes).filter(|&i| app.rack.clips.get(&(tid, i)).is_some_and(|c| c.filled)).collect();
                    if !filled.is_empty() {
                        let pick = filled[((bar_num as usize).wrapping_mul(7) + tid as usize) % filled.len()];
                        app.rack.active_scene_per_track.insert(tid, pick);
                    }
                }
                FollowAction::Stop => {
                    app.rack.active_scene_per_track.remove(&tid);
                }
            }
        }
    }

    // Trigger MIDI notes inside active clips as the playhead crosses their tick positions.
    let bar_ticks = TICKS_PER_QUARTER * 4;
    let cur_tick = ((app.rack.launcher_beat * TICKS_PER_QUARTER as f64) as i64).rem_euclid(bar_ticks);
    let prev_tick = app.rack.launcher_last_tick_in_bar;
    app.rack.launcher_last_tick_in_bar = cur_tick;
    if prev_tick < 0 {
        return;
    }

    let mut fire = Vec::new();
    for (&tid, &sc) in &app.rack.active_scene_per_track {
        let Some(clip) = app.rack.clips.get(&(tid, sc)) else { continue };
        if !clip.filled {
            continue;
        }
        for &(pitch, vel, start_t, len_t) in &clip.notes {
            let t = start_t.rem_euclid(bar_ticks);
            let crossed = if cur_tick >= prev_tick { t >= prev_tick && t < cur_tick } else { t >= prev_tick || t < cur_tick };
            if crossed {
                let dur = ((len_t as f64 / TICKS_PER_QUARTER as f64) / beats_per_sec).clamp(0.04, 1.5);
                fire.push((pitch, vel, dur));
            }
        }
    }
    let now = app.uptime;
    for (pitch, vel, dur) in fire {
        send_virtual_midi(app, &[0x90, pitch, vel]);
        app.rack.seq_held_notes.push((pitch, now + dur));
    }
}

/// Captures the always-on retrospective MIDI buffer from `MidiFeed` onto the active track.
pub fn trigger_retro_capture(app: &mut SoundApp) {
    let Some(m) = &app.midi_inputs else {
        app.rack.status = "No MIDI feed active yet.".into();
        return;
    };
    let snap = m.feed().snapshot_retrospective();
    if snap.is_empty() {
        app.rack.status = "Retrospective MIDI buffer is empty — play notes first.".into();
        return;
    }
    let events: Vec<serde_json::Value> = snap.iter().map(|&(t, st, d1, d2)| json!({"time_us": t, "status": st, "d1": d1, "d2": d2})).collect();
    let tid = active_track(app).map(|id| id.0);
    match app.engine.execute("rack.capture_retrospective", &json!({"track": tid, "quantize": app.rack.retro_quantize, "events": events})) {
        Ok(res) => {
            let n = res["notes"].as_u64().unwrap_or(0);
            m.feed().clear_retrospective();
            app.rack.status = format!("Captured {n} retrospective MIDI note(s) onto timeline.");
        }
        Err(e) => app.rack.status = format!("Retrospective capture failed: {e}"),
    }
}

pub fn show(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    draw_launcher_toolbar(app, ui, &t);
    ui.separator();
    draw_clip_matrix(app, ui, &t);
    ui.separator();
    draw_retrospective_bar(app, ui, &t);
}

fn draw_launcher_toolbar(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    ui.horizontal_wrapped(|ui| {
        let lbl = if app.rack.launcher_running { "Stop Launcher" } else { "Start Launcher" };
        if ui
            .button(RichText::new(lbl).strong().color(if app.rack.launcher_running {
                Color32::from_rgb(255, 130, 110)
            } else {
                Color32::from_rgb(120, 235, 155)
            }))
            .clicked()
        {
            app.rack.launcher_running = !app.rack.launcher_running;
            if app.rack.launcher_running {
                app.rack.launcher_beat = 0.0;
                app.rack.launcher_last_tick_in_bar = -1;
                app.rack.launcher_bar_count = 0;
            }
        }
        if ui.small_button("Stop All Clips").clicked() {
            app.rack.active_scene_per_track.clear();
            app.rack.queued_scene_per_track.clear();
        }
        ui.separator();
        ui.label("Launch Quant:");
        egui::ComboBox::from_id_salt("launcher_quant").selected_text(app.rack.launch_quant.label()).width(72.0).show_ui(ui, |ui| {
            for q in LaunchQuant::ALL {
                ui.selectable_value(&mut app.rack.launch_quant, q, q.label());
            }
        });
        ui.separator();
        ui.checkbox(&mut app.rack.launcher_record_to_arr, "Record Performance to Arrangement");
        let rec_n = app.rack.recorded_launches.len();
        if ui.add_enabled(rec_n > 0, egui::Button::new(format!("Commit {rec_n} Recorded Clip(s) to Timeline"))).clicked() {
            commit_recorded_performance(app);
        }
        if rec_n > 0 && ui.small_button("Clear Log").clicked() {
            app.rack.recorded_launches.clear();
        }
        ui.label(RichText::new(format!("Bar {}", app.rack.launcher_bar_count + 1)).small().color(t.accent));
    });
}

fn commit_recorded_performance(app: &mut SoundApp) {
    let entries: Vec<serde_json::Value> = app
        .rack
        .recorded_launches
        .iter()
        .map(|r| {
            let notes: Vec<serde_json::Value> =
                r.notes.iter().map(|&(p, v, st, len)| json!({"pitch": p, "velocity": v, "start_ticks": st, "length_ticks": len})).collect();
            json!({
                "track": r.track_id,
                "name": r.name,
                "start_bars": r.start_bars,
                "length_bars": r.length_bars,
                "notes": notes,
            })
        })
        .collect();
    match app.engine.execute("rack.commit_scene_recording", &json!({"entries": entries})) {
        Ok(v) => {
            let n = v["clips"].as_u64().unwrap_or(0);
            app.rack.recorded_launches.clear();
            app.rack.status = format!("Committed {n} recorded Clip Launcher clip(s) to Edit Timeline.");
        }
        Err(e) => app.rack.status = format!("Commit failed: {e}"),
    }
}

fn draw_clip_matrix(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    let tracks: Vec<(TrackId, String)> =
        app.engine.session().tracks.iter().filter(|tr| tr.kind.is_midi()).take(8).map(|tr| (tr.id, tr.name.clone())).collect();

    if tracks.is_empty() {
        ui.label(RichText::new("Create an Instrument or MIDI Rack track above to populate the Clip Launcher Grid.").color(t.text_dim));
        return;
    }

    ScrollArea::both().max_height(380.0).id_salt("clip_launcher_grid_scroll").show(ui, |ui| {
        egui::Grid::new("clip_launcher_matrix").spacing(vec2(6.0, 6.0)).show(ui, |ui| {
            // Header row: Track columns + Scene Launch column
            for (tid, name) in &tracks {
                ui.vertical(|ui| {
                    ui.label(RichText::new(name).font(bold(11.0)));
                    ui.horizontal(|ui| {
                        if ui.small_button("Pull Timeline").on_hover_text("Import MIDI clips from this track into scene slots").clicked() {
                            import_track_clips_into_launcher(app, *tid);
                        }
                        if ui.small_button("Stop").clicked() {
                            app.rack.active_scene_per_track.remove(&tid.0);
                            app.rack.queued_scene_per_track.remove(&tid.0);
                        }
                    });
                });
            }
            ui.label(RichText::new("SCENES").font(bold(11.0)).color(t.accent));
            ui.end_row();

            // Scene rows
            for sc in 0..app.rack.scenes {
                for (tid, _) in &tracks {
                    draw_clip_slot(app, ui, *tid, sc, t);
                }
                let sname = app.rack.scene_names.get(sc).cloned().unwrap_or_else(|| format!("Scene {}", sc + 1));
                if ui
                    .add(
                        egui::Button::new(RichText::new(format!("> {sname}")).strong().color(Color32::WHITE))
                            .fill(Color32::from_rgb(44, 58, 76))
                            .min_size(vec2(96.0, 36.0)),
                    )
                    .clicked()
                {
                    app.rack.launcher_running = true;
                    for (tid, _) in &tracks {
                        if app.rack.clips.get(&(tid.0, sc)).is_some_and(|c| c.filled) {
                            app.rack.queued_scene_per_track.insert(tid.0, sc);
                        }
                    }
                    app.rack.status = format!("Queued Scene {} ({})", sc + 1, app.rack.launch_quant.label());
                }
                ui.end_row();
            }
        });
    });
}

fn draw_clip_slot(app: &mut SoundApp, ui: &mut Ui, tid: TrackId, sc: usize, t: &Tokens) {
    let is_active = app.rack.active_scene_per_track.get(&tid.0) == Some(&sc);
    let is_queued = app.rack.queued_scene_per_track.get(&tid.0) == Some(&sc);
    let slot = app.rack.clips.get(&(tid.0, sc)).cloned().unwrap_or_default();

    let col = if slot.filled {
        let [r, g, b] = slot.color;
        if is_active { Color32::from_rgb(r.saturating_add(40), g.saturating_add(50), b.saturating_add(30)) } else { Color32::from_rgb(r, g, b) }
    } else {
        Color32::from_rgb(26, 29, 36)
    };
    let stroke = if is_active {
        Stroke::new(2.0, Color32::from_rgb(130, 245, 165))
    } else if is_queued {
        Stroke::new(2.0, Color32::from_rgb(245, 210, 80))
    } else {
        Stroke::new(1.0, Color32::from_rgb(52, 58, 68))
    };

    let text = if slot.filled {
        let tag = if is_active {
            "[PLAY]"
        } else if is_queued {
            "[WAIT]"
        } else {
            ""
        };
        format!("{} {} ({})", tag, slot.name, slot.follow.label())
    } else {
        "+ Drop Pattern".into()
    };

    let resp = ui.add(
        egui::Button::new(RichText::new(text).small().color(if slot.filled { Color32::WHITE } else { t.text_dim }))
            .fill(col)
            .stroke(stroke)
            .min_size(vec2(138.0, 36.0)),
    );

    if resp.clicked() {
        if slot.filled {
            app.rack.launcher_running = true;
            if app.rack.launch_quant == LaunchQuant::Free {
                app.rack.active_scene_per_track.insert(tid.0, sc);
            } else {
                app.rack.queued_scene_per_track.insert(tid.0, sc);
            }
        } else {
            // Capture current Step Sequencer pattern right into this clip slot!
            let notes = current_seq_notes(app);
            let mut c = LauncherClip {
                name: format!("Clip {}.{}", tid.0, sc + 1),
                filled: true,
                color: SCENE_COLORS[sc % SCENE_COLORS.len()],
                length_bars: app.rack.seq_bars.clamp(1, 8) as u8,
                follow: FollowAction::Loop,
                follow_bars: 2,
                notes,
            };
            if c.notes.is_empty() {
                c.notes.push((36, 110, 0, TICKS_PER_QUARTER / 2));
                c.notes.push((38, 105, TICKS_PER_QUARTER, TICKS_PER_QUARTER / 2));
                c.notes.push((36, 110, TICKS_PER_QUARTER * 2, TICKS_PER_QUARTER / 2));
                c.notes.push((38, 105, TICKS_PER_QUARTER * 3, TICKS_PER_QUARTER / 2));
            }
            app.rack.clips.insert((tid.0, sc), c);
        }
    }

    resp.context_menu(|ui| {
        if let Some(c) = app.rack.clips.get_mut(&(tid.0, sc)) {
            ui.label("Follow Action:");
            for fa in FollowAction::ALL {
                if ui.selectable_label(c.follow == fa, fa.label()).clicked() {
                    c.follow = fa;
                }
            }
            let mut fb = i32::from(c.follow_bars);
            if ui.add(egui::DragValue::new(&mut fb).range(1..=16).prefix("After bars: ")).changed() {
                c.follow_bars = fb as u8;
            }
            if ui.button("Clear Slot").clicked() {
                c.filled = false;
                c.notes.clear();
                ui.close();
            }
        }
    });
}

fn current_seq_notes(app: &SoundApp) -> Vec<(u8, u8, i64, i64)> {
    let mut out = Vec::new();
    let step_ticks = TICKS_PER_QUARTER / 4;
    for lane in &app.rack.lanes {
        if lane.mute {
            continue;
        }
        for (si, st) in lane.steps.iter().take(lane.length.min(16)).enumerate() {
            if st.on {
                let pitch = (i16::from(lane.note) + i16::from(st.pitch_off)).clamp(0, 127) as u8;
                out.push((pitch, st.vel, si as i64 * step_ticks, (step_ticks as f32 * st.gate).max(20.0) as i64));
            }
        }
    }
    out
}

fn import_track_clips_into_launcher(app: &mut SoundApp, tid: TrackId) {
    let Some(tr) = app.engine.session().track(tid) else { return };
    let clips: Vec<(String, Vec<(u8, u8, i64, i64)>)> = tr
        .clips()
        .iter()
        .filter_map(|c| match &c.content {
            ClipContent::Midi { sequence } => {
                Some((c.name.clone(), sequence.notes.iter().map(|n| (n.pitch, n.velocity, n.start, n.length)).collect()))
            }
            _ => None,
        })
        .take(app.rack.scenes)
        .collect();
    for (sc, (name, notes)) in clips.into_iter().enumerate() {
        app.rack.clips.insert(
            (tid.0, sc),
            LauncherClip {
                name,
                filled: true,
                color: SCENE_COLORS[sc % SCENE_COLORS.len()],
                length_bars: 1,
                follow: FollowAction::Loop,
                follow_bars: 2,
                notes,
            },
        );
    }
    app.rack.status = format!("Pulled MIDI clips from track {} into Clip Launcher.", tid.0);
}

fn draw_retrospective_bar(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    let count = app.midi_inputs.as_ref().map_or(0, |m| m.feed().retrospective_count());
    Frame::group(ui.style()).fill(Color32::from_rgb(22, 26, 32)).inner_margin(8.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Retrospective MIDI Capture").font(bold(12.0)));
            ui.label(RichText::new(format!("{count} live event(s) buffered (always listening, no Record arm needed)")).small().color(t.text_dim));
            ui.checkbox(&mut app.rack.retro_quantize, "Quantize 1/16");
            if ui.add_enabled(count > 0, egui::Button::new("Capture Recent MIDI to Track")).clicked() {
                trigger_retro_capture(app);
            }
            if count > 0
                && ui.small_button("Clear Buffer").clicked()
                && let Some(m) = &app.midi_inputs
            {
                m.feed().clear_retrospective();
            }
        });
    });
}
