//! What a channel does to the notes it is given, whatever instrument plays them: polyphony, cut
//! groups, an arpeggiator, note echoes, timing, tuning and levels, and layering. Like a plugin's
//! parameters the settings are numbers described by one table ([`ChannelSettings::FIELDS`]), so
//! the editor, the commands, the CLI and MCP address them all the same way.

use serde::{Deserialize, Serialize};

use crate::{ParamDesc, STEP, Tick};

const OFF_ON: &[&str] = &["Off", "On"];
/// The arpeggiator's directions; 0 is off.
pub const ARPS: &[&str] = &["Off", "Up", "Down", "Up-down", "Random"];
/// The step divisions an arpeggio or an echo is timed by, and each one's length in ticks.
pub const DIVISIONS: &[&str] =
    &["1/4 step", "1/3 step", "1/2 step", "2/3 step", "1 step", "1.5 steps", "2 steps", "3 steps", "4 steps", "6 steps", "8 steps"];
const DIVISION_TICKS: [Tick; 11] = [STEP / 4, STEP / 3, STEP / 2, STEP * 2 / 3, STEP, STEP * 3 / 2, STEP * 2, STEP * 3, STEP * 4, STEP * 6, STEP * 8];

/// What a setting's number stands for.
trait Kind {
    /// Whether only whole numbers mean something.
    const WHOLE: bool;
    fn of(value: f32) -> Self;
}

impl Kind for f32 {
    const WHOLE: bool = false;
    fn of(value: f32) -> Self {
        value
    }
}

impl Kind for u8 {
    const WHOLE: bool = true;
    fn of(value: f32) -> Self {
        value.round() as u8
    }
}

impl Kind for i8 {
    const WHOLE: bool = true;
    fn of(value: f32) -> Self {
        value.round() as i8
    }
}

impl Kind for bool {
    const WHOLE: bool = true;
    fn of(value: f32) -> Self {
        value >= 0.5
    }
}

/// One channel setting: its range and labels, and how to reach it.
pub struct Setting {
    pub desc: ParamDesc,
    /// Whether only whole numbers mean something (a count, a key, a choice).
    pub whole: bool,
    pub get: fn(&ChannelSettings) -> f32,
    set: fn(&mut ChannelSettings, f32),
}

