//! Studio Tools: Batch Stem & Multi-Mix Bounce Queue, Track Manager, FX Chains, Local Sample
//! Browser, Lyrics & Local Speech-to-Text Search, Signal Probe / Reference A/B / Binaural HRTF,
//! and Local Offline Stem Separator.

use crate::SoundApp;
use crate::theme::Tokens;
use egui::{Color32, RichText, Ui};
use serde_json::json;
use soundcraft_engine::cmd::transcript::{self, TranscriptSegment};
use soundcraft_model::{BusId, TrackId, TrackKind};
use soundcraft_time::{Range, TimeFormat};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UtilityTab {
    #[default]
    GuitarMetalRig,
    PluginPortal,
    TrackManager,
    SampleBrowser,
    LyricsAndSpeech,
    SignalProbe,
    StemSeparator,
}

#[derive(Debug, Clone)]
pub struct BatchJob {
    pub enabled: bool,
    pub name: String,
    pub kind: String,
    pub bus: Option<BusId>,
    pub tracks: Vec<TrackId>,
    pub normalize: bool,
}

#[derive(Debug, Clone)]
pub struct BatchResult {
    pub name: String,
    pub path: String,
    pub peak_db: f32,
    pub true_peak_db: f32,
    pub lufs: f32,
}

struct ActiveBatchRun {
    dir: PathBuf,
    format: String,
    bit_depth: u8,
    dither: bool,
    range: Range,
    remaining: Vec<BatchJob>,
    current: Option<(String, String, soundcraft_engine::io::Bounce)>,
    total: usize,
    done_count: usize,
}

struct ReferenceAnalysis {
    name: String,
    peak_db: f32,
    true_peak_db: f32,
    lufs: f32,
    duration_sec: f64,
}

enum StemJobOutcome {
    Builtin { base_name: String, clip_start: i64, sr: u32, stems: soundcraft_dsp::stems::SeparatedStems },
    Demucs { base_name: String, clip_start: i64, files: Vec<(String, Vec<u8>)> },
    Err(String),
}

/// Persistent UI state for all Studio Tools panels and background tasks.
pub struct StudioToolsState {
    pub show_utilities: bool,
    pub show_batch_bounce: bool,
    pub active_tab: UtilityTab,

    // Track Manager
    track_filter: String,

    // Sample Browser
    sample_dir: String,
    sample_query: String,
    sample_files: Vec<PathBuf>,

    // Lyrics & Speech-to-Text
    transcript: Vec<TranscriptSegment>,
    transcript_query: String,
    whisper_bin: String,
    whisper_model: String,
    whisper_rx: Option<Receiver<Result<Vec<TranscriptSegment>, String>>>,
    whisper_status: String,

    // Signal Probe / Reference A/B / Binaural HRTF
    reference: Option<ReferenceAnalysis>,
    reference_err: String,
    hrtf_name: Option<String>,

    // Local Stem Separator
    stem_use_demucs: bool,
    demucs_bin: String,
    demucs_model: String,
    stem_rx: Option<Receiver<StemJobOutcome>>,
    stem_status: String,

    // Batch Stem Bounce Queue
    batch_jobs: Vec<BatchJob>,
    batch_dir: String,
    batch_format: String,
    batch_bits: u8,
    batch_dither: bool,
    batch_use_selection: bool,
    batch_run: Option<ActiveBatchRun>,
    batch_results: Vec<BatchResult>,
    batch_status: String,

    // Guitar & Metal Rig controls
    nam_status: String,
    cab_status: String,
    trigger_thresh_db: f32,
    trigger_retrigger_ms: f32,
    trigger_pitch: u8,
    trigger_hpf_hz: f32,
    trigger_lpf_hz: f32,
    comp_xfade_ms: f32,

    // Built-in Open-Source Plugin Portal (SWTDR34MZ / P0RT4L)
    pub portal: crate::plugin_portal::PluginPortalState,
}

impl Default for StudioToolsState {
    fn default() -> Self {
        Self {
            show_utilities: false,
            show_batch_bounce: false,
            active_tab: UtilityTab::GuitarMetalRig,
            track_filter: String::new(),
            sample_dir: String::new(),
            sample_query: String::new(),
            sample_files: Vec::new(),
            transcript: Vec::new(),
            transcript_query: String::new(),
            whisper_bin: "whisper-cli".to_string(),
            whisper_model: String::new(),
            whisper_rx: None,
            whisper_status: String::new(),
            reference: None,
            reference_err: String::new(),
            hrtf_name: None,
            stem_use_demucs: false,
            demucs_bin: "demucs".to_string(),
            demucs_model: "htdemucs".to_string(),
            stem_rx: None,
            stem_status: String::new(),
            batch_jobs: vec![BatchJob {
                enabled: true,
                name: "Full Mix".to_string(),
                kind: "main".to_string(),
                bus: None,
                tracks: Vec::new(),
                normalize: false,
            }],
            batch_dir: String::new(),
            batch_format: "wav".to_string(),
            batch_bits: 24,
            batch_dither: true,
            batch_use_selection: false,
            batch_run: None,
            batch_results: Vec::new(),
            batch_status: String::new(),
            nam_status: String::new(),
            cab_status: String::new(),
            trigger_thresh_db: -22.0,
            trigger_retrigger_ms: 35.0,
            trigger_pitch: 36,
            trigger_hpf_hz: 40.0,
            trigger_lpf_hz: 12000.0,
            comp_xfade_ms: 5.0,
            portal: crate::plugin_portal::PluginPortalState::default(),
        }
    }
}

/// Polls active background jobs (batch bounce slices, local stem separation, local Whisper) once per frame.
pub(crate) fn step(app: &mut SoundApp, ctx: &egui::Context) {
    step_batch_bounce(app, ctx);
    step_stems(app, ctx);
    step_whisper(app, ctx);
    crate::plugin_portal::step(app, ctx);
}

fn step_batch_bounce(app: &mut SoundApp, ctx: &egui::Context) {
    let Some(mut run) = app.studio_tools.batch_run.take() else { return };
    let mut keep = true;
    if run.current.is_none() {
        if let Some(next_job) = run.remaining.pop() {
            let base = soundcraft_engine::io::sanitize_name(&app.engine.session().name);
            let ext = run.format.as_str();
            let file_name = format!("{base} - {}.{ext}", soundcraft_engine::io::sanitize_name(&next_job.name));
            let path = run.dir.join(file_name);
            let fmt = craft_audio::encode_format_for(ext).unwrap_or(craft_audio::EncodeFormat::Wav);
            let bits = match run.bit_depth {
                16 => craft_audio::BitDepth::Int16,
                32 => craft_audio::BitDepth::Float32,
                _ => craft_audio::BitDepth::Int24,
            };
            let opts = craft_audio::EncodeOptions::new(fmt).with_bit_depth(bits).with_dither(run.dither);
            let snap = soundcraft_engine::cmd::session_for_batch_job(app.engine.session(), &next_job.kind, &next_job.tracks);
            let bus = if next_job.kind == "bus" { next_job.bus } else { None };
            match soundcraft_engine::io::Bounce::new(snap, &path, run.range, &opts, bus, next_job.normalize, false) {
                Ok(b) => {
                    run.current = Some((next_job.name, path.to_string_lossy().into_owned(), b));
                }
                Err(e) => {
                    app.studio_tools.batch_status = format!("Failed `{}`: {e}", next_job.name);
                    keep = false;
                }
            }
        } else {
            app.studio_tools.batch_status = format!("Completed {} bounce(s).", run.done_count);
            keep = false;
        }
    }
    if keep && let Some((name, path, mut b)) = run.current.take() {
        let mut blocks = 0usize;
        match b.step(|| {
            blocks += 1;
            blocks <= 32
        }) {
            Ok(Some(done)) => {
                run.done_count += 1;
                app.studio_tools.batch_results.push(BatchResult {
                    name,
                    path,
                    peak_db: done.peak_db,
                    true_peak_db: done.true_peak_db,
                    lufs: done.lufs,
                });
            }
            Ok(None) => {
                run.current = Some((name, path, b));
            }
            Err(e) => {
                app.studio_tools.batch_status = format!("Error bouncing `{name}`: {e}");
                keep = false;
            }
        }
    }
    if keep {
        app.studio_tools.batch_run = Some(run);
        ctx.request_repaint();
    }
}

