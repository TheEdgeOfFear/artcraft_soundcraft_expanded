//! Local offline speech-to-text (Whisper CLI) and `.srt` / `.lrc` dialogue & lyric parsing,
//! searching, and marker creation.

use super::{CommandSpec, always, bad, str_param};
use crate::{Engine, EngineError, Result, cmd};
use craft_audio::AudioBuffer;
use serde_json::{Value, json};
use soundcraft_model::TrackId;

/// One timestamped dialogue or lyric segment aligned to the session timeline.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TranscriptSegment {
    pub start_sec: f64,
    pub end_sec: f64,
    pub text: String,
    pub track_name: String,
}

pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        noundo
        "audio.transcribe_local",
        "Transcribe Track (Local Whisper)...",
        ["AudioSuite"],
        None,
        "{track?, whisper_bin?, model_path?} — runs a local offline Whisper binary on the selected audio clip and returns timestamped segments",
        always,
        transcribe_local
    )]
}

/// Parses SubRip (`.srt`) text into [`TranscriptSegment`]s offset by `base_sec`.
pub fn parse_srt(srt: &str, base_sec: f64, track_name: &str) -> Vec<TranscriptSegment> {
    let mut out = Vec::new();
    let normalized = srt.replace("\r\n", "\n");
    for block in normalized.split("\n\n") {
        let mut lines = block.lines().map(str::trim).filter(|l| !l.is_empty());
        let Some(first) = lines.next() else { continue };
        let time_line = if first.contains("-->") {
            first
        } else {
            match lines.next() {
                Some(l) if l.contains("-->") => l,
                _ => continue,
            }
        };
        let Some((a, b)) = time_line.split_once("-->") else { continue };
        let (Some(start), Some(end)) = (parse_srt_time(a.trim()), parse_srt_time(b.trim())) else { continue };
        let text: String = lines.collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            out.push(TranscriptSegment { start_sec: base_sec + start, end_sec: base_sec + end.max(start), text, track_name: track_name.to_string() });
        }
    }
    out
}

/// Parses synchronized lyric (`.lrc`) text (`[mm:ss.xx] line`) into [`TranscriptSegment`]s.
pub fn parse_lrc(lrc: &str, base_sec: f64, track_name: &str) -> Vec<TranscriptSegment> {
    let mut raw: Vec<(f64, String)> = Vec::new();
    for line in lrc.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix('[') else { continue };
        let Some((ts, lyric)) = rest.split_once(']') else { continue };
        let Some((mm, ss)) = ts.split_once(':') else { continue };
        let (Ok(m), Ok(s)) = (mm.trim().parse::<f64>(), ss.trim().parse::<f64>()) else { continue };
        let text = lyric.trim().to_string();
        if !text.is_empty() {
            raw.push((base_sec + m * 60.0 + s, text));
        }
    }
    raw.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::with_capacity(raw.len());
    for (i, (start, text)) in raw.iter().enumerate() {
        let end = raw.get(i + 1).map_or(start + 3.0, |(next, _)| (*next).max(*start));
        out.push(TranscriptSegment { start_sec: *start, end_sec: end, text: text.clone(), track_name: track_name.to_string() });
    }
    out
}

/// Formats segments back into standard SubRip (`.srt`) text.
pub fn format_srt(segments: &[TranscriptSegment]) -> String {
    let mut out = String::new();
    for (i, seg) in segments.iter().enumerate() {
        out.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1, fmt_srt_time(seg.start_sec), fmt_srt_time(seg.end_sec), seg.text));
    }
    out
}

fn parse_srt_time(s: &str) -> Option<f64> {
    let s = s.split_whitespace().next()?;
    let (hms, ms_str) = s.split_once(',').or_else(|| s.split_once('.'))?;
    let mut parts = hms.split(':');
    let h: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let sec: f64 = parts.next()?.parse().ok()?;
    let ms: f64 = ms_str.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + sec + ms / 1000.0)
}

