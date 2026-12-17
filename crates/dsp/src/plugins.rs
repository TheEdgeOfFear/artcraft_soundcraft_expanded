//! The built-in plugins and their registry.

pub mod auto_pan;
pub mod cab_ir;
pub mod drum_rack;
pub mod drums;
pub mod dynamics;
pub mod eq;
pub mod freq_shifter;
pub mod harmonic;
pub mod loopcraft_bridge;
pub mod metal_gate;
pub mod modulation;
pub mod neural_amp;
pub mod phase_align;
pub mod pitch;
pub mod rack_mod;
pub mod reverb;
pub mod sampler;
pub mod sfz_player;
pub mod strip;
pub mod synth;
pub mod tuner;
pub mod utility;

use crate::{Plugin, PluginInfo};

/// Every built-in plugin, in menu order.
pub(crate) static REGISTRY: &[&PluginInfo] = &[
    &eq::EQ1_INFO,
    &eq::EQ7_INFO,
    &dynamics::COMP_INFO,
    &dynamics::GATE_INFO,
    &metal_gate::METAL_GATE_INFO,
    &dynamics::DEESS_INFO,
    &dynamics::MAX_INFO,
    &rack_mod::TRANSIENT_SHAPER_INFO,
    &strip::STRIP_INFO,
    &reverb::ROOM_INFO,
    &reverb::PLATE_INFO,
    &modulation::DELAY_INFO,
    &auto_pan::AUTOPAN_INFO,
    &modulation::CHORUS_INFO,
    &modulation::FLANGER_INFO,
    &modulation::PHASER_INFO,
    &modulation::RING_INFO,
    &freq_shifter::FREQ_SHIFTER_INFO,
    &neural_amp::NEURAL_AMP_INFO,
    &cab_ir::CAB_IR_INFO,
    &harmonic::SAT_INFO,
    &harmonic::LOFI_INFO,
    &harmonic::RECT_INFO,
    &harmonic::SUB_INFO,
    &pitch::PITCH_INFO,
    &tuner::TUNER_INFO,
    &phase_align::PHASE_ALIGN_INFO,
    &utility::SHIFT_INFO,
    &utility::GAIN_INFO,
    &utility::TRIM_INFO,
    &utility::INVERT_INFO,
    &utility::DC_INFO,
    &utility::GEN_INFO,
    &utility::DITHER_INFO,
    &rack_mod::RACK_UTILITY_INFO,
    &synth::SYNTH_INFO,
    &drums::DRUM_INFO,
    &drum_rack::DRUM_RACK_INFO,
    &loopcraft_bridge::LOOPCRAFT_STUDIO_INFO,
    &sfz_player::SFZ_PLAYER_INFO,
    &sampler::SAMPLER_INFO,
];

/// Constructs an (unprepared) plugin by id.
pub(crate) fn instantiate(id: &str) -> Option<Box<dyn Plugin>> {
    Some(match id {
        "eq_1band" => Box::new(eq::Eq1::new()),
        "eq_7band" => Box::new(eq::Eq7::new()),
        "compressor" => Box::new(dynamics::Compressor::new()),
        "expander_gate" => Box::new(dynamics::ExpanderGate::new()),
        "metal_gate" => Box::new(metal_gate::MetalGate::new()),
        "de_esser" => Box::new(dynamics::DeEsser::new()),
        "maximizer" => Box::new(dynamics::Maximizer::new()),
        "transient_shaper" => Box::new(rack_mod::TransientShaper::new()),
        "channel_strip" => Box::new(strip::ChannelStrip::new()),
        "room_reverb" => Box::new(reverb::Reverb::room()),
        "plate_reverb" => Box::new(reverb::Reverb::plate()),
        "mod_delay" => Box::new(modulation::ModDelay::new()),
        "auto_pan" => Box::new(auto_pan::AutoPan::new()),
        "chorus" => Box::new(modulation::ModFx::chorus()),
        "flanger" => Box::new(modulation::ModFx::flanger()),
        "phaser" => Box::new(modulation::Phaser::new()),
        "ring_mod" => Box::new(modulation::RingMod::new()),
        "freq_shifter" => Box::new(freq_shifter::FreqShifter::new()),
        "neural_amp" => Box::new(neural_amp::NeuralAmp::new()),
        "cab_ir" => Box::new(cab_ir::CabIr::new()),
        "saturator" => Box::new(harmonic::Saturator::new()),
        "lofi" => Box::new(harmonic::LoFi::new()),
        "rectifier" => Box::new(harmonic::Rectifier::new()),
        "subharmonic" => Box::new(harmonic::SubHarmonic::new()),
        "pitch_shifter" => Box::new(pitch::PitchShifter::new()),
        "tuner" => Box::new(tuner::ChromaticTuner::new()),
        "phase_align" => Box::new(phase_align::PhaseAlign::new()),
        "time_shift" => Box::new(utility::TimeShift::new()),
        "gain" => Box::new(utility::Gain::new()),
        "trim" => Box::new(utility::Trim::new()),
        "invert" => Box::new(utility::Invert::default()),
        "dc_offset_removal" => Box::new(utility::DcRemoval::new()),
        "signal_generator" => Box::new(utility::SignalGenerator::new()),
        "dither" => Box::new(utility::Dither::new()),
        "rack_utility" => Box::new(rack_mod::RackUtility::new()),
        "subtractive_synth" => Box::new(synth::SubtractiveSynth::new()),
        "drum_synth" => Box::new(drums::DrumSynth::new()),
        "drum_rack" => Box::new(drum_rack::DrumRack::new()),
        "loopcraft_studio" => Box::new(loopcraft_bridge::LoopcraftStudio::new()),
        "sfz_player" => Box::new(sfz_player::SfzPlayer::new()),
        "sampler" => Box::new(sampler::Sampler::new()),
        _ => return None,
    })
}