fn step_stems(app: &mut SoundApp, ctx: &egui::Context) {
    let Some(rx) = &app.studio_tools.stem_rx else { return };
    match rx.try_recv() {
        Ok(outcome) => {
            app.studio_tools.stem_rx = None;
            match outcome {
                StemJobOutcome::Builtin { base_name, clip_start, sr, stems } => {
                    let fmt = if stems.vocals.len() >= 2 { soundcraft_model::ChannelFormat::Stereo } else { soundcraft_model::ChannelFormat::Mono };
                    for (label, channels) in [("Vocals", stems.vocals), ("Drums", stems.drums), ("Bass", stems.bass), ("Other", stems.other)] {
                        let frames = channels.first().map_or(0, Vec::len);
                        let title = format!("{base_name} - {label}");
                        let s = app.engine.session_mut();
                        let tid = s.add_track(TrackKind::Audio, fmt, Some(&title));
                        let src_id = soundcraft_engine::io::add_source(
                            s,
                            &title,
                            craft_audio::AudioBuffer { sample_rate: sr, channels },
                            None,
                            soundcraft_model::FileFormat::Wav,
                        );
                        let cid = s.new_clip_id();
                        soundcraft_engine::edit::place_clip(
                            s,
                            tid,
                            soundcraft_model::Clip::audio(cid, &title, src_id, 0, clip_start, i64::try_from(frames).unwrap_or(0)),
                        );
                    }
                    app.engine.revision = app.engine.revision.wrapping_add(1);
                    app.studio_tools.stem_status = format!("Separated `{base_name}` into 4 stems (Vocals, Drums, Bass, Other).");
                }
                StemJobOutcome::Demucs { base_name, clip_start, files } => {
                    let mut count = 0usize;
                    for (label, bytes) in files {
                        let title = format!("{base_name} - {label}");
                        if soundcraft_engine::io::import_audio_bytes(&mut app.engine, &title, &bytes, None, None, clip_start).is_ok() {
                            count += 1;
                        }
                    }
                    app.engine.revision = app.engine.revision.wrapping_add(1);
                    app.studio_tools.stem_status = format!("Imported {count} local Demucs stems for `{base_name}`.");
                }
                StemJobOutcome::Err(e) => {
                    app.studio_tools.stem_status = e;
                }
            }
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            app.studio_tools.stem_rx = None;
            app.studio_tools.stem_status = "Stem separation worker stopped unexpectedly.".to_string();
        }
    }
}

fn step_whisper(app: &mut SoundApp, ctx: &egui::Context) {
    let Some(rx) = &app.studio_tools.whisper_rx else { return };
    match rx.try_recv() {
        Ok(res) => {
            app.studio_tools.whisper_rx = None;
            match res {
                Ok(segs) => {
                    let n = segs.len();
                    app.studio_tools.transcript.extend(segs);
                    app.studio_tools.transcript.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
                    app.studio_tools.whisper_status = format!("Transcribed {n} segment(s) locally.");
                }
                Err(e) => app.studio_tools.whisper_status = e,
            }
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            app.studio_tools.whisper_rx = None;
            app.studio_tools.whisper_status = "Local Whisper worker exited.".to_string();
        }
    }
}

/// Renders both the Studio Utilities Hub window and the Batch Stem Bounce Queue window.
pub(crate) fn show(app: &mut SoundApp, ctx: &egui::Context) {
    show_utilities_window(app, ctx);
    show_batch_bounce_window(app, ctx);
}

fn show_utilities_window(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.studio_tools.show_utilities;
    if !open {
        return;
    }
    egui::Window::new(crate::localization::text("Studio Utilities"))
        .id(egui::Id::unique("studio_utilities_hub"))
        .open(&mut open)
        .default_size([720.0, 480.0])
        .min_size([460.0, 320.0])
        .resizable(true)
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (tab, label) in [
                    (UtilityTab::GuitarMetalRig, "Guitar & Metal Rig"),
                    (UtilityTab::PluginPortal, "Plugin Portal (SWTDR34MZ)"),
                    (UtilityTab::TrackManager, "Track Manager & FX Chains"),
                    (UtilityTab::SampleBrowser, "Sample Browser"),
                    (UtilityTab::LyricsAndSpeech, "Lyrics & Speech Search"),
                    (UtilityTab::SignalProbe, "Signal Probe / Ref A-B / Binaural"),
                    (UtilityTab::StemSeparator, "Local Stem Separator"),
                ] {
                    if ui.selectable_label(app.studio_tools.active_tab == tab, label).clicked() {
                        app.studio_tools.active_tab = tab;
                    }
                }
            });
            ui.separator();
            match app.studio_tools.active_tab {
                UtilityTab::GuitarMetalRig => guitar_metal_rig_ui(app, ui),
                UtilityTab::PluginPortal => crate::plugin_portal::show_tab(app, ui),
                UtilityTab::TrackManager => track_manager_ui(app, ui),
                UtilityTab::SampleBrowser => sample_browser_ui(app, ui),
                UtilityTab::LyricsAndSpeech => lyrics_and_speech_ui(app, ui),
                UtilityTab::SignalProbe => signal_probe_ui(app, ui),
                UtilityTab::StemSeparator => stem_separator_ui(app, ui),
            }
        });
    app.studio_tools.show_utilities = open;
}