fn fmt_srt_time(sec: f64) -> String {
    let total_ms = (sec.max(0.0) * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let s = (total_ms / 1000) % 60;
    let m = (total_ms / 60_000) % 60;
    let h = total_ms / 3_600_000;
    format!("{h:02}:{m:02}:{s:02},{ms:03}")
}

/// Runs a local offline Whisper binary (`whisper-cli` / `whisper`) on `planar` audio and returns
/// timestamped [`TranscriptSegment`]s.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_local_whisper(
    planar: &[Vec<f32>],
    sr: u32,
    base_sec: f64,
    track_name: &str,
    whisper_bin: &str,
    model_path: Option<&str>,
) -> Result<Vec<TranscriptSegment>> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let work_dir = std::env::temp_dir().join(format!("soundcraft-whisper-{stamp}"));
    std::fs::create_dir_all(&work_dir).map_err(|err| EngineError::Io(err.to_string()))?;
    let in_wav = work_dir.join("clip.wav");

    // Mix down to mono 16-bit WAV for universal Whisper compatibility.
    let len = planar.first().map_or(0, Vec::len);
    let mut mono = vec![0.0f32; len];
    if planar.len() >= 2 {
        for i in 0..len {
            mono[i] = 0.5 * (planar[0][i] + planar[1][i]);
        }
    } else if let Some(ch0) = planar.first() {
        mono.copy_from_slice(ch0);
    }
    let opts = craft_audio::EncodeOptions::new(craft_audio::EncodeFormat::Wav).with_bit_depth(craft_audio::BitDepth::Int16);
    let wav_bytes =
        craft_audio::encode(&AudioBuffer { sample_rate: sr, channels: vec![mono] }, &opts).map_err(|err| EngineError::Io(err.to_string()))?;
    std::fs::write(&in_wav, &wav_bytes).map_err(|err| EngineError::Io(err.to_string()))?;

    let mut cmd = std::process::Command::new(whisper_bin);
    let out_prefix = work_dir.join("out");
    if let Some(model) = model_path.filter(|m| !m.trim().is_empty()) {
        // whisper.cpp CLI style: whisper-cli -m <model> -f <wav> -osrt -of <prefix>
        cmd.arg("-m").arg(model).arg("-f").arg(&in_wav).arg("-osrt").arg("-of").arg(&out_prefix);
    } else {
        // Python openai-whisper / faster-whisper CLI style: whisper <wav> --output_format srt --output_dir <dir>
        cmd.arg(&in_wav).arg("--output_format").arg("srt").arg("--output_dir").arg(&work_dir);
    }
    let output = cmd.output().map_err(|err| {
        let _ = std::fs::remove_dir_all(&work_dir);
        bad(
            "audio.transcribe_local",
            format!("could not launch local `{whisper_bin}` ({err}). Install whisper.cpp (`whisper-cli`) or Python `whisper`, or import an .srt/.lrc file."),
        )
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let _ = std::fs::remove_dir_all(&work_dir);
        return Err(bad("audio.transcribe_local", format!("`{whisper_bin}` failed: {}", stderr.trim())));
    }

    let srt_a = out_prefix.with_extension("srt");
    let srt_b = work_dir.join("clip.srt");
    let srt_text = if srt_a.exists() {
        std::fs::read_to_string(&srt_a).unwrap_or_default()
    } else if srt_b.exists() {
        std::fs::read_to_string(&srt_b).unwrap_or_default()
    } else {
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let _ = std::fs::remove_dir_all(&work_dir);
    Ok(parse_srt(&srt_text, base_sec, track_name))
}

#[cfg(target_arch = "wasm32")]
pub fn run_local_whisper(_: &[Vec<f32>], _: u32, _: f64, _: &str, _: &str, _: Option<&str>) -> Result<Vec<TranscriptSegment>> {
    Err(bad("audio.transcribe_local", "local Whisper CLI is unavailable in the browser"))
}

fn transcribe_local(e: &mut Engine, p: &Value) -> Result<Value> {
    let track_opt = p.get("track").and_then(Value::as_u64).map(TrackId);
    let bin = str_param(p, "whisper_bin").unwrap_or("whisper-cli");
    let model = str_param(p, "model_path");
    let (clip_name, clip_start, planar, sr) = super::stems::extract_target_clip_audio(e, track_opt)?;
    let base_sec = e.session().sample_rate.seconds(clip_start);
    let segments = run_local_whisper(&planar, sr, base_sec, &clip_name, bin, model)?;
    Ok(json!({"segments": segments, "count": segments.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_srt_and_lrc_and_round_trips() {
        let srt = "1\n00:00:01,500 --> 00:00:04,250\nHello world\n\n2\n00:00:05,000 --> 00:00:07,000\nSecond line\n";
        let segs = parse_srt(srt, 10.0, "Vox");
        assert_eq!(segs.len(), 2);
        assert!((segs[0].start_sec - 11.5).abs() < 1e-3);
        assert_eq!(segs[0].text, "Hello world");
        let back = format_srt(&segs);
        assert!(back.contains("00:00:11,500 --> 00:00:14,250"));

        let lrc = "[00:12.50] First chorus line\n[00:16.00] Second chorus line\n";
        let lsegs = parse_lrc(lrc, 0.0, "Lead");
        assert_eq!(lsegs.len(), 2);
        assert!((lsegs[0].start_sec - 12.5).abs() < 1e-3);
        assert!((lsegs[0].end_sec - 16.0).abs() < 1e-3);
    }
}
