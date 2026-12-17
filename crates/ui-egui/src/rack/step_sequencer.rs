//! Phase 2: Polyrhythmic Step Sequencer, 16-Pad Hybrid Drum Rack, and MIDI Generators / Transforms.

use super::{StepLane, active_track, send_virtual_midi};
use crate::SoundApp;
use crate::theme::{Tokens, bold};
use egui::{Color32, Frame, RichText, ScrollArea, Stroke, Ui, vec2};
use serde_json::json;
use soundcraft_dsp::plugins::drum_rack::{self, BASE_NOTE, DrumRackBank, PAD_COUNT, PadConfig, PadSample};
use soundcraft_engine::cmd::rack::euclidean_pattern;
use soundcraft_midi::{Note, Sequence};
use soundcraft_model::{Clip, ClipContent};
use soundcraft_time::TICKS_PER_QUARTER;

fn lane_step_hash(mut x: u64) -> f32 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    ((x >> 40) as f32) / ((1u64 << 24) as f32)
}

fn step_index(step: i64, len: usize, dir: &str, seed: u64) -> usize {
    if len <= 1 {
        return 0;
    }
    let s = step.rem_euclid(len as i64) as usize;
    match dir {
        "reverse" => len - 1 - s,
        "ping_pong" => {
            let cyc = (len - 1) * 2;
            let p = (step.rem_euclid(cyc as i64)) as usize;
            if p < len { p } else { cyc - p }
        }
        "random" => ((lane_step_hash(seed.wrapping_add(step as u64 * 7919)) * len as f32) as usize).min(len - 1),
        _ => s,
    }
}

/// Real-time Step Sequencer driver (called every frame from `rack::step`).
pub fn tick_sequencer(app: &mut SoundApp, dt: f32, bpm: f64, transport_playing: bool) {
    // Release expired virtual MIDI notes cleanly.
    let now = app.uptime;
    let mut i = 0;
    while i < app.rack.seq_held_notes.len() {
        if app.rack.seq_held_notes[i].1 <= now {
            let (note, _) = app.rack.seq_held_notes.swap_remove(i);
            send_virtual_midi(app, &[0x80, note & 0x7F, 0]);
        } else {
            i += 1;
        }
    }

    let should_run = app.rack.seq_running
        || (app.rack.seq_sync_transport && transport_playing && app.rack.open && app.rack.active_tab == super::RackTab::StepSequencer);
    if !should_run {
        app.rack.seq_last_step_idx = -1;
        return;
    }

    let beats_per_sec = (bpm / 60.0).max(0.25);
    app.rack.seq_phase_beats += f64::from(dt) * beats_per_sec;
    let step_idx = (app.rack.seq_phase_beats * 4.0).floor() as i64; // 16th-note master tick
    if step_idx == app.rack.seq_last_step_idx {
        return;
    }
    app.rack.seq_last_step_idx = step_idx;
    app.rack.seq_active_step = (step_idx.rem_euclid(32)) as usize;

    let any_solo = app.rack.lanes.iter().any(|l| l.solo);
    let step_dur_sec = 1.0 / (beats_per_sec * 4.0);
    let mut to_fire: Vec<(u8, u8, f64)> = Vec::new();

    for (li, lane) in app.rack.lanes.iter().enumerate() {
        if lane.mute || (any_solo && !lane.solo) || lane.steps.is_empty() {
            continue;
        }
        let div_skip = match lane.rate_div.as_str() {
            "1/4" => 4,
            "1/8" => 2,
            _ => 1,
        };
        if step_idx % div_skip != 0 {
            continue;
        }
        let lane_tick = step_idx / div_skip;
        let len = lane.length.clamp(1, lane.steps.len());
        let si = step_index(lane_tick, len, &lane.direction, 9187u64.wrapping_add(li as u64 * 131));
        let Some(cell) = lane.steps.get(si) else { continue };
        if !cell.on {
            continue;
        }
        if cell.chance < 0.999 {
            let roll = lane_step_hash((step_idx as u64).wrapping_mul(2654435761) ^ ((li as u64) << 16));
            if roll > cell.chance {
                continue;
            }
        }
        let pitch = (i16::from(lane.note) + i16::from(cell.pitch_off)).clamp(0, 127) as u8;
        let gate_sec = (step_dur_sec * f64::from(cell.gate.clamp(0.1, 2.0))).max(0.03);
        to_fire.push((pitch, cell.vel.clamp(1, 127), gate_sec));
    }

    for (pitch, vel, dur) in to_fire {
        send_virtual_midi(app, &[0x90, pitch, vel]);
        app.rack.seq_held_notes.push((pitch, now + dur));
    }
}

