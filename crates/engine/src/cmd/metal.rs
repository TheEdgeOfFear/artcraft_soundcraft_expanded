//! Heavy Metal & Guitar Production commands:
//! - `mix.insert_sidechain`: assign/clear an external sidechain key bus on any insert slot
//! - `audio.drum_trigger`: audio-to-MIDI transient drum replacer / trigger
//! - `track.comp_promote_selection`: promote a take selection onto the main playlist with crossfades
//! - `session.metal_template`: 1-click heavy metal & guitar routing templates

use super::stems::extract_target_clip_audio;
use super::{CommandSpec, always, bad, f32_or, has_tracks, i64_or, range_param, str_param, track_param};
use crate::{Engine, Result, cmd};
use serde_json::{Value, json};
use soundcraft_dsp::biquad::{Biquad, FilterType};
use soundcraft_dsp::db_to_gain;
use soundcraft_midi::{Note, Sequence};
use soundcraft_model::{ChannelFormat, Clip, ClipContent, Fade, FadeShape, Insert, Route, SendSlot, TrackKind};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "mix.insert_sidechain",
            "Set Insert Sidechain Key",
            ["Track"],
            None,
            "{track, slot, bus?: id|name|null} — routes a bus as the external sidechain key for an insert plugin",
            has_tracks,
            set_insert_sidechain
        ),
        cmd!(
            "audio.drum_trigger",
            "Drum Trigger (Audio to MIDI)...",
            ["AudioSuite"],
            None,
            "{track?, threshold_db?: -22, retrigger_ms?: 35, pitch?: 36, hpf_hz?: 40, lpf_hz?: 12000} — detects drum transients and creates a velocity-scaled MIDI trigger track",
            has_tracks,
            drum_trigger
        ),
        cmd!(
            "track.comp_promote_selection",
            "Promote Take Selection to Main",
            ["Edit"],
            None,
            "{track?, playlist: index, crossfade_ms?: 5, start?, end?} — promotes the edit selection from a take playlist onto the main playlist with automatic equal-power crossfades",
            has_tracks,
            comp_promote_selection
        ),
        cmd!(
            "session.metal_template",
            "Create Guitar / Metal Routing Template...",
            ["Track"],
            None,
            "{preset: quad_guitars|split_bass|metal_drums|guitar_reamp_di} — builds a ready-to-track heavy metal / guitar rig",
            always,
            metal_template
        ),
    ]
}

fn set_insert_sidechain(e: &mut Engine, p: &Value) -> Result<Value> {
    let tid = track_param(e, "mix.insert_sidechain", p, "track")?
        .or_else(|| e.session().edit.selected_tracks.first().copied())
        .ok_or_else(|| bad("mix.insert_sidechain", "`track` is required"))?;
    let slot = usize::try_from(i64_or(p, "slot", 0).max(0)).unwrap_or(0);
    let key = format!("sidechain.{}.{slot}", tid.0);

    let bus_val = p.get("bus");
    if bus_val.is_none() || bus_val.is_some_and(Value::is_null) {
        e.session_mut().edit.values.remove(&key);
        e.message("Sidechain key cleared");
        return Ok(json!({ "track": tid.0, "slot": slot, "bus": Value::Null }));
    }

    let bid = {
        let s = e.session();
        if let Some(n) = bus_val.and_then(Value::as_u64) {
            s.bus(soundcraft_model::BusId(n)).map(|b| b.id)
        } else if let Some(name) = bus_val.and_then(Value::as_str) {
            s.busses.iter().find(|b| b.name.eq_ignore_ascii_case(name)).map(|b| b.id)
        } else {
            None
        }
    }
    .ok_or_else(|| bad("mix.insert_sidechain", "sidechain `bus` not found"))?;

    e.session_mut().edit.values.insert(key, bid.0 as f64);
    e.message(format!("Sidechain key set to Bus {}", bid.0));
    Ok(json!({ "track": tid.0, "slot": slot, "bus": bid.0 }))
}

