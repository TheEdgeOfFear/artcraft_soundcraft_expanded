//! Bidirectional Mackie Control Universal (MCU) control surface support, tuned for out-of-the-box
//! integration with the Behringer X-Touch One (0808-AAG) in MC mode.
//!
//! Uses `midir` on Windows, macOS and Linux; compiles to a no-op stub on other targets (FreeBSD,
//! WebAssembly).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

/// Whether a MIDI port name looks like a Behringer X-Touch One or Mackie Control surface.
pub fn is_mcu_port(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("x-touch") || lower.contains("xtouch") || lower.contains("mackie") || lower.contains("mcu")
}

/// Incoming events decoded from an MCU / Behringer X-Touch One surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum McuEvent {
    /// Channel 1 motorized fader moved to a gain in dB (`-144.0..=12.0`).
    FaderDb(f32),
    /// Channel 1 fader touched (`true`) or released (`false`).
    FaderTouch(bool),
    /// V-Pot rotary encoder turned by signed relative detents (`+` CW, `-` CCW).
    VPot(i8),
    /// V-Pot encoder pressed (center pan).
    VPotPress,
    /// Jog wheel rotated by signed relative detents (`+` CW, `-` CCW).
    Jog(i8),
    RecArm,
    Solo,
    Mute,
    Select,
    MasterToggle,
    BankLeft,
    BankRight,
    ChannelLeft,
    ChannelRight,
    Read,
    Write,
    Touch,
    Latch,
    Save,
    Undo,
    Marker,
    Nudge,
    Cycle,
    Click,
    Rewind,
    FastForward,
    Stop,
    Play,
    Record,
    Up,
    Down,
    Left,
    Right,
    Zoom,
    Scrub,
    /// MCU Function key `1..=8` (F1 = Note `0x36` .. F8 = Note `0x3D`).
    FnKey(u8),
}

/// Raw MIDI packet received from an MCU surface, paired with its standard decoded [`McuEvent`]
/// (if any) so custom user bindings can inspect or override any physical control 1:1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct McuPacket {
    pub raw: [u8; 3],
    pub event: Option<McuEvent>,
}

/// Live DAW state pushed back to the X-Touch One (motorized fader, LEDs, meter, scribble strip,
/// 7-segment timecode display).
#[derive(Debug, Clone, PartialEq)]
pub struct McuFeedback {
    /// Selected track (or Master) fader level in dB (`-144.0..=12.0`).
    pub volume_db: f32,
    /// Pan (`-1.0..=1.0`).
    pub pan: f32,
    /// Peak meter linear amplitude (`0.0..=1.0+`).
    pub meter_peak: f32,
    /// True while the user's finger is touching the motorized fader (suppresses motor fight).
    pub fader_touched: bool,
    pub rec_arm: bool,
    pub solo: bool,
    pub mute: bool,
    pub selected: bool,
    pub master_mode: bool,
    pub playing: bool,
    pub stopped: bool,
    pub recording: bool,
    pub loop_on: bool,
    pub click_on: bool,
    pub auto_read: bool,
    pub auto_write: bool,
    pub auto_touch: bool,
    pub auto_latch: bool,
    pub zoom_mode: bool,
    pub scrub_mode: bool,
    /// Top row of the LCD scribble strip (7 ASCII chars, padded/truncated).
    pub scribble_top: [u8; 7],
    /// Bottom row of the LCD scribble strip (7 ASCII chars, padded/truncated).
    pub scribble_bottom: [u8; 7],
    /// 10-character timecode / Bars|Beats digits (left-to-right; spaces or ASCII `'0'..='9'`).
    pub timecode: [u8; 10],
}

