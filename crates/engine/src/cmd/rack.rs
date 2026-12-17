//! Rack & Beat Workstation engine commands:
//! - `rack.create_instrument`: builds an Instrument Rack track with synth/drum + FX chain
//! - `rack.create_parallel_chains`: builds a parallel audio/instrument rack group feeding a Rack Bus
//! - `rack.set_param`: universal parameter setter for Instrument or Insert (stock, VST3, CLAP)
//! - `rack.commit_pattern`: renders a step sequencer pattern (velocity, chance, ratchet, swing) to a MIDI clip
//! - `rack.midi_generate`: MIDI generators & transformations (euclidean, arp, chords, bassline, humanize, scale snap)
//! - `rack.capture_retrospective`: converts recent live MIDI ring events into a new MIDI clip
//! - `rack.save_preset` / `rack.load_preset`: portable `.scrack.json` Rack presets with plugin state
//! - `rack.commit_scene_recording`: commits a recorded Clip Launcher scene performance to the timeline

use super::clap::plugin_info;
use super::{CommandSpec, always, bad, bool_or, f32_or, has_tracks, i64_or, str_param, track_param};
use crate::{Engine, Result, cmd};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_midi::{Note, Sequence};
use soundcraft_model::{ChannelFormat, Clip, ClipContent, INSERT_SLOTS, Insert, Route, SendSlot, TrackId, TrackKind, b64};
use soundcraft_time::{GridValue, NoteValue, Range, Samples, TICKS_PER_QUARTER};
use std::collections::BTreeMap;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "rack.create_instrument",
            "New Instrument Rack Track",
            ["Track"],
            None,
            "{name?, instrument?: id, fx?: [plugin_id], monitor?: true} — creates an Instrument Rack track with chained plugins",
            always,
            create_instrument
        ),
        cmd!(
            "rack.create_parallel_chains",
            "Create Parallel Rack Chains",
            ["Track"],
            None,
            "{source_track?, name?, chains?: [string], mode?: audio_fx|instrument_layer} — creates parallel rack chains summed to a Rack Master bus",
            always,
            create_parallel_chains
        ),
        cmd!(
            noundo "rack.set_param",
            "Set Rack Device Parameter",
            [],
            None,
            "{track, slot: \"instrument\" | 0..9, param, value} — sets any built-in, VST3, or CLAP parameter (used by Macros and Modulators)",
            has_tracks,
            set_param
        ),
        cmd!(
            "rack.commit_pattern",
            "Commit Step Pattern to Timeline",
            ["Clip"],
            None,
            "{track?, name?, bars?: 1, swing?: 0.0, seed?: 1, lanes: [{note, rate_div?, length?, direction?, steps: [{on, vel?, chance?, ratchet?, micro?, gate?, pitch_off?}]}]}",
            has_tracks,
            commit_pattern
        ),
        cmd!(
            "rack.midi_generate",
            "MIDI Generator / Transform",
            ["Event"],
            None,
            "{track?, mode: euclidean|arp|chords|bassline|humanize|scale_snap|reverse|double_time|half_time, root?: 60, scale?: minor, bars?: 2, hits?: 5, steps?: 16, rotation?: 0, amount?: 0.5}",
            has_tracks,
            midi_generate
        ),
        cmd!(
            "rack.capture_retrospective",
            "Capture Retrospective MIDI",
            ["Event"],
            None,
            "{track?, quantize?: bool, events: [{time_us, status, d1, d2}]} — commits recent live MIDI into a MIDI clip",
            has_tracks,
            capture_retrospective
        ),
        cmd!(
            "rack.save_preset",
            "Save Rack Preset",
            [],
            None,
            "{track?, name?, path?, meta?: object} — serializes the track's full Rack (instrument, inserts, state, macros, pattern) to JSON / .scrack.json",
            has_tracks,
            save_preset
        ),
        cmd!(
            "rack.load_preset",
            "Load Rack Preset",
            [],
            None,
            "{track?, path?, preset?: object} — restores a .scrack.json Rack preset onto the track and reports any missing third-party plugins",
            has_tracks,
            load_preset
        ),
        cmd!(
            "rack.commit_scene_recording",
            "Commit Clip Launcher Performance",
            ["Clip"],
            None,
            "{entries: [{track, name?, start_bars, length_bars, notes: [{pitch, velocity, start_ticks, length_ticks}]}]}",
            has_tracks,
            commit_scene_recording
        ),
    ]
}

/// Serializable single-slot device snapshot in a `.scrack.json` Rack preset.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RackDevicePreset {
    pub plugin: String,
    #[serde(default)]
    pub bypassed: bool,
    #[serde(default)]
    pub params: BTreeMap<String, f32>,
    #[serde(default)]
    pub state_b64: Option<String>,
}

/// Portable `.scrack.json` Rack preset covering instrument, FX chain, and Rack UI metadata
/// (macros, modulators, parallel chain links, and step sequencer patterns).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RackPreset {
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub instrument: Option<RackDevicePreset>,
    #[serde(default)]
    pub inserts: Vec<Option<RackDevicePreset>>,
    #[serde(default)]
    pub meta: Value,
}

fn build_insert(plugin_id: &str) -> Option<Insert> {
    let info = plugin_info(plugin_id)?;
    let mut ins = Insert::new(info.id);
    for pi in info.params {
        ins.params.insert(pi.id.to_string(), pi.default);
    }
    Some(ins)
}

