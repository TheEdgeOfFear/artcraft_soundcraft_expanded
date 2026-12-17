//! Phase 1: Device Rack Chain View, 32-Macro Controls (Bank A/B), Map Mode,
//! Plugin Portal Quick-Add & 1-Click Load, and `.scrack.json` Rack Presets.

use super::{MacroMapping, RackSlotRef, active_track, apply_macro, lookup_plugin_info};
use crate::SoundApp;
use crate::theme::{Tokens, bold, regular};
use egui::{Color32, Frame, RichText, ScrollArea, Stroke, Ui, vec2};
use serde_json::{Value, json};
use soundcraft_model::{INSERT_SLOTS, TrackId, TrackKind};

pub fn show(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    let Some(tid) = active_track(app) else {
        ui.label("Create or select a track to build a Device Rack.");
        return;
    };

    ScrollArea::vertical().id_salt("device_rack_main_scroll").show(ui, |ui| {
        draw_preset_bar(app, ui, tid, &t);
        ui.separator();
        draw_macro_strip(app, ui, &t);
        ui.separator();
        draw_device_chain_header(app, ui, tid);
        if app.rack.show_add_device {
            ui.add_space(4.0);
            draw_add_device_drawer(app, ui, tid, &t);
            ui.add_space(6.0);
        }
        draw_device_chain(app, ui, tid, &t);
    });
}

fn draw_preset_bar(app: &mut SoundApp, ui: &mut Ui, tid: TrackId, t: &Tokens) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Rack Preset:").strong());
        ui.add(egui::TextEdit::singleline(&mut app.rack.preset_name).desired_width(130.0));
        if ui.button("Save .scrack.json").clicked() {
            save_rack_preset_dialog(app, tid);
        }
        if ui.button("Load .scrack.json").clicked() {
            load_rack_preset_dialog(app, tid);
        }
        ui.separator();
        ui.label(RichText::new("Quick Starter Racks:").small().color(t.text_dim));
        if ui.small_button("Analog Bass").clicked() {
            apply_starter_rack(app, tid, "subtractive_synth", &["saturator", "eq_7band", "compressor", "rack_utility"], "Analog Bass Rack");
        }
        if ui.small_button("16-Pad Beat Kit").clicked() {
            apply_starter_rack(app, tid, "drum_rack", &["transient_shaper", "compressor", "saturator", "rack_utility"], "16-Pad Beat Rack");
        }
        if ui.small_button("Ambient Synth").clicked() {
            apply_starter_rack(app, tid, "subtractive_synth", &["chorus", "mod_delay", "plate_reverb", "rack_utility"], "Ambient Synth Rack");
        }
        if ui.small_button("Metal Guitar Chain").clicked() {
            apply_starter_rack(app, tid, "", &["metal_gate", "neural_amp", "cab_ir", "phase_align", "rack_utility"], "Metal Guitar Rack");
        }
        ui.separator();
        let lib_lbl = if app.rack.show_core_library { "Hide Core Library" } else { "Core Library (32 Presets)" };
        if ui
            .add(egui::Button::new(RichText::new(lib_lbl).small().color(Color32::WHITE)).fill(if app.rack.show_core_library {
                t.accent
            } else {
                Color32::from_rgb(56, 78, 108)
            }))
            .clicked()
        {
            app.rack.show_core_library = !app.rack.show_core_library;
        }
        let has_sfz = app.engine.session().track(tid).and_then(|tr| tr.instrument.as_ref()).is_some_and(|i| i.plugin == "sfz_player");
        if has_sfz && ui.button("Load .sfz...").on_hover_text("Load an open-licensed .sfz multisample instrument bank").clicked() {
            super::core_library::load_sfz_dialog(app);
        }
        if ui.button("+ New SFZ Player").on_hover_text("Create an Instrument track with the clean-room SFZ Multisample Player").clicked() {
            let _ = app.engine.execute(
                "rack.create_instrument",
                &json!({"name": "SFZ Instrument", "instrument": "sfz_player", "fx": ["plate_reverb", "rack_utility"]}),
            );
            app.rack.locked_track = app.engine.session().edit.selected_tracks.first().copied();
            app.rack.status = "Created SFZ Multisample Player track — click `Load .sfz...` or play built-in electric keys!".into();
        }
    });

    if app.rack.show_core_library {
        ui.add_space(4.0);
        super::core_library::draw_core_library_drawer(app, ui, tid, t);
    }

    if !app.rack.missing_portal_plugins.is_empty() {
        let missing = app.rack.missing_portal_plugins.clone();
        Frame::group(ui.style()).fill(Color32::from_rgb(56, 36, 22)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("Missing plugins in preset: {}", missing.join(", "))).color(Color32::from_rgb(255, 200, 110)));
                if ui.small_button("Open Plugin Portal to Install").clicked() {
                    app.studio_tools.show_utilities = true;
                    app.studio_tools.active_tab = crate::studio_tools::UtilityTab::PluginPortal;
                }
                if ui.small_button("Dismiss").clicked() {
                    app.rack.missing_portal_plugins.clear();
                }
            });
        });
    }
}