fn track_manager_ui(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    ui.horizontal(|ui| {
        ui.label("Filter:");
        ui.add(egui::TextEdit::singleline(&mut app.studio_tools.track_filter).hint_text("Track name…").desired_width(180.0));
        if ui.button("Clear Solos").clicked() {
            let _ = app.run("mix.clear_solos", json!({}));
        }
        if ui.button("Clear Mutes").clicked() {
            let _ = app.run("mix.clear_mutes", json!({}));
        }
        if ui.button("Unpin All").clicked() {
            let _ = app.run("track.unpin_all", json!({}));
        }
    });
    ui.horizontal(|ui| {
        if let Some(pick_save) = &app.services.pick_save
            && ui.button("Save Selected Track FX Chain…").clicked()
            && let Some(path) = pick_save("Save FX Chain", Path::new("chain.fxchain.json"))
        {
            match app.run("mix.fx_chain_save", json!({"path": path.to_string_lossy()})) {
                Ok(_) => app.ui.status = format!("Saved FX chain to {}", path.display()),
                Err(e) => app.ui.status = e,
            }
        }
        if let Some(pick_open) = &app.services.pick_open
            && ui.button("Load FX Chain to Selected…").clicked()
            && let Some(path) = pick_open("Load FX Chain", &["json"])
        {
            match app.run("mix.fx_chain_load", json!({"path": path.to_string_lossy()})) {
                Ok(_) => app.ui.status = format!("Loaded FX chain from {}", path.display()),
                Err(e) => app.ui.status = e,
            }
        }
    });
    ui.separator();

    let query = app.studio_tools.track_filter.trim().to_ascii_lowercase();
    let rows: Vec<(TrackId, String, TrackKind, bool, bool, bool, bool, bool, bool, bool, usize)> = {
        let s = app.engine.session();
        s.tracks
            .iter()
            .filter(|tr| query.is_empty() || tr.name.to_ascii_lowercase().contains(&query))
            .map(|tr| {
                let pinned = s.edit.flag(&format!("track.pinned.{}", tr.id.0));
                let mpe = s.edit.flag(&format!("track.mpe.{}", tr.id.0));
                let inserts = tr.mixer.inserts.iter().flatten().count();
                (
                    tr.id,
                    tr.name.clone(),
                    tr.kind,
                    pinned,
                    tr.hidden,
                    tr.mixer.mute,
                    tr.mixer.solo,
                    tr.mixer.record_arm,
                    mpe,
                    s.edit.selected_tracks.contains(&tr.id),
                    inserts,
                )
            })
            .collect()
    };

    ui.label(RichText::new(format!("{} track(s) shown", rows.len())).small().color(t.text_dim));
    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("track_manager_grid").striped(true).num_columns(9).show(ui, |ui| {
            for h in ["Track", "Type", "Pin", "Show", "M", "S", "R", "MPE", "Inserts"] {
                ui.strong(h);
            }
            ui.end_row();
            for (id, name, kind, pinned, hidden, mute, solo, rec, mpe, selected, inserts) in rows {
                if ui.selectable_label(selected, &name).clicked() {
                    let _ = app.run("track.select", json!({"tracks": [id.0]}));
                    app.edit_scroll_into_view = Some(id);
                    app.mix_scroll_into_view = Some(id);
                }
                ui.label(RichText::new(format!("{kind:?}")).small().color(t.text_dim));
                if ui.selectable_label(pinned, if pinned { "Pinned" } else { "Pin" }).clicked() {
                    let _ = app.run("track.pin", json!({"tracks": [id.0], "pinned": !pinned}));
                }
                if ui.selectable_label(!hidden, if hidden { "Hidden" } else { "Shown" }).clicked() {
                    let _ = app.run(if hidden { "track.show" } else { "track.hide" }, json!({"tracks": [id.0]}));
                }
                if ui.selectable_label(mute, "M").clicked() {
                    let _ = app.run("mix.mute", json!({"tracks": [id.0]}));
                }
                if ui.selectable_label(solo, "S").clicked() {
                    let _ = app.run("mix.solo", json!({"tracks": [id.0]}));
                }
                if ui.selectable_label(rec, "R").clicked() {
                    let _ = app.run("mix.record_arm", json!({"tracks": [id.0]}));
                }
                if kind.is_midi() {
                    if ui.selectable_label(mpe, "MPE").clicked() {
                        let _ = app.run("track.mpe", json!({"tracks": [id.0], "enabled": !mpe}));
                    }
                } else {
                    ui.label("-");
                }
                ui.label(RichText::new(format!("{inserts}")).small());
                ui.end_row();
            }
        });
    });
}

fn sample_browser_ui(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    ui.horizontal(|ui| {
        if let Some(pick) = &app.services.pick_folder
            && ui.button("Choose Sample Folder…").clicked()
            && let Some(dir) = pick(Path::new(&app.studio_tools.sample_dir))
        {
            app.studio_tools.sample_dir = dir.to_string_lossy().into_owned();
            app.studio_tools.sample_files = scan_audio_files(&dir, 4, 2000);
        }
        if !app.studio_tools.sample_dir.is_empty() && ui.button("Refresh").clicked() {
            let dir = PathBuf::from(&app.studio_tools.sample_dir);
            app.studio_tools.sample_files = scan_audio_files(&dir, 4, 2000);
        }
        ui.add(egui::TextEdit::singleline(&mut app.studio_tools.sample_query).hint_text("Search samples…").desired_width(200.0));
    });
    if app.studio_tools.sample_dir.is_empty() {
        ui.label(
            RichText::new("Pick a local folder of WAV, FLAC, AIFF, MP3 or OGG samples to browse and drop into your session.")
                .small()
                .color(t.text_dim),
        );
        return;
    }
    ui.label(RichText::new(format!("{} — {} files", app.studio_tools.sample_dir, app.studio_tools.sample_files.len())).small().color(t.text_dim));
    ui.separator();
    let q = app.studio_tools.sample_query.trim().to_ascii_lowercase();
    let mut import_path: Option<PathBuf> = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        for p in &app.studio_tools.sample_files {
            let name = p.file_name().and_then(std::ffi::OsStr::to_str).unwrap_or("");
            if !q.is_empty() && !name.to_ascii_lowercase().contains(&q) {
                continue;
            }
            ui.horizontal(|ui| {
                if ui.small_button("Import").clicked() {
                    import_path = Some(p.clone());
                }
                ui.label(name);
            });
        }
    });
    if let Some(p) = import_path {
        let at = app.position().max(0);
        match app.run("file.import_audio", json!({"path": p.to_string_lossy(), "at": at})) {
            Ok(_) => app.ui.status = format!("Imported {}", p.display()),
            Err(e) => app.ui.status = e,
        }
    }
}