impl Default for McuFeedback {
    fn default() -> Self {
        Self {
            volume_db: 0.0,
            pan: 0.0,
            meter_peak: 0.0,
            fader_touched: false,
            rec_arm: false,
            solo: false,
            mute: false,
            selected: false,
            master_mode: false,
            playing: false,
            stopped: true,
            recording: false,
            loop_on: false,
            click_on: false,
            auto_read: false,
            auto_write: false,
            auto_touch: false,
            auto_latch: false,
            zoom_mode: false,
            scrub_mode: false,
            scribble_top: *b"       ",
            scribble_bottom: *b"       ",
            timecode: *b"   1010000",
        }
    }
}

/// Formats `text` into a 7-byte ASCII scribble-strip row (padded with spaces).
pub fn format_scribble(text: &str) -> [u8; 7] {
    let mut out = *b"       ";
    for (dst, ch) in out.iter_mut().zip(text.chars().filter(char::is_ascii)) {
        *dst = if ch.is_ascii_graphic() || ch == ' ' { ch as u8 } else { b' ' };
    }
    out
}

/// Converts a 14-bit MCU pitch-bend fader value (`0..=16383`) to dB (`-144.0..=12.0`).
/// Standard MCU taper places unity gain (`0 dB`) near 75% fader travel (`12288`).
pub fn fader_u14_to_db(raw: u16) -> f32 {
    let v = f32::from(raw.min(16_383)) / 16_383.0;
    if v <= 0.0005 {
        return -144.0;
    }
    if v >= 0.75 {
        // 0.75..=1.0 -> 0.0..=+12.0 dB
        ((v - 0.75) / 0.25) * 12.0
    } else if v >= 0.25 {
        // 0.25..=0.75 -> -30.0..=0.0 dB
        ((v - 0.75) / 0.50) * 30.0
    } else {
        // 0.0..=0.25 -> -144.0..=-30.0 dB (curved toward -inf)
        let t = v / 0.25;
        -144.0 + t.sqrt() * 114.0
    }
}

/// Inverse of [`fader_u14_to_db`]: converts dB (`-144.0..=12.0`) to 14-bit MCU pitch-bend (`0..=16383`).
pub fn db_to_fader_u14(db: f32) -> u16 {
    if !db.is_finite() || db <= -140.0 {
        return 0;
    }
    let db = db.clamp(-144.0, 12.0);
    let norm = if db >= 0.0 {
        0.75 + (db / 12.0) * 0.25
    } else if db >= -30.0 {
        0.75 + (db / 30.0) * 0.50
    } else {
        let t = ((db + 144.0) / 114.0).clamp(0.0, 1.0);
        t * t * 0.25
    };
    (norm.clamp(0.0, 1.0) * 16_383.0).round() as u16
}

/// Decodes a relative MCU rotary value (`1..=63` CW, `65..=127` CCW).
fn decode_relative(val: u8) -> i8 {
    let v = val & 0x7F;
    if v == 0 {
        0
    } else if v < 64 {
        v as i8
    } else {
        -((v - 64) as i8)
    }
}