fn apply_starter_rack(app: &mut SoundApp, tid: TrackId, inst: &str, fx: &[&str], label: &str) {
    let is_inst_track = app.engine.session().track(tid).is_some_and(|tr| tr.kind == TrackKind::Instrument);
    if !inst.is_empty() && is_inst_track {
        let _ = app.engine.execute("mix.instrument", &json!({"track": tid.0, "plugin": inst}));
    }
    for slot in 0..INSERT_SLOTS {
        if let Some(&fx_id) = fx.get(slot) {
            let _ = app.engine.execute("mix.insert", &json!({"track": tid.0, "slot": slot, "plugin": fx_id}));
        } else {
            let _ = app.engine.execute("mix.insert_remove", &json!({"track": tid.0, "slot": slot}));
        }
    }
    app.rack.status = format!("Loaded starter rack: {label}");
}

fn save_rack_preset_dialog(app: &mut SoundApp, tid: TrackId) {
    let default_name = format!("{}.scrack.json", app.rack.preset_name.trim().replace(' ', "_"));
    let Some(path) = app.services.pick_save.as_ref().and_then(|f| f("Save Rack Preset", std::path::Path::new(&default_name))) else {
        return;
    };
    let meta = json!({
        "macros": app.rack.macros,
        "modulators": app.rack.modulators,
        "lanes": app.rack.lanes,
        "swing": app.rack.seq_swing,
    });
    match app.engine.execute("rack.save_preset", &json!({"track": tid.0, "name": app.rack.preset_name, "path": path.to_string_lossy(), "meta": meta}))
    {
        Ok(_) => app.rack.status = format!("Saved Rack preset to {}", path.display()),
        Err(e) => app.rack.status = format!("Save preset failed: {e}"),
    }
}

fn load_rack_preset_dialog(app: &mut SoundApp, tid: TrackId) {
    let Some(path) = app.services.pick_open.as_ref().and_then(|f| f("Load Rack Preset (.scrack.json)", &["json"])) else {
        return;
    };
    match app.engine.execute("rack.load_preset", &json!({"track": tid.0, "path": path.to_string_lossy()})) {
        Ok(res) => {
            if let Some(arr) = res.get("missing_plugins").and_then(Value::as_array) {
                app.rack.missing_portal_plugins = arr.iter().filter_map(Value::as_str).map(str::to_string).collect();
            }
            if let Some(meta) = res.get("meta") {
                if let Some(ms) = meta.get("macros").and_then(|v| serde_json::from_value(v.clone()).ok()) {
                    app.rack.macros = ms;
                }
                if let Some(mods) = meta.get("modulators").and_then(|v| serde_json::from_value(v.clone()).ok()) {
                    app.rack.modulators = mods;
                }
                if let Some(lanes) = meta.get("lanes").and_then(|v| serde_json::from_value(v.clone()).ok()) {
                    app.rack.lanes = lanes;
                }
                if let Some(sw) = meta.get("swing").and_then(Value::as_f64) {
                    app.rack.seq_swing = sw as f32;
                }
            }
            app.rack.status = format!("Loaded Rack preset from {}", path.display());
        }
        Err(e) => app.rack.status = format!("Load preset failed: {e}"),
    }
}

