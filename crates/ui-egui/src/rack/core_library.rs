//! Core Library & Factory Presets + `.sfz` Multisample Bank Loader for SoundCraft v1.3.

use super::{RackSlotRef, send_virtual_midi};
use crate::SoundApp;
use crate::theme::{Tokens, bold};
use egui::{Color32, Frame, RichText, ScrollArea, Stroke, Ui, vec2};
use serde_json::json;
use soundcraft_dsp::db_to_gain;
use soundcraft_dsp::plugins::sfz_player::{self, SfzBank, SfzRegion, SfzSample};
use soundcraft_model::{INSERT_SLOTS, TrackId, TrackKind};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Built-in factory instrument / FX chain preset.
pub struct FactoryPreset {
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    /// Empty when the preset targets FX insert slots only (usable on Audio or Instrument tracks).
    pub instrument: &'static str,
    pub fx: &'static [&'static str],
    /// `(slot, param_id, value)` where `None` targets the Instrument slot and `Some(i)` targets Insert `i`.
    pub params: &'static [(Option<usize>, &'static str, f32)],
}

pub const CORE_CATEGORIES: &[&str] = &["All", "Bass", "Leads", "Pads & Keys", "Drums & Beats", "Guitar & Metal", "FX Chains", "Mastering"];

pub const FACTORY_PRESETS: &[FactoryPreset] = &[
    // --- BASS (5) ---
    FactoryPreset {
        name: "Sub 808 Reese",
        category: "Bass",
        description: "Detuned dual-saw sub bass with warm tube saturation and controlled lows.",
        instrument: "subtractive_synth",
        fx: &["saturator", "eq_7band", "rack_utility"],
        params: &[
            (None, "osc1_wave", 0.0),
            (None, "osc2_wave", 0.0),
            (None, "osc2_detune", 18.0),
            (None, "cutoff", 420.0),
            (None, "resonance", 35.0),
            (None, "glide", 45.0),
            (Some(0), "drive", 9.0),
            (Some(1), "low_shelf_gain", 2.5),
            (Some(2), "mono_bass_hz", 140.0),
        ],
    },
    FactoryPreset {
        name: "Acid Resonant Sq",
        category: "Bass",
        description: "Punchy square-wave acid bass with snappy filter envelope bite.",
        instrument: "subtractive_synth",
        fx: &["saturator", "compressor", "mod_delay"],
        params: &[
            (None, "osc1_wave", 1.0),
            (None, "osc2_wave", 0.0),
            (None, "osc_mix", 25.0),
            (None, "cutoff", 280.0),
            (None, "resonance", 76.0),
            (None, "filter_env_amount", 78.0),
            (None, "filter_decay", 180.0),
            (None, "glide", 25.0),
            (Some(0), "drive", 14.0),
            (Some(2), "mix", 18.0),
        ],
    },
    FactoryPreset {
        name: "FM Rubber Pluck",
        category: "Bass",
        description: "Tight transient-shaped synth pluck bass built for electronic grooves.",
        instrument: "subtractive_synth",
        fx: &["transient_shaper", "eq_7band", "rack_utility"],
        params: &[
            (None, "osc1_wave", 3.0),
            (None, "osc2_wave", 1.0),
            (None, "osc2_semitones", 12.0),
            (None, "cutoff", 620.0),
            (None, "amp_decay", 240.0),
            (None, "amp_sustain", 10.0),
            (Some(0), "attack", 35.0),
            (Some(0), "sustain", -20.0),
            (Some(2), "mono_bass_hz", 120.0),
        ],
    },
    FactoryPreset {
        name: "Analog Synth Bass",
        category: "Bass",
        description: "Classic fat dual-oscillator analog bass locked to center.",
        instrument: "subtractive_synth",
        fx: &["saturator", "compressor", "rack_utility"],
        params: &[
            (None, "osc1_wave", 0.0),
            (None, "osc2_wave", 1.0),
            (None, "osc2_detune", -9.0),
            (None, "cutoff", 780.0),
            (None, "filter_env_amount", 48.0),
            (Some(0), "drive", 7.0),
            (Some(1), "threshold", -18.0),
            (Some(1), "ratio", 4.0),
        ],
    },
    FactoryPreset {
        name: "Lo-Fi Warm Sub",
        category: "Bass",
        description: "Rounded sine-triangle sub with subtle grit and mid-dip.",
        instrument: "subtractive_synth",
        fx: &["lofi", "eq_7band", "rack_utility"],
        params: &[
            (None, "osc1_wave", 2.0),
            (None, "osc2_wave", 3.0),
            (None, "cutoff", 360.0),
            (Some(0), "bits", 12.0),
            (Some(0), "sample_rate", 22050.0),
            (Some(0), "mix", 35.0),
            (Some(2), "mono_bass_hz", 160.0),
        ],
    },
    // --- LEADS (4) ---
    FactoryPreset {
        name: "Supersaw Anthem",
        category: "Leads",
        description: "Wide detuned dual-saw lead with stereo chorus and hall shimmer.",
        instrument: "subtractive_synth",
        fx: &["chorus", "eq_7band", "plate_reverb"],
        params: &[
            (None, "osc1_wave", 0.0),
            (None, "osc2_wave", 0.0),
            (None, "osc2_detune", 24.0),
            (None, "cutoff", 6500.0),
            (Some(0), "depth", 65.0),
            (Some(0), "mix", 55.0),
            (Some(1), "hpf_on", 1.0),
            (Some(1), "hpf_freq", 140.0),
            (Some(2), "mix", 28.0),
        ],
    },
    FactoryPreset {
        name: "Mono Glide Lead",
        category: "Leads",
        description: "Expressive portamento square lead with dotted echo delay.",
        instrument: "subtractive_synth",
        fx: &["saturator", "mod_delay", "room_reverb"],
        params: &[
            (None, "osc1_wave", 1.0),
            (None, "osc2_wave", 0.0),
            (None, "osc2_semitones", 12.0),
            (None, "glide", 85.0),
            (None, "cutoff", 3200.0),
            (Some(0), "drive", 8.0),
            (Some(1), "time", 375.0),
            (Some(1), "feedback", 38.0),
            (Some(1), "mix", 32.0),
        ],
    },
    FactoryPreset {
        name: "Retro Chiptune Pulse",
        category: "Leads",
        description: "Crisp 8-bit inspired square lead with sample-rate crunch.",
        instrument: "subtractive_synth",
        fx: &["lofi", "mod_delay"],
        params: &[
            (None, "osc1_wave", 1.0),
            (None, "osc2_wave", 1.0),
            (None, "osc2_semitones", 12.0),
            (None, "amp_release", 80.0),
            (Some(0), "bits", 8.0),
            (Some(0), "sample_rate", 16000.0),
            (Some(1), "time", 180.0),
            (Some(1), "mix", 22.0),
        ],
    },
    FactoryPreset {
        name: "Bell Pluck Lead",
        category: "Leads",
        description: "Clean-room SFZ/tine harmonic pluck with airy delay & plate.",
        instrument: "sfz_player",
        fx: &["mod_delay", "plate_reverb", "rack_utility"],
        params: &[
            (None, "attack", 2.0),
            (None, "decay", 420.0),
            (None, "sustain", 20.0),
            (None, "release", 600.0),
            (Some(0), "time", 320.0),
            (Some(0), "mix", 26.0),
            (Some(1), "decay", 2.8),
            (Some(1), "mix", 32.0),
        ],
    },
    // --- PADS & KEYS (5) ---
    FactoryPreset {
        name: "Warm Analog Pad",
        category: "Pads & Keys",
        description: "Slow-swell lush dual-triangle pad with chorus and deep plate reverb.",
        instrument: "subtractive_synth",
        fx: &["chorus", "plate_reverb", "rack_utility"],
        params: &[
            (None, "osc1_wave", 3.0),
            (None, "osc2_wave", 0.0),
            (None, "osc2_detune", 12.0),
            (None, "cutoff", 1600.0),
            (None, "amp_attack", 420.0),
            (None, "amp_release", 1600.0),
            (Some(0), "mix", 60.0),
            (Some(1), "decay", 4.5),
            (Some(1), "mix", 45.0),
            (Some(2), "width", 135.0),
        ],
    },
    FactoryPreset {
        name: "Glass Choir Drift",
        category: "Pads & Keys",
        description: "Breathy phaser-swept ambient synth with stereo shimmer delay.",
        instrument: "subtractive_synth",
        fx: &["phaser", "mod_delay", "plate_reverb"],
        params: &[
            (None, "osc1_wave", 2.0),
            (None, "osc2_wave", 3.0),
            (None, "osc2_semitones", 12.0),
            (None, "amp_attack", 650.0),
            (None, "amp_release", 2400.0),
            (Some(0), "rate", 0.35),
            (Some(0), "mix", 45.0),
            (Some(1), "time", 440.0),
            (Some(2), "decay", 6.0),
            (Some(2), "mix", 50.0),
        ],
    },
    FactoryPreset {
        name: "SFZ Classic Rhodes",
        category: "Pads & Keys",
        description: "Electric-piano harmonic engine (or custom .sfz piano) with stereo chorus.",
        instrument: "sfz_player",
        fx: &["chorus", "saturator", "room_reverb"],
        params: &[
            (None, "attack", 3.0),
            (None, "decay", 650.0),
            (None, "sustain", 45.0),
            (None, "release", 450.0),
            (None, "cutoff", 9000.0),
            (Some(0), "rate", 0.65),
            (Some(0), "mix", 38.0),
            (Some(1), "drive", 4.0),
            (Some(2), "mix", 22.0),
        ],
    },
    FactoryPreset {
        name: "Lo-Fi Dusty Keys",
        category: "Pads & Keys",
        description: "Bit-reduced warm keys with tape-style gentle room ambience.",
        instrument: "sfz_player",
        fx: &["lofi", "eq_7band", "room_reverb"],
        params: &[
            (None, "cutoff", 4200.0),
            (None, "decay", 520.0),
            (Some(0), "bits", 10.0),
            (Some(0), "sample_rate", 14000.0),
            (Some(0), "noise", 12.0),
            (Some(1), "lpf_on", 1.0),
            (Some(1), "lpf_freq", 5800.0),
            (Some(2), "mix", 28.0),
        ],
    },
    FactoryPreset {
        name: "Wide Synth Brass",
        category: "Pads & Keys",
        description: "Punchy filter-envelope brass ensemble with bus glue.",
        instrument: "subtractive_synth",
        fx: &["chorus", "compressor", "room_reverb"],
        params: &[
            (None, "osc1_wave", 0.0),
            (None, "osc2_wave", 0.0),
            (None, "osc2_detune", 15.0),
            (None, "cutoff", 900.0),
            (None, "filter_env_amount", 65.0),
            (None, "filter_attack", 65.0),
            (Some(0), "mix", 35.0),
            (Some(2), "mix", 25.0),
        ],
    },
    // --- DRUMS & BEATS (5) ---
    FactoryPreset {
        name: "Punchy 16-Pad Kit",
        category: "Drums & Beats",
        description: "Balanced modern drum rack with transient attack snap and soft clip.",
        instrument: "drum_rack",
        fx: &["transient_shaper", "compressor", "rack_utility"],
        params: &[
            (None, "punch", 35.0),
            (None, "drive", 15.0),
            (Some(0), "attack", 28.0),
            (Some(0), "sustain", -10.0),
            (Some(0), "clip_mode", 0.0),
            (Some(1), "threshold", -16.0),
            (Some(1), "ratio", 3.5),
        ],
    },
    FactoryPreset {
        name: "Boom Bap Lo-Fi Kit",
        category: "Drums & Beats",
        description: "Crunchy 12-bit drum rack with analog saturation and tight room.",
        instrument: "drum_rack",
        fx: &["lofi", "saturator", "room_reverb", "transient_shaper"],
        params: &[
            (None, "tune", -1.5),
            (None, "drive", 25.0),
            (Some(0), "bits", 12.0),
            (Some(0), "sample_rate", 26000.0),
            (Some(0), "mix", 55.0),
            (Some(1), "drive", 8.0),
            (Some(2), "mix", 14.0),
            (Some(3), "attack", 22.0),
        ],
    },
    FactoryPreset {
        name: "Industrial Slam Kit",
        category: "Drums & Beats",
        description: "Aggressive distorted drum rack with hard clip ceiling and glue.",
        instrument: "drum_rack",
        fx: &["saturator", "transient_shaper", "compressor"],
        params: &[
            (None, "punch", 60.0),
            (None, "drive", 45.0),
            (Some(0), "drive", 18.0),
            (Some(0), "mix", 65.0),
            (Some(1), "attack", 45.0),
            (Some(1), "clip_mode", 1.0),
            (Some(1), "ceiling_db", -1.0),
        ],
    },
    FactoryPreset {
        name: "Trap 808 Sub Kit",
        category: "Drums & Beats",
        description: "Extended decay 808 kit with mono-bass utility and clip ceiling.",
        instrument: "drum_rack",
        fx: &["transient_shaper", "rack_utility", "maximizer"],
        params: &[
            (None, "decay", 125.0),
            (Some(0), "attack", 20.0),
            (Some(0), "ceiling_db", -0.5),
            (Some(1), "mono_bass_hz", 130.0),
            (Some(2), "ceiling", -0.3),
        ],
    },
    FactoryPreset {
        name: "Classic Synth Drums",
        category: "Drums & Beats",
        description: "Tight electronic drum synthesizer kit with transient punch.",
        instrument: "drum_synth",
        fx: &["transient_shaper", "eq_7band", "compressor"],
        params: &[(Some(0), "attack", 25.0), (Some(1), "low_shelf_gain", 2.0), (Some(1), "high_shelf_gain", 2.5), (Some(2), "ratio", 4.0)],
    },
    // --- GUITAR & METAL (5) ---
    FactoryPreset {
        name: "Djent Tight Rhythm",
        category: "Guitar & Metal",
        description: "Fast Metal Gate -> Neural Amp -> Dual 4x12 Cab IR -> Mid-focused EQ.",
        instrument: "",
        fx: &["metal_gate", "neural_amp", "cab_ir", "eq_7band", "rack_utility"],
        params: &[
            (Some(0), "thresh_db", -42.0),
            (Some(0), "attack_ms", 0.1),
            (Some(0), "release_ms", 28.0),
            (Some(1), "input_db", 6.0),
            (Some(1), "mid", 3.5),
            (Some(1), "treble", 2.0),
            (Some(3), "hpf_on", 1.0),
            (Some(3), "hpf_freq", 95.0),
            (Some(3), "low_mid_gain", -2.5),
        ],
    },
    FactoryPreset {
        name: "Melodic Metal Lead",
        category: "Guitar & Metal",
        description: "Sustained high-gain amp with dual-cab smoothness, delay, and plate.",
        instrument: "",
        fx: &["metal_gate", "neural_amp", "cab_ir", "mod_delay", "plate_reverb"],
        params: &[
            (Some(0), "thresh_db", -52.0),
            (Some(1), "input_db", 8.0),
            (Some(1), "mid", 4.0),
            (Some(1), "presence", 2.5),
            (Some(3), "time", 390.0),
            (Some(3), "feedback", 32.0),
            (Some(3), "mix", 24.0),
            (Some(4), "mix", 18.0),
        ],
    },
    FactoryPreset {
        name: "Crunch Rock Marshall",
        category: "Guitar & Metal",
        description: "Dynamic mid-gain British crunch with room mic ambience.",
        instrument: "",
        fx: &["neural_amp", "cab_ir", "compressor", "room_reverb"],
        params: &[
            (Some(0), "input_db", 1.5),
            (Some(0), "mid", 2.5),
            (Some(1), "lpf_hz", 7200.0),
            (Some(2), "threshold", -18.0),
            (Some(3), "mix", 16.0),
        ],
    },
    FactoryPreset {
        name: "Shimmer Clean Guitar",
        category: "Guitar & Metal",
        description: "Sparkling clean compressor -> stereo chorus -> modulated delay + hall.",
        instrument: "",
        fx: &["compressor", "chorus", "mod_delay", "plate_reverb"],
        params: &[
            (Some(0), "threshold", -22.0),
            (Some(0), "ratio", 3.0),
            (Some(0), "makeup", 3.0),
            (Some(1), "mix", 45.0),
            (Some(2), "time", 420.0),
            (Some(2), "mix", 30.0),
            (Some(3), "decay", 3.4),
            (Some(3), "mix", 35.0),
        ],
    },
    FactoryPreset {
        name: "Sludge Doom Fuzz",
        category: "Guitar & Metal",
        description: "Saturated rectifying fuzz + Neural Amp + subharmonic weight.",
        instrument: "",
        fx: &["saturator", "neural_amp", "cab_ir", "eq_7band"],
        params: &[
            (Some(0), "drive", 16.0),
            (Some(0), "bias", 35.0),
            (Some(1), "bass", 4.0),
            (Some(1), "input_db", 5.0),
            (Some(3), "low_shelf_gain", 3.0),
        ],
    },
    // --- FX CHAINS (5) ---
    FactoryPreset {
        name: "Parallel Drum Crush",
        category: "FX Chains",
        description: "Heavy NY-style parallel compression + transient punch + blendable Utility.",
        instrument: "",
        fx: &["compressor", "transient_shaper", "saturator", "rack_utility"],
        params: &[
            (Some(0), "threshold", -32.0),
            (Some(0), "ratio", 10.0),
            (Some(0), "attack", 1.5),
            (Some(0), "mix", 65.0),
            (Some(1), "attack", 30.0),
            (Some(2), "drive", 6.0),
            (Some(2), "mix", 50.0),
        ],
    },
    FactoryPreset {
        name: "Vocal Radio Polish",
        category: "FX Chains",
        description: "HPF cleanup -> smooth compressor -> de-esser -> plate shimmer.",
        instrument: "",
        fx: &["eq_7band", "compressor", "de_esser", "plate_reverb"],
        params: &[
            (Some(0), "hpf_on", 1.0),
            (Some(0), "hpf_freq", 100.0),
            (Some(0), "high_shelf_gain", 2.5),
            (Some(1), "threshold", -20.0),
            (Some(1), "ratio", 3.5),
            (Some(2), "threshold", -26.0),
            (Some(3), "pre_delay", 28.0),
            (Some(3), "mix", 18.0),
        ],
    },
    FactoryPreset {
        name: "Stereo Widener & Sub Lock",
        category: "FX Chains",
        description: "Keeps bass strictly mono below 130 Hz while widening stereo sides.",
        instrument: "",
        fx: &["rack_utility", "eq_7band"],
        params: &[(Some(0), "width", 145.0), (Some(0), "mono_bass_hz", 130.0), (Some(0), "dc_block", 1.0)],
    },
    FactoryPreset {
        name: "Dub Echo Wash",
        category: "FX Chains",
        description: "Filtered modulated delay into wide plate reverb for dub throws.",
        instrument: "",
        fx: &["mod_delay", "phaser", "plate_reverb"],
        params: &[
            (Some(0), "time", 360.0),
            (Some(0), "feedback", 58.0),
            (Some(0), "lpf", 4200.0),
            (Some(0), "mix", 45.0),
            (Some(1), "mix", 35.0),
            (Some(2), "decay", 4.2),
            (Some(2), "mix", 40.0),
        ],
    },
    FactoryPreset {
        name: "Lo-Fi Vinyl Texture",
        category: "FX Chains",
        description: "Warm bit/rate reduction, subtle crackle noise, and telephone band-limit.",
        instrument: "",
        fx: &["lofi", "saturator", "eq_7band"],
        params: &[
            (Some(0), "bits", 11.0),
            (Some(0), "sample_rate", 18000.0),
            (Some(0), "noise", 16.0),
            (Some(1), "drive", 5.0),
            (Some(2), "hpf_on", 1.0),
            (Some(2), "hpf_freq", 180.0),
            (Some(2), "lpf_on", 1.0),
            (Some(2), "lpf_freq", 6500.0),
        ],
    },
    // --- MASTERING (3) ---
    FactoryPreset {
        name: "EDM Loudness Master",
        category: "Mastering",
        description: "Sub-mono lock, glue compression, harmonic excite, and ceiling Maximizer.",
        instrument: "",
        fx: &["eq_7band", "compressor", "rack_utility", "maximizer"],
        params: &[
            (Some(0), "hpf_on", 1.0),
            (Some(0), "hpf_freq", 28.0),
            (Some(1), "threshold", -14.0),
            (Some(1), "ratio", 2.2),
            (Some(1), "sc_hpf_on", 1.0),
            (Some(2), "mono_bass_hz", 110.0),
            (Some(3), "threshold", -7.5),
            (Some(3), "ceiling", -0.3),
        ],
    },
    FactoryPreset {
        name: "Acoustic Dynamic Master",
        category: "Mastering",
        description: "Transparent mastering EQ, gentle 1.6:1 glue, and safe -1.0 dBTP limiter.",
        instrument: "",
        fx: &["eq_7band", "compressor", "maximizer"],
        params: &[
            (Some(0), "high_shelf_gain", 1.2),
            (Some(1), "threshold", -18.0),
            (Some(1), "ratio", 1.6),
            (Some(1), "attack", 25.0),
            (Some(2), "threshold", -3.5),
            (Some(2), "ceiling", -1.0),
        ],
    },
    FactoryPreset {
        name: "Club Soft-Clip Bus",
        category: "Mastering",
        description: "Controlled soft clipper + glue compressor + Utility gain trim.",
        instrument: "",
        fx: &["compressor", "transient_shaper", "maximizer", "rack_utility"],
        params: &[
            (Some(0), "threshold", -16.0),
            (Some(0), "ratio", 2.5),
            (Some(1), "ceiling_db", -1.5),
            (Some(1), "clip_mode", 0.0),
            (Some(2), "threshold", -6.0),
            (Some(2), "ceiling", -0.3),
        ],
    },
];