/// Decodes a raw MIDI message from an MCU / Behringer X-Touch One into an [`McuEvent`].
pub fn decode_midi(msg: &[u8]) -> Option<McuEvent> {
    let status = *msg.first()?;
    let d1 = *msg.get(1).unwrap_or(&0) & 0x7F;
    let d2 = *msg.get(2).unwrap_or(&0) & 0x7F;
    match status {
        // Pitch Bend on channel 1 (or master channel 9 = 0xE8) -> motorized fader.
        0xE0 | 0xE8 => {
            let raw = u16::from(d1) | (u16::from(d2) << 7);
            Some(McuEvent::FaderDb(fader_u14_to_db(raw)))
        }
        // Control Change on channel 1 -> V-Pot or Jog Wheel.
        0xB0 => match d1 {
            0x10 => Some(McuEvent::VPot(decode_relative(d2))),
            0x3C | 0x58 => Some(McuEvent::Jog(decode_relative(d2))),
            _ => None,
        },
        // Note On on channel 1 -> buttons and fader touch.
        0x90 => {
            if d1 == 0x68 || d1 == 0x70 {
                return Some(McuEvent::FaderTouch(d2 > 0));
            }
            if d2 == 0 {
                return None;
            }
            match d1 {
                0x00 => Some(McuEvent::RecArm),
                0x08 => Some(McuEvent::Solo),
                0x10 => Some(McuEvent::Mute),
                0x18 => Some(McuEvent::Select),
                0x20 => Some(McuEvent::VPotPress),
                0x2E => Some(McuEvent::BankLeft),
                0x2F => Some(McuEvent::BankRight),
                0x30 => Some(McuEvent::ChannelLeft),
                0x31 => Some(McuEvent::ChannelRight),
                0x32 => Some(McuEvent::MasterToggle),
                0x36..=0x3D => Some(McuEvent::FnKey(d1 - 0x36 + 1)),
                0x4A => Some(McuEvent::Read),
                0x4B => Some(McuEvent::Write),
                0x4D => Some(McuEvent::Touch),
                0x4E => Some(McuEvent::Latch),
                0x50 => Some(McuEvent::Save),
                0x51 => Some(McuEvent::Undo),
                0x54 => Some(McuEvent::Marker),
                0x55 => Some(McuEvent::Nudge),
                0x56 => Some(McuEvent::Cycle),
                0x59 => Some(McuEvent::Click),
                0x5B => Some(McuEvent::Rewind),
                0x5C => Some(McuEvent::FastForward),
                0x5D => Some(McuEvent::Stop),
                0x5E => Some(McuEvent::Play),
                0x5F => Some(McuEvent::Record),
                0x60 => Some(McuEvent::Up),
                0x61 => Some(McuEvent::Down),
                0x62 => Some(McuEvent::Left),
                0x63 => Some(McuEvent::Right),
                0x64 => Some(McuEvent::Zoom),
                0x65 => Some(McuEvent::Scrub),
                _ => None,
            }
        }
        0x80 if d1 == 0x68 || d1 == 0x70 => Some(McuEvent::FaderTouch(false)),
        _ => None,
    }
}

/// Human-readable MCU button name for a channel-1 Note On (`0x90`), if known.
pub fn mcu_button_name(status: u8, d1: u8) -> Option<&'static str> {
    if status & 0xF0 != 0x90 {
        return None;
    }
    match d1 & 0x7F {
        0x00 => Some("MCU Rec"),
        0x08 => Some("MCU Solo"),
        0x10 => Some("MCU Mute"),
        0x18 => Some("MCU Select"),
        0x20 => Some("MCU V-Pot Press"),
        0x2E => Some("MCU Bank Left"),
        0x2F => Some("MCU Bank Right"),
        0x30 => Some("MCU Channel Left"),
        0x31 => Some("MCU Channel Right"),
        0x32 => Some("MCU Master"),
        0x36 => Some("MCU F1"),
        0x37 => Some("MCU F2"),
        0x38 => Some("MCU F3"),
        0x39 => Some("MCU F4"),
        0x3A => Some("MCU F5"),
        0x3B => Some("MCU F6"),
        0x3C => Some("MCU F7"),
        0x3D => Some("MCU F8"),
        0x4A => Some("MCU Read"),
        0x4B => Some("MCU Write"),
        0x4D => Some("MCU Touch"),
        0x4E => Some("MCU Latch"),
        0x50 => Some("MCU Save"),
        0x51 => Some("MCU Undo"),
        0x54 => Some("MCU Marker"),
        0x55 => Some("MCU Nudge"),
        0x56 => Some("MCU Cycle"),
        0x59 => Some("MCU Click"),
        0x5B => Some("MCU Rewind"),
        0x5C => Some("MCU Fast Forward"),
        0x5D => Some("MCU Stop"),
        0x5E => Some("MCU Play"),
        0x5F => Some("MCU Record"),
        0x60 => Some("MCU Up"),
        0x61 => Some("MCU Down"),
        0x62 => Some("MCU Left"),
        0x63 => Some("MCU Right"),
        0x64 => Some("MCU Zoom"),
        0x65 => Some("MCU Scrub"),
        _ => None,
    }
}

