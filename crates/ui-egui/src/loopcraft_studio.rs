//! Embedded LoopCraft Studio (`storytold/loopcraft`) for SoundCraft ASIO Edition v1.3.
//!
//! Runs LoopCraft's pattern-based workstation (Channel Rack, Piano Roll, Playlist, Mixer,
//! 13 built-in instruments + SF2 player, 33 FX, and 4 demo songs) inside SoundCraft's
//! single Windows ASIO audio stream via `soundcraft_dsp::plugins::loopcraft_bridge`, with
//! 1-click MIDI/Audio bridging onto SoundCraft tracks and shared Portal plugin scanning.

use crate::SoundApp;
use crate::theme::Tokens;
use egui::{Color32, RichText, Ui, vec2};
use loopcraft_audio::{Callback, Offline, PlayMode, Renderer};
use loopcraft_engine::Session;
use loopcraft_project::{PPQ, PluginKind};
use loopcraft_ui_egui::LoopcraftApp;
use serde_json::json;
use soundcraft_dsp::plugins::loopcraft_bridge::{self, ExternalStereoRenderer};
use soundcraft_midi::{Note, Sequence};
use soundcraft_model::{ChannelFormat, Clip, TrackId, TrackKind};
use soundcraft_time::{GridValue, NoteValue, Samples, TICKS_PER_QUARTER};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

struct BridgeRenderer {
    renderer: Arc<Mutex<Renderer>>,
    callback: Callback,
    interleaved: Vec<f32>,
    clock_start: web_time::Instant,
}

impl ExternalStereoRenderer for BridgeRenderer {
    fn set_sample_rate(&mut self, sr: f32) {
        if let Ok(mut r) = self.renderer.lock() {
            r.set_sample_rate(sr);
        }
    }

    fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32], frames: usize) {
        let n = frames.min(left.len()).min(right.len());
        let need = n.saturating_mul(2);
        if self.interleaved.len() < need {
            // Only grows if host buffer quantum increases past initial preallocation.
            self.interleaved.resize(need, 0.0);
        }
        let slice = &mut self.interleaved[..need];
        slice.fill(0.0);
        let t0 = self.clock_start;
        self.callback.fill(&self.renderer, slice, || t0.elapsed().as_secs_f64());
        for i in 0..n {
            left[i] = slice[i * 2];
            right[i] = slice[i * 2 + 1];
        }
    }
}

/// Persistent state for the unified LoopCraft Studio window and SoundCraft bridges.
pub struct LoopcraftStudioState {
    pub open: bool,
    pub separate_window: bool,
    pub sync_transport: bool,
    pub status: String,
    app: Option<LoopcraftApp>,
    last_sc_playing: bool,
    last_sc_bpm: f64,
}

impl Default for LoopcraftStudioState {
    fn default() -> Self {
        Self { open: false, separate_window: true, sync_transport: true, status: String::new(), app: None, last_sc_playing: false, last_sc_bpm: 0.0 }
    }
}

impl LoopcraftStudioState {
    fn ensure_initialized(&mut self) -> &mut LoopcraftApp {
        if self.app.is_none() {
            self.status = "LoopCraft Studio ready — route via `LoopCraft Studio` track for unified ASIO output.".into();
        }
        self.app.get_or_insert_with(|| {
            loopcraft_plugins::install();
            let mut session = Session::default();
            session.keep_recent = false;
            session.view.welcome = false;
            let _ = session.execute("file.new", &json!({}));

            // Add SoundCraft's Plugin Portal VST3 folder into LoopCraft's plugin paths if present.
            let portal_dir = crate::plugin_portal::portal_vst3_dir();
            if portal_dir.is_dir() {
                let dir_str = portal_dir.to_string_lossy().into_owned();
                let _ = session.execute("plugins.addFolder", &json!({"path": dir_str}));
            }

            let bridge = BridgeRenderer {
                renderer: Arc::clone(&session.renderer),
                callback: Callback::default(),
                interleaved: vec![0.0; 4096 * 2],
                clock_start: web_time::Instant::now(),
            };
            loopcraft_bridge::set_renderer(Some(Box::new(bridge)));

            let mut lc = LoopcraftApp::new(session);
            lc.set_embedded_mode(true);
            lc
        })
    }
}