pub fn show(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    ScrollArea::vertical().id_salt("rack_step_seq_scroll").show(ui, |ui| {
        draw_transport_and_commit_bar(app, ui, &t);
        ui.add_space(4.0);
        draw_step_grid(app, ui, &t);
        ui.add_space(4.0);
        draw_step_inspector(app, ui, &t);
        ui.separator();
        draw_drum_pad_matrix(app, ui, &t);
        ui.separator();
        draw_midi_generators_bar(app, ui, &t);
    });
}

fn draw_transport_and_commit_bar(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    ui.horizontal_wrapped(|ui| {
        let play_lbl = if app.rack.seq_running { "Stop Pattern" } else { "Play Pattern" };
        if ui
            .button(RichText::new(play_lbl).strong().color(if app.rack.seq_running {
                Color32::from_rgb(255, 130, 110)
            } else {
                Color32::from_rgb(120, 235, 155)
            }))
            .clicked()
        {
            app.rack.seq_running = !app.rack.seq_running;
            if app.rack.seq_running {
                app.rack.seq_phase_beats = 0.0;
                app.rack.seq_last_step_idx = -1;
                ensure_active_track_monitored(app);
            }
        }
        ui.checkbox(&mut app.rack.seq_sync_transport, "Sync with Transport");
        ui.separator();
        ui.label("Bars:");
        ui.add(egui::DragValue::new(&mut app.rack.seq_bars).range(1..=8));
        ui.label("Swing:");
        ui.add(egui::Slider::new(&mut app.rack.seq_swing, 0.0..=0.75).fixed_decimals(2));
        ui.separator();
        if ui.button("Commit Pattern to Timeline").clicked() {
            commit_current_pattern(app);
        }
        if ui.small_button("Send to Launcher Slot").clicked() {
            send_pattern_to_launcher(app);
        }
        if ui.small_button("+ Add Lane").clicked() {
            let next_note = (36 + (app.rack.lanes.len() as u8) % 16).min(127);
            let name = drum_rack::DEFAULT_PAD_NAMES.get(app.rack.lanes.len() % PAD_COUNT).copied().unwrap_or("Lane");
            app.rack.lanes.push(StepLane::new(name, next_note, &[]));
        }
        if ui.small_button("Clear All").clicked() {
            for lane in &mut app.rack.lanes {
                for st in &mut lane.steps {
                    st.on = false;
                }
            }
        }
        ui.label(RichText::new(format!("Step {}", (app.rack.seq_active_step % 16) + 1)).small().color(t.accent));
    });
}

fn ensure_active_track_monitored(app: &mut SoundApp) {
    if let Some(tid) = active_track(app) {
        let needs_mon = app.engine.session().track(tid).is_some_and(|tr| tr.kind.is_midi() && !tr.mixer.input_monitor && !tr.mixer.record_arm);
        if needs_mon {
            let _ = app.engine.execute("mix.input_monitor", &json!({"tracks": [tid.0], "value": true}));
        }
    }
}

pub(crate) fn pattern_to_json(app: &SoundApp, tid: u64) -> serde_json::Value {
    let lanes: Vec<serde_json::Value> = app
        .rack
        .lanes
        .iter()
        .map(|l| {
            let steps: Vec<serde_json::Value> = l
                .steps
                .iter()
                .take(l.length)
                .map(|s| {
                    json!({
                        "on": s.on,
                        "vel": s.vel,
                        "chance": s.chance,
                        "ratchet": s.ratchet,
                        "micro": s.micro,
                        "gate": s.gate,
                        "pitch_off": s.pitch_off,
                    })
                })
                .collect();
            json!({
                "note": l.note,
                "length": l.length,
                "rate_div": l.rate_div,
                "direction": l.direction,
                "mute": l.mute,
                "steps": steps,
            })
        })
        .collect();
    json!({
        "track": tid,
        "name": format!("{} Pattern", app.rack.preset_name),
        "bars": app.rack.seq_bars,
        "swing": app.rack.seq_swing,
        "lanes": lanes,
    })
}

fn commit_current_pattern(app: &mut SoundApp) {
    let Some(tid) = active_track(app) else {
        app.rack.status = "Select or create a MIDI/Instrument track first.".into();
        return;
    };
    let payload = pattern_to_json(app, tid.0);
    match app.engine.execute("rack.commit_pattern", &payload) {
        Ok(res) => {
            let n = res["notes"].as_u64().unwrap_or(0);
            app.rack.status = format!("Committed Step Sequencer pattern ({n} notes) to timeline.");
        }
        Err(e) => app.rack.status = format!("Commit failed: {e}"),
    }
}