fn draw_macro_strip(app: &mut SoundApp, ui: &mut Ui, t: &Tokens) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Rack Macros (32)").font(bold(12.0)));
        if ui.selectable_label(app.rack.macro_bank == 0, "Bank A (1-16)").clicked() {
            app.rack.macro_bank = 0;
        }
        if ui.selectable_label(app.rack.macro_bank == 1, "Bank B (17-32)").clicked() {
            app.rack.macro_bank = 1;
        }
        ui.separator();
        if ui.small_button("Reset Bank").clicked() {
            let start = app.rack.macro_bank * 16;
            for i in start..(start + 16).min(app.rack.macros.len()) {
                app.rack.macros[i].value = 0.5;
                apply_macro(app, i);
            }
        }
        if ui.small_button("Randomize Mapped").clicked() {
            let start = app.rack.macro_bank * 16;
            let seed = (app.uptime * 1000.0) as u64;
            for i in start..(start + 16).min(app.rack.macros.len()) {
                if !app.rack.macros[i].mappings.is_empty() {
                    let x =
                        ((seed.wrapping_mul(6364136223846793005).wrapping_add(i as u64 * 1442695040888963407)) >> 40) as f32 / ((1u64 << 24) as f32);
                    app.rack.macros[i].value = x.clamp(0.0, 1.0);
                    apply_macro(app, i);
                }
            }
        }
        ui.separator();
        if let Some(m_idx) = app.rack.mapping_macro {
            ui.label(RichText::new(format!("MAP MODE: Click [+M{}] beside any parameter below", m_idx + 1)).color(Color32::from_rgb(100, 235, 160)));
            if ui.small_button("Done Mapping").clicked() {
                app.rack.mapping_macro = None;
            }
        } else {
            ui.label(RichText::new("Click [Map] on a Macro, then [+M#] on any Stock / VST3 / CLAP parameter.").small().color(t.text_dim));
        }
    });

    ui.add_space(4.0);
    let start = app.rack.macro_bank * 16;
    let mut changed_macro = None;
    let mut clear_map_req = None;

    ScrollArea::horizontal().id_salt("rack_macro_scroll").show(ui, |ui| {
        egui::Grid::new("rack_macro_grid").num_columns(8).spacing(vec2(6.0, 6.0)).show(ui, |ui| {
            for offset in 0..16 {
                let idx = start + offset;
                if idx >= app.rack.macros.len() {
                    break;
                }
                let is_mapping = app.rack.mapping_macro == Some(idx);
                let border = if is_mapping { Color32::from_rgb(90, 225, 145) } else { Color32::from_rgb(56, 62, 72) };
                Frame::group(ui.style())
                    .fill(Color32::from_rgb(26, 29, 35))
                    .stroke(Stroke::new(if is_mapping { 1.6 } else { 1.0 }, border))
                    .inner_margin(5.0)
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(116.0);
                            ui.spacing_mut().slider_width = 108.0;
                            let m = &mut app.rack.macros[idx];
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut m.name).desired_width(66.0).font(regular(10.5)));
                                let map_lbl = if is_mapping { "MAP*" } else { "Map" };
                                if ui.small_button(map_lbl).clicked() {
                                    app.rack.mapping_macro = if is_mapping { None } else { Some(idx) };
                                }
                            });
                            if m.is_switch {
                                let mut on = m.value >= 0.5;
                                let lbl = if on { "ON" } else { "OFF" };
                                if ui.add_sized(vec2(110.0, 20.0), egui::Button::selectable(on, RichText::new(lbl).strong())).clicked() {
                                    on = !on;
                                    m.value = if on { 1.0 } else { 0.0 };
                                    changed_macro = Some(idx);
                                }
                            } else if ui.add(egui::Slider::new(&mut m.value, 0.0..=1.0).show_value(false)).changed() {
                                changed_macro = Some(idx);
                            }
                            ui.horizontal(|ui| {
                                let sw_lbl = if m.is_switch { "Sw" } else { "Dial" };
                                if ui.small_button(sw_lbl).on_hover_text("Toggle Dial / On-Off Switch mode").clicked() {
                                    m.is_switch = !m.is_switch;
                                }
                                let map_cnt = m.mappings.len();
                                ui.label(RichText::new(format!("{map_cnt} map")).small().color(if map_cnt > 0 { t.accent } else { t.text_dim }));
                                if map_cnt > 0 && ui.small_button("x").on_hover_text("Clear mappings on this Macro").clicked() {
                                    clear_map_req = Some(idx);
                                }
                            });
                        });
                    });
                if offset % 8 == 7 {
                    ui.end_row();
                }
            }
        });
    });

    if let Some(i) = clear_map_req
        && let Some(m) = app.rack.macros.get_mut(i)
    {
        m.mappings.clear();
    }
    if let Some(i) = changed_macro {
        apply_macro(app, i);
    }
}

