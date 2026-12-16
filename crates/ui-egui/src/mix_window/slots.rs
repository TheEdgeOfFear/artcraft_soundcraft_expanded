use super::modifiers::OPEN_EXTRA_WINDOW;
use super::plugin_menu::{instrument_menu, plugin_info, plugin_menu};
use super::{Align2, Color32, Rect, Sense, SoundApp, Stroke, StrokeKind, Tokens, Track, TrackId, Ui, bold, groove, json, pos2, raised_key, shade, vec2};

/// Active drag-and-drop state for an insert or send slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SlotDrag {
    pub(super) is_send: bool,
    pub(super) from_track: TrackId,
    pub(super) from_slot: usize,
    pub(super) label: String,
}

impl Default for SlotDrag {
    fn default() -> Self {
        Self { is_send: false, from_track: TrackId(0), from_slot: 0, label: String::new() }
    }
}

fn slot_drag_id() -> egui::Id {
    egui::Id::unique("mix_slot_drag")
}

pub(super) fn begin_slot_drag(ctx: &egui::Context, drag: SlotDrag) {
    ctx.data_mut(|d| d.insert_temp(slot_drag_id(), drag));
}

pub(super) fn active_slot_drag(ctx: &egui::Context) -> Option<SlotDrag> {
    ctx.data(|d| d.get_temp::<SlotDrag>(slot_drag_id()))
}

pub(super) fn clear_slot_drag(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_temp::<SlotDrag>(slot_drag_id()));
}

/// Draw drag feedback and accept drops onto `(id, slot)` for inserts (`is_send = false`) or sends (`is_send = true`).
pub(super) fn handle_slot_drop(app: &mut SoundApp, ui: &mut Ui, is_send: bool, id: TrackId, slot: usize, r: Rect) {
    let Some(drag) = active_slot_drag(ui.ctx()) else { return };
    if drag.is_send != is_send {
        return;
    }
    let t = Tokens::current();
    let (copy, released, primary_down, esc, ptr) = ui.input(|i| {
        (
            i.modifiers.command || i.modifiers.ctrl,
            i.pointer.any_released(),
            i.pointer.primary_down(),
            i.key_pressed(egui::Key::Escape),
            i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()),
        )
    });
    if esc {
        clear_slot_drag(ui.ctx());
        return;
    }
    // Draw a floating ghost pill near the cursor (once, from the source slot).
    if drag.from_track == id && drag.from_slot == slot {
        if let Some(p) = ptr {
            let text = if copy { format!("+ Copy: {}", drag.label) } else { format!("Move: {}", drag.label) };
            let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("slot_drag_ghost"));
            let painter = ui.ctx().layer_painter(layer);
            let galley = painter.layout_no_wrap(text, bold(10.0), t.text);
            let box_r = Rect::from_min_size(p + vec2(12.0, -10.0), galley.size() + vec2(10.0, 6.0));
            let stroke_col = if copy { t.meter_green } else { t.accent };
            painter.rect_filled(box_r, 3.0, Color32::from_rgba_unmultiplied(24, 26, 30, 235));
            painter.rect_stroke(box_r, 3.0, Stroke::new(1.5, stroke_col), StrokeKind::Inside);
            painter.galley(box_r.min + vec2(5.0, 3.0), galley, t.text);
        }
        // Highlight source slot subtly while dragging.
        ui.painter().rect_stroke(r, 2.0, Stroke::new(1.0, t.text_dim), StrokeKind::Inside);
    }
    let hovered = ptr.is_some_and(|p| r.contains(p));
    let is_other = (drag.from_track, drag.from_slot) != (id, slot);
    if hovered && is_other {
        let col = if copy { t.meter_green } else { t.accent };
        ui.painter().rect_stroke(r.expand(0.5), 2.0, Stroke::new(2.0, col), StrokeKind::Inside);
        if released {
            if !is_send {
                app.capture_plugin_states();
            }
            let cmd = if is_send { "mix.send_move" } else { "mix.insert_move" };
            let _ = app.run(
                cmd,
                json!({
                    "track": drag.from_track.0,
                    "from": drag.from_slot,
                    "to_track": id.0,
                    "to": slot,
                    "copy": copy,
                }),
            );
            clear_slot_drag(ui.ctx());
            return;
        }
    }
    if !primary_down && !released {
        clear_slot_drag(ui.ctx());
    }
}

