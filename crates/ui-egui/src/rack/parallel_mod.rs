//! Phase 3: Parallel Chains Mixer, Rack Modulators (LFO / Envelope Follower / 8-Step Mod),
//! and Reason-style Rear-Panel Visual Patchbay with virtual signal cables.

use super::{MacroMapping, ModSourceKind, RackSlotRef, active_track, lookup_plugin_info};
use crate::SoundApp;
use crate::theme::{Tokens, bold, regular};
use egui::epaint::CubicBezierShape;
use egui::{Align2, Color32, Frame, RichText, ScrollArea, Sense, Stroke, Ui, pos2, vec2};
use serde_json::json;
use soundcraft_model::{Route, TrackId};
use std::f32::consts::TAU;

/// Real-time modulator tick: evaluates LFO, Envelope Follower, and 8-Step Modulator and
/// updates target Stock / VST3 / CLAP parameters smoothly.
pub fn tick_modulators(app: &mut SoundApp, dt: f32, bpm: f64) {
    let mut updates: Vec<(u64, RackSlotRef, String, f32)> = Vec::new();
    let active_tid = active_track(app);
    let track_peak = active_tid
        .and_then(|tid| app.meter_snapshot.tracks.get(&tid))
        .and_then(|m| m.peaks.iter().copied().reduce(f32::max))
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);

    for m in &mut app.rack.modulators {
        if !m.enabled {
            continue;
        }
        let hz = if m.sync_tempo { ((bpm as f32) / 240.0) * m.rate.clamp(0.125, 16.0) } else { m.rate.clamp(0.05, 20.0) };
        let prev = m.phase;
        m.phase = (m.phase + dt * hz).fract();

        let raw = match m.kind {
            ModSourceKind::LfoSine => 0.5 + 0.5 * (m.phase * TAU).sin(),
            ModSourceKind::LfoTriangle => {
                if m.phase < 0.5 {
                    m.phase * 2.0
                } else {
                    2.0 - m.phase * 2.0
                }
            }
            ModSourceKind::LfoSaw => m.phase,
            ModSourceKind::LfoSquare => {
                if m.phase < 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            ModSourceKind::LfoSampleHold => {
                if m.phase < prev {
                    let h = ((app.uptime * 10_000.0) as u64).wrapping_mul(6364136223846793005).wrapping_add(1);
                    m.sh_val = ((h >> 40) as f32) / ((1u64 << 24) as f32);
                }
                m.sh_val
            }
            ModSourceKind::EnvFollower => track_peak,
            ModSourceKind::StepMod => {
                let idx = ((m.phase * 8.0) as usize).min(7);
                m.steps[idx]
            }
        };

        let shaped = (m.offset + (raw - 0.5) * 2.0 * m.depth).clamp(0.0, 1.0);
        m.last_out = shaped;
        if let Some(tgt) = &m.target {
            let t = if tgt.invert { 1.0 - shaped } else { shaped };
            let val = tgt.min + (tgt.max - tgt.min) * t;
            updates.push((tgt.track_id, tgt.slot, tgt.param_id.clone(), val));
        }
    }

    for (tid, slot, param, value) in updates {
        let _ = app.engine.execute("rack.set_param", &json!({"track": tid, "slot": slot.to_cmd_value(), "param": param, "value": value}));
    }
}

pub fn show(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    ScrollArea::vertical().id_salt("rack_parallel_patch_scroll").show(ui, |ui| {
        draw_parallel_chains_section(app, ui, &t);
        ui.add_space(6.0);
        draw_modulators_section(app, ui, &t);
        ui.add_space(6.0);
        draw_rear_patchbay(app, ui, &t);
    });
}