/// Applies a Core Library factory preset onto `tid` via registered engine commands.
pub fn apply_factory_preset(app: &mut SoundApp, tid: TrackId, preset: &FactoryPreset) {
    let is_inst_track = app.engine.session().track(tid).is_some_and(|tr| tr.kind == TrackKind::Instrument);
    if !preset.instrument.is_empty() && is_inst_track {
        let _ = app.engine.execute("mix.instrument", &json!({"track": tid.0, "plugin": preset.instrument}));
    }
    for slot in 0..INSERT_SLOTS {
        if let Some(&fx_id) = preset.fx.get(slot) {
            let _ = app.engine.execute("mix.insert", &json!({"track": tid.0, "slot": slot, "plugin": fx_id}));
        } else {
            let _ = app.engine.execute("mix.insert_remove", &json!({"track": tid.0, "slot": slot}));
        }
    }
    for &(slot_opt, param, val) in preset.params {
        let slot_val = match slot_opt {
            None => {
                if preset.instrument.is_empty() || !is_inst_track {
                    continue;
                }
                RackSlotRef::Instrument.to_cmd_value()
            }
            Some(i) => RackSlotRef::Insert(i).to_cmd_value(),
        };
        let _ = app.engine.execute("rack.set_param", &json!({"track": tid.0, "slot": slot_val, "param": param, "value": val}));
    }
    if !preset.instrument.is_empty() && is_inst_track {
        let _ = app.engine.execute("mix.input_monitor", &json!({"tracks": [tid.0], "value": true}));
    }
    app.rack.status = format!("Loaded Core Library preset: {}", preset.name);
}