/// Per-frame transport & BPM sync between SoundCraft and LoopCraft.
pub fn step(app: &mut SoundApp, ctx: &egui::Context) {
    let sc_playing = app.is_playing();
    let s = app.engine.session();
    let tick_now = s.tempo.samples_to_ticks(app.position(), s.sample_rate);
    let sc_bpm = s.tempo.tempo_at_tick(tick_now).clamp(20.0, 400.0);

    let sync = app.loopcraft.sync_transport;
    let prev_play = app.loopcraft.last_sc_playing;
    let prev_bpm = app.loopcraft.last_sc_bpm;
    app.loopcraft.last_sc_playing = sc_playing;
    app.loopcraft.last_sc_bpm = sc_bpm;

    if let Some(lc) = app.loopcraft.app.as_mut() {
        if sync {
            if (sc_bpm - prev_bpm).abs() > 0.05 {
                let _ = lc.session.execute("transport.tempo", &json!({"bpm": sc_bpm}));
            }
            if sc_playing != prev_play {
                if sc_playing && !lc.is_playing() {
                    let _ = lc.session.execute("transport.play", &json!({}));
                } else if !sc_playing && lc.is_playing() {
                    let _ = lc.session.execute("transport.stop", &json!({}));
                }
            }
        }
        if app.loopcraft.open && lc.is_playing() {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}

/// Renders LoopCraft Studio either in its own second-monitor OS viewport or as an embedded window.
pub fn show(app: &mut SoundApp, ctx: &egui::Context) {
    if !app.loopcraft.open {
        return;
    }

    // Ensure at least a bridge track check is easy and LoopCraft session exists.
    let separate = app.loopcraft.separate_window;
    if separate {
        let mut keep_open = true;
        let vp_id = egui::ViewportId::from_hash_of("SoundCraftLoopcraftViewport");
        let builder = egui::ViewportBuilder::default()
            .with_title("LoopCraft Studio — SoundCraft ASIO v1.3")
            .with_inner_size(vec2(1240.0, 760.0))
            .with_min_inner_size(vec2(820.0, 520.0));
        ctx.show_viewport_immediate(vp_id, builder, |ctx, _class| {
            if ctx.input(|i| i.viewport().close_requested()) {
                keep_open = false;
            }
            egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::from_rgb(24, 27, 34))).show(ctx, |ui| {
                draw_studio_contents(app, ui, &mut keep_open);
            });
        });
        if !keep_open {
            app.loopcraft.open = false;
        }
        return;
    }

    let mut open = app.loopcraft.open;
    let mut keep = true;
    egui::Window::new(RichText::new("LoopCraft Studio (Pattern & Beat Workstation)").strong())
        .id(egui::Id::unique("SoundCraftLoopcraftEmbedded"))
        .open(&mut open)
        .default_size(vec2(1180.0, 720.0))
        .min_size(vec2(780.0, 480.0))
        .resizable(true)
        .show(ctx, |ui| {
            draw_studio_contents(app, ui, &mut keep);
        });
    app.loopcraft.open = open && keep;
}