fn scan_audio_files(root: &Path, depth: usize, cap: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fn walk(dir: &Path, depth: usize, cap: usize, out: &mut Vec<PathBuf>) {
        if out.len() >= cap {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for entry in rd.flatten() {
            if out.len() >= cap {
                break;
            }
            let p = entry.path();
            if p.is_dir() && depth > 0 {
                walk(&p, depth - 1, cap, out);
            } else if let Some(ext) = p.extension().and_then(std::ffi::OsStr::to_str)
                && matches!(ext.to_ascii_lowercase().as_str(), "wav" | "flac" | "aif" | "aiff" | "mp3" | "ogg")
            {
                out.push(p);
            }
        }
    }
    walk(root, depth, cap, &mut out);
    out.sort();
    out
}

fn lyrics_and_speech_ui(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    ui.horizontal_wrapped(|ui| {
        if ui.button("Insert Playhead Timestamp into Notes").clicked() {
            let pos_str = app.engine.session().format_position(app.position(), TimeFormat::MinSecs);
            let c = &mut app.engine.session_mut().comments;
            if !c.is_empty() && !c.ends_with('\n') {
                c.push('\n');
            }
            c.push_str(&format!("[{pos_str}] "));
        }
        if let Some(pick) = &app.services.pick_open
            && ui.button("Import .SRT / .LRC…").clicked()
            && let Some(path) = pick("Import Subtitles or Lyrics", &["srt", "lrc", "txt"])
            && let Ok(text) = std::fs::read_to_string(&path)
        {
            let name = path.file_stem().and_then(std::ffi::OsStr::to_str).unwrap_or("Lyrics");
            let ext = path.extension().and_then(std::ffi::OsStr::to_str).unwrap_or("").to_ascii_lowercase();
            let parsed = if ext == "lrc" { transcript::parse_lrc(&text, 0.0, name) } else { transcript::parse_srt(&text, 0.0, name) };
            let n = parsed.len();
            app.studio_tools.transcript.extend(parsed);
            app.studio_tools.transcript.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
            app.studio_tools.whisper_status = format!("Imported {n} timestamped line(s) from {}.", path.display());
        }
        if !app.studio_tools.transcript.is_empty()
            && let Some(pick_save) = &app.services.pick_save
            && ui.button("Export .SRT…").clicked()
            && let Some(path) = pick_save("Export SRT", Path::new("transcript.srt"))
        {
            let srt = transcript::format_srt(&app.studio_tools.transcript);
            let _ = std::fs::write(&path, srt.as_bytes());
            app.studio_tools.whisper_status = format!("Exported SRT to {}", path.display());
        }
        if !app.studio_tools.transcript.is_empty() && ui.button("Clear List").clicked() {
            app.studio_tools.transcript.clear();
        }
    });

    ui.collapsing("Local Offline Whisper Transcription", |ui| {
        ui.horizontal(|ui| {
            ui.label("Whisper binary:");
            ui.add(egui::TextEdit::singleline(&mut app.studio_tools.whisper_bin).desired_width(160.0));
            ui.label("Model (optional for whisper.cpp):");
            ui.add(egui::TextEdit::singleline(&mut app.studio_tools.whisper_model).hint_text("ggml-base.en.bin").desired_width(180.0));
            if let Some(pick) = &app.services.pick_open
                && ui.small_button("Browse…").clicked()
                && let Some(p) = pick("Select Whisper GGML Model", &["bin"])
            {
                app.studio_tools.whisper_model = p.to_string_lossy().into_owned();
            }
        });
        let running = app.studio_tools.whisper_rx.is_some();
        if ui
            .add_enabled(!running, egui::Button::new(if running { "Transcribing locally…" } else { "Transcribe Selected Track (Offline)" }))
            .clicked()
        {
            match soundcraft_engine::cmd::stems::extract_target_clip_audio(&app.engine, None) {
                Ok((name, start, planar, sr)) => {
                    let base_sec = app.engine.session().sample_rate.seconds(start);
                    let bin = app.studio_tools.whisper_bin.clone();
                    let model = if app.studio_tools.whisper_model.trim().is_empty() { None } else { Some(app.studio_tools.whisper_model.clone()) };
                    let (tx, rx) = channel();
                    app.studio_tools.whisper_rx = Some(rx);
                    app.studio_tools.whisper_status = format!("Transcribing `{name}` locally with `{bin}`…");
                    let _ = std::thread::Builder::new().name("whisper-local".into()).spawn(move || {
                        let res = transcript::run_local_whisper(&planar, sr, base_sec, &name, &bin, model.as_deref()).map_err(|e| e.to_string());
                        let _ = tx.send(res);
                    });
                }
                Err(e) => app.studio_tools.whisper_status = e.to_string(),
            }
        }
    });
    if !app.studio_tools.whisper_status.is_empty() {
        ui.label(RichText::new(&app.studio_tools.whisper_status).small().color(t.meter_yellow));
    }

    ui.separator();
    ui.horizontal(|ui| {
        ui.label("Search dialogue / lyrics:");
        ui.add(
            egui::TextEdit::singleline(&mut app.studio_tools.transcript_query)
                .hint_text("Find word or phrase and click to jump…")
                .desired_width(280.0),
        );
    });
    let play_sec = app.engine.session().sample_rate.seconds(app.position());
    let q = app.studio_tools.transcript_query.trim().to_ascii_lowercase();
    let mut jump_to: Option<f64> = None;
    egui::ScrollArea::vertical().id_salt("transcript_scroll").max_height(180.0).show(ui, |ui| {
        for seg in &app.studio_tools.transcript {
            if !q.is_empty() && !seg.text.to_ascii_lowercase().contains(&q) && !seg.track_name.to_ascii_lowercase().contains(&q) {
                continue;
            }
            let active = play_sec >= seg.start_sec && play_sec <= seg.end_sec;
            let label = format!("[{:02}:{:05.2}] ({}) {}", (seg.start_sec as u64) / 60, seg.start_sec % 60.0, seg.track_name, seg.text);
            let rt = if active { RichText::new(label).strong().color(t.meter_green) } else { RichText::new(label) };
            if ui.selectable_label(active, rt).clicked() {
                jump_to = Some(seg.start_sec);
            }
        }
        if app.studio_tools.transcript.is_empty() {
            ui.label(
                RichText::new("No timestamped dialogue/lyrics yet. Import an .srt/.lrc file or run local Whisper above.").small().color(t.text_dim),
            );
        }
    });
    if let Some(sec) = jump_to {
        let samples = app.engine.session().sample_rate.samples(sec);
        let _ = app.run("transport.locate", json!({"samples": samples}));
    }

    ui.separator();
    ui.label(RichText::new("Session Notes & Lyrics (saved in .scraft):").strong());
    let mut notes = app.engine.session().comments.clone();
    if ui.add(egui::TextEdit::multiline(&mut notes).desired_rows(5).desired_width(f32::INFINITY)).changed() {
        app.engine.session_mut().comments = notes;
    }
}

fn signal_probe_ui(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    // Live Main Output Signal Probe
    let l = app.main_meter.level[0];
    let r = app.main_meter.level[1];
    let db = |v: f32| if v <= 1e-6 { -144.0 } else { 20.0 * v.log10() };
    ui.strong("Live Main Output Signal Probe");
    ui.horizontal(|ui| {
        ui.label(format!("L: {:+5.1} dBFS", db(l)));
        ui.add_space(12.0);
        ui.label(format!("R: {:+5.1} dBFS", db(r)));
        ui.add_space(12.0);
        ui.label(format!("Hold L/R: {:+5.1} / {:+5.1} dBFS", db(app.main_meter.hold[0]), db(app.main_meter.hold[1])));
        if app.main_meter.clip {
            ui.label(RichText::new("CLIP").strong().color(Color32::from_rgb(235, 70, 70)));
        }
    });
    ui.separator();

    // Binaural Headphone Monitoring + Custom HRTF Loader
    ui.strong("Binaural Headphone Monitoring (Surround & Stereo Virtualization)");
    let mut bin_on = app.engine.session().edit.flag("monitor.binaural");
    if ui.checkbox(&mut bin_on, "Enable Binaural Headphone Fold-Down (ITD + ILD + Pinna)").changed() {
        let _ = app.run("monitor.binaural", json!({"enabled": bin_on}));
    }
    ui.horizontal(|ui| {
        if let Some(pick) = &app.services.pick_open
            && ui.button("Load Custom HRTF / BRIR (.wav)…").clicked()
            && let Some(path) = pick("Select Stereo HRTF/BRIR WAV", &["wav", "flac", "aiff"])
        {
            match std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| craft_audio::decode(&bytes, None).map(|(_, b)| b).map_err(|e| e.to_string()))
            {
                Ok(buf) if buf.channels.len() >= 2 => {
                    let hrtf = soundcraft_dsp::binaural::CustomHrtf::from_stereo(&buf.channels[0], &buf.channels[1]);
                    soundcraft_dsp::binaural::set_global_hrtf(hrtf);
                    app.studio_tools.hrtf_name = path.file_name().map(|n| n.to_string_lossy().into_owned());
                    app.ui.status = format!("Loaded custom HRTF: {}", path.display());
                }
                Ok(_) => app.ui.status = "Custom HRTF file must be stereo (2 channels).".to_string(),
                Err(e) => app.ui.status = format!("Could not load HRTF: {e}"),
            }
        }
        if app.studio_tools.hrtf_name.is_some() && ui.button("Clear Custom HRTF").clicked() {
            soundcraft_dsp::binaural::set_global_hrtf(None);
            app.studio_tools.hrtf_name = None;
        }
    });
    if let Some(name) = &app.studio_tools.hrtf_name {
        ui.label(RichText::new(format!("Active custom HRTF: {name}")).small().color(t.meter_green));
    }
    ui.separator();

    // Reference Track A/B Loudness Analyzer
    ui.strong("Reference Track Loudness & A/B Analyzer");
    ui.horizontal(|ui| {
        if let Some(pick) = &app.services.pick_open
            && ui.button("Load Reference Audio File…").clicked()
            && let Some(path) = pick("Select Reference Track", &["wav", "flac", "mp3", "ogg", "aiff"])
        {
            match analyze_reference(&path) {
                Ok(ref_info) => {
                    app.studio_tools.reference = Some(ref_info);
                    app.studio_tools.reference_err.clear();
                }
                Err(e) => app.studio_tools.reference_err = e,
            }
        }
        if let Some(ref_info) = &app.studio_tools.reference
            && ui.button("Import Reference as Track").clicked()
        {
            app.ui.status = format!("Use File > Import Audio or Sample Browser to place `{}` on a pinned Reference track.", ref_info.name);
        }
    });
    if !app.studio_tools.reference_err.is_empty() {
        ui.label(RichText::new(&app.studio_tools.reference_err).small().color(t.meter_yellow));
    }
    if let Some(r) = &app.studio_tools.reference {
        egui::Grid::new("ref_analysis_grid").num_columns(2).striped(true).show(ui, |ui| {
            ui.label("Reference file:");
            ui.label(&r.name);
            ui.end_row();
            ui.label("Duration:");
            ui.label(format!("{:.1} s", r.duration_sec));
            ui.end_row();
            ui.label("Integrated Loudness:");
            ui.label(format!("{:.1} LUFS", r.lufs));
            ui.end_row();
            ui.label("True Peak:");
            ui.label(format!("{:+.1} dBTP", r.true_peak_db));
            ui.end_row();
            ui.label("Sample Peak:");
            ui.label(format!("{:+.1} dBFS", r.peak_db));
            ui.end_row();
        });
    }
}