fn send_pattern_to_launcher(app: &mut SoundApp) {
    let Some(tid) = active_track(app) else { return };
    let mut notes = Vec::new();
    let step_ticks = soundcraft_time::TICKS_PER_QUARTER / 4;
    for lane in &app.rack.lanes {
        if lane.mute {
            continue;
        }
        for (si, st) in lane.steps.iter().take(lane.length.min(16)).enumerate() {
            if st.on {
                let pitch = (i16::from(lane.note) + i16::from(st.pitch_off)).clamp(0, 127) as u8;
                notes.push((pitch, st.vel, si as i64 * step_ticks, (step_ticks as f32 * st.gate).max(20.0) as i64));
            }
        }
    }
    let scene = (0..app.rack.scenes).find(|&sc| !app.rack.clips.get(&(tid.0, sc)).is_some_and(|c| c.filled)).unwrap_or(0);
    let clip = app.rack.clips.entry((tid.0, scene)).or_default();
    clip.name = format!("Pat {}", scene + 1);
    clip.filled = true;
    clip.length_bars = app.rack.seq_bars.clamp(1, 8) as u8;
    clip.notes = notes;
    app.rack.status = format!("Stored current Step Pattern into Clip Launcher Scene {}", scene + 1);
}

fn draw_step_grid(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    let active_step = app.rack.seq_active_step;
    let running = app.rack.seq_running;
    let mut audition_note: Option<u8> = None;

    Frame::group(ui.style()).fill(Color32::from_rgb(20, 23, 29)).inner_margin(6.0).show(ui, |ui| {
        for li in 0..app.rack.lanes.len() {
            let is_sel_lane = app.rack.selected_lane == li;
            let lane = &mut app.rack.lanes[li];
            ui.horizontal(|ui| {
                if ui.selectable_label(is_sel_lane, RichText::new(format!("{:<10}", lane.name)).strong()).clicked() {
                    app.rack.selected_lane = li;
                    audition_note = Some(lane.note);
                }
                let mut note_i = i32::from(lane.note);
                if ui.add(egui::DragValue::new(&mut note_i).range(0..=127).prefix("N")).changed() {
                    lane.note = note_i.clamp(0, 127) as u8;
                }
                let mut len_i = lane.length as i32;
                if ui.add(egui::DragValue::new(&mut len_i).range(1..=32).prefix("L")).on_hover_text("Polyrhythmic lane length").changed() {
                    lane.length = len_i.clamp(1, 32) as usize;
                }
                egui::ComboBox::from_id_salt(("lane_rate", li)).selected_text(&lane.rate_div).width(48.0).show_ui(ui, |ui| {
                    for r in ["1/4", "1/8", "1/16", "1/32", "1/8T"] {
                        ui.selectable_value(&mut lane.rate_div, r.to_string(), r);
                    }
                });
                egui::ComboBox::from_id_salt(("lane_dir", li)).selected_text(&lane.direction[..3.min(lane.direction.len())]).width(46.0).show_ui(
                    ui,
                    |ui| {
                        for d in ["forward", "reverse", "ping_pong", "random"] {
                            ui.selectable_value(&mut lane.direction, d.to_string(), d);
                        }
                    },
                );
                if ui.selectable_label(lane.mute, "M").clicked() {
                    lane.mute = !lane.mute;
                }
                if ui.selectable_label(lane.solo, "S").clicked() {
                    lane.solo = !lane.solo;
                }

                // Euclidean quick fill for this lane
                let mut eh = lane.euclid_hits as i32;
                if ui.add(egui::DragValue::new(&mut eh).range(0..=32).prefix("E")).on_hover_text("Euclidean hits").changed() {
                    lane.euclid_hits = eh.clamp(0, lane.length as i32) as usize;
                    let pat = euclidean_pattern(lane.length, lane.euclid_hits, lane.euclid_rot);
                    for (si, &hit) in pat.iter().enumerate() {
                        if let Some(c) = lane.steps.get_mut(si) {
                            c.on = hit;
                        }
                    }
                }

                // 16 step buttons (scroll or show up to lane.length)
                let show_steps = lane.length.min(16);
                for si in 0..show_steps {
                    let st = &mut lane.steps[si];
                    let is_play = running && (active_step % lane.length) == si;
                    let is_sel = is_sel_lane && app.rack.selected_step == si;
                    let beat_bg = if (si / 4) % 2 == 0 { Color32::from_rgb(36, 40, 48) } else { Color32::from_rgb(28, 31, 38) };
                    let fill = if st.on {
                        let v_scale = (f32::from(st.vel) / 127.0).clamp(0.35, 1.0);
                        Color32::from_rgb((70.0 + 165.0 * v_scale) as u8, (130.0 + 80.0 * v_scale) as u8, 95)
                    } else {
                        beat_bg
                    };
                    let stroke = if is_play {
                        Stroke::new(2.0, Color32::WHITE)
                    } else if is_sel {
                        Stroke::new(1.5, t.accent)
                    } else {
                        Stroke::new(1.0, Color32::from_rgb(54, 60, 70))
                    };
                    let lbl = if st.ratchet > 1 {
                        format!("{}x", st.ratchet)
                    } else if st.chance < 0.99 {
                        format!("{}%", (st.chance * 100.0) as u8)
                    } else {
                        String::new()
                    };
                    let btn =
                        egui::Button::new(RichText::new(lbl).small().color(Color32::BLACK)).fill(fill).stroke(stroke).min_size(vec2(26.0, 22.0));
                    let resp = ui.add(btn);
                    if resp.clicked() {
                        st.on = !st.on;
                        app.rack.selected_lane = li;
                        app.rack.selected_step = si;
                    } else if resp.secondary_clicked() {
                        app.rack.selected_lane = li;
                        app.rack.selected_step = si;
                    }
                }
            });
        }
    });

    if let Some(n) = audition_note {
        ensure_active_track_monitored(app);
        send_virtual_midi(app, &[0x90, n, 110]);
        app.rack.seq_held_notes.push((n, app.uptime + 0.14));
    }
}