fn draw_studio_contents(app: &mut SoundApp, ui: &mut Ui, keep_open: &mut bool) {
    let t = Tokens::current();
    app.loopcraft.ensure_initialized();

    let mut action_route_asio = false;
    let mut action_demo: Option<&'static str> = None;
    let mut action_send_pattern_midi = false;
    let mut action_send_song_midi = false;
    let mut action_print_audio = false;
    let mut action_print_stems = false;
    let mut action_load_ir = false;
    let mut action_toggle_dock = false;

    egui::Frame::new()
        .fill(Color32::from_rgb(20, 23, 29))
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("SoundCraft <-> LoopCraft Bridge").strong().color(t.accent));
                ui.separator();

                let routed = has_bridge_track(app);
                let route_lbl = if routed { "ASIO Bridge Active" } else { "Route to SoundCraft ASIO" };
                let route_fill = if routed { Color32::from_rgb(42, 112, 78) } else { Color32::from_rgb(66, 94, 148) };
                if ui
                    .add(egui::Button::new(RichText::new(route_lbl).small().color(Color32::WHITE)).fill(route_fill))
                    .on_hover_text("Creates/selects an Instrument track hosting `LoopCraft Studio Bridge` so LoopCraft plays through SoundCraft's ASIO output & mixer")
                    .clicked()
                {
                    action_route_asio = true;
                }

                ui.checkbox(&mut app.loopcraft.sync_transport, "Sync Transport & BPM");
                ui.separator();

                egui::ComboBox::from_id_salt("lc_demo_songs")
                    .selected_text("Demo Songs...")
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        for d in loopcraft_engine::songs::DEMOS {
                            if ui.button(format!("{} — {}", d.title, d.about)).clicked() {
                                action_demo = Some(d.id);
                            }
                        }
                    });

                ui.separator();
                if ui
                    .small_button("Send Pattern MIDI -> SoundCraft")
                    .on_hover_text("Exports the active LoopCraft pattern's notes onto native SoundCraft MIDI tracks (to trigger BA-55, DrumRack, VST3/CLAP)")
                    .clicked()
                {
                    action_send_pattern_midi = true;
                }
                if ui
                    .small_button("Send Song MIDI -> SoundCraft")
                    .on_hover_text("Exports all LoopCraft Playlist pattern clips onto SoundCraft MIDI tracks")
                    .clicked()
                {
                    action_send_song_midi = true;
                }
                if ui
                    .small_button("Print Audio -> SoundCraft Timeline")
                    .on_hover_text("Renders LoopCraft's current Pattern/Song offline and drops the stereo mix directly onto a SoundCraft Audio track")
                    .clicked()
                {
                    action_print_audio = true;
                }
                if ui
                    .small_button("Print Stems -> SoundCraft")
                    .on_hover_text("Renders each active LoopCraft mixer insert separately onto individual SoundCraft Stereo Audio tracks")
                    .clicked()
                {
                    action_print_stems = true;
                }
                if ui
                    .small_button("Load Convolver IR (.wav)...")
                    .on_hover_text("Loads a custom .wav/.flac impulse response onto the selected LoopCraft mixer insert's Convolution Reverb")
                    .clicked()
                {
                    action_load_ir = true;
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let dock_lbl = if app.loopcraft.separate_window { "Dock Inside SoundCraft" } else { "Pop Out Window" };
                    if ui.small_button(dock_lbl).clicked() {
                        action_toggle_dock = true;
                    }
                    if !app.loopcraft.status.is_empty() {
                        ui.label(RichText::new(&app.loopcraft.status).small().color(t.accent));
                    }
                });
            });
        });

    ui.separator();

    // Execute bridge actions before drawing LoopCraft's workspace.
    if action_route_asio {
        ensure_bridge_track(app);
    }
    if let Some(demo_id) = action_demo
        && let Some(lc) = app.loopcraft.app.as_mut()
    {
        match lc.session.execute("file.openDemo", &json!({"name": demo_id})) {
            Ok(_) => {
                ensure_bridge_track(app);
                app.loopcraft.status = format!("Loaded LoopCraft demo `{demo_id}`");
            }
            Err(e) => app.loopcraft.status = format!("Demo load failed: {e}"),
        }
    }
    if action_send_pattern_midi {
        export_pattern_midi_to_soundcraft(app);
    }
    if action_send_song_midi {
        export_song_midi_to_soundcraft(app);
    }
    if action_print_audio {
        print_audio_to_soundcraft(app);
    }
    if action_print_stems {
        print_stems_to_soundcraft(app);
    }
    if action_load_ir {
        load_convolver_ir_into_loopcraft(app);
    }
    if action_toggle_dock {
        app.loopcraft.separate_window = !app.loopcraft.separate_window;
    }

    let avail = ui.available_rect_before_wrap();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(avail));
    if let Some(lc) = app.loopcraft.app.as_mut() {
        let alive = lc.render_embedded(&mut child);
        if !alive {
            *keep_open = false;
        }
    }
}

fn has_bridge_track(app: &SoundApp) -> bool {
    app.engine.session().tracks.iter().any(|tr| tr.instrument.as_ref().is_some_and(|ins| ins.plugin == "loopcraft_studio"))
}