/// Opens a file picker for `.sfz`, decodes referenced samples relative to the `.sfz` directory,
/// and swaps the bank lock-free into `sfz_player`.
pub fn load_sfz_dialog(app: &mut SoundApp) {
    let Some(sfz_path) = app.services.pick_open.as_ref().and_then(|f| f("Load SFZ Multisample (.sfz)", &["sfz"])) else {
        return;
    };
    let text = match std::fs::read_to_string(&sfz_path) {
        Ok(t) => t,
        Err(e) => {
            app.rack.status = format!("Could not read SFZ file: {e}");
            return;
        }
    };
    let def = sfz_player::parse_sfz(&text);
    if def.regions.is_empty() {
        app.rack.status = "SFZ file contained no `<region>` sample entries.".into();
        return;
    }

    let base_dir = sfz_path.parent().map(PathBuf::from).unwrap_or_default();
    let mut cache: HashMap<PathBuf, Arc<SfzSample>> = HashMap::new();
    let mut regions = Vec::with_capacity(def.regions.len());
    let mut missing = 0usize;

    for spec in &def.regions {
        let rel = spec.sample.replace('\\', "/");
        let full = base_dir.join(&rel);
        let smp = if let Some(cached) = cache.get(&full) {
            Some(Arc::clone(cached))
        } else if let Ok(bytes) = std::fs::read(&full)
            && let Ok((_, buf)) = craft_audio::decode(&bytes, None)
            && !buf.channels.is_empty()
        {
            let left = &buf.channels[0];
            let right = buf.channels.get(1).unwrap_or(left);
            if let Some(arc_smp) = SfzSample::from_stereo(buf.sample_rate as f32, left, right) {
                cache.insert(full, Arc::clone(&arc_smp));
                Some(arc_smp)
            } else {
                None
            }
        } else {
            None
        };

        let Some(sample) = smp else {
            missing += 1;
            continue;
        };
        regions.push(SfzRegion {
            lokey: spec.lokey,
            hikey: spec.hikey,
            root_key: spec.root_key,
            lovel: spec.lovel,
            hivel: spec.hivel,
            tune_cents: spec.tune_cents,
            gain: db_to_gain(spec.volume_db),
            pan: spec.pan,
            loop_mode: spec.loop_mode,
            loop_start: spec.loop_start,
            loop_end: spec.loop_end,
            sample,
        });
    }

    let name = sfz_path.file_stem().and_then(|s| s.to_str()).unwrap_or("SFZ Bank").to_string();
    let loaded_cnt = regions.len();
    if loaded_cnt == 0 {
        app.rack.status = format!("Could not decode any audio files referenced by `{name}` ({missing} missing).");
        return;
    }
    sfz_player::set_bank(SfzBank { name: name.clone(), source_path: Some(sfz_path.to_string_lossy().into_owned()), regions });
    app.rack.status = if missing > 0 {
        format!("Loaded SFZ `{name}`: {loaded_cnt} regions ({missing} missing audio files)")
    } else {
        format!("Loaded SFZ `{name}`: {loaded_cnt} multisample regions ready")
    };
}