fn draw_step_inspector(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    let li = app.rack.selected_lane.min(app.rack.lanes.len().saturating_sub(1));
    let Some(lane) = app.rack.lanes.get_mut(li) else { return };
    let si = app.rack.selected_step.min(lane.steps.len().saturating_sub(1));
    let Some(cell) = lane.steps.get_mut(si) else { return };

    Frame::group(ui.style()).fill(Color32::from_rgb(24, 27, 34)).inner_margin(6.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("Step Inspector — {} Step {}", lane.name, si + 1)).font(bold(11.5)).color(t.accent));
            ui.checkbox(&mut cell.on, "Active");
            let mut vel = i32::from(cell.vel);
            if ui.add(egui::Slider::new(&mut vel, 1..=127).text("Vel")).changed() {
                cell.vel = vel as u8;
            }
            ui.add(egui::Slider::new(&mut cell.chance, 0.0..=1.0).text("Chance").fixed_decimals(2));
            let mut ratch = i32::from(cell.ratchet);
            if ui.add(egui::DragValue::new(&mut ratch).range(1..=4).prefix("Ratchet:")).changed() {
                cell.ratchet = ratch as u8;
            }
            ui.add(egui::Slider::new(&mut cell.micro, -0.5..=0.5).text("Micro").fixed_decimals(2));
            ui.add(egui::Slider::new(&mut cell.gate, 0.1..=2.0).text("Gate").fixed_decimals(2));
            let mut poff = i32::from(cell.pitch_off);
            if ui.add(egui::DragValue::new(&mut poff).range(-24..=24).prefix("Pitch:")).changed() {
                cell.pitch_off = poff as i8;
            }
        });
    });
}