fn ensure_bridge_track(app: &mut SoundApp) {
    if let Some((tid, tname)) = app
        .engine
        .session()
        .tracks
        .iter()
        .find(|tr| tr.instrument.as_ref().is_some_and(|ins| ins.plugin == "loopcraft_studio"))
        .map(|tr| (tr.id, tr.name.clone()))
    {
        let _ = app.engine.execute("mix.input_monitor", &json!({"tracks": [tid.0], "value": true}));
        app.loopcraft.status = format!("LoopCraft ASIO bridge active on track `{tname}`");
        return;
    }
    match app
        .engine
        .execute("rack.create_instrument", &json!({"name": "LoopCraft Studio", "instrument": "loopcraft_studio", "fx": [], "monitor": true}))
    {
        Ok(v) => {
            let tid = v["track"].as_u64().unwrap_or(0);
            app.loopcraft.status = format!("Created `LoopCraft Studio` ASIO bridge track ({tid})");
        }
        Err(e) => app.loopcraft.status = format!("Could not create bridge track: {e}"),
    }
}

fn lc_tick_to_sc(tick: u32) -> i64 {
    ((i64::from(tick) * TICKS_PER_QUARTER) / i64::from(PPQ)).max(0)
}

fn find_or_create_midi_track(app: &mut SoundApp, name: &str) -> TrackId {
    if let Some(tr) = app.engine.session().tracks.iter().find(|t| t.kind.is_midi() && t.name == name) {
        return tr.id;
    }
    let s = app.engine.session_mut();
    s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some(name))
}

fn export_pattern_midi_to_soundcraft(app: &mut SoundApp) {
    let Some(lc) = app.loopcraft.app.as_ref() else { return };
    let proj = lc.session.project.clone();
    let pat_idx = lc.session.pattern;
    let Some(pat) = proj.patterns.get(pat_idx).cloned() else {
        app.loopcraft.status = "No active LoopCraft pattern to export.".into();
        return;
    };

    let mut ch_names: BTreeMap<u32, String> = BTreeMap::new();
    for ch in &proj.channels {
        ch_names.insert(ch.id, ch.name.clone());
    }

    let s_rate = app.engine.session().sample_rate;
    let tempo = app.engine.session().tempo.clone();
    let f_rate = app.engine.session().frame_rate;
    let start: Samples = app.engine.session().edit.selection.start.max(0);
    let len_bars = pat.bars.max(pat.end().div_ceil(PPQ * 4).max(1));
    let bar_grid = GridValue::Note { value: NoteValue::Bar, dotted: false, triplet: false };
    let mut end = start;
    for _ in 0..len_bars {
        end = bar_grid.next_line(end, s_rate, &tempo, f_rate);
    }
    let clip_len = (end - start).max(1);

    let mut tracks_written = 0usize;
    let mut total_notes = 0usize;
    for (ch_id, notes) in &pat.notes {
        if notes.is_empty() {
            continue;
        }
        let cname = ch_names.get(ch_id).cloned().unwrap_or_else(|| format!("LC Ch {ch_id}"));
        let tname = format!("LC - {cname}");
        let tid = find_or_create_midi_track(app, &tname);
        let mut seq = Sequence::default();
        for n in notes {
            if n.muted || n.slide {
                continue;
            }
            seq.notes.push(Note {
                pitch: n.key.min(127),
                velocity: (n.vel.clamp(0.05, 1.0) * 127.0).round() as u8,
                release_velocity: 64,
                channel: 0,
                start: lc_tick_to_sc(n.start),
                length: lc_tick_to_sc(n.len.max(6)).max(15),
            });
        }
        if seq.notes.is_empty() {
            continue;
        }
        total_notes += seq.notes.len();
        seq.sort();
        let s = app.engine.session_mut();
        let cid = s.new_clip_id();
        soundcraft_engine::edit::place_clip(s, tid, Clip::midi(cid, format!("{} ({cname})", pat.name), start, clip_len, seq));
        tracks_written += 1;
    }
    app.engine.revision = app.engine.revision.wrapping_add(1);
    app.loopcraft.status = format!("Sent LoopCraft pattern `{}`: {total_notes} note(s) across {tracks_written} SoundCraft track(s).", pat.name);
}