fn draw_device_chain_header(app: &mut SoundApp, ui: &mut Ui, tid: TrackId) {
    let Some(tr) = app.engine.session().track(tid) else { return };
    let name = tr.name.clone();
    let is_inst = tr.kind == TrackKind::Instrument;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("Device Chain — {name}")).font(bold(12.0)));
        if is_inst && ui.button("+ Set Instrument (VST3 / CLAP / Portal / Stock)").clicked() {
            app.rack.show_add_device = true;
            app.rack.add_device_for_instrument = true;
        }
        if ui.button("+ Add FX / Plugin to Chain").clicked() {
            app.rack.show_add_device = true;
            app.rack.add_device_for_instrument = false;
        }
        if app.rack.show_add_device && ui.small_button("Hide Browser").clicked() {
            app.rack.show_add_device = false;
        }
    });
}

fn draw_device_chain(app: &mut SoundApp, ui: &mut Ui, tid: TrackId, t: &Tokens) {
    let Some(tr) = app.engine.session().track(tid).cloned() else { return };

    ScrollArea::horizontal().id_salt("rack_chain_scroll").show(ui, |ui| {
        ui.horizontal_top(|ui| {
            // Instrument faceplate (for Instrument tracks)
            if tr.kind == TrackKind::Instrument {
                if let Some(inst) = &tr.instrument {
                    draw_device_card(app, ui, tid, RackSlotRef::Instrument, inst, t);
                    ui.label(RichText::new("->").strong().color(t.accent));
                } else {
                    Frame::group(ui.style()).fill(Color32::from_rgb(24, 27, 32)).inner_margin(8.0).show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(160.0);
                            ui.set_min_height(240.0);
                            ui.label(RichText::new("INSTRUMENT SLOT").small().color(t.text_dim));
                            ui.add_space(12.0);
                            if ui.button("+ Pick Synth / VST3").clicked() {
                                app.rack.show_add_device = true;
                                app.rack.add_device_for_instrument = true;
                            }
                        });
                    });
                    ui.label(RichText::new("->").strong().color(t.text_dim));
                }
            }

            // Occupied Insert slots A..J
            let mut any_fx = false;
            for (slot_idx, slot) in tr.mixer.inserts.iter().enumerate() {
                let Some(ins) = slot else { continue };
                if any_fx {
                    ui.label(RichText::new("->").strong().color(t.accent));
                }
                any_fx = true;
                draw_device_card(app, ui, tid, RackSlotRef::Insert(slot_idx), ins, t);
            }

            // Add-next slot card
            Frame::group(ui.style()).fill(Color32::from_rgb(22, 25, 30)).inner_margin(8.0).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(126.0);
                    ui.set_min_height(240.0);
                    ui.label(RichText::new("NEXT SLOT").small().color(t.text_dim));
                    ui.add_space(12.0);
                    if ui.button("+ Add Device").clicked() {
                        app.rack.show_add_device = true;
                        app.rack.add_device_for_instrument = false;
                    }
                    ui.add_space(6.0);
                    if ui.small_button("+ Utility").clicked() {
                        add_plugin_to_first_free_slot(app, tid, "rack_utility");
                    }
                    if ui.small_button("+ TransClip").clicked() {
                        add_plugin_to_first_free_slot(app, tid, "transient_shaper");
                    }
                });
            });
        });
    });
}

fn add_plugin_to_first_free_slot(app: &mut SoundApp, tid: TrackId, plugin_id: &str) {
    let free = app.engine.session().track(tid).and_then(|tr| tr.mixer.inserts.iter().position(Option::is_none));
    if let Some(slot) = free {
        let _ = app.engine.execute("mix.insert", &json!({"track": tid.0, "slot": slot, "plugin": plugin_id}));
    } else {
        app.rack.status = "All 10 insert slots on this track are full.".into();
    }
}