/// An instrument track's INSTRUMENT row: a click on a set instrument opens its plugin window as an
/// insert's click does (see `insert_slot`); right-click (or click, when none is set) picks another
/// instrument. Dropping an audio file on it loads the sampler.
pub(crate) fn instrument_slot(app: &mut SoundApp, ui: &mut Ui, track: &Track, r: Rect) {
    let t = Tokens::current();
    let (id, slot) = (track.id, soundcraft_mix::INSTRUMENT_SLOT);
    let ins = track.instrument.as_ref();
    let info = ins.and_then(|i| plugin_info(&i.plugin));
    let resp = ui.interact(r, ui.scope_id().with(("instrument", id.0)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, crate::localized_format!("Instrument for {}", track.name)));
    match info {
        Some(info) => used_slot(ui.painter(), r, t.slot_face, Mark::Dot, info.short_name, t.text, None),
        None => empty_slot(ui.painter(), r, resp.hovered(), Mark::Dot),
    }
    let used = ins.is_some();
    if used {
        crate::plugin_windows::slot_drawn(app, &resp);
    }
    if resp.clicked() && used {
        let keep = OPEN_EXTRA_WINDOW.held(ui.input(|i| i.modifiers));
        crate::plugin_windows::slot_click(app, (id, slot), keep, resp.id);
    }
    let menu_resp =
        if used { resp.clone().on_hover_text(crate::localization::text("Click: open instrument · right-click: change")) } else { resp.clone() };
    let popup = if used { egui::Popup::context_menu(&menu_resp) } else { egui::Popup::menu(&menu_resp) };
    let popup = popup.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    if popup.show(|ui| instrument_menu(app, ui, id)).is_some() {
        app.ui.plugin_window_focus.menu_slot = Some(((id, slot), resp.id));
    }
    crate::sampler_window::drop_target(app, ui.ctx(), r, id);
}

/// What a plugin slot shows at its left: a dot for inserts, the send's letter, or an arrow for
/// a send on a short track.
#[derive(Clone, Copy)]
pub(super) enum Mark {
    Dot,
    Letter(char),
    Arrow,
}

/// Slots narrower than this are a short track's squares: a mark, no name.
pub(super) const COMPACT_SLOT: f32 = 30.0;

const NAME_SIZE: f32 = 9.5;

fn draw_mark(p: &egui::Painter, r: Rect, mark: Mark, color: Color32) {
    let at = r.min + vec2(4.75, 4.75);
    match mark {
        Mark::Dot => {
            p.circle_filled(at, 2.0, color);
        }
        Mark::Letter(l) => {
            p.text(pos2(r.min.x + 2.5, r.center().y), Align2::LEFT_CENTER, l, bold(NAME_SIZE), color);
        }
        Mark::Arrow => {
            let at = at + vec2(0.0, 0.5);
            p.rect_filled(Rect::from_min_max(at + vec2(-2.5, -1.5), at + vec2(0.0, 1.5)), 0.0, color);
            p.add(egui::Shape::convex_polygon(vec![at + vec2(-0.5, -3.5), at + vec2(2.75, 0.0), at + vec2(-0.5, 3.5)], color, Stroke::NONE));
        }
    }
}

pub(super) fn empty_slot(p: &egui::Painter, r: Rect, hovered: bool, mark: Mark) {
    let t = Tokens::current();
    p.rect_filled(r, 2.0, if hovered { shade(t.slot_empty, 0.06) } else { t.slot_empty });
    let color = if matches!(mark, Mark::Letter(_)) { t.slot_mark.lerp_to_gamma(t.text, 0.55) } else { t.slot_mark };
    draw_mark(p, r, mark, color);
}