fn export_song_midi_to_soundcraft(app: &mut SoundApp) {
    let Some(lc) = app.loopcraft.app.as_ref() else { return };
    let proj = lc.session.project.clone();
    let mut ch_names: BTreeMap<u32, String> = BTreeMap::new();
    for ch in &proj.channels {
        ch_names.insert(ch.id, ch.name.clone());
    }

    let mut per_channel: BTreeMap<u32, Sequence> = BTreeMap::new();
    for clip in &proj.clips {
        if clip.muted {
            continue;
        }
        if let loopcraft_project::ClipSource::Pattern { index } = clip.source
            && let Some(pat) = proj.patterns.get(index)
        {
            let clip_end = clip.start.saturating_add(clip.len);
            for (ch_id, notes) in &pat.notes {
                let seq = per_channel.entry(*ch_id).or_default();
                for n in notes {
                    if n.muted || n.slide || n.start < clip.offset {
                        continue;
                    }
                    let song_tick = clip.start.saturating_add(n.start - clip.offset);
                    if song_tick >= clip_end {
                        continue;
                    }
                    seq.notes.push(Note {
                        pitch: n.key.min(127),
                        velocity: (n.vel.clamp(0.05, 1.0) * 127.0).round() as u8,
                        release_velocity: 64,
                        channel: 0,
                        start: lc_tick_to_sc(song_tick),
                        length: lc_tick_to_sc(n.len.max(6)).max(15),
                    });
                }
            }
        }
    }

    if per_channel.is_empty() {
        app.loopcraft.status = "LoopCraft Playlist has no pattern clips to export.".into();
        return;
    }

    let s_rate = app.engine.session().sample_rate;
    let tempo = app.engine.session().tempo.clone();
    let start: Samples = app.engine.session().edit.selection.start.max(0);
    let base_tick = tempo.samples_to_ticks(start, s_rate);

    let mut tracks_written = 0usize;
    let mut total_notes = 0usize;
    for (ch_id, mut seq) in per_channel {
        if seq.notes.is_empty() {
            continue;
        }
        seq.sort();
        let max_sc_tick = seq.notes.iter().map(|n| n.start + n.length).max().unwrap_or(TICKS_PER_QUARTER * 4);
        let end = tempo.tick_to_samples(base_tick.saturating_add(max_sc_tick), s_rate);
        let cname = ch_names.get(&ch_id).cloned().unwrap_or_else(|| format!("LC Ch {ch_id}"));
        let tid = find_or_create_midi_track(app, &format!("LC Song - {cname}"));
        total_notes += seq.notes.len();
        let s = app.engine.session_mut();
        let cid = s.new_clip_id();
        soundcraft_engine::edit::place_clip(s, tid, Clip::midi(cid, cname, start, (end - start).max(1), seq));
        tracks_written += 1;
    }
    app.engine.revision = app.engine.revision.wrapping_add(1);
    app.loopcraft.status = format!("Sent LoopCraft Song MIDI: {total_notes} note(s) across {tracks_written} SoundCraft track(s).");
}

fn print_audio_to_soundcraft(app: &mut SoundApp) {
    let Some(lc) = app.loopcraft.app.as_ref() else { return };
    let proj = lc.session.project.clone();
    let bank = lc.session.bank();
    let mode = if lc.session.song_mode { PlayMode::Song } else { PlayMode::Pattern(lc.session.pattern) };
    let sr = app.engine.session().sample_rate.hz();

    let (buf, _) = Offline::whole(proj.clone(), bank, sr, mode, 4.0).run();
    let frames = buf.frames();
    if frames == 0 {
        app.loopcraft.status = "LoopCraft render produced no audio (add notes or load a demo song first).".into();
        return;
    }

    let title = if proj.title.trim().is_empty() { "LoopCraft Mix".to_string() } else { format!("LC - {}", proj.title) };
    let start = app.engine.session().edit.selection.start.max(0);
    let s = app.engine.session_mut();
    let tid = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(&title));
    let src_id = soundcraft_engine::io::add_source(
        s,
        &title,
        craft_audio::AudioBuffer { sample_rate: buf.sample_rate, channels: buf.channels },
        None,
        soundcraft_model::FileFormat::Wav,
    );
    let cid = s.new_clip_id();
    soundcraft_engine::edit::place_clip(s, tid, Clip::audio(cid, &title, src_id, 0, start, i64::try_from(frames).unwrap_or(0)));
    app.engine.revision = app.engine.revision.wrapping_add(1);
    app.loopcraft.status = format!("Printed {frames} frames from LoopCraft onto SoundCraft track `{title}`.");
}