fn draw_parallel_chains_section(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    Frame::group(ui.style()).fill(Color32::from_rgb(22, 25, 31)).inner_margin(8.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Parallel Chains & Instrument Layering").font(bold(12.0)));
            ui.separator();
            ui.label("Rack Name:");
            ui.add(egui::TextEdit::singleline(&mut app.rack.parallel_rack_name).desired_width(115.0));
            if ui.button("+ Parallel FX Split (Dry / Crush / Space)").clicked() {
                let name = app.rack.parallel_rack_name.clone();
                let src = active_track(app).map(|id| id.0);
                let _ = app.engine.execute(
                    "rack.create_parallel_chains",
                    &json!({"source_track": src, "name": name, "mode": "audio_fx", "chains": ["Dry", "Crush", "Space"]}),
                );
                app.rack.status = format!("Created 3-chain Parallel FX Rack `{name}` -> Rack Master");
            }
            if ui.button("+ Layered Instrument Rack (Layer A + B)").clicked() {
                let name = app.rack.parallel_rack_name.clone();
                let src = active_track(app).map(|id| id.0);
                let _ = app.engine.execute(
                    "rack.create_parallel_chains",
                    &json!({"source_track": src, "name": name, "mode": "instrument_layer", "chains": ["Synth Layer A", "Drum/Sub Layer B"]}),
                );
                app.rack.status = format!("Created 2-layer Instrument Rack `{name}` -> Rack Master");
            }
        });

        let cur = active_track(app);
        let related: Vec<(TrackId, String, f32, f32, bool, bool, String)> = app
            .engine
            .session()
            .tracks
            .iter()
            .filter(|tr| {
                cur.is_none_or(|c| tr.id == c || matches!(tr.mixer.input, Route::Bus(_)) || tr.name.contains(" - ") || tr.name.ends_with("Master"))
            })
            .take(8)
            .map(|tr| {
                let out_lbl = match tr.mixer.output {
                    Route::Main => "Main".into(),
                    Route::Bus(b) => format!("Bus {}", b.0),
                    _ => "Out".into(),
                };
                let pan = tr.mixer.pan.first().copied().unwrap_or(0.0);
                (tr.id, tr.name.clone(), tr.mixer.volume_db, pan, tr.mixer.mute, tr.mixer.solo, out_lbl)
            })
            .collect();

        if !related.is_empty() {
            ui.add_space(4.0);
            egui::Grid::new("parallel_chain_grid").striped(true).spacing(vec2(8.0, 4.0)).show(ui, |ui| {
                ui.label(RichText::new("Chain Track").small().strong());
                ui.label(RichText::new("Gain (dB)").small().strong());
                ui.label(RichText::new("Pan").small().strong());
                ui.label(RichText::new("Mute / Solo").small().strong());
                ui.label(RichText::new("Key Zone").small().strong());
                ui.label(RichText::new("Output").small().strong());
                ui.end_row();

                for (tid, name, mut vol, mut pan, mute, solo, out_lbl) in related {
                    if ui.selectable_label(cur == Some(tid), name).clicked() {
                        app.rack.locked_track = Some(tid);
                    }
                    if ui.add(egui::Slider::new(&mut vol, -48.0..=12.0).fixed_decimals(1)).changed() {
                        let _ = app.engine.execute("mix.volume", &json!({"tracks": [tid.0], "db": vol}));
                    }
                    if ui.add(egui::Slider::new(&mut pan, -1.0..=1.0).fixed_decimals(2)).changed() {
                        let _ = app.engine.execute("mix.pan", &json!({"tracks": [tid.0], "pan": pan, "index": 0}));
                    }
                    ui.horizontal(|ui| {
                        if ui.selectable_label(mute, "M").clicked() {
                            let _ = app.engine.execute("mix.mute", &json!({"tracks": [tid.0], "value": !mute}));
                        }
                        if ui.selectable_label(solo, "S").clicked() {
                            let _ = app.engine.execute("mix.solo", &json!({"tracks": [tid.0], "value": !solo}));
                        }
                    });
                    let zone = app.rack.chain_zones.entry(tid.0).or_default();
                    ui.horizontal(|ui| {
                        let mut lo = i32::from(zone.key_lo);
                        let mut hi = i32::from(zone.key_hi);
                        if ui.add(egui::DragValue::new(&mut lo).range(0..=127).prefix("Lo:")).changed() {
                            zone.key_lo = lo.clamp(0, 127) as u8;
                        }
                        if ui.add(egui::DragValue::new(&mut hi).range(0..=127).prefix("Hi:")).changed() {
                            zone.key_hi = hi.clamp(0, 127) as u8;
                        }
                    });
                    ui.label(RichText::new(out_lbl).small().color(t.text_dim));
                    ui.end_row();
                }
            });
        }
    });
}