fn draw_device_card(app: &mut SoundApp, ui: &mut Ui, tid: TrackId, slot_ref: RackSlotRef, ins: &soundcraft_model::Insert, t: &Tokens) {
    let info = lookup_plugin_info(&ins.plugin);
    let title = info.map(|i| i.name).unwrap_or(&ins.plugin);
    let is_third_party = soundcraft_mix::is_third_party(&ins.plugin);
    let header_bg = if ins.bypass {
        Color32::from_rgb(45, 45, 50)
    } else if matches!(slot_ref, RackSlotRef::Instrument) {
        Color32::from_rgb(38, 66, 92)
    } else if is_third_party {
        Color32::from_rgb(64, 48, 86)
    } else {
        Color32::from_rgb(38, 54, 58)
    };

    Frame::group(ui.style()).fill(Color32::from_rgb(24, 27, 33)).stroke(Stroke::new(1.2, header_bg)).inner_margin(6.0).show(ui, |ui| {
        // Explicit vertical layout so widgets never inherit the parent's `horizontal_top`!
        ui.vertical(|ui| {
            ui.set_width(232.0);
            ui.set_min_height(240.0);
            ui.spacing_mut().slider_width = 148.0;

            // Module faceplate header
            Frame::new().fill(header_bg).corner_radius(3.0).inner_margin(4.0).show(ui, |ui| {
                ui.set_width(224.0);
                ui.horizontal(|ui| {
                    let pwr_lbl = if ins.bypass { "OFF" } else { "ON" };
                    if matches!(slot_ref, RackSlotRef::Insert(_))
                        && ui.small_button(pwr_lbl).on_hover_text("Bypass / Enable device").clicked()
                        && let RackSlotRef::Insert(idx) = slot_ref
                    {
                        let _ = app.engine.execute("mix.insert_bypass", &json!({"track": tid.0, "slot": idx}));
                    }
                    ui.add(
                        egui::Label::new(RichText::new(format!("{} {}", slot_ref.label(), title)).font(bold(11.0)).color(Color32::WHITE)).truncate(),
                    );
                });
            });

            ui.add_space(2.0);
            // Action strip: Native UI, Move, Copy, Delete
            ui.horizontal(|ui| {
                let win_slot = match slot_ref {
                    RackSlotRef::Instrument => soundcraft_mix::INSTRUMENT_SLOT,
                    RackSlotRef::Insert(i) => i,
                };
                let ui_lbl = if is_third_party { "Plugin UI" } else { "Full UI" };
                if ui.small_button(ui_lbl).clicked() {
                    app.show_plugin_window((tid, win_slot), false);
                }
                if let RackSlotRef::Insert(idx) = slot_ref {
                    if idx > 0 && ui.small_button("<").on_hover_text("Move left").clicked() {
                        let _ = app.engine.execute("mix.insert_move", &json!({"track": tid.0, "from": idx, "to": idx - 1}));
                    }
                    if idx + 1 < INSERT_SLOTS && ui.small_button(">").on_hover_text("Move right").clicked() {
                        let _ = app.engine.execute("mix.insert_move", &json!({"track": tid.0, "from": idx, "to": idx + 1}));
                    }
                    if ui.small_button("Copy").on_hover_text("Duplicate into next empty slot").clicked()
                        && let Some(free) = app.engine.session().track(tid).and_then(|tr| tr.mixer.inserts.iter().position(Option::is_none))
                    {
                        let _ = app.engine.execute("mix.insert_move", &json!({"track": tid.0, "from": idx, "to": free, "copy": true}));
                    }
                    if ui.small_button("X").on_hover_text("Remove device").clicked() {
                        let _ = app.engine.execute("mix.insert_remove", &json!({"track": tid.0, "slot": idx}));
                    }
                }
            });

            // Sidechain key badge (for insert slots)
            if let RackSlotRef::Insert(idx) = slot_ref {
                let sc_key = format!("sidechain.{}.{idx}", tid.0);
                if let Some(bid) = app.engine.session().edit.values.get(&sc_key).map(|v| v.round() as u64) {
                    ui.label(RichText::new(format!("Sidechain Key: Bus {bid}")).small().color(Color32::from_rgb(230, 140, 220)));
                }
            }

            ui.separator();

            // Scrollable vertical list of inline quick parameters
            ScrollArea::vertical().id_salt(("rack_dev_params", tid.0, slot_ref.label())).max_height(175.0).show(ui, |ui| {
                ui.set_width(222.0);
                if let Some(info) = info {
                    let mapping_active = app.rack.mapping_macro;
                    for pi in info.params.iter().take(8) {
                        let mut cur = ins.params.get(pi.id).copied().unwrap_or(pi.default);
                        ui.horizontal(|ui| {
                            if let Some(m_idx) = mapping_active
                                && ui
                                    .small_button(format!("+M{}", m_idx + 1))
                                    .on_hover_text(format!("Map `{}` to Macro {}", pi.name, m_idx + 1))
                                    .clicked()
                                && let Some(m) = app.rack.macros.get_mut(m_idx)
                            {
                                m.mappings.push(MacroMapping {
                                    track_id: tid.0,
                                    slot: slot_ref,
                                    param_id: pi.id.to_string(),
                                    param_name: format!("{}: {}", info.short_name, pi.name),
                                    min: pi.min,
                                    max: pi.max,
                                    invert: false,
                                });
                                app.rack.status = format!("Mapped `{}` -> Macro {}", pi.name, m_idx + 1);
                            }
                            ui.add(egui::Label::new(RichText::new(pi.name).small().color(t.text_dim)).truncate());
                        });
                        if ui.add(egui::Slider::new(&mut cur, pi.min..=pi.max).show_value(true)).changed() {
                            let _ = app
                                .engine
                                .execute("rack.set_param", &json!({"track": tid.0, "slot": slot_ref.to_cmd_value(), "param": pi.id, "value": cur}));
                        }
                        ui.add_space(2.0);
                    }
                    if info.params.len() > 8 {
                        ui.label(
                            RichText::new(format!(
                                "+{} more params (click {})",
                                info.params.len() - 8,
                                if is_third_party { "Plugin UI" } else { "Full UI" }
                            ))
                            .small()
                            .color(t.text_dim),
                        );
                    }
                } else {
                    ui.label(RichText::new("Plugin metadata unavailable — click Rescan VST3/CLAP.").small().color(t.text_dim));
                }
            });
        });
    });
}