fn analyze_reference(path: &Path) -> Result<ReferenceAnalysis, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let (_, buf) = craft_audio::decode(&bytes, None).map_err(|e| e.to_string())?;
    let ch = buf.channels.len().max(1);
    let len = buf.channels.first().map_or(0, Vec::len);
    let sr = buf.sample_rate.max(1) as f32;
    let mut meter = soundcraft_dsp::meter::LoudnessMeter::new(sr, ch);
    let mut peak = 0.0f32;
    let mut pos = 0usize;
    let mut block = vec![vec![0.0f32; 4096]; ch];
    while pos < len {
        let n = (len - pos).min(4096);
        for (dst, src) in block.iter_mut().zip(buf.channels.iter()).take(ch) {
            dst[..n].copy_from_slice(&src[pos..pos + n]);
            for &x in &dst[..n] {
                peak = peak.max(x.abs());
            }
        }
        meter.process(&block, n);
        pos += n;
    }
    let peak_db = if peak <= 1e-6 { -144.0 } else { 20.0 * peak.log10() };
    Ok(ReferenceAnalysis {
        name: path.file_name().map_or_else(|| "Reference".into(), |n| n.to_string_lossy().into_owned()),
        peak_db,
        true_peak_db: meter.true_peak_db(),
        lufs: meter.integrated_lufs(),
        duration_sec: len as f64 / f64::from(sr),
    })
}

fn stem_separator_ui(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    ui.label(RichText::new("Split any selected audio track/clip locally (100% offline) into aligned stem tracks.").small().color(t.text_dim));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.radio_value(&mut app.studio_tools.stem_use_demucs, false, "Built-in Spectral/HPSS 4-Stem (Vocals / Drums / Bass / Other)");
        ui.radio_value(&mut app.studio_tools.stem_use_demucs, true, "Local AI Engine (Demucs CLI)");
    });
    if app.studio_tools.stem_use_demucs {
        ui.horizontal(|ui| {
            ui.label("Demucs command:");
            ui.add(egui::TextEdit::singleline(&mut app.studio_tools.demucs_bin).desired_width(140.0));
            ui.label("Model:");
            egui::ComboBox::from_id_salt("demucs_model_combo").selected_text(&app.studio_tools.demucs_model).show_ui(ui, |ui| {
                for m in ["htdemucs", "htdemucs_ft", "htdemucs_6s"] {
                    ui.selectable_value(&mut app.studio_tools.demucs_model, m.to_string(), m);
                }
            });
        });
    }
    ui.add_space(6.0);
    let busy = app.studio_tools.stem_rx.is_some();
    if ui.add_enabled(!busy, egui::Button::new(if busy { "Separating stems locally…" } else { "Separate Selected Track Stems" })).clicked() {
        match soundcraft_engine::cmd::stems::extract_target_clip_audio(&app.engine, None) {
            Ok((base_name, clip_start, planar, sr)) => {
                let use_demucs = app.studio_tools.stem_use_demucs;
                let bin = app.studio_tools.demucs_bin.clone();
                let model = app.studio_tools.demucs_model.clone();
                let (tx, rx) = channel();
                app.studio_tools.stem_rx = Some(rx);
                app.studio_tools.stem_status = format!("Separating `{base_name}` in background…");
                let _ = std::thread::Builder::new().name("stem-separator".into()).spawn(move || {
                    let outcome = if use_demucs {
                        run_demucs_bg(&base_name, clip_start, &planar, sr, &bin, &model)
                    } else {
                        let stems = soundcraft_dsp::stems::separate_4_stems(&planar, sr as f32);
                        StemJobOutcome::Builtin { base_name, clip_start, sr, stems }
                    };
                    let _ = tx.send(outcome);
                });
            }
            Err(e) => app.studio_tools.stem_status = e.to_string(),
        }
    }
    if !app.studio_tools.stem_status.is_empty() {
        ui.add_space(4.0);
        ui.label(RichText::new(&app.studio_tools.stem_status).small().color(t.meter_yellow));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn run_demucs_bg(base_name: &str, clip_start: i64, planar: &[Vec<f32>], sr: u32, bin: &str, model: &str) -> StemJobOutcome {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let work = std::env::temp_dir().join(format!("soundcraft-demucs-ui-{stamp}"));
    let in_wav = work.join("input.wav");
    let out_dir = work.join("out");
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        return StemJobOutcome::Err(e.to_string());
    }
    let opts = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(craft_audio::BitDepth::Float32);
    let wav = match craft_audio::encode(&craft_audio::AudioBuffer { sample_rate: sr, channels: planar.to_vec() }, &opts) {
        Ok(b) => b,
        Err(e) => return StemJobOutcome::Err(e.to_string()),
    };
    if let Err(e) = std::fs::write(&in_wav, wav) {
        return StemJobOutcome::Err(e.to_string());
    }
    match std::process::Command::new(bin).arg("-n").arg(model).arg("-o").arg(&out_dir).arg(&in_wav).status() {
        Ok(st) if st.success() => {}
        Ok(st) => {
            let _ = std::fs::remove_dir_all(&work);
            return StemJobOutcome::Err(format!("`{bin}` exited with {st}"));
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&work);
            return StemJobOutcome::Err(format!("Could not run `{bin}` ({e}). Install Demucs locally or switch to Built-in mode."));
        }
    }
    let stem_dir = out_dir.join(model).join("input");
    let mut files = Vec::new();
    for s in ["vocals", "drums", "bass", "other", "guitar", "piano"] {
        let p = stem_dir.join(format!("{s}.wav"));
        if let Ok(bytes) = std::fs::read(&p) {
            files.push((s.to_string(), bytes));
        }
    }
    let _ = std::fs::remove_dir_all(&work);
    if files.is_empty() {
        StemJobOutcome::Err("Demucs finished but produced no stem WAV files.".to_string())
    } else {
        StemJobOutcome::Demucs { base_name: base_name.to_string(), clip_start, files }
    }
}

#[cfg(target_arch = "wasm32")]
fn run_demucs_bg(_: &str, _: i64, _: &[Vec<f32>], _: u32, _: &str, _: &str) -> StemJobOutcome {
    StemJobOutcome::Err("Demucs CLI is unavailable on WebAssembly.".to_string())
}