fn create_instrument(e: &mut Engine, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").filter(|s| !s.trim().is_empty()).unwrap_or("Rack Synth").to_string();
    let inst_id = str_param(p, "instrument").unwrap_or("subtractive_synth");
    let monitor = bool_or(p, "monitor", true);
    let fx_ids: Vec<String> = p
        .get("fx")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_else(|| vec!["rack_utility".into()]);

    let s = e.session_mut();
    let tid = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some(&name));
    if let Some(tr) = s.track_mut(tid) {
        tr.mixer.input_monitor = monitor;
        if let Some(ins) = build_insert(inst_id) {
            tr.instrument = Some(ins);
        }
        for (slot, fx_id) in fx_ids.iter().take(INSERT_SLOTS).enumerate() {
            if let Some(fx_ins) = build_insert(fx_id)
                && let Some(dst) = tr.mixer.inserts.get_mut(slot)
            {
                *dst = Some(fx_ins);
            }
        }
    }
    s.edit.selected_tracks = vec![tid];
    e.message(format!("Created Rack track `{name}`"));
    Ok(json!({ "track": tid.0, "name": name, "instrument": inst_id }))
}

fn create_parallel_chains(e: &mut Engine, p: &Value) -> Result<Value> {
    let rack_name = str_param(p, "name").filter(|s| !s.trim().is_empty()).unwrap_or("Rack").to_string();
    let mode = str_param(p, "mode").unwrap_or("audio_fx");
    let chain_names: Vec<String> = p
        .get("chains")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string).collect())
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| {
            if mode == "instrument_layer" { vec!["Layer A".into(), "Layer B".into()] } else { vec!["Dry".into(), "Crush".into(), "Space".into()] }
        });

    let src_tid = track_param(e, "rack.create_parallel_chains", p, "source_track")?.or_else(|| e.session().edit.selected_tracks.first().copied());

    let s = e.session_mut();
    let master_bus = s.add_bus(&format!("{rack_name} Sum"), ChannelFormat::Stereo);
    let master_name = format!("{rack_name} Master");
    let master_tid = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some(&master_name));
    if let Some(m) = s.track_mut(master_tid) {
        m.mixer.input = Route::Bus(master_bus);
        m.mixer.output = Route::Main;
        if let Some(u) = build_insert("rack_utility")
            && let Some(slot) = m.mixer.inserts.first_mut()
        {
            *slot = Some(u);
        }
    }

    let mut created_chains = Vec::new();
    if mode == "instrument_layer" {
        let midi_bus = s.add_bus(&format!("{rack_name} MIDI"), ChannelFormat::Stereo);
        let midi_src = match src_tid {
            Some(tid) if s.track(tid).is_some_and(|t| t.kind.is_midi()) => {
                if let Some(tr) = s.track_mut(tid) {
                    tr.mixer.output = Route::Bus(midi_bus);
                    tr.mixer.input_monitor = true;
                }
                tid
            }
            _ => {
                let mname = format!("{rack_name} MIDI");
                let tid = s.add_track(TrackKind::Midi, ChannelFormat::Stereo, Some(&mname));
                if let Some(tr) = s.track_mut(tid) {
                    tr.mixer.output = Route::Bus(midi_bus);
                    tr.mixer.input_monitor = true;
                }
                tid
            }
        };
        for (idx, cname) in chain_names.iter().enumerate() {
            let full_name = format!("{rack_name} - {cname}");
            let cid = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some(&full_name));
            if let Some(tr) = s.track_mut(cid) {
                tr.mixer.input = Route::Bus(midi_bus);
                tr.mixer.output = Route::Bus(master_bus);
                let default_inst = if idx % 2 == 0 { "subtractive_synth" } else { "drum_rack" };
                if let Some(inst) = build_insert(default_inst)
                    && let Some(slot) = tr.mixer.inserts.first_mut()
                {
                    *slot = Some(inst);
                }
            }
            created_chains.push(cid.0);
        }
        s.edit.selected_tracks = vec![midi_src];
        e.message(format!("Created {}-layer Instrument Rack `{rack_name}`", created_chains.len()));
        return Ok(json!({
            "source_track": midi_src.0,
            "master_track": master_tid.0,
            "master_bus": master_bus.0,
            "chains": created_chains,
        }));
    }

    // Parallel Audio FX split: source feeds split bus via sends or direct bus -> N parallel Aux chains -> Rack Master.
    let split_bus = s.add_bus(&format!("{rack_name} Split"), ChannelFormat::Stereo);
    if let Some(src) = src_tid
        && let Some(tr) = s.track_mut(src)
    {
        if let Some(empty_send) = tr.mixer.sends.iter_mut().find(|slot| slot.is_none()) {
            let mut sl = SendSlot::new(Route::Bus(split_bus));
            sl.level_db = 0.0;
            *empty_send = Some(sl);
        } else {
            tr.mixer.output = Route::Bus(split_bus);
        }
    }
    for (idx, cname) in chain_names.iter().enumerate() {
        let full_name = format!("{rack_name} - {cname}");
        let cid = s.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some(&full_name));
        if let Some(tr) = s.track_mut(cid) {
            tr.mixer.input = Route::Bus(split_bus);
            tr.mixer.output = Route::Bus(master_bus);
            let fx = match idx {
                0 => "rack_utility",
                1 => "saturator",
                2 => "room_reverb",
                _ => "mod_delay",
            };
            if let Some(ins) = build_insert(fx)
                && let Some(slot) = tr.mixer.inserts.first_mut()
            {
                *slot = Some(ins);
            }
        }
        created_chains.push(cid.0);
    }
    s.edit.selected_tracks = vec![master_tid];
    e.message(format!("Created {}-chain Parallel Rack `{rack_name}`", created_chains.len()));
    Ok(json!({
        "split_bus": split_bus.0,
        "master_track": master_tid.0,
        "master_bus": master_bus.0,
        "chains": created_chains,
    }))
}