/// Builds an MCU LCD scribble-strip SysEx packet for Channel 1 (`row = 0` top, `row = 1` bottom).
pub fn scribble_sysex(row: u8, text: &[u8; 7]) -> [u8; 15] {
    let offset = if row == 0 { 0x00 } else { 0x38 };
    [0xF0, 0x00, 0x00, 0x66, 0x14, 0x12, offset, text[0], text[1], text[2], text[3], text[4], text[5], text[6], 0xF7]
}

/// Maps pan (`-1.0..=1.0`) to the MCU V-Pot boost/cut LED ring byte (`0x11..=0x1B`, center `0x16`).
pub fn pan_to_vpot_led(pan: f32) -> u8 {
    let step = ((pan.clamp(-1.0, 1.0) + 1.0) * 5.0).round() as u8;
    0x11 + step.min(10)
}

/// Maps linear peak amplitude (`0.0..=1.0+`) to an MCU meter level (`0..=12`, `14` = clip).
pub fn peak_to_mcu_meter(peak: f32) -> u8 {
    if !peak.is_finite() || peak < 1e-4 {
        return 0;
    }
    if peak >= 1.0 {
        return 14;
    }
    let db = 20.0 * peak.log10();
    let norm = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
    (norm * 12.0).round() as u8
}

/// Maps an ASCII character to the MCU 7-segment display byte (`0x20..=0x3F`).
fn mcu_digit_char(ch: u8) -> u8 {
    match ch {
        b'0'..=b'9' => ch,
        _ => b' ',
    }
}