fn show_batch_bounce_window(app: &mut SoundApp, ctx: &egui::Context) {
    let mut open = app.studio_tools.show_batch_bounce;
    if !open {
        return;
    }
    let t = Tokens::current();
    egui::Window::new(crate::localization::text("Batch Stem & Deliverable Bounce Queue"))
        .id(egui::Id::unique("batch_stem_bounce_queue"))
        .open(&mut open)
        .default_size([640.0, 460.0])
        .resizable(true)
        .show(ctx, |ui| {
            // Quick queue presets
            ui.horizontal_wrapped(|ui| {
                if ui.button("+ Full Mix").clicked() {
                    app.studio_tools.batch_jobs.push(BatchJob {
                        enabled: true,
                        name: "Full Mix".into(),
                        kind: "main".into(),
                        bus: None,
                        tracks: Vec::new(),
                        normalize: false,
                    });
                }
                if ui.button("+ Instrumental (Mute Selected)").clicked() {
                    let sel = app.engine.session().edit.selected_tracks.clone();
                    app.studio_tools.batch_jobs.push(BatchJob {
                        enabled: true,
                        name: "Instrumental".into(),
                        kind: "mute".into(),
                        bus: None,
                        tracks: sel,
                        normalize: false,
                    });
                }
                if ui.button("+ Selected Only (Solo)").clicked() {
                    let sel = app.engine.session().edit.selected_tracks.clone();
                    app.studio_tools.batch_jobs.push(BatchJob {
                        enabled: true,
                        name: "Selected Stem".into(),
                        kind: "solo".into(),
                        bus: None,
                        tracks: sel,
                        normalize: false,
                    });
                }
                if ui.button("+ All Busses").clicked() {
                    let busses: Vec<(BusId, String)> = app.engine.session().busses.iter().map(|b| (b.id, b.name.clone())).collect();
                    for (bid, name) in busses {
                        app.studio_tools.batch_jobs.push(BatchJob {
                            enabled: true,
                            name,
                            kind: "bus".into(),
                            bus: Some(bid),
                            tracks: Vec::new(),
                            normalize: false,
                        });
                    }
                }
                if ui.button("+ Selected Tracks as Stems").clicked() {
                    let tracks: Vec<(TrackId, String)> = app
                        .engine
                        .session()
                        .edit
                        .selected_tracks
                        .iter()
                        .filter_map(|id| app.engine.session().track(*id).map(|tr| (*id, tr.name.clone())))
                        .collect();
                    for (tid, name) in tracks {
                        app.studio_tools.batch_jobs.push(BatchJob {
                            enabled: true,
                            name,
                            kind: "solo".into(),
                            bus: None,
                            tracks: vec![tid],
                            normalize: false,
                        });
                    }
                }
            });
            ui.separator();

            // Output settings
            ui.horizontal(|ui| {
                ui.label("Output folder:");
                ui.add(egui::TextEdit::singleline(&mut app.studio_tools.batch_dir).desired_width(280.0));
                if let Some(pick) = &app.services.pick_folder
                    && ui.button("Browse…").clicked()
                    && let Some(dir) = pick(Path::new(&app.studio_tools.batch_dir))
                {
                    app.studio_tools.batch_dir = dir.to_string_lossy().into_owned();
                }
            });
            ui.horizontal(|ui| {
                ui.label("Format:");
                for f in ["wav", "flac", "aiff"] {
                    ui.selectable_value(&mut app.studio_tools.batch_format, f.to_string(), f.to_ascii_uppercase());
                }
                ui.separator();
                ui.label("Bits:");
                for b in [16u8, 24, 32] {
                    ui.selectable_value(&mut app.studio_tools.batch_bits, b, if b == 32 { "32f".to_string() } else { format!("{b}-bit") });
                }
                ui.checkbox(&mut app.studio_tools.batch_dither, "Dither");
                ui.checkbox(&mut app.studio_tools.batch_use_selection, "Selection only");
            });
            ui.separator();

            // Job list
            let mut remove = None;
            egui::ScrollArea::vertical().id_salt("batch_jobs_scroll").max_height(170.0).show(ui, |ui| {
                for (i, job) in app.studio_tools.batch_jobs.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut job.enabled, "");
                        ui.add(egui::TextEdit::singleline(&mut job.name).desired_width(180.0));
                        ui.label(RichText::new(format!("[{}]", job.kind)).small().color(t.text_dim));
                        ui.checkbox(&mut job.normalize, "Norm");
                        if ui.small_button("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                }
            });
            if let Some(i) = remove {
                app.studio_tools.batch_jobs.remove(i);
            }
            ui.separator();

            // Run / Progress
            if let Some(run) = &app.studio_tools.batch_run {
                let frac = run.done_count as f32 / run.total.max(1) as f32;
                let cur_name = run.current.as_ref().map_or("Finishing…", |(n, ..)| n.as_str());
                ui.add(egui::ProgressBar::new(frac).text(format!("Bouncing {}/{}: {cur_name}", run.done_count + 1, run.total)));
                if ui.button("Cancel Queue").clicked() {
                    app.studio_tools.batch_run = None;
                    app.studio_tools.batch_status = "Batch bounce cancelled.".to_string();
                }
            } else {
                let active_jobs: Vec<BatchJob> = app.studio_tools.batch_jobs.iter().filter(|j| j.enabled).cloned().collect();
                let ready = !active_jobs.is_empty() && !app.studio_tools.batch_dir.trim().is_empty();
                if ui.add_enabled(ready, egui::Button::new(format!("Run Batch Bounce ({} deliverables)", active_jobs.len()))).clicked() {
                    let s = app.engine.session();
                    let range = if app.studio_tools.batch_use_selection && !s.edit.selection.is_empty() {
                        s.edit.selection
                    } else {
                        Range::new(0, s.content_end().max(1))
                    };
                    let mut remaining = active_jobs;
                    let total = remaining.len();
                    remaining.reverse();
                    app.studio_tools.batch_results.clear();
                    app.studio_tools.batch_status.clear();
                    app.studio_tools.batch_run = Some(ActiveBatchRun {
                        dir: PathBuf::from(&app.studio_tools.batch_dir),
                        format: app.studio_tools.batch_format.clone(),
                        bit_depth: app.studio_tools.batch_bits,
                        dither: app.studio_tools.batch_dither,
                        range,
                        remaining,
                        current: None,
                        total,
                        done_count: 0,
                    });
                }
            }

            if !app.studio_tools.batch_status.is_empty() {
                ui.label(RichText::new(&app.studio_tools.batch_status).small().color(t.meter_green));
            }
            if !app.studio_tools.batch_results.is_empty() {
                ui.separator();
                egui::ScrollArea::vertical().id_salt("batch_results_scroll").max_height(120.0).show(ui, |ui| {
                    egui::Grid::new("batch_results_grid").striped(true).num_columns(4).show(ui, |ui| {
                        for h in ["Deliverable", "Integrated LUFS", "True Peak", "Peak"] {
                            ui.strong(h);
                        }
                        ui.end_row();
                        for r in &app.studio_tools.batch_results {
                            ui.label(&r.name).on_hover_text(&r.path);
                            ui.label(format!("{:.1} LUFS", r.lufs));
                            ui.label(format!("{:+.1} dBTP", r.true_peak_db));
                            ui.label(format!("{:+.1} dBFS", r.peak_db));
                            ui.end_row();
                        }
                    });
                });
            }
        });
    app.studio_tools.show_batch_bounce = open;
}