fn set_param(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd_id = "rack.set_param";
    let tid = track_param(e, cmd_id, p, "track")?
        .or_else(|| e.session().edit.selected_tracks.first().copied())
        .ok_or_else(|| bad(cmd_id, "`track` required"))?;
    let param = str_param(p, "param").ok_or_else(|| bad(cmd_id, "`param` required"))?.to_string();
    let raw = p.get("value").and_then(Value::as_f64).filter(|v| v.is_finite()).ok_or_else(|| bad(cmd_id, "`value` must be a finite number"))? as f32;

    let is_inst = p.get("slot").and_then(Value::as_str).is_some_and(|s| s.eq_ignore_ascii_case("instrument"));
    let slot_idx = if is_inst {
        None
    } else {
        let n = p.get("slot").and_then(Value::as_u64).ok_or_else(|| bad(cmd_id, "`slot` must be \"instrument\" or 0..9"))?;
        let idx = usize::try_from(n).map_err(|_| bad(cmd_id, "slot out of range"))?;
        if idx >= INSERT_SLOTS {
            return Err(bad(cmd_id, "slot out of range"));
        }
        Some(idx)
    };

    let tr = e.session_mut().track_mut(tid).ok_or_else(|| bad(cmd_id, "track not found"))?;
    let ins = match slot_idx {
        None => tr.instrument.as_mut(),
        Some(i) => tr.mixer.inserts.get_mut(i).and_then(Option::as_mut),
    }
    .ok_or_else(|| bad(cmd_id, "device slot is empty"))?;

    let clamped = if let Some(pi) = plugin_info(&ins.plugin).and_then(|info| info.param(&param)) { pi.clamp(raw) } else { raw };
    ins.params.insert(param.clone(), clamped);
    Ok(json!({ "track": tid.0, "param": param, "value": clamped }))
}

fn simple_hash(mut x: u64) -> f32 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^= x >> 33;
    ((x >> 40) as f32) / ((1u64 << 24) as f32)
}

fn step_index_for(step: usize, len: usize, dir: &str, seed: u64) -> usize {
    if len <= 1 {
        return 0;
    }
    match dir {
        "reverse" => len - 1 - (step % len),
        "ping_pong" => {
            let cycle = (len - 1) * 2;
            let pos = step % cycle;
            if pos < len { pos } else { cycle - pos }
        }
        "random" => {
            let r = simple_hash(seed.wrapping_add(step as u64 * 7919));
            ((r * len as f32) as usize).min(len - 1)
        }
        _ => step % len,
    }
}

fn ticks_per_step(rate_div: &str) -> i64 {
    match rate_div {
        "1/4" => TICKS_PER_QUARTER,
        "1/8" => TICKS_PER_QUARTER / 2,
        "1/8T" => TICKS_PER_QUARTER / 3,
        "1/32" => TICKS_PER_QUARTER / 8,
        "1/16T" => TICKS_PER_QUARTER / 6,
        _ => TICKS_PER_QUARTER / 4, // 1/16
    }
}

fn bar_range_for(e: &Engine, bars: i64) -> Range {
    let s = e.session();
    let sel = s.edit.selection;
    let bar = GridValue::Note { value: NoteValue::Bar, dotted: false, triplet: false };
    let start = if !sel.is_empty() { sel.start } else { bar.line_at_or_before(sel.start, s.sample_rate, &s.tempo, s.frame_rate) };
    let mut end = start;
    for _ in 0..bars.clamp(1, 32) {
        end = bar.next_line(end, s.sample_rate, &s.tempo, s.frame_rate);
    }
    Range::new(start, end.max(start + 1))
}

fn resolve_midi_track(e: &mut Engine, cmd_id: &str, p: &Value) -> Result<TrackId> {
    if let Some(tid) = track_param(e, cmd_id, p, "track")? {
        if e.session().track(tid).is_some_and(|t| t.kind.is_midi()) {
            return Ok(tid);
        }
        return Err(bad(cmd_id, "target track must be a MIDI or Instrument track"));
    }
    if let Some(tid) = e.session().edit.selected_tracks.iter().copied().find(|&id| e.session().track(id).is_some_and(|t| t.kind.is_midi())) {
        return Ok(tid);
    }
    e.session().tracks.iter().find(|t| t.kind.is_midi()).map(|t| t.id).ok_or_else(|| bad(cmd_id, "no MIDI or Instrument track in session"))
}