fn draw_drum_pad_matrix(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    let bank = drum_rack::current_bank();
    let sel_pad = app.rack.selected_pad.min(PAD_COUNT - 1);
    let mut trigger_pad: Option<usize> = None;

    ui.columns(2, |cols| {
        // Left: 4x4 tactile velocity pad bank + Transient Loop Slicer
        cols[0].horizontal_wrapped(|ui| {
            ui.label(RichText::new("16-Pad Hybrid Drum Rack (Notes 36..51)").font(bold(12.0)));
            ui.separator();
            let mode_lbl = if app.rack.slice_equal_mode { "Slice: Equal 16" } else { "Slice: Transients" };
            if ui.small_button(mode_lbl).on_hover_text("Toggle between Transient Onset detection and Equal 16 slices").clicked() {
                app.rack.slice_equal_mode = !app.rack.slice_equal_mode;
            }
            ui.checkbox(&mut app.rack.slice_auto_pattern, "Auto-Fill Pattern");
            if ui
                .add(
                    egui::Button::new(RichText::new("Slice Audio Loop -> 16 Pads...").small().color(Color32::WHITE))
                        .fill(Color32::from_rgb(54, 92, 130)),
                )
                .on_hover_text("Detect transients/BPM in an audio loop and chop up to 16 slices onto Pads 1..16")
                .clicked()
            {
                slice_loop_to_16_pads(app);
            }
        });
        egui::Grid::new("drum_rack_4x4").spacing(vec2(6.0, 6.0)).show(&mut cols[0], |ui| {
            for row in (0..4).rev() {
                for col in 0..4 {
                    let pad = row * 4 + col;
                    let cfg = &bank.pads[pad];
                    let flash = app.rack.pad_flash[pad];
                    let is_sel = pad == sel_pad;
                    let base = if cfg.sample.is_some() { Color32::from_rgb(46, 74, 96) } else { Color32::from_rgb(38, 44, 54) };
                    let fill = Color32::from_rgb(
                        (f32::from(base.r()) + flash * 140.0).min(255.0) as u8,
                        (f32::from(base.g()) + flash * 120.0).min(255.0) as u8,
                        (f32::from(base.b()) + flash * 60.0).min(255.0) as u8,
                    );
                    let stroke = if is_sel { Stroke::new(2.0, t.accent) } else { Stroke::new(1.0, Color32::from_rgb(66, 74, 86)) };
                    let label = format!("P{:02} ({})\n{}", pad + 1, BASE_NOTE + pad as u8, cfg.name);
                    let btn =
                        egui::Button::new(RichText::new(label).small().color(Color32::WHITE)).fill(fill).stroke(stroke).min_size(vec2(108.0, 44.0));
                    if ui.add(btn).clicked() {
                        app.rack.selected_pad = pad;
                        trigger_pad = Some(pad);
                    }
                }
                ui.end_row();
            }
        });

        // Right: Selected Pad Inspector + .wav sample loader
        let cfg = &bank.pads[sel_pad];
        cols[1]
            .label(RichText::new(format!("Pad {:02} Inspector — {} (MIDI {})", sel_pad + 1, cfg.name, BASE_NOTE + sel_pad as u8)).font(bold(12.0)));
        Frame::group(cols[1].style()).fill(Color32::from_rgb(24, 27, 34)).inner_margin(8.0).show(&mut cols[1], |ui| {
            let mut lvl = cfg.level_db;
            let mut pan = cfg.pan;
            let mut tune = cfg.tune_st;
            let mut decay = cfg.decay_ms;
            let mut cutoff = cfg.cutoff_hz;
            let mut drive = cfg.drive;
            let mut choke = cfg.choke_group;
            let mut mute = cfg.mute;
            let mut solo = cfg.solo;

            let mut changed = false;
            changed |= ui.add(egui::Slider::new(&mut lvl, -36.0..=12.0).text("Level dB")).changed();
            changed |= ui.add(egui::Slider::new(&mut pan, -1.0..=1.0).text("Pan")).changed();
            changed |= ui.add(egui::Slider::new(&mut tune, -12.0..=12.0).text("Tune st")).changed();
            changed |= ui.add(egui::Slider::new(&mut decay, 25.0..=3000.0).logarithmic(true).text("Decay ms")).changed();
            changed |= ui.add(egui::Slider::new(&mut cutoff, 120.0..=20_000.0).logarithmic(true).text("Filter Hz")).changed();
            changed |= ui.add(egui::Slider::new(&mut drive, 0.0..=1.0).text("Drive")).changed();
            ui.horizontal(|ui| {
                ui.label("Choke Grp:");
                for g in 0..=4u8 {
                    let lbl = if g == 0 { "Off".into() } else { format!("{g}") };
                    if ui.selectable_label(choke == g, lbl).clicked() {
                        choke = g;
                        changed = true;
                    }
                }
                changed |= ui.checkbox(&mut mute, "Mute").changed();
                changed |= ui.checkbox(&mut solo, "Solo").changed();
            });
            if changed {
                drum_rack::update_pad(sel_pad, |p| {
                    p.level_db = lvl;
                    p.pan = pan;
                    p.tune_st = tune;
                    p.decay_ms = decay;
                    p.cutoff_hz = cutoff;
                    p.drive = drive;
                    p.choke_group = choke;
                    p.mute = mute;
                    p.solo = solo;
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                let src_lbl = if let Some(s) = &cfg.sample {
                    format!("Sample: {} ({} frames)", s.name, s.left.len())
                } else {
                    "Source: Built-in Synthesized Drum Core".into()
                };
                ui.label(RichText::new(src_lbl).small().color(t.text_dim));
            });
            ui.horizontal(|ui| {
                if ui.button("Load .wav / .flac Sample...").clicked() {
                    load_pad_sample_dialog(app, sel_pad);
                }
                if cfg.sample.is_some() && ui.small_button("Reset to Synth").clicked() {
                    drum_rack::clear_pad_sample(sel_pad);
                    app.rack.status = format!("Pad {} reset to built-in synth voice", sel_pad + 1);
                }
                if ui.small_button("Audition Pad").clicked() {
                    trigger_pad = Some(sel_pad);
                }
            });
        });
    });

    if let Some(pad) = trigger_pad {
        ensure_active_track_monitored(app);
        let note = BASE_NOTE + pad as u8;
        send_virtual_midi(app, &[0x90, note, 118]);
        app.rack.seq_held_notes.push((note, app.uptime + 0.16));
        app.rack.pad_flash[pad] = 1.0;
    }
}

fn load_pad_sample_dialog(app: &mut SoundApp, pad: usize) {
    let Some(path) = app.services.pick_open.as_ref().and_then(|f| f("Load Drum Pad Sample", &["wav", "flac", "aif", "aiff", "mp3", "ogg"])) else {
        return;
    };
    match std::fs::read(&path) {
        Ok(bytes) => match craft_audio::decode(&bytes, None) {
            Ok((_, buf)) if !buf.channels.is_empty() => {
                let left = &buf.channels[0];
                let right = buf.channels.get(1).unwrap_or(left);
                let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Sample");
                if drum_rack::set_pad_sample(pad, name, Some(path.to_string_lossy().into_owned()), buf.sample_rate as f32, left, right) {
                    app.rack.status = format!("Loaded `{name}` onto Pad {}", pad + 1);
                }
            }
            Ok(_) => app.rack.status = "Audio file had no channels.".into(),
            Err(e) => app.rack.status = format!("Could not decode sample: {e}"),
        },
        Err(e) => app.rack.status = format!("Could not read sample: {e}"),
    }
}

fn draw_midi_generators_bar(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    Frame::group(ui.style()).fill(Color32::from_rgb(22, 25, 31)).inner_margin(6.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("MIDI Generators & Transformations:").font(bold(11.5)));
            ui.add(egui::DragValue::new(&mut app.rack.gen_root).range(24..=96).prefix("Root:"));
            egui::ComboBox::from_id_salt("rack_gen_scale").selected_text(&app.rack.gen_scale).width(110.0).show_ui(ui, |ui| {
                for sc in ["minor", "major", "dorian", "phrygian", "pentatonic_minor", "harmonic_minor", "chromatic"] {
                    ui.selectable_value(&mut app.rack.gen_scale, sc.to_string(), sc);
                }
            });
            ui.add(egui::DragValue::new(&mut app.rack.gen_bars).range(1..=16).prefix("Bars:"));
            ui.add(egui::DragValue::new(&mut app.rack.gen_euclid_hits).range(1..=32).prefix("Hits:"));
            ui.add(egui::DragValue::new(&mut app.rack.gen_euclid_steps).range(2..=32).prefix("Steps:"));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Generate:").small().color(t.text_dim));
            for (lbl, mode) in [("Euclidean", "euclidean"), ("Arpeggio", "arp"), ("Chords", "chords"), ("Bassline", "bassline")] {
                if ui.small_button(lbl).clicked() {
                    run_midi_gen(app, mode);
                }
            }
            ui.separator();
            ui.label(RichText::new("Transform Existing Clips:").small().color(t.text_dim));
            for (lbl, mode) in [
                ("Snap to Scale", "scale_snap"),
                ("Humanize", "humanize"),
                ("Reverse", "reverse"),
                ("Double Time", "double_time"),
                ("Half Time", "half_time"),
            ] {
                if ui.small_button(lbl).clicked() {
                    run_midi_gen(app, mode);
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Groove & Swing Pool:").font(bold(11.0)));
            let cur_idx = app.rack.groove_template.min(GROOVE_TEMPLATES.len() - 1);
            egui::ComboBox::from_id_salt("rack_groove_pool").selected_text(GROOVE_TEMPLATES[cur_idx].0).width(165.0).show_ui(ui, |ui| {
                for (idx, tmpl) in GROOVE_TEMPLATES.iter().enumerate() {
                    ui.selectable_value(&mut app.rack.groove_template, idx, tmpl.0);
                }
            });
            if ui.small_button("Apply to Sequencer").clicked() {
                apply_groove_to_sequencer(app);
            }
            if ui.small_button("Apply to MIDI Clips").clicked() {
                apply_groove_to_midi_clips(app);
            }
        });
    });
}