fn print_stems_to_soundcraft(app: &mut SoundApp) {
    let Some(lc) = app.loopcraft.app.as_ref() else { return };
    let proj = lc.session.project.clone();
    let bank = lc.session.bank();
    let mode = if lc.session.song_mode { PlayMode::Song } else { PlayMode::Pattern(lc.session.pattern) };
    let sr = app.engine.session().sample_rate.hz();
    let start = app.engine.session().edit.selection.start.max(0);

    let mut stems_added = 0usize;
    for (insert_idx, insert) in proj.mixer.iter().enumerate().skip(1) {
        let has_route =
            proj.channels.iter().any(|c| c.insert == insert_idx) || proj.mixer.iter().any(|m| m.sends.iter().any(|sd| sd.to == insert_idx));
        if !has_route && insert.effects.is_empty() {
            continue;
        }
        let (buf, _) = Offline::span_output(proj.clone(), bank.clone(), sr, mode, None, 4.0, insert_idx).run();
        let frames = buf.frames();
        if frames == 0 {
            continue;
        }
        let peak = buf.channels.iter().flat_map(|c| c.iter()).fold(0.0f32, |m, s| m.max(s.abs()));
        if peak <= 1e-4 {
            continue;
        }

        let base_name = if insert.name.trim().is_empty() { format!("Insert {insert_idx}") } else { insert.name.clone() };
        let track_name = format!("LC Stem - {base_name}");
        let s = app.engine.session_mut();
        let tid = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(&track_name));
        let src_id = soundcraft_engine::io::add_source(
            s,
            &track_name,
            craft_audio::AudioBuffer { sample_rate: buf.sample_rate, channels: buf.channels },
            None,
            soundcraft_model::FileFormat::Wav,
        );
        let cid = s.new_clip_id();
        soundcraft_engine::edit::place_clip(s, tid, Clip::audio(cid, &track_name, src_id, 0, start, i64::try_from(frames).unwrap_or(0)));
        stems_added += 1;
    }

    if stems_added == 0 {
        app.loopcraft.status = "No audible LoopCraft mixer stems found (add notes or load a demo song first).".into();
        return;
    }
    app.engine.revision = app.engine.revision.wrapping_add(1);
    app.loopcraft.status = format!("Printed {stems_added} LoopCraft mixer stem(s) onto SoundCraft Audio tracks.");
}

fn load_convolver_ir_into_loopcraft(app: &mut SoundApp) {
    let Some(path) = app.services.pick_open.as_ref().and_then(|f| f("Load LoopCraft Convolution Reverb IR", &["wav", "flac", "aif", "aiff"])) else {
        return;
    };
    let path_str = path.to_string_lossy().into_owned();
    let Some(lc) = app.loopcraft.app.as_mut() else { return };

    let insert_idx = lc.session.insert.min(lc.session.project.mixer.len().saturating_sub(1));
    let existing_slot =
        lc.session.project.mixer.get(insert_idx).and_then(|ins| ins.effects.iter().position(|fx| fx.plugin.kind == PluginKind::Convolution));

    let slot_idx = if let Some(slot) = existing_slot {
        slot
    } else {
        match lc.session.execute("mixer.addEffect", &json!({"insert": insert_idx, "kind": "convolution"})) {
            Ok(v) => v["slot"].as_u64().unwrap_or(0) as usize,
            Err(e) => {
                app.loopcraft.status = format!("Could not add Convolution Reverb on Insert {insert_idx}: {e}");
                return;
            }
        }
    };

    match lc.session.execute("mixer.effect", &json!({"insert": insert_idx, "slot": slot_idx, "sample": path_str})) {
        Ok(res) => {
            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("IR");
            let warn = res.get("warnings").and_then(|w| w.as_array()).and_then(|a| a.first()).and_then(|v| v.as_str());
            if let Some(w) = warn {
                app.loopcraft.status = format!("IR `{file_name}` -> Insert {insert_idx} Slot {slot_idx} (note: {w})");
            } else {
                app.loopcraft.status = format!("Loaded Convolution IR `{file_name}` onto LoopCraft Insert {insert_idx} Slot {slot_idx}.");
            }
        }
        Err(e) => app.loopcraft.status = format!("Could not load Convolution IR: {e}"),
    }
}