fn draw_add_device_drawer(app: &mut SoundApp, ui: &mut Ui, tid: TrackId, t: &Tokens) {
    let target_lbl = if app.rack.add_device_for_instrument { "Select Instrument" } else { "Add FX / Plugin to Chain" };
    Frame::group(ui.style()).fill(Color32::from_rgb(20, 24, 31)).stroke(Stroke::new(1.2, t.accent)).inner_margin(8.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(target_lbl).strong().color(t.accent));
            if ui.selectable_label(app.rack.add_device_source == 0, "Stock DSP").clicked() {
                app.rack.add_device_source = 0;
            }
            if ui.selectable_label(app.rack.add_device_source == 1, "Installed VST3 / CLAP").clicked() {
                app.rack.add_device_source = 1;
                if soundcraft_vst3_host::cached().is_none() {
                    let _ = soundcraft_vst3_host::scan_in_background();
                }
                if soundcraft_clap_host::cached().is_none() {
                    let _ = soundcraft_clap_host::scan_in_background();
                }
            }
            if ui.selectable_label(app.rack.add_device_source == 2, "Open-Source Portal (Install & Load)").clicked() {
                app.rack.add_device_source = 2;
            }
            ui.separator();
            ui.label("Filter:");
            ui.add(egui::TextEdit::singleline(&mut app.rack.add_device_search).desired_width(150.0));
            if ui.small_button("Close").clicked() {
                app.rack.show_add_device = false;
            }
        });

        let q = app.rack.add_device_search.trim().to_ascii_lowercase();
        let want_inst = app.rack.add_device_for_instrument;

        ScrollArea::vertical().max_height(165.0).id_salt("rack_add_device_list").show(ui, |ui| {
            match app.rack.add_device_source {
                0 => {
                    ui.horizontal_wrapped(|ui| {
                        for p in soundcraft_dsp::plugins() {
                            if want_inst && !p.is_instrument {
                                continue;
                            }
                            if !q.is_empty() && !p.name.to_ascii_lowercase().contains(&q) && !p.id.contains(&q) {
                                continue;
                            }
                            if ui.button(p.name).clicked() {
                                attach_device(app, tid, want_inst, p.id, p.name);
                            }
                        }
                    });
                }
                1 => {
                    let vst3s = soundcraft_vst3_host::cached().unwrap_or_default();
                    let claps = soundcraft_clap_host::cached().unwrap_or_default();
                    let portal_installed = app.studio_tools.portal.installed.clone();
                    let portal_catalog = app.studio_tools.portal.catalog.clone();

                    // Show Portal-installed plugins right at the top with instant 1-click Load!
                    let mut shown_portal = false;
                    ui.horizontal_wrapped(|ui| {
                        for p in &portal_catalog {
                            let Some(rec) = portal_installed.get(&p.repo) else { continue };
                            if want_inst && p.category == crate::plugin_portal::PortalCategory::Fx {
                                continue;
                            }
                            if !q.is_empty() && !p.name.to_ascii_lowercase().contains(&q) {
                                continue;
                            }
                            shown_portal = true;
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(format!("[Portal] {}", p.name)).color(Color32::WHITE))
                                        .fill(Color32::from_rgb(44, 118, 84)),
                                )
                                .clicked()
                            {
                                crate::plugin_portal::load_portal_plugin_to_rack(app, &p.repo, &p.name, p.category, rec);
                                app.rack.show_add_device = false;
                            }
                        }
                    });
                    if shown_portal {
                        ui.separator();
                    }

                    if vst3s.is_empty() && claps.is_empty() {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Scanning or no cached system VST3/CLAP plugins yet.").color(t.text_dim));
                            if ui.small_button("Rescan VST3 & CLAP Now").clicked() {
                                let _ = soundcraft_vst3_host::rescan_in_background();
                                let _ = soundcraft_clap_host::scan_in_background();
                                app.rack.status = "Rescanning VST3 & CLAP plugin directories...".into();
                            }
                        });
                    }
                    ui.horizontal_wrapped(|ui| {
                        for d in &vst3s {
                            if want_inst && !d.is_instrument {
                                continue;
                            }
                            if !q.is_empty() && !d.name.to_ascii_lowercase().contains(&q) && !d.vendor.to_ascii_lowercase().contains(&q) {
                                continue;
                            }
                            if ui.button(format!("[VST3] {}", d.name)).clicked() {
                                attach_device(app, tid, want_inst, &d.id, &d.name);
                            }
                        }
                        for d in &claps {
                            if want_inst && !d.is_instrument {
                                continue;
                            }
                            if !q.is_empty() && !d.name.to_ascii_lowercase().contains(&q) && !d.vendor.to_ascii_lowercase().contains(&q) {
                                continue;
                            }
                            if ui.button(format!("[CLAP] {}", d.name)).clicked() {
                                attach_device(app, tid, want_inst, &d.id, &d.name);
                            }
                        }
                    });
                }
                _ => {
                    // Open-Source Plugin Portal quick browser with 1-Click Load OR 1-Click Install!
                    let items = app.studio_tools.portal.catalog.clone();
                    let installed = app.studio_tools.portal.installed.clone();
                    let busy = app.studio_tools.portal.busy_repo.clone();
                    for p in &items {
                        if want_inst && p.category == crate::plugin_portal::PortalCategory::Fx {
                            continue;
                        }
                        if !q.is_empty() && !p.name.to_ascii_lowercase().contains(&q) && !p.summary.to_ascii_lowercase().contains(&q) {
                            continue;
                        }
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("[{}] {}", p.category.label(), p.name)).strong());
                            ui.label(RichText::new(&p.summary).small().color(t.text_dim));
                            if let Some(rec) = installed.get(&p.repo) {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("Load Now").small().color(Color32::WHITE))
                                            .fill(Color32::from_rgb(44, 118, 84)),
                                    )
                                    .clicked()
                                {
                                    crate::plugin_portal::load_portal_plugin_to_rack(app, &p.repo, &p.name, p.category, rec);
                                    app.rack.show_add_device = false;
                                }
                            } else if busy.as_deref() == Some(p.repo.as_str()) {
                                ui.label(RichText::new("Installing...").small().color(t.accent));
                            } else if ui.small_button("1-Click Install").clicked() {
                                crate::plugin_portal::start_install_repo(app, &p.repo);
                                app.rack.status = format!("Installing {} from Plugin Portal...", p.name);
                            }
                        });
                    }
                }
            }
        });
    });
}

fn attach_device(app: &mut SoundApp, tid: TrackId, as_instrument: bool, plugin_id: &str, name: &str) {
    if as_instrument {
        match app.engine.execute("mix.instrument", &json!({"track": tid.0, "plugin": plugin_id})) {
            Ok(_) => {
                app.rack.status = format!("Loaded Instrument: {name}");
                app.show_plugin_window((tid, soundcraft_mix::INSTRUMENT_SLOT), false);
            }
            Err(e) => app.rack.status = format!("Could not load {name}: {e}"),
        }
    } else {
        let free = app.engine.session().track(tid).and_then(|tr| tr.mixer.inserts.iter().position(Option::is_none));
        add_plugin_to_first_free_slot(app, tid, plugin_id);
        app.rack.status = format!("Added {name} to Rack chain");
        if let Some(slot) = free {
            app.show_plugin_window((tid, slot), false);
        }
    }
    app.rack.show_add_device = false;
}
