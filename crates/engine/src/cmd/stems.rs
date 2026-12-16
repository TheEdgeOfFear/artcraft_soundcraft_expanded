//! Local offline stem separation (`audio.separate_stems`) and multi-plugin FX Chains
//! (`mix.fx_chain_save`, `mix.fx_chain_load`).

use super::{CommandSpec, bad, has_selection, has_tracks, str_param, tracks_required};
use crate::{Engine, EngineError, Result, cmd};
use craft_audio::AudioBuffer;
use serde_json::{Value, json};
use soundcraft_model::{ChannelFormat, Clip, ClipContent, FileFormat, Insert, TrackId, TrackKind};

const FX_CHAIN_FORMAT: &str = "soundcraft-fx-chain";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "audio.separate_stems",
            "Separate Stems (Local)...",
            ["AudioSuite"],
            None,
            "{track?, mode?: builtin|demucs, demucs_bin?, model?: htdemucs|htdemucs_6s} — splits an audio clip/track locally into Vocals, Drums, Bass and Other tracks",
            has_tracks,
            separate_stems
        ),
        cmd!(
            noundo
            "mix.fx_chain_save",
            "Save FX Chain...",
            ["Track"],
            None,
            "{path, track?} — saves a track's insert plugin chain (plugins, parameters and states) to JSON",
            has_selection,
            save_fx_chain
        ),
        cmd!(
            "mix.fx_chain_load",
            "Load FX Chain...",
            ["Track"],
            None,
            "{path, tracks?} — loads a saved insert plugin chain onto the target track(s)",
            has_selection,
            load_fx_chain
        ),
    ]
}

/// Resolves the first audio clip on the target (or selected) audio track and extracts its planar
/// f32 audio slice + timeline start position + name.
pub fn extract_target_clip_audio(e: &Engine, track_opt: Option<TrackId>) -> Result<(String, i64, Vec<Vec<f32>>, u32)> {
    let s = e.session();
    let tid = track_opt
        .or_else(|| s.edit.selected_tracks.iter().copied().find(|id| s.track(*id).is_some_and(|t| t.kind == TrackKind::Audio)))
        .or_else(|| s.tracks.iter().find(|t| t.kind == TrackKind::Audio && !t.clips().is_empty()).map(|t| t.id))
        .ok_or_else(|| bad("audio.separate_stems", "select an audio track with a clip"))?;
    let tr = s.track(tid).ok_or_else(|| bad("audio.separate_stems", "track not found"))?;
    let clip = tr
        .clips()
        .iter()
        .find(|c| s.edit.selected_clips.contains(&c.id) && c.is_audio())
        .or_else(|| tr.clips().iter().find(|c| c.is_audio()))
        .ok_or_else(|| bad("audio.separate_stems", format!("track `{}` has no audio clip", tr.name)))?;
    let ClipContent::Audio { source, offset } = &clip.content else {
        return Err(bad("audio.separate_stems", "clip has no audio"));
    };
    let len = usize::try_from(clip.length.max(0)).unwrap_or(0);
    if len == 0 {
        return Err(bad("audio.separate_stems", "audio clip is empty"));
    }
    let src_audio = s.pool.get(*source).ok_or_else(|| bad("audio.separate_stems", "source audio is not loaded"))?;
    let off = usize::try_from((*offset).max(0)).unwrap_or(0);
    let ch_count = src_audio.buffer.channels.len().clamp(1, 2);
    let mut planar = vec![vec![0.0f32; len]; ch_count];
    for (c, dst) in planar.iter_mut().enumerate().take(ch_count) {
        if let Some(ch_data) = src_audio.channel(c) {
            let end = (off + len).min(ch_data.len());
            if off < end {
                let n = end - off;
                dst[..n].copy_from_slice(&ch_data[off..end]);
            }
        }
    }
    Ok((clip.name.clone(), clip.start, planar, src_audio.buffer.sample_rate))
}

fn separate_stems(e: &mut Engine, p: &Value) -> Result<Value> {
    let track_opt = p.get("track").and_then(Value::as_u64).map(TrackId);
    let mode = str_param(p, "mode").unwrap_or("builtin");
    let (base_name, clip_start, planar, sr) = extract_target_clip_audio(e, track_opt)?;

    if mode.eq_ignore_ascii_case("demucs") {
        let bin = str_param(p, "demucs_bin").unwrap_or("demucs");
        let model = str_param(p, "model").unwrap_or("htdemucs");
        return separate_with_demucs(e, &base_name, clip_start, &planar, sr, bin, model);
    }

    let separated = soundcraft_dsp::stems::separate_4_stems(&planar, sr as f32);
    let fmt = if planar.len() >= 2 { ChannelFormat::Stereo } else { ChannelFormat::Mono };
    let stem_list: [(&str, Vec<Vec<f32>>); 4] =
        [("Vocals", separated.vocals), ("Drums", separated.drums), ("Bass", separated.bass), ("Other", separated.other)];
    let mut created = Vec::new();
    for (label, channels) in stem_list {
        let frames = channels.first().map_or(0, Vec::len);
        let track_name = format!("{base_name} - {label}");
        let s = e.session_mut();
        let tid = s.add_track(TrackKind::Audio, fmt, Some(&track_name));
        let src_id = crate::io::add_source(s, &track_name, AudioBuffer { sample_rate: sr, channels }, None, FileFormat::Wav);
        let cid = s.new_clip_id();
        crate::edit::place_clip(s, tid, Clip::audio(cid, &track_name, src_id, 0, clip_start, i64::try_from(frames).unwrap_or(0)));
        created.push(json!({"name": track_name, "track": tid.0, "clip": cid.0}));
    }
    Ok(json!({"mode": "builtin", "stems": created}))
}