/// A used slot, a button a point bigger than the empty cell: the mark, a groove, the name
/// centred, and for sends a level box at the right. It doesn't brighten on hover, which would
/// cost its name contrast.
pub(super) fn used_slot(p: &egui::Painter, r: Rect, faces: [Color32; 2], mark: Mark, name: &str, color: Color32, level: Option<f32>) {
    let t = Tokens::current();
    let outer = r.expand(1.0);
    let top = raised_key(p, outer, faces, false);
    draw_mark(p, r, mark, if matches!(mark, Mark::Dot) { t.slot_mark.lerp_to_gamma(color, 0.35) } else { color });
    if r.width() < COMPACT_SLOT {
        return;
    }
    let groove_x = r.min.x + 10.5;
    groove(p, groove_x, r.y_range(), top);
    let mut text = r.with_min_x(groove_x + 1.5);
    if let Some(k) = level {
        let well = level_icon(r);
        p.rect_filled(well, 1.0, Color32::BLACK);
        let inner = well.shrink(1.0);
        p.rect_filled(inner, 0.0, Color32::from_rgb(36, 38, 8));
        p.rect_filled(inner.with_min_y(inner.max.y - inner.height() * k.clamp(0.0, 1.0)), 0.0, Color32::from_rgb(51, 49, 11));
        text.max.x = well.min.x - 1.0;
    }
    let g = p.layout_no_wrap(name.to_string(), bold(NAME_SIZE), color);
    let x = if g.size().x <= text.width() { text.center().x - g.size().x / 2.0 } else { text.min.x + 1.0 };
    p.with_clip_rect(text).galley(pos2(x, text.center().y - g.size().y / 2.0), g, color);
}

/// A used send's level icon: the small fader at the right of its slot.
pub(super) fn level_icon(r: Rect) -> Rect {
    let outer = r.expand(1.0);
    Rect::from_min_max(pos2(outer.max.x - 9.0, outer.min.y + 2.0), pos2(outer.max.x - 4.0, outer.max.y - 2.0))
}

/// Draw one insert slot. Clicking a filled slot shows its plugin in the reusable window, or closes
/// that window when it shows this slot; Shift-click keeps an extra window; Cmd/Ctrl-click toggles bypass.
pub(crate) fn insert_slot(app: &mut SoundApp, ui: &mut Ui, track: &Track, slot: usize, r: Rect) {
    let t = Tokens::current();
    let id = track.id;
    let ins = track.mixer.inserts.get(slot).cloned().flatten();
    let resp = ui.interact(r, ui.scope_id().with(("ins", id.0, slot)), Sense::click_and_drag());
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, crate::localized_format!("Insert {} for {}", (b'A' + slot as u8) as char, track.name))
    });
    let info = ins.as_ref().and_then(|i| plugin_info(&i.plugin));
    let name = ins.as_ref().map(|i| info.map_or(i.plugin.as_str(), |p| p.short_name)).unwrap_or_default();
    if resp.drag_started() && ins.is_some() {
        begin_slot_drag(
            ui.ctx(),
            SlotDrag { is_send: false, from_track: id, from_slot: slot, label: name.to_string() },
        );
    }
    match &ins {
        None => empty_slot(ui.painter(), r, resp.hovered(), Mark::Dot),
        Some(i) => {
            let faces = if i.bypass { t.slot_bypassed } else { t.slot_face };
            let color = if info.is_some() { t.text } else { t.text_dim };
            used_slot(ui.painter(), r, faces, Mark::Dot, name, color, None);
        }
    }
    handle_slot_drop(app, ui, false, id, slot, r);
    if ins.is_some() {
        crate::plugin_windows::slot_drawn(app, &resp);
    }
    if resp.clicked() && ins.is_some() {
        if ui.input(|i| i.modifiers.command) {
            let _ = app.run("mix.insert_bypass", json!({"track": id.0, "slot": slot}));
        } else {
            let keep = OPEN_EXTRA_WINDOW.held(ui.input(|i| i.modifiers));
            crate::plugin_windows::slot_click(app, (id, slot), keep, resp.id);
        }
    }
    let cmd = if ui.ctx().os().is_mac() { "⌘" } else { "Ctrl+" };
    let tip = format!(
        "{name}: click to open · drag to reorder/move · Shift+drag to move across tracks · {cmd}drag to duplicate · {cmd}click to bypass · right-click to change"
    );
    let menu_resp = if ins.is_none() { resp.clone() } else { resp.clone().on_hover_text(tip) };
    let popup = if ins.is_none() { egui::Popup::menu(&menu_resp) } else { egui::Popup::context_menu(&menu_resp) };
    let popup = popup.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    if popup.show(|ui| plugin_menu(app, ui, id, slot, ins.is_some())).is_some() {
        app.ui.plugin_window_focus.menu_slot = Some(((id, slot), resp.id));
    }
}