fn drum_trigger(e: &mut Engine, p: &Value) -> Result<Value> {
    let tid = track_param(e, "audio.drum_trigger", p, "track")?;
    let threshold_db = f32_or(p, "threshold_db", -22.0).clamp(-60.0, -1.0);
    let retrigger_ms = f32_or(p, "retrigger_ms", 35.0).clamp(10.0, 500.0);
    let pitch = i64_or(p, "pitch", 36).clamp(0, 127) as u8;
    let hpf_hz = f32_or(p, "hpf_hz", 40.0).clamp(20.0, 8000.0);
    let lpf_hz = f32_or(p, "lpf_hz", 12000.0).clamp(200.0, 20000.0);

    let (name, clip_start, planar, sr_u32) = extract_target_clip_audio(e, tid)?;
    let sr = (sr_u32.max(8_000)) as f32;
    let frames = planar.first().map_or(0, Vec::len);
    if frames == 0 {
        return Err(bad("audio.drum_trigger", "audio clip is empty"));
    }

    // Mix down to mono and bandpass-filter to isolate the target drum shell
    let chs = planar.len().max(1) as f32;
    let mut mono = vec![0.0_f32; frames];
    for ch in &planar {
        for (dst, &s) in mono.iter_mut().zip(ch.iter()) {
            *dst += s / chs;
        }
    }
    let mut hpf = Biquad::design(FilterType::HighPass, hpf_hz, 0.707, 0.0, sr);
    let mut lpf = Biquad::design(FilterType::LowPass, lpf_hz.max(hpf_hz + 50.0), 0.707, 0.0, sr);
    for s in &mut mono {
        *s = lpf.process_sample(hpf.process_sample(*s));
    }

    let thresh = db_to_gain(threshold_db);
    let retrigger_samples = ((retrigger_ms * 0.001 * sr).round() as usize).max(1);
    let peak_win = ((0.006 * sr).round() as usize).max(16);

    // Detect sharp onsets above threshold with retrigger holdoff
    let mut hits: Vec<(usize, f32)> = Vec::new();
    let mut fast_env = 0.0_f32;
    let mut slow_env = 0.0_f32;
    let fast_rel = (-1.0 / (0.003 * sr)).exp();
    let slow_rel = (-1.0 / (0.045 * sr)).exp();
    let mut i = 0usize;
    while i < frames {
        let mag = mono.get(i).copied().unwrap_or(0.0).abs();
        fast_env = if mag > fast_env { mag } else { fast_rel * fast_env + (1.0 - fast_rel) * mag };
        slow_env = if mag > slow_env { 0.92 * slow_env + 0.08 * mag } else { slow_rel * slow_env + (1.0 - slow_rel) * mag };
        if mag >= thresh && fast_env > slow_env * 1.35 {
            // Measure peak over a 6 ms attack window for accurate hit velocity
            let end = (i + peak_win).min(frames);
            let mut peak = mag;
            for &s in mono.get(i..end).unwrap_or(&[]) {
                peak = peak.max(s.abs());
            }
            hits.push((i, peak));
            // Advance past retrigger holdoff while updating slow envelope
            let skip_to = (i + retrigger_samples).min(frames);
            for &s in mono.get(i..skip_to).unwrap_or(&[]) {
                let a = s.abs();
                slow_env = slow_rel * slow_env + (1.0 - slow_rel) * a;
                fast_env = fast_rel * fast_env + (1.0 - fast_rel) * a;
            }
            i = skip_to;
        } else {
            i += 1;
        }
    }

    // Build MIDI Sequence with velocity scaled to the loudest hit in the clip
    let max_peak = hits.iter().map(|(_, pk)| *pk).fold(thresh.max(1e-4), f32::max);
    let s_ref = e.session();
    let sr_val = s_ref.sample_rate;
    let clip_start_tick = s_ref.tempo.samples_to_ticks(clip_start, sr_val);
    let note_len_ticks = 120i64; // 1/8 of a quarter note (32nd-ish trigger pulse)
    let mut seq = Sequence::default();
    for (sample_off, pk) in &hits {
        let abs_sample = clip_start.saturating_add(*sample_off as i64);
        let abs_tick = s_ref.tempo.samples_to_ticks(abs_sample, sr_val);
        let rel_tick = abs_tick.saturating_sub(clip_start_tick).max(0);
        let norm = ((*pk / max_peak).clamp(0.05, 1.0)).powf(0.75);
        let vel = ((norm * 127.0).round() as i32).clamp(16, 127) as u8;
        seq.notes.push(Note {
            pitch,
            velocity: vel,
            release_velocity: 64,
            channel: 9, // GM Drum channel 10 (0-based 9)
            start: rel_tick,
            length: note_len_ticks,
        });
    }

    let midi_track_name = format!("{name} Trigger MIDI");
    let midi_tid = e.session_mut().add_track(TrackKind::Midi, ChannelFormat::Stereo, Some(&midi_track_name));
    let cid = e.session_mut().new_clip_id();
    let clip = Clip::midi(cid, format!("{name} Hits"), clip_start, frames as i64, seq);
    if let Some(pl) = e.session_mut().track_mut(midi_tid).and_then(|t| t.playlist_mut()) {
        pl.clips.push(clip);
    }
    e.message(format!("Drum Trigger: {} hits extracted to `{midi_track_name}` (MIDI note {pitch})", hits.len()));
    Ok(json!({
        "track": midi_tid.0,
        "name": midi_track_name,
        "hits": hits.len(),
        "pitch": pitch,
    }))
}