/// `(name, swing_pct_for_seq, 4-step micro timing offsets [-0.5..0.5], 4-step velocity multipliers)`.
const GROOVE_TEMPLATES: &[(&str, f32, [f32; 4], [f32; 4])] = &[
    ("Straight (50%)", 0.0, [0.0, 0.0, 0.0, 0.0], [1.05, 0.90, 0.98, 0.88]),
    ("MPC 16-Bit 54%", 0.16, [0.0, 0.08, 0.0, 0.08], [1.06, 0.86, 1.00, 0.84]),
    ("MPC 16-Bit 58%", 0.32, [0.0, 0.16, 0.0, 0.16], [1.08, 0.84, 1.00, 0.82]),
    ("MPC 16-Bit 62%", 0.48, [0.0, 0.24, 0.0, 0.24], [1.10, 0.80, 1.02, 0.78]),
    ("MPC 16-Bit 66%", 0.64, [0.0, 0.32, 0.0, 0.32], [1.10, 0.76, 1.02, 0.74]),
    ("Triplet Shuffle", 0.66, [0.0, 0.33, 0.02, 0.33], [1.08, 0.74, 1.00, 0.72]),
    ("Laid-Back Pocket", 0.20, [0.03, 0.11, 0.04, 0.13], [1.00, 0.88, 0.96, 0.85]),
    ("Pushed Energetic", 0.10, [-0.04, 0.04, -0.03, 0.05], [1.10, 0.95, 1.05, 0.92]),
    ("Humanize Live", 0.12, [-0.03, 0.07, 0.02, -0.05], [1.04, 0.82, 0.94, 0.86]),
];