/// Declares the settings once: the stored field (a number, as a plugin's parameters are), its
/// entry in [`ChannelSettings::FIELDS`], and a method of the same name that reads it as what it
/// means, inside its range whatever a hand-edited file holds.
macro_rules! settings {
    ($($(#[$doc:meta])* $field:ident: $kind:ty = $default:literal, $name:literal, $min:literal..$max:literal, $choices:expr;)*) => {
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct ChannelSettings {
            $($(#[$doc])* pub $field: f32,)*
            /// A layer channel: the ids of the channels that play every note this one is given,
            /// each with its own settings.
            pub layer: Vec<u32>,
        }

        impl Default for ChannelSettings {
            fn default() -> Self {
                ChannelSettings { $($field: $default,)* layer: Vec::new() }
            }
        }

        impl ChannelSettings {
            pub const FIELDS: &'static [Setting] = &[$(Setting {
                desc: ParamDesc { id: stringify!($field), name: $name, min: $min, max: $max, default: $default, choices: $choices },
                whole: <$kind as Kind>::WHOLE,
                get: |s| s.$field,
                set: |s, value| s.$field = value,
            },)*];

            $(pub fn $field(&self) -> $kind {
                <$kind as Kind>::of(if self.$field.is_finite() { self.$field.clamp($min, $max) } else { $default })
            })*
        }
    };
}

settings! {
    /// The most notes held at once; a further one ends the oldest. 0 is no limit.
    max_voices: u8 = 0.0, "Max poly", 0.0..32.0, &[];
    /// One note at a time: a new one ends the one before it.
    mono: bool = 0.0, "Mono", 0.0..1.0, OFF_ON;
    /// Milliseconds a mono channel takes to glide to a note that starts while another is held.
    porta: f32 = 0.0, "Porta ms", 0.0..2000.0, &[];
    /// The cut group a note of this channel silences (0 = none)…
    cut: u8 = 0.0, "Cut", 0.0..99.0, &[];
    /// …and the group whose notes silence this channel: an open hat cut by the closed one.
    cut_by: u8 = 0.0, "Cut by", 0.0..99.0, &[];
    /// An index into [`ARPS`].
    arp: u8 = 0.0, "Arp", 0.0..4.0, ARPS;
    /// Octaves the arpeggio runs over.
    arp_range: u8 = 1.0, "Arp range", 1.0..4.0, &[];
    /// An index into [`DIVISIONS`]: the time from one arpeggio step to the next.
    arp_rate: u8 = 4.0, "Arp rate", 0.0..10.0, DIVISIONS;
    /// How much of its step an arpeggio note is held for.
    arp_gate: f32 = 0.8, "Arp gate", 0.05..1.0, &[];
    /// How often each arpeggio note plays before the next.
    arp_repeat: u8 = 1.0, "Arp repeat", 1.0..8.0, &[];
    /// How often a note is played again after itself.
    echoes: u8 = 0.0, "Echoes", 0.0..16.0, &[];
    /// An index into [`DIVISIONS`]: the time from one echo to the next.
    echo_time: u8 = 6.0, "Echo time", 0.0..10.0, DIVISIONS;
    /// The velocity of each echo over the one before it.
    echo_feedback: f32 = 0.6, "Echo feed", 0.0..1.0, &[];
    /// Semitones each echo is from the one before it.
    echo_pitch: i8 = 0.0, "Echo pitch", -24.0..24.0, &[];
    /// How far the echoes swing from side to side.
    echo_pan: f32 = 0.0, "Ping-pong", 0.0..1.0, &[];
    /// How much of the project's swing this channel takes.
    swing: f32 = 1.0, "Swing mix", 0.0..1.0, &[];
    /// Milliseconds every note plays early (negative) or late.
    offset: f32 = 0.0, "Shift ms", -100.0..100.0, &[];
    /// The length of every note, as a multiple of what is written.
    gate: f32 = 1.0, "Length", 0.1..4.0, &[];
    /// Semitones every note is transposed by.
    coarse: i8 = 0.0, "Transpose", -48.0..48.0, &[];
    /// Cents on top.
    fine: f32 = 0.0, "Fine", -100.0..100.0, &[];
    /// How much a note's velocity sets its level: at 0 every note is as loud.
    vel_amount: f32 = 1.0, "Vel > vol", 0.0..1.0, &[];
    /// The keys the channel answers to; notes outside are not played.
    key_low: u8 = 0.0, "Key low", 0.0..127.0, &[];
    key_high: u8 = 127.0, "Key high", 0.0..127.0, &[];
    /// The velocity every note plays at, whatever its own; 0 leaves the notes theirs.
    fixed_vel: f32 = 0.0, "Fixed vel", 0.0..1.0, &[];
    /// Semitones a keyboard's pitch wheel bends the channel either way, at its stops.
    bend_range: u8 = 2.0, "Bend range", 1.0..48.0, &[];
}

impl ChannelSettings {
    /// Sets the setting `id` names, inside its range; `false` when there is none or `value` is no number.
    pub fn set(&mut self, id: &str, value: f32) -> bool {
        Self::FIELDS.iter().position(|f| f.desc.id == id).is_some_and(|index| self.set_at(index, value))
    }

    /// As [`ChannelSettings::set`], for the setting at `index` of [`ChannelSettings::FIELDS`].
    pub fn set_at(&mut self, index: usize, value: f32) -> bool {
        let Some(field) = Self::FIELDS.get(index).filter(|_| value.is_finite()) else { return false };
        (field.set)(self, value.clamp(field.desc.min, field.desc.max));
        true
    }

    /// Takes every number of `other` as it is stored, and leaves the layer alone: nothing is allocated.
    pub fn copy_numbers(&mut self, other: &ChannelSettings) {
        for field in Self::FIELDS {
            (field.set)(self, (field.get)(other));
        }
    }
}

/// The length in ticks of the step division `index` of [`DIVISIONS`].
pub fn division(index: u8) -> Tick {
    DIVISION_TICKS.get(usize::from(index)).copied().unwrap_or(STEP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_describes_every_setting() {
        let mut s = ChannelSettings::default();
        assert_eq!(DIVISIONS.len(), DIVISION_TICKS.len());
        assert_eq!((division(0), division(4), division(10), division(99)), (6, STEP, 192, STEP));
        for f in ChannelSettings::FIELDS {
            let d = f.desc;
            assert!(d.min <= d.default && d.default <= d.max && (f.get)(&s) == d.default, "{}", d.id);
            assert!(d.choices.is_empty() || (f.whole && d.min == 0.0 && d.max == (d.choices.len() - 1) as f32), "{}", d.id);
            assert!(s.set(d.id, 1e9) && (f.get)(&s) == d.max && s.set(d.id, -1e9) && (f.get)(&s) == d.min, "{}", d.id);
            assert!(!s.set(d.id, f32::NAN) && (f.get)(&s) == d.min, "{}", d.id);
        }
        assert!(!s.set("nope", 1.0));
    }

    #[test]
    fn settings_read_as_what_they_mean_whatever_the_file_holds() {
        let old: crate::Channel = serde_json::from_str(r#"{"name": "X"}"#).unwrap();
        assert_eq!(old.settings, ChannelSettings::default());
        let s: ChannelSettings =
            serde_json::from_str(r#"{"arp": 2.4, "mono": 1, "coarse": -700, "echoes": 1e30, "key_high": -3, "gate": 0, "future": 1, "layer": [3]}"#)
                .unwrap();
        assert_eq!((s.arp(), s.mono(), s.coarse(), s.echoes(), s.key_high(), s.gate(), &s.layer[..]), (2, true, -48, 16, 0, 0.1, &[3][..]));
        let wild = ChannelSettings { porta: f32::NAN, arp_rate: f32::INFINITY, fine: f32::NEG_INFINITY, ..ChannelSettings::default() };
        assert_eq!((wild.porta(), wild.arp_rate(), wild.fine()), (0.0, 4, 0.0));
        assert_eq!(serde_json::from_str::<ChannelSettings>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
    }
}