fn comp_promote_selection(e: &mut Engine, p: &Value) -> Result<Value> {
    let tid = track_param(e, "track.comp_promote_selection", p, "track")?
        .or_else(|| e.session().edit.selected_tracks.first().copied())
        .ok_or_else(|| bad("track.comp_promote_selection", "select a track first"))?;
    let pl_idx = usize::try_from(i64_or(p, "playlist", 1).max(0)).unwrap_or(1);
    if pl_idx == 0 {
        return Err(bad("track.comp_promote_selection", "`playlist` must be >= 1 (0 is the main playlist)"));
    }
    let range = range_param(e, "track.comp_promote_selection", p)?;
    if range.is_empty() {
        return Err(bad("track.comp_promote_selection", "make a non-empty edit selection first"));
    }
    let xfade_ms = f32_or(p, "crossfade_ms", 5.0).clamp(0.0, 100.0);
    let sr = e.session().sample_rate.as_f64();
    let xfade_samples = ((f64::from(xfade_ms) * 0.001 * sr).round() as i64).min(range.len() / 2);

    // Gather overlapping slices from the source take playlist
    let slices: Vec<Clip> = {
        let s = e.session();
        let tr = s.track(tid).ok_or_else(|| bad("track.comp_promote_selection", "track not found"))?;
        let src_pl = tr.playlists.get(pl_idx).ok_or_else(|| bad("track.comp_promote_selection", format!("playlist {pl_idx} does not exist")))?;
        let mut out = Vec::new();
        for c in &src_pl.clips {
            let r = c.range();
            let ov_start = r.start.max(range.start);
            let ov_end = r.end.min(range.end);
            if ov_end <= ov_start {
                continue;
            }
            let mut copy = c.clone();
            let delta = ov_start - c.start;
            copy.start = ov_start;
            copy.length = ov_end - ov_start;
            if let ClipContent::Audio { offset, .. } = &mut copy.content {
                *offset = offset.saturating_add(delta);
            }
            if xfade_samples > 0 {
                copy.fade_in = Fade { len: xfade_samples.min(copy.length / 2), shape: FadeShape::EqualPower, curvature: 0.0 };
                copy.fade_out = Fade { len: xfade_samples.min(copy.length / 2), shape: FadeShape::EqualPower, curvature: 0.0 };
            }
            out.push(copy);
        }
        out
    };

    if slices.is_empty() {
        return Err(bad("track.comp_promote_selection", "source take playlist has no audio in the selection"));
    }

    // Allocate fresh ClipIds for promoted slices and split/clear overlapping clips on main playlist (0)
    let mut new_clips = Vec::with_capacity(slices.len());
    for mut c in slices {
        c.id = e.session_mut().new_clip_id();
        new_clips.push(c);
    }

    let mut replacement_main: Vec<Clip> = Vec::new();
    let existing_main = e.session().track(tid).and_then(|t| t.playlists.first()).map(|pl| pl.clips.clone()).unwrap_or_default();

    for c in existing_main {
        let r = c.range();
        if r.end <= range.start || r.start >= range.end {
            replacement_main.push(c);
            continue;
        }
        // Keep left remainder before range.start
        if r.start < range.start {
            let mut left = c.clone();
            left.length = range.start - r.start;
            if xfade_samples > 0 {
                left.fade_out = Fade { len: xfade_samples.min(left.length / 2), shape: FadeShape::EqualPower, curvature: 0.0 };
            }
            replacement_main.push(left);
        }
        // Keep right remainder after range.end
        if r.end > range.end {
            let mut right = c.clone();
            right.id = e.session_mut().new_clip_id();
            let cut = range.end - r.start;
            right.start = range.end;
            right.length = r.end - range.end;
            if let ClipContent::Audio { offset, .. } = &mut right.content {
                *offset = offset.saturating_add(cut);
            }
            if xfade_samples > 0 {
                right.fade_in = Fade { len: xfade_samples.min(right.length / 2), shape: FadeShape::EqualPower, curvature: 0.0 };
            }
            replacement_main.push(right);
        }
    }

    let promoted = new_clips.len();
    replacement_main.extend(new_clips);
    replacement_main.sort_by_key(|c| c.start);

    if let Some(tr) = e.session_mut().track_mut(tid) {
        if let Some(main_pl) = tr.playlists.first_mut() {
            main_pl.clips = replacement_main;
        }
        tr.active_playlist = 0;
    }

    e.message(format!("Promoted {promoted} take slice(s) from playlist {pl_idx} to Main with {xfade_ms:.1} ms crossfade"));
    Ok(json!({ "track": tid.0, "promoted": promoted, "crossfade_ms": xfade_ms }))
}