fn commit_pattern(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd_id = "rack.commit_pattern";
    let tid = resolve_midi_track(e, cmd_id, p)?;
    let bars = i64_or(p, "bars", 1).clamp(1, 16);
    let swing = f32_or(p, "swing", 0.0).clamp(0.0, 0.75);
    let seed = p.get("seed").and_then(Value::as_u64).unwrap_or(42);
    let clip_name = str_param(p, "name").filter(|s| !s.trim().is_empty()).unwrap_or("Rack Pattern").to_string();
    let lanes = p.get("lanes").and_then(Value::as_array).ok_or_else(|| bad(cmd_id, "`lanes` array required"))?;

    let total_ticks = bars * TICKS_PER_QUARTER * 4;
    let mut seq = Sequence::default();

    for (lane_idx, lane) in lanes.iter().enumerate() {
        if lane.get("mute").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let base_note = lane.get("note").and_then(Value::as_i64).unwrap_or(36).clamp(0, 127) as u8;
        let rate_div = lane.get("rate_div").and_then(Value::as_str).unwrap_or("1/16");
        let dir = lane.get("direction").and_then(Value::as_str).unwrap_or("forward");
        let step_ticks = ticks_per_step(rate_div).max(1);
        let Some(steps) = lane.get("steps").and_then(Value::as_array) else { continue };
        let lane_len =
            lane.get("length").and_then(Value::as_u64).map(|n| (n as usize).clamp(1, steps.len().max(1))).unwrap_or_else(|| steps.len().max(1));
        if steps.is_empty() {
            continue;
        }

        let total_steps = ((total_ticks + step_ticks - 1) / step_ticks) as usize;
        for s_idx in 0..total_steps {
            let src_idx = step_index_for(s_idx, lane_len, dir, seed.wrapping_add(lane_idx as u64 * 131));
            let Some(st) = steps.get(src_idx) else { continue };
            if !st.get("on").and_then(Value::as_bool).unwrap_or(false) {
                continue;
            }
            let chance = st.get("chance").and_then(Value::as_f64).unwrap_or(1.0).clamp(0.0, 1.0) as f32;
            if chance < 0.999 {
                let roll = simple_hash(seed ^ ((lane_idx as u64) << 24) ^ ((s_idx as u64) << 8) ^ 0xA5A5);
                if roll > chance {
                    continue;
                }
            }
            let vel = st.get("vel").and_then(Value::as_i64).unwrap_or(100).clamp(1, 127) as u8;
            let ratchet = st.get("ratchet").and_then(Value::as_i64).unwrap_or(1).clamp(1, 4);
            let micro = st.get("micro").and_then(Value::as_f64).unwrap_or(0.0).clamp(-0.5, 0.5);
            let gate = st.get("gate").and_then(Value::as_f64).unwrap_or(0.8).clamp(0.1, 4.0);
            let pitch_off = st.get("pitch_off").and_then(Value::as_i64).unwrap_or(0).clamp(-24, 24);
            let pitch = (i64::from(base_note) + pitch_off).clamp(0, 127) as u8;

            let swing_ticks = if s_idx % 2 == 1 { (f64::from(swing) * 0.5 * step_ticks as f64).round() as i64 } else { 0 };
            let micro_ticks = (micro * step_ticks as f64).round() as i64;
            let base_tick = (s_idx as i64 * step_ticks + swing_ticks + micro_ticks).max(0);
            let sub_step = (step_ticks / ratchet).max(1);
            let note_len = ((sub_step as f64) * gate).round().max(15.0) as i64;

            for r in 0..ratchet {
                let start_t = base_tick + r * sub_step;
                if start_t >= total_ticks {
                    break;
                }
                seq.notes.push(Note {
                    pitch,
                    velocity: vel,
                    release_velocity: 64,
                    channel: 0,
                    start: start_t,
                    length: note_len.min((total_ticks - start_t).max(1)),
                });
            }
        }
    }

    seq.sort();
    let note_count = seq.notes.len();
    let range = bar_range_for(e, bars);
    let s = e.session_mut();
    let cid = s.new_clip_id();
    crate::edit::place_clip(s, tid, Clip::midi(cid, clip_name, range.start, range.len(), seq));
    e.message(format!("Committed Rack pattern ({note_count} notes, {bars} bar(s))"));
    Ok(json!({ "clip": cid, "track": tid.0, "notes": note_count, "start": range.start, "end": range.end }))
}

fn scale_intervals(name: &str) -> &'static [i64] {
    match name {
        "major" => &[0, 2, 4, 5, 7, 9, 11],
        "dorian" => &[0, 2, 3, 5, 7, 9, 10],
        "phrygian" => &[0, 1, 3, 5, 7, 8, 10],
        "pentatonic_minor" => &[0, 3, 5, 7, 10],
        "harmonic_minor" => &[0, 2, 3, 5, 7, 8, 11],
        "chromatic" => &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        _ => &[0, 2, 3, 5, 7, 8, 10], // natural minor
    }
}

fn snap_pitch_to_scale(pitch: u8, root: i64, intervals: &[i64]) -> u8 {
    let p = i64::from(pitch);
    let rel = (p - root).rem_euclid(12);
    let best = intervals
        .iter()
        .copied()
        .min_by_key(|&iv| {
            let d = (iv - rel).abs();
            d.min(12 - d)
        })
        .unwrap_or(0);
    let octave_base = p - rel;
    (octave_base + best).clamp(0, 127) as u8
}