fn apply_groove_to_sequencer(app: &mut SoundApp) {
    let idx = app.rack.groove_template.min(GROOVE_TEMPLATES.len() - 1);
    let (name, swing_pct, micro, vel_mul) = GROOVE_TEMPLATES[idx];
    app.rack.seq_swing = swing_pct;
    for lane in &mut app.rack.lanes {
        for (si, st) in lane.steps.iter_mut().enumerate() {
            let phase = si % 4;
            st.micro = micro[phase];
            let base = if phase == 0 { 114.0 } else { 96.0 };
            st.vel = (base * vel_mul[phase]).round().clamp(24.0, 127.0) as u8;
        }
    }
    app.rack.status = format!("Applied Groove `{name}` across Step Sequencer lanes.");
}

fn apply_groove_to_midi_clips(app: &mut SoundApp) {
    let Some(tid) = active_track(app) else {
        app.rack.status = "Select a MIDI or Instrument track first.".into();
        return;
    };
    let idx = app.rack.groove_template.min(GROOVE_TEMPLATES.len() - 1);
    let (name, _, micro, vel_mul) = GROOVE_TEMPLATES[idx];
    let step_ticks = (TICKS_PER_QUARTER / 4) as f32;

    let mut notes_touched = 0usize;
    {
        let s = app.engine.session_mut();
        let selected_clips = s.edit.selected_clips.clone();
        let has_selected = !selected_clips.is_empty();
        if let Some(tr) = s.track_mut(tid) {
            for pl in &mut tr.playlists {
                for clip in &mut pl.clips {
                    if has_selected && !selected_clips.contains(&clip.id) {
                        continue;
                    }
                    if let ClipContent::Midi { sequence } = &mut clip.content {
                        for n in &mut sequence.notes {
                            let step_pos = ((n.start as f32) / step_ticks).round().max(0.0) as usize;
                            let phase = step_pos % 4;
                            let shift = (micro[phase] * step_ticks).round() as i64;
                            let grid_start = (step_pos as i64) * (TICKS_PER_QUARTER / 4);
                            n.start = (grid_start + shift).max(0);
                            n.velocity = (f32::from(n.velocity) * vel_mul[phase]).round().clamp(1.0, 127.0) as u8;
                            notes_touched += 1;
                        }
                        sequence.sort();
                    }
                }
            }
        }
    }
    app.engine.revision = app.engine.revision.wrapping_add(1);
    app.rack.status = format!("Applied Groove `{name}` to {notes_touched} MIDI clip note(s).");
}