/// Helper: opens a `.nam` JSON file (Tone3000 / Neural Amp Modeler capture) and installs it globally.
fn pick_and_load_nam(app: &mut SoundApp) {
    let Some(path) = app.services.pick_open.as_ref().and_then(|f| f("Load Neural Amp Capture (.nam)", &["nam", "json"])) else {
        return;
    };
    let name = path.file_stem().map_or_else(|| "Capture".to_string(), |s| s.to_string_lossy().into_owned());
    match std::fs::read_to_string(&path) {
        Ok(text) => match soundcraft_dsp::plugins::neural_amp::parse_nam_json(&name, &text) {
            Ok(model) => {
                let msg = format!("Loaded .nam capture `{}` ({})", model.name, model.architecture);
                soundcraft_dsp::plugins::neural_amp::set_global_model(Some(model));
                app.studio_tools.nam_status = msg.clone();
                app.ui.status = msg;
            }
            Err(e) => {
                let msg = format!("Invalid .nam file: {e}");
                app.studio_tools.nam_status = msg.clone();
                app.ui.status = msg;
            }
        },
        Err(e) => {
            let msg = format!("Could not read .nam file: {e}");
            app.studio_tools.nam_status = msg.clone();
            app.ui.status = msg;
        }
    }
}

/// Helper: loads a `.wav` impulse response into Dual Cab IR Loader slot 0 (Cab A) or slot 1 (Cab B).
fn pick_and_load_cab_ir(app: &mut SoundApp, slot: usize) {
    let label = if slot == 0 { "Load Cab A Impulse Response (.wav)" } else { "Load Cab B Impulse Response (.wav)" };
    let Some(path) = app.services.pick_open.as_ref().and_then(|f| f(label, &["wav", "aif", "aiff", "flac"])) else {
        return;
    };
    let name = path.file_stem().map_or_else(|| "Cab IR".to_string(), |s| s.to_string_lossy().into_owned());
    match std::fs::read(&path) {
        Ok(bytes) => match craft_audio::decode(&bytes, None) {
            Ok((_, audio)) => {
                if let Some(ch0) = audio.channels.first()
                    && let Some(ir) = soundcraft_dsp::plugins::cab_ir::CabIrData::from_samples(&name, ch0)
                {
                    soundcraft_dsp::plugins::cab_ir::set_global_ir(slot, Some(ir));
                    let msg = format!("Loaded Cab {} IR: {name}", if slot == 0 { "A" } else { "B" });
                    app.studio_tools.cab_status = msg.clone();
                    app.ui.status = msg;
                }
            }
            Err(e) => {
                let msg = format!("Could not decode Cab IR: {e}");
                app.studio_tools.cab_status = msg.clone();
                app.ui.status = msg;
            }
        },
        Err(e) => {
            let msg = format!("Could not read Cab IR: {e}");
            app.studio_tools.cab_status = msg.clone();
            app.ui.status = msg;
        }
    }
}

/// Inline capture loader shown inside the stock `neural_amp` plugin window.
pub(crate) fn neural_amp_inline_strip(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    let active = soundcraft_dsp::plugins::neural_amp::try_global_model().flatten();
    ui.group(|ui| {
        let label = match &active {
            Some(m) => format!("Active Capture: {} ({})", m.name, m.architecture),
            None => "Active Model: Built-in High-Gain Metal Tube (No .nam loaded)".to_string(),
        };
        ui.label(RichText::new(label).strong().color(if active.is_some() { t.meter_green } else { t.accent }));
        ui.horizontal(|ui| {
            if ui.button("Load .nam (Tone3000)...").clicked() {
                pick_and_load_nam(app);
            }
            if active.is_some() && ui.button("Clear (Built-in Amp)").clicked() {
                soundcraft_dsp::plugins::neural_amp::set_global_model(None);
                app.studio_tools.nam_status = "Reverted to Built-in High-Gain Metal Tube".into();
            }
        });
        ui.label(RichText::new("Download .nam amp & pedal captures at https://www.tone3000.com").small().color(t.text_dim));
    });
}

/// Inline dual-IR loader shown inside the stock `cab_ir` plugin window.
pub(crate) fn cab_ir_inline_strip(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    let irs = soundcraft_dsp::plugins::cab_ir::try_global_irs().unwrap_or([None, None]);
    let name_a = irs[0].as_ref().map_or("Built-in 4x12 Metal Cab", |x| x.name.as_str());
    let name_b = irs[1].as_ref().map_or("None", |x| x.name.as_str());
    ui.group(|ui| {
        ui.label(RichText::new(format!("Cab A: {name_a}   |   Cab B: {name_b}")).small().color(t.accent));
        ui.horizontal(|ui| {
            if ui.button("Load Cab A (.wav)...").clicked() {
                pick_and_load_cab_ir(app, 0);
            }
            if ui.button("Load Cab B (.wav)...").clicked() {
                pick_and_load_cab_ir(app, 1);
            }
            if (irs[0].is_some() || irs[1].is_some()) && ui.button("Reset Default 4x12").clicked() {
                soundcraft_dsp::plugins::cab_ir::set_global_ir(0, None);
                soundcraft_dsp::plugins::cab_ir::set_global_ir(1, None);
                app.studio_tools.cab_status = "Reset to Built-in 4x12 Metal Cab".into();
            }
        });
    });
}

/// Live giant chromatic tuner bar shown inside the stock `tuner` plugin window and Guitar Rig tab.
pub(crate) fn tuner_inline_strip(ui: &mut Ui) {
    let t = Tokens::current();
    let r = soundcraft_dsp::plugins::tuner::current_reading();
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    ui.group(|ui| {
        ui.horizontal(|ui| {
            let note_str = if r.active { soundcraft_dsp::plugins::tuner::note_name(r.midi_note) } else { "--".to_string() };
            let in_tune = r.active && r.cents.abs() <= 4.0;
            let color = if !r.active {
                t.text_dim
            } else if in_tune {
                t.meter_green
            } else if r.cents.abs() <= 14.0 {
                Color32::from_rgb(235, 195, 65)
            } else {
                Color32::from_rgb(230, 80, 80)
            };
            ui.label(RichText::new(note_str).size(28.0).strong().color(color));
            ui.vertical(|ui| {
                if r.active {
                    let status = if in_tune {
                        "IN TUNE"
                    } else if r.cents < 0.0 {
                        "FLAT"
                    } else {
                        "SHARP"
                    };
                    ui.label(RichText::new(format!("{:+.1} cents  ({status})", r.cents)).strong().color(color));
                    ui.label(RichText::new(format!("{:.2} Hz", r.hz)).small().color(t.text_dim));
                } else {
                    ui.label(RichText::new("Play a single guitar or bass string (down to 28 Hz / 8-string)").small().color(t.text_dim));
                }
            });
        });
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(180.0), 14.0), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 3.0, Color32::from_rgb(24, 24, 28));
        let cx = rect.center().x;
        p.line_segment([egui::pos2(cx, rect.min.y), egui::pos2(cx, rect.max.y)], egui::Stroke::new(2.0, Color32::from_rgb(90, 210, 120)));
        if r.active {
            let norm = (r.cents / 50.0).clamp(-1.0, 1.0);
            let x = cx + norm * (rect.width() * 0.46);
            let ind_col = if r.cents.abs() <= 4.0 { t.meter_green } else { Color32::from_rgb(240, 175, 55) };
            p.rect_filled(egui::Rect::from_center_size(egui::pos2(x, rect.center().y), egui::vec2(8.0, rect.height() - 2.0)), 2.0, ind_col);
        }
    });
}