/// Generates Bjorklund / Euclidean rhythm pattern of length `steps` with `hits` pulses rotated by `rot`.
pub fn euclidean_pattern(steps: usize, hits: usize, rot: usize) -> Vec<bool> {
    let steps = steps.clamp(1, 64);
    let hits = hits.min(steps);
    let mut out = vec![false; steps];
    if hits == 0 {
        return out;
    }
    for i in 0..steps {
        let cur = (i * hits) / steps;
        let prev = if i == 0 { usize::MAX } else { ((i - 1) * hits) / steps };
        if i == 0 || cur != prev {
            out[(i + rot) % steps] = true;
        }
    }
    out
}

fn build_generated_sequence(mode: &str, root: i64, intervals: &[i64], bars: i64, hits: usize, steps: usize, rot: usize) -> Sequence {
    let mut seq = Sequence::default();
    let total_ticks = bars * TICKS_PER_QUARTER * 4;
    let step_ticks = TICKS_PER_QUARTER / 4;
    match mode {
        "euclidean" => {
            let pat = euclidean_pattern(steps, hits, rot);
            let n_steps = (total_ticks / step_ticks) as usize;
            for i in 0..n_steps {
                if pat[i % pat.len()] {
                    seq.notes.push(Note {
                        pitch: root.clamp(0, 127) as u8,
                        velocity: if i % 4 == 0 { 118 } else { 92 },
                        release_velocity: 64,
                        channel: 0,
                        start: i as i64 * step_ticks,
                        length: step_ticks * 3 / 4,
                    });
                }
            }
        }
        "chords" => {
            let degrees = [0usize, 5, 3, 4];
            let chord_len = TICKS_PER_QUARTER * 4;
            for bar_i in 0..bars {
                let deg = degrees[(bar_i as usize) % degrees.len()];
                for triad in [0usize, 2, 4] {
                    let idx = deg + triad;
                    let oct = (idx / intervals.len()) as i64;
                    let semi = intervals[idx % intervals.len()] + oct * 12;
                    seq.notes.push(Note {
                        pitch: (root + semi).clamp(0, 127) as u8,
                        velocity: 96,
                        release_velocity: 64,
                        channel: 0,
                        start: bar_i * chord_len,
                        length: chord_len - 20,
                    });
                }
            }
        }
        "bassline" => {
            let pattern = [0usize, 0, 3, 0, 5, 4, 3, 2];
            let n_steps = (total_ticks / (TICKS_PER_QUARTER / 2)) as usize;
            let bass_root = (root - 12).clamp(24, 60);
            for i in 0..n_steps {
                let deg = pattern[i % pattern.len()];
                let semi = intervals[deg % intervals.len()];
                seq.notes.push(Note {
                    pitch: (bass_root + semi).clamp(0, 127) as u8,
                    velocity: if i % 2 == 0 { 112 } else { 88 },
                    release_velocity: 64,
                    channel: 0,
                    start: i as i64 * (TICKS_PER_QUARTER / 2),
                    length: TICKS_PER_QUARTER * 3 / 8,
                });
            }
        }
        _ => {
            // "arp": rising/falling 16th-note arpeggio through scale degrees
            let order = [0usize, 2, 4, 7, 4, 2, 5, 3];
            let n_steps = (total_ticks / step_ticks) as usize;
            for i in 0..n_steps {
                let deg = order[i % order.len()];
                let oct = (deg / intervals.len()) as i64;
                let semi = intervals[deg % intervals.len()] + oct * 12;
                seq.notes.push(Note {
                    pitch: (root + semi).clamp(0, 127) as u8,
                    velocity: if i % 4 == 0 { 112 } else { 86 },
                    release_velocity: 64,
                    channel: 0,
                    start: i as i64 * step_ticks,
                    length: step_ticks * 3 / 4,
                });
            }
        }
    }
    seq.sort();
    seq
}

fn transform_existing_notes(seq: &mut Sequence, mode: &str, root: i64, intervals: &[i64], amount: f32) {
    let max_end = seq.notes.iter().map(|n| n.start + n.length).max().unwrap_or(0);
    match mode {
        "scale_snap" => {
            for n in &mut seq.notes {
                n.pitch = snap_pitch_to_scale(n.pitch, root, intervals);
            }
        }
        "humanize" => {
            let amt = amount.clamp(0.0, 1.0);
            for (i, n) in seq.notes.iter_mut().enumerate() {
                let r1 = simple_hash((i as u64).wrapping_mul(1103515245) ^ 0x1234) * 2.0 - 1.0;
                let r2 = simple_hash((i as u64).wrapping_mul(214013) ^ 0x5678) * 2.0 - 1.0;
                let dt = (r1 * amt * 45.0).round() as i64;
                let dv = (r2 * amt * 22.0).round() as i64;
                n.start = (n.start + dt).max(0);
                n.velocity = (i64::from(n.velocity) + dv).clamp(1, 127) as u8;
            }
        }
        "reverse" => {
            for n in &mut seq.notes {
                n.start = (max_end - (n.start + n.length)).max(0);
            }
        }
        "double_time" => {
            for n in &mut seq.notes {
                n.start /= 2;
                n.length = (n.length / 2).max(15);
            }
        }
        "half_time" => {
            for n in &mut seq.notes {
                n.start *= 2;
                n.length = (n.length * 2).max(15);
            }
        }
        _ => {}
    }
    seq.sort();
}