fn draw_modulators_section(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    let tid = active_track(app);
    let available_targets = collect_track_targets(app, tid);

    Frame::group(ui.style()).fill(Color32::from_rgb(22, 25, 31)).inner_margin(8.0).show(ui, |ui| {
        ui.label(RichText::new("Rack Modulators (LFO / Envelope Follower / 8-Step Modulator)").font(bold(12.0)));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for idx in 0..app.rack.modulators.len() {
                Frame::group(ui.style()).fill(Color32::from_rgb(28, 32, 39)).inner_margin(6.0).show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(235.0);
                        ui.spacing_mut().slider_width = 128.0;
                        let m = &mut app.rack.modulators[idx];
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut m.enabled, RichText::new(&m.name).strong());
                            egui::ComboBox::from_id_salt(("mod_kind", idx)).selected_text(m.kind.label()).width(96.0).show_ui(ui, |ui| {
                                for k in ModSourceKind::ALL {
                                    ui.selectable_value(&mut m.kind, k, k.label());
                                }
                            });
                        });

                        // Live modulation output bar
                        let (bar_r, _) = ui.allocate_exact_size(vec2(220.0, 10.0), Sense::hover());
                        let p = ui.painter_at(bar_r);
                        p.rect_filled(bar_r, 3.0, Color32::from_rgb(16, 18, 22));
                        let fill_w = bar_r.width() * m.last_out.clamp(0.0, 1.0);
                        p.rect_filled(
                            egui::Rect::from_min_size(bar_r.min, vec2(fill_w, bar_r.height())),
                            3.0,
                            if m.enabled { Color32::from_rgb(80, 220, 155) } else { Color32::from_rgb(70, 76, 86) },
                        );

                        ui.horizontal(|ui| {
                            ui.checkbox(&mut m.sync_tempo, "Sync");
                            let rate_lbl = if m.sync_tempo { "x/bar" } else { "Hz" };
                            ui.add(egui::Slider::new(&mut m.rate, 0.125..=8.0).text(rate_lbl).fixed_decimals(2));
                        });
                        ui.add(egui::Slider::new(&mut m.depth, 0.0..=1.0).text("Depth").fixed_decimals(2));
                        ui.add(egui::Slider::new(&mut m.offset, 0.0..=1.0).text("Offset").fixed_decimals(2));

                        if m.kind == ModSourceKind::StepMod {
                            ui.horizontal(|ui| {
                                for s in 0..8 {
                                    ui.add(egui::DragValue::new(&mut m.steps[s]).range(0.0..=1.0).speed(0.02).fixed_decimals(1));
                                }
                            });
                        }

                        // Target picker (any Stock / VST3 / CLAP parameter on the active track)
                        let cur_tgt = m.target.as_ref().map_or("Unassigned", |tg| tg.param_name.as_str()).to_string();
                        egui::ComboBox::from_id_salt(("mod_target", idx)).selected_text(format!("-> {cur_tgt}")).width(215.0).show_ui(ui, |ui| {
                            if ui.selectable_label(m.target.is_none(), "None (Disconnect)").clicked() {
                                m.target = None;
                            }
                            for cand in &available_targets {
                                let same = m.target.as_ref().is_some_and(|tg| tg.slot == cand.slot && tg.param_id == cand.param_id);
                                if ui.selectable_label(same, &cand.param_name).clicked() {
                                    m.target = Some(cand.clone());
                                }
                            }
                        });
                        ui.label(RichText::new(if m.enabled { "Modulating live" } else { "Bypassed" }).small().color(t.text_dim));
                    });
                });
            }
        });
    });
}

fn collect_track_targets(app: &SoundApp, tid: Option<TrackId>) -> Vec<MacroMapping> {
    let mut out = Vec::new();
    let Some(tid) = tid else { return out };
    let Some(tr) = app.engine.session().track(tid) else { return out };
    if let Some(inst) = &tr.instrument
        && let Some(info) = lookup_plugin_info(&inst.plugin)
    {
        for pi in info.params.iter().take(16) {
            out.push(MacroMapping {
                track_id: tid.0,
                slot: RackSlotRef::Instrument,
                param_id: pi.id.to_string(),
                param_name: format!("INST {} / {}", info.short_name, pi.name),
                min: pi.min,
                max: pi.max,
                invert: false,
            });
        }
    }
    for (idx, slot) in tr.mixer.inserts.iter().enumerate() {
        let Some(ins) = slot else { continue };
        if let Some(info) = lookup_plugin_info(&ins.plugin) {
            for pi in info.params.iter().take(12) {
                out.push(MacroMapping {
                    track_id: tid.0,
                    slot: RackSlotRef::Insert(idx),
                    param_id: pi.id.to_string(),
                    param_name: format!("FX {} {} / {}", (b'A' + idx as u8) as char, info.short_name, pi.name),
                    min: pi.min,
                    max: pi.max,
                    invert: false,
                });
            }
        }
    }
    out
}

