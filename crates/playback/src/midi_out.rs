//! External Hardware MIDI Output (`MidiOutHub`).
//!
//! Sends MIDI 1.0 Program Change (patch switching for Quad Cortex, Axe-Fx, Kemper, Helix, ToneX),
//! Control Change (expression / scene toggles), Note On/Off, and 24-PPQN MIDI Clock / Transport
//! sync messages to connected hardware MIDI output ports.

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use midir::{MidiOutput, MidiOutputConnection};

/// Real-time external MIDI output manager owned by the UI/control thread.
pub struct MidiOutHub {
    port_name: Option<String>,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    conn: Option<MidiOutputConnection>,
}

impl Default for MidiOutHub {
    fn default() -> Self {
        Self::new()
    }
}

impl MidiOutHub {
    pub fn new() -> Self {
        Self {
            port_name: None,
            #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
            conn: None,
        }
    }

    /// Lists all available system MIDI output ports.
    pub fn list_ports() -> Vec<String> {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            let Ok(out) = MidiOutput::new("SoundCraft MIDI Out Scan") else {
                return Vec::new();
            };
            out.ports().iter().filter_map(|p| out.port_name(p).ok()).collect()
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            Vec::new()
        }
    }

    /// Name of the currently connected MIDI output port, if any.
    pub fn connected_port(&self) -> Option<&str> {
        self.port_name.as_deref()
    }

    /// Connects to the first MIDI output port matching `name`.
    pub fn connect(&mut self, name: &str) -> Result<(), String> {
        self.disconnect();
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            let out = MidiOutput::new("SoundCraft MIDI Out").map_err(|e| format!("MIDI output init failed: {e}"))?;
            let target = out
                .ports()
                .into_iter()
                .find(|p| out.port_name(p).ok().as_deref() == Some(name))
                .ok_or_else(|| format!("MIDI output port `{name}` not found"))?;
            let conn = out.connect(&target, "soundcraft-out").map_err(|e| format!("MIDI output connect failed: {e}"))?;
            self.conn = Some(conn);
            self.port_name = Some(name.to_string());
            Ok(())
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            let _ = name;
            Err("MIDI output is unavailable on this platform".into())
        }
    }

    /// Closes any active MIDI output connection.
    pub fn disconnect(&mut self) {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            self.conn = None;
        }
        self.port_name = None;
    }

    /// Sends raw MIDI bytes to the connected output port (no-op if disconnected).
    pub fn send(&mut self, bytes: &[u8]) {
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        if let Some(conn) = &mut self.conn {
            let _ = conn.send(bytes);
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            let _ = bytes;
        }
    }

    /// Sends a MIDI Program Change message (`channel` 0..=15, `program` 0..=127).
    pub fn send_program_change(&mut self, channel: u8, program: u8) {
        self.send(&encode_program_change(channel, program));
    }

    /// Sends a MIDI Control Change message (`channel` 0..=15, `cc` 0..=127, `value` 0..=127).
    pub fn send_cc(&mut self, channel: u8, cc: u8, value: u8) {
        self.send(&encode_cc(channel, cc, value));
    }

    /// Sends a MIDI Note On message.
    pub fn send_note_on(&mut self, channel: u8, pitch: u8, velocity: u8) {
        self.send(&[0x90 | (channel & 0x0F), pitch & 0x7F, velocity & 0x7F]);
    }

    /// Sends a MIDI Note Off message.
    pub fn send_note_off(&mut self, channel: u8, pitch: u8) {
        self.send(&[0x80 | (channel & 0x0F), pitch & 0x7F, 0]);
    }

    /// Sends All Notes Off (CC 123 = 0) on every MIDI channel (1..=16).
    pub fn all_notes_off(&mut self) {
        for ch in 0..16u8 {
            self.send_cc(ch, 123, 0);
        }
    }

    /// Sends a single 24-PPQN MIDI Clock pulse (`0xF8`).
    pub fn send_clock_tick(&mut self) {
        self.send(&[0xF8]);
    }

    /// Sends MIDI Real-Time Start (`0xFA`).
    pub fn send_start(&mut self) {
        self.send(&[0xFA]);
    }

    /// Sends MIDI Real-Time Stop (`0xFC`).
    pub fn send_stop(&mut self) {
        self.send(&[0xFC]);
    }
}

/// Encodes a 2-byte MIDI 1.0 Program Change message.
pub fn encode_program_change(channel: u8, program: u8) -> [u8; 2] {
    [0xC0 | (channel & 0x0F), program & 0x7F]
}

/// Encodes a 3-byte MIDI 1.0 Control Change message.
pub fn encode_cc(channel: u8, cc: u8, value: u8) -> [u8; 3] {
    [0xB0 | (channel & 0x0F), cc & 0x7F, value & 0x7F]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_program_change_and_cc_safely() {
        assert_eq!(encode_program_change(2, 45), [0xC2, 45]);
        assert_eq!(encode_program_change(0xFF, 0xFF), [0xCF, 0x7F]);
        assert_eq!(encode_cc(1, 7, 127), [0xB1, 7, 127]);
        let mut hub = MidiOutHub::new();
        hub.send_program_change(0, 12);
        hub.send_clock_tick();
        hub.all_notes_off();
        assert!(hub.connected_port().is_none());
    }
}