fn midi_generate(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd_id = "rack.midi_generate";
    let tid = resolve_midi_track(e, cmd_id, p)?;
    let mode = str_param(p, "mode").unwrap_or("euclidean");
    let root = i64_or(p, "root", 60).clamp(24, 96);
    let scale = str_param(p, "scale").unwrap_or("minor");
    let bars = i64_or(p, "bars", 2).clamp(1, 16);
    let hits = i64_or(p, "hits", 5).clamp(1, 64) as usize;
    let steps = i64_or(p, "steps", 16).clamp(1, 64) as usize;
    let rot = i64_or(p, "rotation", 0).max(0) as usize;
    let amount = f32_or(p, "amount", 0.5).clamp(0.0, 1.0);
    let intervals = scale_intervals(scale);

    if matches!(mode, "scale_snap" | "humanize" | "reverse" | "double_time" | "half_time") {
        let mut modified = 0usize;
        if let Some(tr) = e.session_mut().track_mut(tid) {
            for pl in &mut tr.playlists {
                for clip in &mut pl.clips {
                    if let ClipContent::Midi { sequence } = &mut clip.content {
                        transform_existing_notes(sequence, mode, root, intervals, amount);
                        modified += sequence.notes.len();
                    }
                }
            }
        }
        e.message(format!("Applied MIDI transform `{mode}` to {modified} notes"));
        return Ok(json!({ "track": tid.0, "mode": mode, "notes": modified }));
    }

    let seq = build_generated_sequence(mode, root, intervals, bars, hits, steps, rot);
    let count = seq.notes.len();
    let range = bar_range_for(e, bars);
    let s = e.session_mut();
    let cid = s.new_clip_id();
    crate::edit::place_clip(s, tid, Clip::midi(cid, format!("Gen {mode}"), range.start, range.len(), seq));
    e.message(format!("Generated MIDI `{mode}` ({count} notes)"));
    Ok(json!({ "clip": cid, "track": tid.0, "mode": mode, "notes": count }))
}

fn capture_retrospective(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd_id = "rack.capture_retrospective";
    let tid = resolve_midi_track(e, cmd_id, p)?;
    let quantize = bool_or(p, "quantize", false);
    let raw_events = p.get("events").and_then(Value::as_array).ok_or_else(|| bad(cmd_id, "`events` array required"))?;
    if raw_events.is_empty() {
        return Err(bad(cmd_id, "no retrospective MIDI events to capture"));
    }

    let s = e.session();
    let tick_now = s.tempo.samples_to_ticks(s.edit.selection.start, s.sample_rate);
    let bpm = s.tempo.tempo_at_tick(tick_now).max(20.0);
    let ticks_per_us = (bpm / 60.0) * (TICKS_PER_QUARTER as f64) / 1_000_000.0;
    let first_us = raw_events.first().and_then(|v| v.get("time_us")).and_then(Value::as_i64).unwrap_or(0);

    let mut active: BTreeMap<u8, (i64, u8, u8)> = BTreeMap::new();
    let mut seq = Sequence::default();
    let mut max_tick = TICKS_PER_QUARTER;

    for ev in raw_events {
        let t_us = ev.get("time_us").and_then(Value::as_i64).unwrap_or(first_us);
        let status = ev.get("status").and_then(Value::as_u64).unwrap_or(0) as u8;
        let d1 = ev.get("d1").and_then(Value::as_u64).unwrap_or(0).min(127) as u8;
        let d2 = ev.get("d2").and_then(Value::as_u64).unwrap_or(0).min(127) as u8;
        let mut tick = ((t_us.saturating_sub(first_us)) as f64 * ticks_per_us).round().max(0.0) as i64;
        if quantize {
            let q = TICKS_PER_QUARTER / 4;
            tick = ((tick + q / 2) / q) * q;
        }
        max_tick = max_tick.max(tick + TICKS_PER_QUARTER / 2);
        let kind = status & 0xF0;
        let ch = status & 0x0F;
        if kind == 0x90 && d2 > 0 {
            active.insert(d1, (tick, d2, ch));
        } else if (kind == 0x80 || (kind == 0x90 && d2 == 0))
            && let Some((st, vel, nch)) = active.remove(&d1)
        {
            seq.notes.push(Note { pitch: d1, velocity: vel, release_velocity: 64, channel: nch, start: st, length: (tick - st).max(30) });
        }
    }
    for (pitch, (st, vel, nch)) in active {
        seq.notes.push(Note { pitch, velocity: vel, release_velocity: 64, channel: nch, start: st, length: (max_tick - st).max(120) });
    }
    if seq.notes.is_empty() {
        return Err(bad(cmd_id, "no MIDI notes found in retrospective buffer"));
    }
    seq.sort();
    let bars = ((max_tick + TICKS_PER_QUARTER * 4 - 1) / (TICKS_PER_QUARTER * 4)).clamp(1, 32);
    let range = bar_range_for(e, bars);
    let count = seq.notes.len();
    let s = e.session_mut();
    let cid = s.new_clip_id();
    crate::edit::place_clip(s, tid, Clip::midi(cid, "Captured MIDI", range.start, range.len(), seq));
    e.message(format!("Captured {count} retrospective MIDI notes"));
    Ok(json!({ "clip": cid, "track": tid.0, "notes": count, "bars": bars }))
}

fn insert_to_preset(ins: &Insert) -> RackDevicePreset {
    let mut params = BTreeMap::new();
    for (k, &v) in &ins.params {
        params.insert(k.clone(), v);
    }
    RackDevicePreset { plugin: ins.plugin.clone(), bypassed: ins.bypass, params, state_b64: ins.state_bytes().map(|b| b64::encode(&b)) }
}