fn draw_rear_patchbay(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    let Some(tid) = active_track(app) else { return };
    let Some(tr) = app.engine.session().track(tid).cloned() else { return };
    let busses: Vec<(u64, String)> = app.engine.session().busses.iter().map(|b| (b.id.0, b.name.clone())).collect();

    Frame::group(ui.style()).fill(Color32::from_rgb(18, 20, 24)).inner_margin(8.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Rear-Panel Patchbay (Virtual Signal Cables)").font(bold(12.0)));
            ui.separator();
            ui.label(RichText::new("Audio").small().color(Color32::from_rgb(245, 175, 65)));
            ui.label(RichText::new("MIDI").small().color(Color32::from_rgb(80, 210, 240)));
            ui.label(RichText::new("Sidechain").small().color(Color32::from_rgb(235, 110, 210)));
            ui.label(RichText::new("Modulation").small().color(Color32::from_rgb(85, 225, 150)));
        });

        let mut nodes: Vec<(String, String, Option<RackSlotRef>)> = Vec::new();
        nodes.push(("INPUT".into(), format!("{:?}", tr.mixer.input), None));
        if let Some(inst) = &tr.instrument {
            let name = lookup_plugin_info(&inst.plugin).map(|i| i.short_name).unwrap_or(&inst.plugin);
            nodes.push(("INST".into(), name.to_string(), Some(RackSlotRef::Instrument)));
        }
        for (i, slot) in tr.mixer.inserts.iter().enumerate() {
            if let Some(ins) = slot {
                let name = lookup_plugin_info(&ins.plugin).map(|p| p.short_name).unwrap_or(&ins.plugin);
                nodes.push((format!("FX {}", (b'A' + i as u8) as char), name.to_string(), Some(RackSlotRef::Insert(i))));
            }
        }
        nodes.push(("OUTPUT".into(), format!("{:?}", tr.mixer.output), None));

        let w = (nodes.len() as f32 * 145.0).max(ui.available_width() - 16.0);
        let (rect, _) = ui.allocate_exact_size(vec2(w, 165.0), Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 6.0, Color32::from_rgb(14, 16, 20));

        let step_x = rect.width() / (nodes.len().max(1) as f32);
        let mut out_jacks = Vec::new();
        let mut in_jacks = Vec::new();

        for (i, (tag, title, slot_ref)) in nodes.iter().enumerate() {
            let cx = rect.min.x + step_x * (i as f32 + 0.5);
            let box_r = egui::Rect::from_center_size(pos2(cx, rect.center().y), vec2((step_x - 24.0).clamp(84.0, 128.0), 104.0));
            p.rect_filled(box_r, 5.0, Color32::from_rgb(30, 34, 42));
            p.rect_stroke(box_r, 5.0, Stroke::new(1.0, Color32::from_rgb(72, 80, 94)), egui::StrokeKind::Inside);
            p.text(pos2(cx, box_r.min.y + 14.0), Align2::CENTER_CENTER, tag, bold(10.0), t.accent);
            p.text(pos2(cx, box_r.min.y + 32.0), Align2::CENTER_CENTER, title, regular(10.5), Color32::WHITE);

            let j_in = pos2(box_r.min.x + 8.0, box_r.center().y + 12.0);
            let j_out = pos2(box_r.max.x - 8.0, box_r.center().y + 12.0);
            p.circle_filled(j_in, 5.0, Color32::from_rgb(210, 160, 60));
            p.circle_filled(j_out, 5.0, Color32::from_rgb(210, 160, 60));
            in_jacks.push((j_in, *slot_ref));
            out_jacks.push((j_out, *slot_ref));

            // Sidechain jack indicator if patched
            if let Some(RackSlotRef::Insert(si)) = slot_ref {
                let sc_key = format!("sidechain.{}.{si}", tid.0);
                if let Some(bid) = app.engine.session().edit.values.get(&sc_key).map(|v| v.round() as u64) {
                    let j_sc = pos2(cx, box_r.min.y + 8.0);
                    let top_src = pos2(rect.min.x + 24.0, rect.min.y + 12.0);
                    p.circle_filled(j_sc, 5.0, Color32::from_rgb(235, 110, 210));
                    let bez = CubicBezierShape::from_points_stroke(
                        [top_src, pos2(top_src.x, rect.min.y + 42.0), pos2(j_sc.x, rect.min.y + 42.0), j_sc],
                        false,
                        Color32::TRANSPARENT,
                        Stroke::new(2.0, Color32::from_rgb(235, 110, 210)),
                    );
                    p.add(bez);
                    p.text(
                        pos2(cx, box_r.max.y - 12.0),
                        Align2::CENTER_CENTER,
                        format!("SC: Bus {bid}"),
                        regular(9.0),
                        Color32::from_rgb(235, 140, 220),
                    );
                }
            }

            // Modulator cable into this node if targeted
            for (mi, m) in app.rack.modulators.iter().enumerate() {
                if m.enabled && m.target.as_ref().is_some_and(|tg| tg.track_id == tid.0 && Some(tg.slot) == *slot_ref) {
                    let j_mod = pos2(cx, box_r.max.y - 6.0);
                    let src_mod = pos2(rect.min.x + 30.0 + mi as f32 * 55.0, rect.max.y - 8.0);
                    p.circle_filled(j_mod, 4.5, Color32::from_rgb(85, 225, 150));
                    let bez = CubicBezierShape::from_points_stroke(
                        [src_mod, pos2(src_mod.x, rect.max.y - 32.0), pos2(j_mod.x, rect.max.y - 26.0), j_mod],
                        false,
                        Color32::TRANSPARENT,
                        Stroke::new(2.0, Color32::from_rgb(85, 225, 150)),
                    );
                    p.add(bez);
                }
            }
        }

        // Draw serial audio/MIDI patch cables between adjacent rack units
        for i in 0..nodes.len().saturating_sub(1) {
            let a = out_jacks[i].0;
            let b = in_jacks[i + 1].0;
            let is_midi_leg = i == 0 && tr.kind.is_midi();
            let col = if is_midi_leg { Color32::from_rgb(80, 210, 240) } else { Color32::from_rgb(245, 175, 65) };
            let sag = 26.0;
            let bez = CubicBezierShape::from_points_stroke(
                [a, pos2(a.x + 18.0, a.y + sag), pos2(b.x - 18.0, b.y + sag), b],
                false,
                Color32::TRANSPARENT,
                Stroke::new(2.4, col),
            );
            p.add(bez);
        }

        // Quick sidechain patching bar below the visual patchbay
        if !busses.is_empty() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Patch Sidechain Key:").small().strong());
                for (si, slot) in tr.mixer.inserts.iter().enumerate() {
                    let Some(ins) = slot else { continue };
                    let sc_key = format!("sidechain.{}.{si}", tid.0);
                    let cur_sc = app.engine.session().edit.values.get(&sc_key).map(|v| v.round() as u64);
                    let label = format!(
                        "FX {} ({})",
                        (b'A' + si as u8) as char,
                        lookup_plugin_info(&ins.plugin).map(|i| i.short_name).unwrap_or(&ins.plugin)
                    );
                    egui::ComboBox::from_id_salt(("patch_sc", tid.0, si))
                        .selected_text(match cur_sc {
                            Some(b) => format!("{label}: Bus {b}"),
                            None => format!("{label}: None"),
                        })
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(cur_sc.is_none(), "None").clicked() {
                                let _ = app.engine.execute("mix.insert_sidechain", &json!({"track": tid.0, "slot": si, "bus": null}));
                            }
                            for (bid, bname) in &busses {
                                if ui.selectable_label(cur_sc == Some(*bid), bname).clicked() {
                                    let _ = app.engine.execute("mix.insert_sidechain", &json!({"track": tid.0, "slot": si, "bus": *bid}));
                                }
                            }
                        });
                }
            });
        }
    });
}