fn metal_template(e: &mut Engine, p: &Value) -> Result<Value> {
    let preset = str_param(p, "preset").unwrap_or("quad_guitars");
    let mut created: Vec<u64> = Vec::new();
    match preset {
        "quad_guitars" => {
            let s = e.session_mut();
            let bus = s.add_bus("Guitars Bus", ChannelFormat::Stereo);
            let configs = [("Rhythm L 100", -1.0_f32), ("Rhythm R 100", 1.0_f32), ("Rhythm L 80", -0.8_f32), ("Rhythm R 80", 0.8_f32)];
            for (name, pan) in configs {
                let tid = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
                if let Some(tr) = s.track_mut(tid) {
                    tr.mixer.output = Route::Bus(bus);
                    tr.mixer.pan = vec![pan];
                    tr.mixer.inserts[0] = Some(Insert::new("metal_gate"));
                    tr.mixer.inserts[1] = Some(Insert::new("neural_amp"));
                    tr.mixer.inserts[2] = Some(Insert::new("cab_ir"));
                }
                created.push(tid.0);
            }
            let aux = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Guitars Bus"));
            if let Some(tr) = s.track_mut(aux) {
                tr.mixer.input = Route::Bus(bus);
                tr.mixer.output = Route::Main;
                tr.mixer.inserts[0] = Some(Insert::new("eq_7band"));
                tr.mixer.inserts[1] = Some(Insert::new("compressor"));
                let mut align = Insert::new("phase_align");
                align.params.insert("mono_below_hz".into(), 100.0);
                tr.mixer.inserts[2] = Some(align);
            }
            created.push(aux.0);
            e.message("Created Quad-Tracked Metal Guitars rig (4 NeuralAmp+CabIR tracks -> Guitars Bus)");
        }
        "split_bass" => {
            let s = e.session_mut();
            let bus = s.add_bus("Bass Bus", ChannelFormat::Stereo);
            let di = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Bass Clean Low"));
            if let Some(tr) = s.track_mut(di) {
                tr.mixer.output = Route::Bus(bus);
                tr.mixer.inserts[0] = Some(Insert::new("eq_7band"));
                tr.mixer.inserts[1] = Some(Insert::new("compressor"));
            }
            let grit = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Bass Grit High"));
            if let Some(tr) = s.track_mut(grit) {
                tr.mixer.output = Route::Bus(bus);
                tr.mixer.inserts[0] = Some(Insert::new("metal_gate"));
                tr.mixer.inserts[1] = Some(Insert::new("neural_amp"));
                tr.mixer.inserts[2] = Some(Insert::new("phase_align"));
            }
            let aux = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Bass Bus"));
            if let Some(tr) = s.track_mut(aux) {
                tr.mixer.input = Route::Bus(bus);
                tr.mixer.output = Route::Main;
                tr.mixer.inserts[0] = Some(Insert::new("compressor"));
            }
            created.extend([di.0, grit.0, aux.0]);
            e.message("Created Split Metal Bass rig (Clean Low + Grit High -> Bass Bus)");
        }
        "metal_drums" => {
            let s = e.session_mut();
            let drums_bus = s.add_bus("Drums Bus", ChannelFormat::Stereo);
            let crush_bus = s.add_bus("Drum Crush Bus", ChannelFormat::Stereo);
            let kit = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Metal Drums"));
            if let Some(tr) = s.track_mut(kit) {
                tr.instrument = Some(Insert::new("drum_synth"));
                tr.mixer.output = Route::Bus(drums_bus);
                let mut send = SendSlot::new(Route::Bus(crush_bus));
                send.level_db = -6.0;
                tr.mixer.sends[0] = Some(send);
            }
            let crush = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Drum Parallel Crush"));
            if let Some(tr) = s.track_mut(crush) {
                tr.mixer.input = Route::Bus(crush_bus);
                tr.mixer.output = Route::Bus(drums_bus);
                tr.mixer.volume_db = -8.0;
                let mut comp = Insert::new("compressor");
                comp.params.insert("threshold".into(), -28.0);
                comp.params.insert("ratio".into(), 10.0);
                tr.mixer.inserts[0] = Some(comp);
                tr.mixer.inserts[1] = Some(Insert::new("saturator"));
            }
            let master = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Drums Master"));
            if let Some(tr) = s.track_mut(master) {
                tr.mixer.input = Route::Bus(drums_bus);
                tr.mixer.output = Route::Main;
                tr.mixer.inserts[0] = Some(Insert::new("eq_7band"));
                tr.mixer.inserts[1] = Some(Insert::new("maximizer"));
            }
            created.extend([kit.0, crush.0, master.0]);
            e.message("Created Metal Drum Kit + Parallel Crush Bus");
        }
        "guitar_reamp_di" => {
            let s = e.session_mut();
            let di_bus = s.add_bus("DI Key Bus", ChannelFormat::Stereo);
            let di = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Guitar DI (Clean)"));
            if let Some(tr) = s.track_mut(di) {
                tr.mixer.output = Route::Bus(di_bus);
                tr.mixer.inserts[0] = Some(Insert::new("tuner"));
            }
            let amp = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Guitar Amp (DI-Keyed Gate)"));
            if let Some(tr) = s.track_mut(amp) {
                tr.mixer.input = Route::Bus(di_bus);
                tr.mixer.output = Route::Main;
                tr.mixer.inserts[0] = Some(Insert::new("neural_amp"));
                tr.mixer.inserts[1] = Some(Insert::new("cab_ir"));
                let mut gate = Insert::new("metal_gate");
                gate.params.insert("sidechain".into(), 1.0);
                tr.mixer.inserts[2] = Some(gate);
            }
            s.edit.values.insert(format!("sidechain.{}.2", amp.0), di_bus.0 as f64);
            created.extend([di.0, amp.0]);
            e.message("Created Guitar DI + Re-Amp Pair with DI-Keyed Post-Amp MetalGate");
        }
        other => {
            return Err(bad("session.metal_template", format!("unknown preset `{other}`")));
        }
    }
    Ok(json!({ "preset": preset, "tracks": created }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_audio::AudioBuffer;
    use soundcraft_model::{FileFormat, Playlist};
    use soundcraft_time::Range;

    #[test]
    fn drum_trigger_detects_transients_and_creates_midi_track() {
        let mut e = Engine::default();
        let tid = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Kick"));
        let mut samples = vec![0.0_f32; 48_000];
        // Three sharp drum hits at 0.1s, 0.4s, 0.7s
        for &pos in &[4_800usize, 19_200, 33_600] {
            for k in 0..400 {
                let env = (-((k as f32) / 90.0)).exp();
                samples[pos + k] = 0.8 * env * ((k as f32) * 0.15).sin();
            }
        }
        let sid =
            crate::io::add_source(e.session_mut(), "kick.wav", AudioBuffer { sample_rate: 48_000, channels: vec![samples] }, None, FileFormat::Wav);
        let cid = e.session_mut().new_clip_id();
        e.session_mut().track_mut(tid).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(cid, "Kick", sid, 0, 0, 48_000));

        let res = e.execute("audio.drum_trigger", &json!({"track": tid.0, "pitch": 36, "threshold_db": -24.0})).unwrap();
        assert_eq!(res["hits"].as_u64(), Some(3));
        assert_eq!(res["pitch"].as_u64(), Some(36));
    }

    #[test]
    fn comp_promote_selection_splices_with_crossfades() {
        let mut e = Engine::default();
        let tid = e.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Lead Gtr"));
        let sid_main = crate::io::add_source(
            e.session_mut(),
            "main.wav",
            AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.1; 48_000]] },
            None,
            FileFormat::Wav,
        );
        let sid_take = crate::io::add_source(
            e.session_mut(),
            "take2.wav",
            AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 48_000]] },
            None,
            FileFormat::Wav,
        );
        let c1 = e.session_mut().new_clip_id();
        let c2 = e.session_mut().new_clip_id();
        {
            let tr = e.session_mut().track_mut(tid).unwrap();
            tr.playlists[0].clips.push(Clip::audio(c1, "Main", sid_main, 0, 0, 48_000));
            let mut pl2 = Playlist::new("Take 2");
            pl2.clips.push(Clip::audio(c2, "Take 2", sid_take, 0, 0, 48_000));
            tr.playlists.push(pl2);
        }
        e.session_mut().edit.selected_tracks = vec![tid];
        e.session_mut().edit.selection = Range::new(10_000, 20_000);

        let res = e.execute("track.comp_promote_selection", &json!({"playlist": 1, "crossfade_ms": 5.0})).unwrap();
        assert_eq!(res["promoted"].as_u64(), Some(1));
        let clips = &e.session().track(tid).unwrap().playlists[0].clips;
        assert_eq!(clips.len(), 3, "main clip should split into left, promoted take, right");
        assert_eq!(clips[1].start, 10_000);
        assert_eq!(clips[1].length, 10_000);
        assert!(clips[1].fade_in.len > 0 && clips[1].fade_out.len > 0);
    }

    #[test]
    fn metal_templates_build_all_four_presets() {
        for preset in ["quad_guitars", "split_bass", "metal_drums", "guitar_reamp_di"] {
            let mut e = Engine::default();
            let res = e.execute("session.metal_template", &json!({"preset": preset})).unwrap();
            assert!(!res["tracks"].as_array().unwrap().is_empty(), "{preset} created no tracks");
        }
    }
}