fn preset_to_insert(dev: &RackDevicePreset, missing: &mut Vec<String>) -> Option<Insert> {
    if plugin_info(&dev.plugin).is_none() {
        missing.push(dev.plugin.clone());
        return None;
    }
    let mut ins = build_insert(&dev.plugin)?;
    ins.bypass = dev.bypassed;
    for (k, &v) in &dev.params {
        if v.is_finite() {
            ins.params.insert(k.clone(), v);
        }
    }
    if let Some(b64_str) = &dev.state_b64
        && let Some(bytes) = b64::decode(b64_str)
    {
        ins.set_state_bytes(&bytes);
    }
    Some(ins)
}

fn save_preset(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd_id = "rack.save_preset";
    let tid = track_param(e, cmd_id, p, "track")?
        .or_else(|| e.session().edit.selected_tracks.first().copied())
        .ok_or_else(|| bad(cmd_id, "`track` required"))?;
    let tr = e.session().track(tid).ok_or_else(|| bad(cmd_id, "track not found"))?;
    let name = str_param(p, "name").filter(|s| !s.trim().is_empty()).unwrap_or(&tr.name).to_string();
    let preset = RackPreset {
        version: 1,
        name: name.clone(),
        instrument: tr.instrument.as_ref().map(insert_to_preset),
        inserts: tr.mixer.inserts.iter().map(|slot| slot.as_ref().map(insert_to_preset)).collect(),
        meta: p.get("meta").cloned().unwrap_or(Value::Null),
    };
    if let Some(path_str) = str_param(p, "path") {
        let path = std::path::Path::new(path_str);
        crate::file_access::check_write(path).map_err(|err| bad(cmd_id, err))?;
        let text = serde_json::to_string_pretty(&preset).map_err(|err| bad(cmd_id, err.to_string()))?;
        std::fs::write(path, text).map_err(|err| bad(cmd_id, format!("write failed: {err}")))?;
        e.message(format!("Saved Rack preset `{name}`"));
    }
    let val = serde_json::to_value(&preset).map_err(|err| bad(cmd_id, err.to_string()))?;
    Ok(json!({ "preset": val }))
}

fn load_preset(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd_id = "rack.load_preset";
    let tid = track_param(e, cmd_id, p, "track")?
        .or_else(|| e.session().edit.selected_tracks.first().copied())
        .ok_or_else(|| bad(cmd_id, "`track` required"))?;

    let preset: RackPreset = if let Some(path_str) = str_param(p, "path") {
        let path = std::path::Path::new(path_str);
        crate::file_access::check_read(path).map_err(|err| bad(cmd_id, err))?;
        let text = std::fs::read_to_string(path).map_err(|err| bad(cmd_id, format!("read failed: {err}")))?;
        serde_json::from_str(&text).map_err(|err| bad(cmd_id, format!("invalid preset JSON: {err}")))?
    } else if let Some(v) = p.get("preset") {
        serde_json::from_value(v.clone()).map_err(|err| bad(cmd_id, format!("invalid preset object: {err}")))?
    } else {
        return Err(bad(cmd_id, "`path` or `preset` required"));
    };

    let mut missing = Vec::new();
    let new_inst = preset.instrument.as_ref().and_then(|d| preset_to_insert(d, &mut missing));
    let mut new_inserts: Vec<Option<Insert>> = Vec::with_capacity(INSERT_SLOTS);
    for slot in preset.inserts.iter().take(INSERT_SLOTS) {
        new_inserts.push(slot.as_ref().and_then(|d| preset_to_insert(d, &mut missing)));
    }
    while new_inserts.len() < INSERT_SLOTS {
        new_inserts.push(None);
    }

    let tr = e.session_mut().track_mut(tid).ok_or_else(|| bad(cmd_id, "track not found"))?;
    if tr.kind == TrackKind::Instrument {
        tr.instrument = new_inst;
    }
    for (dst, src) in tr.mixer.inserts.iter_mut().zip(new_inserts) {
        *dst = src;
    }
    if missing.is_empty() {
        e.message(format!("Loaded Rack preset `{}`", preset.name));
    } else {
        e.message(format!("Loaded Rack preset `{}` ({} missing plugin(s))", preset.name, missing.len()));
    }
    Ok(json!({ "track": tid.0, "name": preset.name, "missing_plugins": missing, "meta": preset.meta }))
}