/// Renders the searchable Core Library Preset Browser drawer inside Device Rack.
pub fn draw_core_library_drawer(app: &mut SoundApp, ui: &mut Ui, tid: TrackId, t: &Tokens) {
    let mut selected_preset: Option<&'static FactoryPreset> = None;
    let mut audition_preset: Option<&'static FactoryPreset> = None;

    Frame::group(ui.style()).fill(Color32::from_rgb(20, 24, 30)).stroke(Stroke::new(1.0, t.accent)).inner_margin(8.0).show(ui, |ui| {
        ui.vertical(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("SoundCraft Core Library (32 Factory Presets)").font(bold(12.0)).color(t.accent));
                ui.separator();
                ui.label("Search:");
                ui.add(egui::TextEdit::singleline(&mut app.rack.core_lib_search).desired_width(150.0));
                for &cat in CORE_CATEGORIES {
                    let active = app.rack.core_lib_category == cat;
                    if ui.selectable_label(active, cat).clicked() {
                        app.rack.core_lib_category = cat.to_string();
                    }
                }
            });

            ui.add_space(4.0);
            let q = app.rack.core_lib_search.trim().to_ascii_lowercase();
            let cat_filter = app.rack.core_lib_category.as_str();
            let is_inst_track = app.engine.session().track(tid).is_some_and(|tr| tr.kind == TrackKind::Instrument);

            ScrollArea::vertical().max_height(210.0).id_salt("core_lib_preset_scroll").show(ui, |ui| {
                egui::Grid::new("core_lib_grid").num_columns(2).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
                    let mut col = 0usize;
                    for preset in FACTORY_PRESETS {
                        if cat_filter != "All" && preset.category != cat_filter {
                            continue;
                        }
                        if !q.is_empty()
                            && !preset.name.to_ascii_lowercase().contains(&q)
                            && !preset.description.to_ascii_lowercase().contains(&q)
                            && !preset.category.to_ascii_lowercase().contains(&q)
                        {
                            continue;
                        }
                        Frame::group(ui.style()).fill(Color32::from_rgb(27, 31, 39)).inner_margin(6.0).show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(450.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(preset.name).strong().color(Color32::WHITE));
                                    ui.label(RichText::new(format!("[{}]", preset.category)).small().color(t.accent));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if !preset.instrument.is_empty()
                                            && is_inst_track
                                            && ui.small_button("Audition").on_hover_text("Load and audition C3").clicked()
                                        {
                                            audition_preset = Some(preset);
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(RichText::new("Load").small().color(Color32::WHITE))
                                                    .fill(Color32::from_rgb(44, 114, 82)),
                                            )
                                            .clicked()
                                        {
                                            selected_preset = Some(preset);
                                        }
                                    });
                                });
                                ui.label(RichText::new(preset.description).small().color(t.text_dim));
                            });
                        });
                        col += 1;
                        if col.is_multiple_of(2) {
                            ui.end_row();
                        }
                    }
                });
            });
        });
    });

    if let Some(p) = selected_preset {
        apply_factory_preset(app, tid, p);
    }
    if let Some(p) = audition_preset {
        apply_factory_preset(app, tid, p);
        send_virtual_midi(app, &[0x90, 60, 110]);
        app.rack.seq_held_notes.push((60, app.uptime + 0.35));
    }
}