#[cfg(not(target_arch = "wasm32"))]
fn separate_with_demucs(e: &mut Engine, base_name: &str, clip_start: i64, planar: &[Vec<f32>], sr: u32, bin: &str, model: &str) -> Result<Value> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let work_dir = std::env::temp_dir().join(format!("soundcraft-demucs-{stamp}"));
    let in_wav = work_dir.join("input.wav");
    let out_dir = work_dir.join("out");
    std::fs::create_dir_all(&out_dir).map_err(|err| EngineError::Io(err.to_string()))?;

    let opts = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(craft_audio::BitDepth::Float32);
    let wav_bytes =
        craft_audio::encode(&AudioBuffer { sample_rate: sr, channels: planar.to_vec() }, &opts).map_err(|err| EngineError::Io(err.to_string()))?;
    std::fs::write(&in_wav, &wav_bytes).map_err(|err| EngineError::Io(err.to_string()))?;

    let status = std::process::Command::new(bin).arg("-n").arg(model).arg("-o").arg(&out_dir).arg(&in_wav).status().map_err(|err| {
        bad("audio.separate_stems", format!("could not launch local `{bin}` ({err}). Install Demucs locally or use Built-in mode."))
    })?;
    if !status.success() {
        let _ = std::fs::remove_dir_all(&work_dir);
        return Err(bad("audio.separate_stems", format!("`{bin}` exited with status {status}")));
    }

    let stem_dir = out_dir.join(model).join("input");
    let mut created = Vec::new();
    for stem_name in ["vocals", "drums", "bass", "other", "guitar", "piano"] {
        let stem_wav = stem_dir.join(format!("{stem_name}.wav"));
        if !stem_wav.exists() {
            continue;
        }
        let bytes = std::fs::read(&stem_wav).map_err(|err| EngineError::Io(err.to_string()))?;
        let title = format!("{base_name} - {}", capitalize(stem_name));
        let imported = crate::io::import_audio_bytes(e, &title, &bytes, None, None, clip_start)?;
        created.push(json!({"name": title, "imported": imported}));
    }
    let _ = std::fs::remove_dir_all(&work_dir);
    if created.is_empty() {
        return Err(bad("audio.separate_stems", "Demucs completed but produced no recognized stem WAV files"));
    }
    Ok(json!({"mode": "demucs", "model": model, "stems": created}))
}

#[cfg(target_arch = "wasm32")]
fn separate_with_demucs(_: &mut Engine, _: &str, _: i64, _: &[Vec<f32>], _: u32, _: &str, _: &str) -> Result<Value> {
    Err(bad("audio.separate_stems", "local Demucs CLI is unavailable in the browser; use Built-in mode"))
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        None => String::new(),
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct FxChainFile {
    format: String,
    name: String,
    inserts: Vec<Option<Insert>>,
}

fn save_fx_chain(e: &mut Engine, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").ok_or_else(|| bad("mix.fx_chain_save", "`path` required"))?;
    let tid = tracks_required(e, "mix.fx_chain_save", p)?.first().copied().ok_or_else(|| bad("mix.fx_chain_save", "no track"))?;
    let tr = e.session().track(tid).ok_or_else(|| bad("mix.fx_chain_save", "track not found"))?;
    let chain = FxChainFile {
        format: FX_CHAIN_FORMAT.to_string(),
        name: str_param(p, "name").unwrap_or(&tr.name).to_string(),
        inserts: tr.mixer.inserts.clone(),
    };
    let text = serde_json::to_string_pretty(&chain).map_err(|err| EngineError::Io(err.to_string()))?;
    crate::io::write_file(path, text.as_bytes())?;
    let active = chain.inserts.iter().flatten().count();
    Ok(json!({"path": path, "plugins": active}))
}

fn load_fx_chain(e: &mut Engine, p: &Value) -> Result<Value> {
    let path = str_param(p, "path").ok_or_else(|| bad("mix.fx_chain_load", "`path` required"))?;
    let tracks = tracks_required(e, "mix.fx_chain_load", p)?;
    let bytes = crate::io::read_file(path)?;
    let chain: FxChainFile = serde_json::from_slice(&bytes).map_err(|err| bad("mix.fx_chain_load", format!("invalid FX chain: {err}")))?;
    if chain.format != FX_CHAIN_FORMAT {
        return Err(bad("mix.fx_chain_load", "file is not a SoundCraft FX Chain"));
    }
    let s = e.session_mut();
    for tid in &tracks {
        if let Some(tr) = s.track_mut(*tid) {
            for (dst, src) in tr.mixer.inserts.iter_mut().zip(chain.inserts.iter()) {
                *dst = src.clone();
            }
        }
    }
    Ok(json!({"tracks": tracks.len(), "name": chain.name, "plugins": chain.inserts.iter().flatten().count()}))
}