fn commit_scene_recording(e: &mut Engine, p: &Value) -> Result<Value> {
    let cmd_id = "rack.commit_scene_recording";
    let entries = p.get("entries").and_then(Value::as_array).ok_or_else(|| bad(cmd_id, "`entries` array required"))?;
    if entries.is_empty() {
        return Err(bad(cmd_id, "no scene entries to commit"));
    }
    let s_rate = e.session().sample_rate;
    let tempo = e.session().tempo.clone();
    let f_rate = e.session().frame_rate;
    let bar_grid = GridValue::Note { value: NoteValue::Bar, dotted: false, triplet: false };
    let origin = e.session().edit.selection.start.max(0);

    let bar_offset_samples = |bars: i64| -> Samples {
        let mut pos = origin;
        for _ in 0..bars.max(0) {
            pos = bar_grid.next_line(pos, s_rate, &tempo, f_rate);
        }
        pos
    };

    let mut placed = 0usize;
    for entry in entries {
        let tid = TrackId(entry.get("track").and_then(Value::as_u64).unwrap_or(0));
        if !e.session().track(tid).is_some_and(|t| t.kind.is_midi()) {
            continue;
        }
        let start_bars = entry.get("start_bars").and_then(Value::as_i64).unwrap_or(0).max(0);
        let len_bars = entry.get("length_bars").and_then(Value::as_i64).unwrap_or(1).clamp(1, 32);
        let name = entry.get("name").and_then(Value::as_str).unwrap_or("Scene Clip").to_string();
        let mut seq = Sequence::default();
        if let Some(notes) = entry.get("notes").and_then(Value::as_array) {
            for n in notes {
                seq.notes.push(Note {
                    pitch: n.get("pitch").and_then(Value::as_i64).unwrap_or(60).clamp(0, 127) as u8,
                    velocity: n.get("velocity").and_then(Value::as_i64).unwrap_or(100).clamp(1, 127) as u8,
                    release_velocity: 64,
                    channel: 0,
                    start: n.get("start_ticks").and_then(Value::as_i64).unwrap_or(0).max(0),
                    length: n.get("length_ticks").and_then(Value::as_i64).unwrap_or(120).max(15),
                });
            }
        }
        seq.sort();
        let start = bar_offset_samples(start_bars);
        let end = bar_offset_samples(start_bars + len_bars);
        let s = e.session_mut();
        let cid = s.new_clip_id();
        crate::edit::place_clip(s, tid, Clip::midi(cid, name, start, (end - start).max(1), seq));
        placed += 1;
    }
    e.message(format!("Committed {placed} scene clip(s) to timeline"));
    Ok(json!({ "clips": placed }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_instrument_rack_and_applies_universal_param() {
        let mut e = Engine::default();
        let res = e
            .execute("rack.create_instrument", &json!({"name": "Beat Kit", "instrument": "drum_rack", "fx": ["transient_shaper", "rack_utility"]}))
            .unwrap();
        let tid = res["track"].as_u64().unwrap();
        let tr = e.session().track(TrackId(tid)).unwrap();
        assert_eq!(tr.instrument.as_ref().unwrap().plugin, "drum_rack");
        assert_eq!(tr.mixer.inserts[0].as_ref().unwrap().plugin, "transient_shaper");
        assert_eq!(tr.mixer.inserts[1].as_ref().unwrap().plugin, "rack_utility");

        e.execute("rack.set_param", &json!({"track": tid, "slot": "instrument", "param": "punch", "value": 75.0})).unwrap();
        e.execute("rack.set_param", &json!({"track": tid, "slot": 0, "param": "attack", "value": 45.0})).unwrap();
        let tr = e.session().track(TrackId(tid)).unwrap();
        assert_eq!(tr.instrument.as_ref().unwrap().params.get("punch").copied(), Some(75.0));
        assert_eq!(tr.mixer.inserts[0].as_ref().unwrap().params.get("attack").copied(), Some(45.0));
    }

    #[test]
    fn commits_step_pattern_with_ratchets_and_generates_midi() {
        let mut e = Engine::default();
        let tid = e.execute("rack.create_instrument", &json!({"instrument": "drum_rack"})).unwrap()["track"].as_u64().unwrap();
        let pat = json!({
            "track": tid,
            "bars": 1,
            "swing": 0.2,
            "lanes": [{
                "note": 36,
                "steps": [
                    {"on": true, "vel": 120, "ratchet": 2},
                    {"on": false},
                    {"on": true, "vel": 100, "chance": 1.0},
                    {"on": false}
                ]
            }]
        });
        let r = e.execute("rack.commit_pattern", &pat).unwrap();
        assert!(r["notes"].as_u64().unwrap() >= 8);

        let g = e.execute("rack.midi_generate", &json!({"track": tid, "mode": "euclidean", "hits": 5, "steps": 16, "bars": 1})).unwrap();
        assert_eq!(g["notes"].as_u64().unwrap(), 5);
    }

    #[test]
    fn round_trips_rack_preset_and_captures_retrospective_midi() {
        let mut e = Engine::default();
        let tid = e
            .execute("rack.create_instrument", &json!({"name": "Bass Rack", "instrument": "subtractive_synth", "fx": ["saturator", "rack_utility"]}))
            .unwrap()["track"]
            .as_u64()
            .unwrap();
        let saved = e.execute("rack.save_preset", &json!({"track": tid, "meta": {"macros": [{"name": "Cutoff"}]}})).unwrap();
        let tid2 = e.execute("rack.create_instrument", &json!({"name": "Target"})).unwrap()["track"].as_u64().unwrap();
        let loaded = e.execute("rack.load_preset", &json!({"track": tid2, "preset": saved["preset"]})).unwrap();
        assert_eq!(loaded["missing_plugins"].as_array().unwrap().len(), 0);
        assert_eq!(e.session().track(TrackId(tid2)).unwrap().mixer.inserts[0].as_ref().unwrap().plugin, "saturator");

        let cap = e
            .execute(
                "rack.capture_retrospective",
                &json!({
                    "track": tid2,
                    "quantize": true,
                    "events": [
                        {"time_us": 1000, "status": 144, "d1": 60, "d2": 100},
                        {"time_us": 251000, "status": 128, "d1": 60, "d2": 0}
                    ]
                }),
            )
            .unwrap();
        assert_eq!(cap["notes"].as_u64().unwrap(), 1);
    }
}