/// Live stereo phase correlation bar shown inside the stock `phase_align` plugin window.
pub(crate) fn phase_align_inline_strip(ui: &mut Ui) {
    let t = Tokens::current();
    let corr = soundcraft_dsp::plugins::phase_align::current_correlation();
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
    ui.group(|ui| {
        let col = if corr >= 0.2 {
            t.meter_green
        } else if corr >= -0.1 {
            Color32::from_rgb(235, 195, 65)
        } else {
            Color32::from_rgb(230, 80, 80)
        };
        ui.label(RichText::new(format!("Stereo Phase Correlation: {:+.2}", corr)).strong().color(col));
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(180.0), 10.0), egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 2.0, Color32::from_rgb(24, 24, 28));
        let cx = rect.center().x;
        let x = cx + corr.clamp(-1.0, 1.0) * (rect.width() * 0.48);
        let fill_rect = egui::Rect::from_min_max(egui::pos2(cx.min(x), rect.min.y + 1.0), egui::pos2(cx.max(x), rect.max.y - 1.0));
        p.rect_filled(fill_rect, 2.0, col);
    });
}

fn guitar_metal_rig_ui(app: &mut SoundApp, ui: &mut Ui) {
    let t = Tokens::current();
    egui::ScrollArea::vertical().id_salt("guitar_metal_rig_scroll").show(ui, |ui| {
        ui.heading("Neural Amp (.nam / Tone3000) & Dual Cab IR Loader");
        neural_amp_inline_strip(app, ui);
        if !app.studio_tools.nam_status.is_empty() {
            ui.label(RichText::new(&app.studio_tools.nam_status).small().color(t.text_dim));
        }
        cab_ir_inline_strip(app, ui);
        if !app.studio_tools.cab_status.is_empty() {
            ui.label(RichText::new(&app.studio_tools.cab_status).small().color(t.text_dim));
        }

        ui.add_space(6.0);
        ui.separator();
        ui.heading("Extended-Range Chromatic Tuner");
        tuner_inline_strip(ui);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Metal Tunings:").small().color(t.text_dim));
            for (name, notes) in [
                ("E Std", "E2 A2 D3 G3 B3 E4"),
                ("Drop D", "D2 A2 D3 G3 B3 E4"),
                ("Drop C", "C2 G2 C3 F3 A3 D4"),
                ("Drop B", "B1 F#2 B2 E3 G#3 C#4"),
                ("Drop A", "A1 E2 A2 D3 F#3 B3"),
                ("7-Str Drop G", "G1 D2 G2 C3 F3 A3 D4"),
                ("8-Str F# Std", "F#1 B1 E2 A2 D3 G3 B3 E4"),
            ] {
                ui.label(RichText::new(format!("{name}: {notes}")).small().color(t.accent));
            }
        });

        ui.add_space(6.0);
        ui.separator();
        ui.heading("1-Click Heavy Metal & Guitar Templates");
        ui.horizontal_wrapped(|ui| {
            for (preset, label, tip) in [
                ("quad_guitars", "+ Quad-Tracked Metal Guitars", "4 Mono Tracks (MetalGate + NeuralAmp + CabIR, L100/R100/L80/R80) -> Guitars Bus"),
                ("split_bass", "+ Split Metal Bass Rig", "Bass Clean Low + Bass Grit High (NeuralAmp + PhaseAlign) -> Bass Bus"),
                ("metal_drums", "+ Metal Drums + Parallel Crush", "Metal Drums + Parallel Smash Aux -> Drums Master"),
                (
                    "guitar_reamp_di",
                    "+ Guitar DI + Re-Amp (DI-Keyed Gate)",
                    "Clean DI Track -> DI Key Bus -> Amp Aux with post-amp MetalGate sidechain-keyed off DI",
                ),
            ] {
                if ui.button(label).on_hover_text(tip).clicked() {
                    let _ = app.run("session.metal_template", json!({"preset": preset}));
                }
            }
        });

        ui.add_space(6.0);
        ui.separator();
        ui.heading("Audio-to-MIDI Drum Trigger / Replacer");
        ui.horizontal_wrapped(|ui| {
            ui.label("Threshold:");
            ui.add(egui::DragValue::new(&mut app.studio_tools.trigger_thresh_db).range(-60.0..=-1.0).speed(0.5).suffix(" dB"));
            ui.label("Retrigger:");
            ui.add(egui::DragValue::new(&mut app.studio_tools.trigger_retrigger_ms).range(10.0..=250.0).speed(1.0).suffix(" ms"));
            ui.label("HPF:");
            ui.add(egui::DragValue::new(&mut app.studio_tools.trigger_hpf_hz).range(20.0..=4000.0).speed(10.0).suffix(" Hz"));
            ui.label("LPF:");
            ui.add(egui::DragValue::new(&mut app.studio_tools.trigger_lpf_hz).range(500.0..=20000.0).speed(50.0).suffix(" Hz"));
            ui.label("Target Note:");
            egui::ComboBox::from_id_salt("drum-trigger-note").width(115.0).selected_text(format!("Note {}", app.studio_tools.trigger_pitch)).show_ui(
                ui,
                |ui| {
                    for (p, lbl) in [
                        (36u8, "36 - Kick"),
                        (38, "38 - Snare"),
                        (40, "40 - Snare Rim"),
                        (48, "48 - High Tom"),
                        (45, "45 - Mid Tom"),
                        (43, "43 - Floor Tom"),
                    ] {
                        if ui.selectable_label(app.studio_tools.trigger_pitch == p, lbl).clicked() {
                            app.studio_tools.trigger_pitch = p;
                        }
                    }
                },
            );
            if ui.button("Extract MIDI Triggers").clicked() {
                let _ = app.run(
                    "audio.drum_trigger",
                    json!({
                        "threshold_db": app.studio_tools.trigger_thresh_db,
                        "retrigger_ms": app.studio_tools.trigger_retrigger_ms,
                        "pitch": app.studio_tools.trigger_pitch,
                        "hpf_hz": app.studio_tools.trigger_hpf_hz,
                        "lpf_hz": app.studio_tools.trigger_lpf_hz,
                    }),
                );
            }
        });

        ui.add_space(6.0);
        ui.separator();
        ui.heading("Multi-Take Comping (Selected Track)");
        let selected_track = app.engine.session().edit.selected_tracks.first().copied();
        if let Some(tid) = selected_track
            && let Some(tr) = app.engine.session().track(tid)
        {
            let tname = tr.name.clone();
            let active_pl = tr.active_playlist;
            let playlists: Vec<(usize, String, usize)> =
                tr.playlists.iter().enumerate().map(|(idx, pl)| (idx, pl.name.clone(), pl.clips.len())).collect();
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Track: {tname} ({} playlist(s))", playlists.len())).strong());
                ui.label("Crossfade:");
                ui.add(egui::DragValue::new(&mut app.studio_tools.comp_xfade_ms).range(0.0..=50.0).speed(0.5).suffix(" ms"));
                if ui.button("+ New Take Playlist").clicked() {
                    let _ = app.run("track.playlist_new", json!({"track": tid.0}));
                }
            });
            for (idx, pl_name, n_clips) in playlists {
                ui.horizontal(|ui| {
                    let is_act = idx == active_pl;
                    if ui.selectable_label(is_act, format!("#{idx}: {pl_name} ({n_clips} clips)")).clicked() {
                        let _ = app.run("track.playlist_switch", json!({"track": tid.0, "index": idx}));
                    }
                    if idx > 0 && ui.small_button("Promote Edit Selection -> Main").clicked() {
                        let _ = app.run(
                            "track.comp_promote_selection",
                            json!({"track": tid.0, "playlist": idx, "crossfade_ms": app.studio_tools.comp_xfade_ms}),
                        );
                    }
                });
            }
        } else {
            ui.label(RichText::new("Select an audio track to manage takes and promote selections to the Main playlist.").small().color(t.text_dim));
        }
    });
}