/// Snapshot of available MIDI ports and active connection state for Preferences UI.
#[derive(Debug, Clone, Default)]
pub struct McuStatus {
    pub connected_in: Option<String>,
    pub connected_out: Option<String>,
    pub available_in: Vec<String>,
    pub available_out: Vec<String>,
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod native {
    use super::{
        Arc, McuEvent, McuFeedback, McuPacket, McuStatus, Mutex, PoisonError, VecDeque, db_to_fader_u14, decode_midi, is_mcu_port, mcu_digit_char,
        pan_to_vpot_led, peak_to_mcu_meter, scribble_sysex,
    };
    use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

    pub struct McuSurface {
        queue: Arc<Mutex<VecDeque<McuPacket>>>,
        in_conn: Option<(String, MidiInputConnection<()>)>,
        out_conn: Option<(String, MidiOutputConnection)>,
        last_sent: Option<McuFeedback>,
        last_meter: u8,
    }

    impl Default for McuSurface {
        fn default() -> Self {
            Self::new()
        }
    }

    impl McuSurface {
        pub fn new() -> Self {
            Self { queue: Arc::new(Mutex::new(VecDeque::with_capacity(128))), in_conn: None, out_conn: None, last_sent: None, last_meter: 0 }
        }

        pub fn is_connected(&self) -> bool {
            self.in_conn.is_some() || self.out_conn.is_some()
        }

        pub fn disconnect(&mut self) {
            self.in_conn = None;
            self.out_conn = None;
            self.last_sent = None;
        }

        pub fn status(&self) -> McuStatus {
            let available_in =
                MidiInput::new("SoundCraft MCU Probe").map(|m| m.ports().iter().filter_map(|p| m.port_name(p).ok()).collect()).unwrap_or_default();
            let available_out =
                MidiOutput::new("SoundCraft MCU Probe").map(|m| m.ports().iter().filter_map(|p| m.port_name(p).ok()).collect()).unwrap_or_default();
            McuStatus {
                connected_in: self.in_conn.as_ref().map(|(n, _)| n.clone()),
                connected_out: self.out_conn.as_ref().map(|(n, _)| n.clone()),
                available_in,
                available_out,
            }
        }

        /// Scans MIDI ports and connects to the requested port names, or auto-connects to a
        /// Behringer X-Touch One / Mackie Control surface when `auto_connect` is true.
        pub fn sync_ports(&mut self, auto_connect: bool, want_in: Option<&str>, want_out: Option<&str>) {
            let pick_in = |name: &str| match want_in {
                Some(w) => name == w,
                None => auto_connect && is_mcu_port(name),
            };
            let pick_out = |name: &str| match want_out {
                Some(w) => name == w,
                None => auto_connect && is_mcu_port(name),
            };

            // Verify existing connections still match desired selection and still exist.
            if let Ok(probe) = MidiInput::new("SoundCraft MCU In Probe") {
                let names: Vec<String> = probe.ports().iter().filter_map(|p| probe.port_name(p).ok()).collect();
                if let Some((cur, _)) = &self.in_conn
                    && (!pick_in(cur) || !names.iter().any(|n| n == cur))
                {
                    self.in_conn = None;
                }
                if self.in_conn.is_none()
                    && let Some(target_name) = names.iter().find(|n| pick_in(n)).cloned()
                {
                    self.open_input(&target_name);
                }
            }

            if let Ok(probe) = MidiOutput::new("SoundCraft MCU Out Probe") {
                let names: Vec<String> = probe.ports().iter().filter_map(|p| probe.port_name(p).ok()).collect();
                if let Some((cur, _)) = &self.out_conn
                    && (!pick_out(cur) || !names.iter().any(|n| n == cur))
                {
                    self.out_conn = None;
                    self.last_sent = None;
                }
                if self.out_conn.is_none()
                    && let Some(target_name) = names.iter().find(|n| pick_out(n)).cloned()
                {
                    self.open_output(&target_name);
                }
            }
        }

        fn open_input(&mut self, name: &str) {
            let Ok(mut midi_in) = MidiInput::new("SoundCraft MCU In") else { return };
            midi_in.ignore(Ignore::None);
            let Some(port) = midi_in.ports().into_iter().find(|p| midi_in.port_name(p).ok().as_deref() == Some(name)) else { return };
            let q = Arc::clone(&self.queue);
            match midi_in.connect(
                &port,
                "soundcraft-mcu-in",
                move |_stamp, msg, _| {
                    let Some(&status) = msg.first() else { return };
                    // Skip realtime/SysEx status bytes (`0xF0..=0xFF`); keep channel messages.
                    if status >= 0xF0 {
                        return;
                    }
                    let raw = [status, msg.get(1).copied().unwrap_or(0) & 0x7F, msg.get(2).copied().unwrap_or(0) & 0x7F];
                    let event = decode_midi(msg);
                    let mut guard = q.lock().unwrap_or_else(PoisonError::into_inner);
                    if guard.len() < 256 {
                        guard.push_back(McuPacket { raw, event });
                    }
                },
                (),
            ) {
                Ok(conn) => {
                    log::info!("MCU control surface input connected: {name}");
                    self.in_conn = Some((name.to_string(), conn));
                }
                Err(e) => log::warn!("failed to open MCU input `{name}`: {e}"),
            }
        }

        fn open_output(&mut self, name: &str) {
            let Ok(midi_out) = MidiOutput::new("SoundCraft MCU Out") else { return };
            let Some(port) = midi_out.ports().into_iter().find(|p| midi_out.port_name(p).ok().as_deref() == Some(name)) else { return };
            match midi_out.connect(&port, "soundcraft-mcu-out") {
                Ok(conn) => {
                    log::info!("MCU control surface output connected: {name}");
                    self.out_conn = Some((name.to_string(), conn));
                    self.last_sent = None;
                }
                Err(e) => log::warn!("failed to open MCU output `{name}`: {e}"),
            }
        }

        /// Drains all incoming decoded events received since the last call.
        pub fn drain(&mut self, out: &mut Vec<McuEvent>) {
            let mut guard = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
            out.extend(guard.drain(..).filter_map(|p| p.event));
        }

        /// Drains all incoming raw MIDI packets paired with their decoded [`McuEvent`].
        pub fn drain_packets(&mut self, out: &mut Vec<McuPacket>) {
            let mut guard = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
            out.extend(guard.drain(..));
        }

        /// Sends changed feedback (motorized fader, LEDs, V-Pot ring, meter, scribble strip,
        /// timecode) to the connected control surface.
        pub fn send_feedback(&mut self, fb: &McuFeedback) {
            let Some((_, conn)) = self.out_conn.as_mut() else { return };
            let prev = self.last_sent.as_ref();

            // Motorized fader (suppressed while touched so the motor doesn't fight the user).
            if !fb.fader_touched {
                let raw = db_to_fader_u14(fb.volume_db);
                let prev_raw = prev.map(|p| db_to_fader_u14(p.volume_db));
                if prev_raw != Some(raw) {
                    let _ = conn.send(&[0xE0, (raw & 0x7F) as u8, ((raw >> 7) & 0x7F) as u8]);
                }
            }

            // V-Pot LED ring.
            let ring = pan_to_vpot_led(fb.pan);
            if prev.map(|p| pan_to_vpot_led(p.pan)) != Some(ring) {
                let _ = conn.send(&[0xB0, 0x30, ring]);
            }

            // Channel LED meter (always update when level changes).
            let meter = peak_to_mcu_meter(fb.meter_peak);
            if meter != self.last_meter {
                let _ = conn.send(&[0xD0, meter]);
                self.last_meter = meter;
            }

            // Button LEDs.
            let leds: [(u8, bool, Option<bool>); 16] = [
                (0x00, fb.rec_arm, prev.map(|p| p.rec_arm)),
                (0x08, fb.solo, prev.map(|p| p.solo)),
                (0x10, fb.mute, prev.map(|p| p.mute)),
                (0x18, fb.selected, prev.map(|p| p.selected)),
                (0x32, fb.master_mode, prev.map(|p| p.master_mode)),
                (0x4A, fb.auto_read, prev.map(|p| p.auto_read)),
                (0x4B, fb.auto_write, prev.map(|p| p.auto_write)),
                (0x4D, fb.auto_touch, prev.map(|p| p.auto_touch)),
                (0x4E, fb.auto_latch, prev.map(|p| p.auto_latch)),
                (0x56, fb.loop_on, prev.map(|p| p.loop_on)),
                (0x59, fb.click_on, prev.map(|p| p.click_on)),
                (0x5D, fb.stopped, prev.map(|p| p.stopped)),
                (0x5E, fb.playing, prev.map(|p| p.playing)),
                (0x5F, fb.recording, prev.map(|p| p.recording)),
                (0x64, fb.zoom_mode, prev.map(|p| p.zoom_mode)),
                (0x65, fb.scrub_mode, prev.map(|p| p.scrub_mode)),
            ];
            for (note, on, old) in leds {
                if old != Some(on) {
                    let _ = conn.send(&[0x90, note, if on { 0x7F } else { 0x00 }]);
                }
            }

            // LCD scribble strip (top & bottom rows).
            if prev.map(|p| p.scribble_top) != Some(fb.scribble_top) {
                let _ = conn.send(&scribble_sysex(0, &fb.scribble_top));
            }
            if prev.map(|p| p.scribble_bottom) != Some(fb.scribble_bottom) {
                let _ = conn.send(&scribble_sysex(1, &fb.scribble_bottom));
            }

            // 10-digit 7-segment display (MCU CC 0x40 is rightmost digit, 0x49 is leftmost).
            if prev.map(|p| p.timecode) != Some(fb.timecode) {
                for (i, &ch) in fb.timecode.iter().enumerate() {
                    let cc = 0x49u8.saturating_sub(i as u8);
                    let _ = conn.send(&[0xB0, cc, mcu_digit_char(ch)]);
                }
            }

            self.last_sent = Some(fb.clone());
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod native {
    use super::{McuEvent, McuFeedback, McuPacket, McuStatus};

    #[derive(Default)]
    pub struct McuSurface;

    impl McuSurface {
        pub fn new() -> Self {
            Self
        }
        pub fn is_connected(&self) -> bool {
            false
        }
        pub fn disconnect(&mut self) {}
        pub fn status(&self) -> McuStatus {
            McuStatus::default()
        }
        pub fn sync_ports(&mut self, _: bool, _: Option<&str>, _: Option<&str>) {}
        pub fn drain(&mut self, _: &mut Vec<McuEvent>) {}
        pub fn drain_packets(&mut self, _: &mut Vec<McuPacket>) {}
        pub fn send_feedback(&mut self, _: &McuFeedback) {}
    }
}

pub use native::McuSurface;

#[cfg(test)]
mod tests {
    use super::{McuEvent, db_to_fader_u14, decode_midi, fader_u14_to_db, format_scribble, is_mcu_port, mcu_button_name, scribble_sysex};

    #[test]
    fn fader_taper_round_trips_unity_and_endpoints() {
        assert_eq!(db_to_fader_u14(-144.0), 0);
        assert_eq!(db_to_fader_u14(12.0), 16_383);
        let unity = db_to_fader_u14(0.0);
        assert!((fader_u14_to_db(unity) - 0.0).abs() < 0.05);
        for db in [-48.0, -24.0, -12.0, -6.0, 0.0, 6.0, 12.0] {
            let rt = fader_u14_to_db(db_to_fader_u14(db));
            assert!((rt - db).abs() < 0.2, "db={db} round-tripped to {rt}");
        }
    }

    #[test]
    fn decodes_xtouch_one_mcu_messages() {
        assert_eq!(decode_midi(&[0x90, 0x5E, 0x7F]), Some(McuEvent::Play));
        assert_eq!(decode_midi(&[0x90, 0x5E, 0x00]), None);
        assert_eq!(decode_midi(&[0x90, 0x68, 0x7F]), Some(McuEvent::FaderTouch(true)));
        assert_eq!(decode_midi(&[0x90, 0x68, 0x00]), Some(McuEvent::FaderTouch(false)));
        assert_eq!(decode_midi(&[0xB0, 0x10, 0x02]), Some(McuEvent::VPot(2)));
        assert_eq!(decode_midi(&[0xB0, 0x10, 0x43]), Some(McuEvent::VPot(-3)));
        assert_eq!(decode_midi(&[0xB0, 0x3C, 0x01]), Some(McuEvent::Jog(1)));
        assert_eq!(decode_midi(&[0xB0, 0x3C, 0x41]), Some(McuEvent::Jog(-1)));
        assert_eq!(decode_midi(&[0x90, 0x36, 0x7F]), Some(McuEvent::FnKey(1)));
        assert_eq!(decode_midi(&[0x90, 0x3D, 0x7F]), Some(McuEvent::FnKey(8)));
        assert_eq!(mcu_button_name(0x90, 0x36), Some("MCU F1"));
        assert!(matches!(decode_midi(&[0xE0, 0x00, 0x60]), Some(McuEvent::FaderDb(db)) if db.abs() < 0.1));
    }

    #[test]
    fn scribble_strip_sysex_matches_mcu_header() {
        let top = format_scribble("Lead Vox");
        let syx = scribble_sysex(0, &top);
        assert_eq!(&syx[..7], &[0xF0, 0x00, 0x00, 0x66, 0x14, 0x12, 0x00]);
        assert_eq!(&syx[7..14], b"Lead Vo");
        assert_eq!(syx[14], 0xF7);
        assert!(is_mcu_port("X-Touch One"));
        assert!(!is_mcu_port("Arturia KeyLab 61"));
    }
}