fn slice_loop_to_16_pads(app: &mut SoundApp) {
    let Some(path) =
        app.services.pick_open.as_ref().and_then(|f| f("Slice Audio Loop Across 16 Pads", &["wav", "flac", "aif", "aiff", "mp3", "ogg"]))
    else {
        return;
    };
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            app.rack.status = format!("Could not read audio loop: {e}");
            return;
        }
    };
    let buf = match craft_audio::decode(&bytes, None) {
        Ok((_, b)) if !b.channels.is_empty() => b,
        Ok(_) => {
            app.rack.status = "Audio loop had no channels.".into();
            return;
        }
        Err(e) => {
            app.rack.status = format!("Could not decode audio loop: {e}");
            return;
        }
    };

    let frames = buf.channels[0].len();
    if frames == 0 {
        app.rack.status = "Audio loop is empty.".into();
        return;
    }
    let lc_buf = loopcraft_dsp::AudioBuffer { sample_rate: buf.sample_rate, channels: buf.channels.clone() };
    let est_bpm = loopcraft_dsp::tempo(&lc_buf);
    let found = loopcraft_dsp::onsets(&lc_buf);
    let slicing = if !app.rack.slice_equal_mode && found.len() >= 2 {
        loopcraft_dsp::Slicing::Onsets(&found, 0.12)
    } else {
        loopcraft_dsp::Slicing::Equal(PAD_COUNT)
    };

    let left = &buf.channels[0];
    let right = buf.channels.get(1).unwrap_or(left);
    let src_tag = path.to_string_lossy().into_owned();
    let mut bank = DrumRackBank::default();
    let mut slice_count = 0usize;

    for (pad, cfg) in bank.pads.iter_mut().enumerate() {
        *cfg = PadConfig::default_for(pad);
        if let Some((from, to)) = slicing.bounds(frames, pad)
            && to > from
            && let (Some(sl), Some(sr)) = (left.get(from..to), right.get(from..to))
        {
            let name = format!("Slice {:02}", pad + 1);
            if let Some(sample) = PadSample::from_stereo(&name, buf.sample_rate as f32, sl, sr) {
                cfg.name = name;
                cfg.choke_group = 1;
                cfg.decay_ms = 2200.0;
                cfg.sample_path = Some(src_tag.clone());
                cfg.sample = Some(sample);
                slice_count += 1;
            }
        }
    }

    drum_rack::set_bank(bank);
    app.rack.selected_pad = 0;

    if app.rack.slice_auto_pattern && slice_count > 0 {
        if let Some(tid) = active_track(app).filter(|id| app.engine.session().track(*id).is_some_and(|tr| tr.kind.is_midi())) {
            let mut seq = Sequence::default();
            let step_ticks = TICKS_PER_QUARTER / 4;
            for i in 0..16 {
                let pad_idx = i % slice_count;
                seq.notes.push(Note {
                    pitch: BASE_NOTE + pad_idx as u8,
                    velocity: if i % 4 == 0 { 118 } else { 102 },
                    release_velocity: 64,
                    channel: 0,
                    start: (i as i64) * step_ticks,
                    length: step_ticks - 15,
                });
            }
            seq.sort();
            let s = app.engine.session_mut();
            let start = s.edit.selection.start.max(0);
            let cid = s.new_clip_id();
            let stem = path.file_stem().and_then(|n| n.to_str()).unwrap_or("Sliced Loop");
            soundcraft_engine::edit::place_clip(s, tid, Clip::midi(cid, format!("Chop: {stem}"), start, TICKS_PER_QUARTER * 4, seq));
            app.engine.revision = app.engine.revision.wrapping_add(1);
        } else if let Some(lane) = app.rack.lanes.first_mut() {
            lane.note = BASE_NOTE;
            lane.length = slice_count.clamp(1, 16);
            for (i, st) in lane.steps.iter_mut().take(16).enumerate() {
                st.on = i < slice_count;
                st.pitch_off = (i % slice_count) as i8;
            }
        }
    }

    let bpm_txt = est_bpm.map(|b| format!(" (~{b:.1} BPM)")).unwrap_or_default();
    app.rack.status = format!("Sliced `{}` into {slice_count} choke-grouped pads{bpm_txt}.", path.display());
}

fn run_midi_gen(app: &mut SoundApp, mode: &str) {
    let tid = active_track(app).map(|id| id.0);
    let res = app.engine.execute(
        "rack.midi_generate",
        &json!({
            "track": tid,
            "mode": mode,
            "root": app.rack.gen_root,
            "scale": app.rack.gen_scale,
            "bars": app.rack.gen_bars,
            "hits": app.rack.gen_euclid_hits,
            "steps": app.rack.gen_euclid_steps,
            "amount": 0.45,
        }),
    );
    match res {
        Ok(v) => app.rack.status = format!("MIDI `{mode}` applied ({} notes)", v["notes"].as_u64().unwrap_or(0)),
        Err(e) => app.rack.status = format!("MIDI `{mode}` failed: {e}"),
    }
}
