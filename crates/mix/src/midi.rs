use super::clips::Key;
use super::live_midi::LiveNotes;
use super::strip::Strip;
use super::{ClipContent, CtrlKind, Plugin, Range, SampleSource, Samples, Session, SourceAudio, Track};
use std::sync::Arc;

/// Maximum MIDI events buffered per strip or bus in one render block (fixed capacity so the
/// audio callback never allocates).
pub(crate) const MAX_BLOCK_MIDI: usize = 1024;

/// Anything that receives MIDI events for a block: a plugin instance or a [`MidiBuffer`].
pub(crate) trait MidiTarget {
    fn note_on(&mut self, offset: usize, note: u8, velocity: u8);
    fn note_off(&mut self, offset: usize, note: u8);
    fn note_on_ch(&mut self, offset: usize, _channel: u8, note: u8, velocity: u8) {
        self.note_on(offset, note, velocity);
    }
    fn note_off_ch(&mut self, offset: usize, _channel: u8, note: u8) {
        self.note_off(offset, note);
    }
    fn midi(&mut self, offset: usize, msg: [u8; 3]);
    fn midi_ch(&mut self, offset: usize, msg: [u8; 3]) {
        self.midi(offset, msg);
    }
}

impl<T: Plugin + ?Sized> MidiTarget for T {
    fn note_on(&mut self, offset: usize, note: u8, velocity: u8) {
        Plugin::note_on(self, offset, note, velocity);
    }
    fn note_off(&mut self, offset: usize, note: u8) {
        Plugin::note_off(self, offset, note);
    }
    fn note_on_ch(&mut self, offset: usize, channel: u8, note: u8, velocity: u8) {
        Plugin::note_on_ch(self, offset, channel, note, velocity);
    }
    fn note_off_ch(&mut self, offset: usize, channel: u8, note: u8) {
        Plugin::note_off_ch(self, offset, channel, note);
    }
    fn midi(&mut self, offset: usize, msg: [u8; 3]) {
        Plugin::midi(self, offset, msg);
    }
    fn midi_ch(&mut self, offset: usize, msg: [u8; 3]) {
        Plugin::midi_ch(self, offset, msg);
    }
}

/// One MIDI event scheduled within a render block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MidiEvent {
    NoteOn { offset: usize, channel: u8, pitch: u8, velocity: u8 },
    NoteOff { offset: usize, channel: u8, pitch: u8 },
    Msg { offset: usize, msg: [u8; 3] },
}

/// Pre-allocated per-block MIDI event buffer shared across a strip's instrument, inserts and
/// outgoing bus routes without allocating on the audio thread.
pub(crate) struct MidiBuffer {
    events: Vec<MidiEvent>,
}

impl MidiBuffer {
    pub(crate) fn new() -> Self {
        Self { events: Vec::with_capacity(MAX_BLOCK_MIDI) }
    }

    pub(crate) fn clear(&mut self) {
        self.events.clear();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// Peak activity level (0.0..=1.0) across all MIDI events in this block so MIDI track meters
    /// visibly respond to notes, CCs, expression pedals, program changes, pitch bend, and pressure.
    pub(crate) fn activity_level(&self) -> f32 {
        let mut peak = 0.0f32;
        for &ev in &self.events {
            let lvl = match ev {
                MidiEvent::NoteOn { velocity, .. } => (f32::from(velocity) / 127.0).max(0.25),
                MidiEvent::NoteOff { .. } => 0.15,
                MidiEvent::Msg { msg, .. } => match msg[0] & 0xF0 {
                    0xB0 => (f32::from(msg[2] & 0x7F) / 127.0).max(0.35),
                    0xC0 | 0xD0 | 0xE0 | 0xA0 => 0.75,
                    _ => 0.35,
                },
            };
            if lvl > peak {
                peak = lvl;
            }
        }
        peak
    }

    pub(crate) fn push(&mut self, ev: MidiEvent) {
        if self.events.len() < self.events.capacity() {
            self.events.push(ev);
        }
    }

    pub(crate) fn extend_from(&mut self, other: &MidiBuffer) {
        let room = self.events.capacity().saturating_sub(self.events.len());
        if room > 0 {
            self.events.extend_from_slice(other.events.get(..other.events.len().min(room)).unwrap_or(&[]));
        }
    }

    pub(crate) fn deliver(&self, target: &mut (impl MidiTarget + ?Sized)) {
        for &ev in &self.events {
            match ev {
                MidiEvent::NoteOn { offset, channel, pitch, velocity } => target.note_on_ch(offset, channel, pitch, velocity),
                MidiEvent::NoteOff { offset, channel, pitch } => target.note_off_ch(offset, channel, pitch),
                MidiEvent::Msg { offset, msg } => target.midi_ch(offset, msg),
            }
        }
    }
}

impl MidiTarget for MidiBuffer {
    fn note_on(&mut self, offset: usize, note: u8, velocity: u8) {
        self.push(MidiEvent::NoteOn { offset, channel: 0, pitch: note, velocity });
    }
    fn note_off(&mut self, offset: usize, note: u8) {
        self.push(MidiEvent::NoteOff { offset, channel: 0, pitch: note });
    }
    fn note_on_ch(&mut self, offset: usize, channel: u8, note: u8, velocity: u8) {
        self.push(MidiEvent::NoteOn { offset, channel: channel & 0x0F, pitch: note, velocity });
    }
    fn note_off_ch(&mut self, offset: usize, channel: u8, note: u8) {
        self.push(MidiEvent::NoteOff { offset, channel: channel & 0x0F, pitch: note });
    }
    fn midi(&mut self, offset: usize, msg: [u8; 3]) {
        self.push(MidiEvent::Msg { offset, msg });
    }
    fn midi_ch(&mut self, offset: usize, msg: [u8; 3]) {
        self.push(MidiEvent::Msg { offset, msg });
    }
}

/// Whether MPE (per-note MIDI channel preservation) is enabled for `t`, looked up without
/// allocating on the audio thread.
pub(crate) fn is_mpe(s: &Session, t: &Track) -> bool {
    const PREFIX: &str = "track.mpe.";
    s.edit
        .flags
        .range::<str, _>((std::ops::Bound::Included(PREFIX), std::ops::Bound::Unbounded))
        .take_while(|k| k.starts_with(PREFIX))
        .any(|k| k.get(PREFIX.len()..).and_then(|id| id.parse::<u64>().ok()) == Some(t.id.0))
}

/// The track's MIDI Track Offset (`midi.offset.<id>` in the edit values), in samples. Looked up
/// without formatting the key, since this runs on the audio thread every block.
fn midi_offset(s: &Session, t: &Track) -> i64 {
    const PREFIX: &str = "midi.offset.";
    s.edit
        .values
        .range::<str, _>((std::ops::Bound::Included(PREFIX), std::ops::Bound::Unbounded))
        .take_while(|(k, _)| k.starts_with(PREFIX))
        .find(|(k, _)| k.get(PREFIX.len()..).and_then(|id| id.parse::<u64>().ok()) == Some(t.id.0))
        .map(|(_, v)| *v)
        .filter(|v| v.is_finite())
        .map_or(0, |v| v as i64)
}

/// Send note on/offs and controllers for MIDI clips overlapping the block. With `chase` (the
/// first block after a start or seek), notes already sounding at `pos` are struck at the block
/// start too, so a chord that began before a seek is heard rather than skipped until the next one.
///
/// `live` holds the notes played live on the same instrument. Instruments end notes by pitch, so
/// a clip note-off is not sent while a live key holds that pitch: the key's own release ends it.
/// A note-off held back that way is told to `live`: when the key goes up earlier in the same
/// block, the note still lasts until the clip's note-off.
// The block, the instrument, its held and live notes, and whether this block chases: one call per
// block from `render_instrument`, so a struct would only repack these.
#[allow(clippy::too_many_arguments)]
pub(crate) fn schedule_notes(
    s: &Session,
    t: &Track,
    pos: Samples,
    frames: usize,
    target: &mut impl MidiTarget,
    held: &mut Vec<u8>,
    live: &mut LiveNotes,
    chase: bool,
) {
    let sr = s.sample_rate;
    let mpe = is_mpe(s, t);
    // MIDI Track Offsets: the track's notes sound `offset` samples later (earlier if negative), so
    // the block looks that far back into the clips.
    let offset = midi_offset(s, t);
    let pos = pos.saturating_sub(offset);
    let end = pos.saturating_add(frames as i64);
    for clip in t.clips() {
        if clip.muted {
            continue;
        }
        let ClipContent::Midi { sequence } = &clip.content else { continue };
        // A note-off clamped to the clip end falls on the first sample after the
        // clip, so a block starting exactly there still releases its notes.
        if !clip.range().overlaps(&Range { start: pos, end }) && clip.end() != pos {
            continue;
        }
        let base = s.tempo.samples_to_ticks(clip.start, sr);
        // MIDI Real-Time Properties (non-destructive velocity/transpose/duration/delay).
        let rtp = |name: &str, d: f64| Key::new(format_args!("rtp.{}.{name}", t.id.0)).map_or(d, |k| s.edit.value(k.as_str(), d));
        let (dv, dp, dur, delay) = if s.edit.values.is_empty() {
            (0i64, 0i64, 1.0f64, 0i64)
        } else {
            (
                rtp("velocity", 0.0).clamp(-127.0, 127.0) as i64,
                rtp("transpose", 0.0).clamp(-127.0, 127.0) as i64,
                rtp("duration", 100.0).clamp(1.0, 1000.0) / 100.0,
                rtp("delay", 0.0).clamp(-1e7, 1e7) as i64,
            )
        };
        // The block in clip ticks, one tick wider on each side so rounding never drops an event.
        let near = s.tempo.samples_to_ticks(pos, sr).saturating_sub(base).saturating_sub(1)
            ..=s.tempo.samples_to_ticks(end, sr).saturating_sub(base).saturating_add(1);
        for n0 in &sequence.notes {
            let mut n = *n0;
            n.velocity = (i64::from(n.velocity) + dv).clamp(1, 127) as u8;
            n.pitch = (i64::from(n.pitch) + dp).clamp(0, 127) as u8;
            n.length = ((n.length as f64 * dur) as i64).max(1);
            n.start = n.start.saturating_add(delay).max(0);
            // A note whose on and off both fall outside the block sends nothing: skip it before
            // converting its positions, so a long sequence costs a comparison per note per block.
            if n.start > *near.end() || n.start.saturating_add(n.length) < *near.start() {
                continue;
            }
            let on = s.tempo.tick_to_samples(base.saturating_add(n.start), sr);
            let off = s.tempo.tick_to_samples(base.saturating_add(n.start).saturating_add(n.length), sr).min(clip.end());
            if on >= clip.end() {
                continue;
            }
            let ch = if mpe { n.channel & 0x0F } else { 0 };
            if (on >= pos && on < end) || (chase && on < pos && off > pos) {
                target.note_on_ch(usize::try_from(on - pos).unwrap_or(0), ch, n.pitch, n.velocity);
                if !held.contains(&n.pitch) && held.len() < 128 {
                    held.push(n.pitch);
                }
            }
            if off >= pos && off < end {
                let at = usize::try_from(off - pos).unwrap_or(0);
                if live.holds(n.pitch) {
                    live.clip_off_held_back(n.pitch, at);
                } else {
                    target.note_off_ch(at, ch, n.pitch);
                }
                held.retain(|p| *p != n.pitch);
            }
        }
        // Events before tick 0 are what a start trim hid: they don't play.
        for c in sequence.ctrls.iter().filter(|c| c.tick >= 0) {
            let tick = c.tick.saturating_add(delay).max(0);
            if !near.contains(&tick) {
                continue;
            }
            let at = s.tempo.tick_to_samples(base.saturating_add(tick), sr);
            if at >= pos && at < end && at < clip.end() {
                let ch = if mpe { c.channel & 0x0F } else { 0 };
                let mut msg = ctrl_message(c.kind, c.value, dp);
                msg[0] |= ch;
                target.midi_ch(usize::try_from(at - pos).unwrap_or(0), msg);
            }
        }
    }
}

/// A controller event as a MIDI 1.0 message on channel 1 (where the notes go), with `transpose`
/// applied to a poly-pressure key.
fn ctrl_message(kind: CtrlKind, value: i32, transpose: i64) -> [u8; 3] {
    let v7 = value.clamp(0, 127) as u8;
    match kind {
        CtrlKind::Cc(n) => [0xB0, n & 0x7F, v7],
        CtrlKind::PitchBend => {
            let v = value.saturating_add(8192).clamp(0, 16383);
            [0xE0, (v & 0x7F) as u8, (v >> 7) as u8]
        }
        CtrlKind::ChannelPressure => [0xD0, v7, 0],
        CtrlKind::PolyPressure(k) => [0xA0, (i64::from(k) + transpose).clamp(0, 127) as u8, v7],
        CtrlKind::Program => [0xC0, v7, 0],
    }
}

/// Before an instrument plays from `pos`: reset its controllers, then send each one the last value
/// it had on this track before `pos`. Returns the control changes that were given a value, bit
/// `n` for CC `n`.
pub(crate) fn chase_controllers(s: &Session, t: &Track, pos: Samples, target: &mut impl MidiTarget) -> u128 {
    target.midi(0, [0xB0, 121, 0]);
    let pos = pos.saturating_sub(midi_offset(s, t));
    const BEND: usize = 128;
    const PRESSURE: usize = 129;
    const PROGRAM: usize = 130;
    // MIDI Real-Time Properties: the delay moves the track's controllers as it does when they
    // are played (`schedule_notes`), so a value is in the past here when it was already sent.
    let delay = if s.edit.values.is_empty() {
        0i64
    } else {
        Key::new(format_args!("rtp.{}.delay", t.id.0)).map_or(0.0, |k| s.edit.value(k.as_str(), 0.0)).clamp(-1e7, 1e7) as i64
    };
    let mut last = [(i64::MIN, 0i32); 131];
    let mut sent = 0u128;
    let sr = s.sample_rate;
    for clip in t.clips() {
        let ClipContent::Midi { sequence } = &clip.content else { continue };
        if clip.muted || clip.start >= pos {
            continue;
        }
        let base = s.tempo.samples_to_ticks(clip.start, sr);
        let until = pos.min(clip.end());
        for c in sequence.ctrls.iter().filter(|c| c.tick >= 0) {
            let slot = match c.kind {
                CtrlKind::Cc(n) => usize::from(n & 0x7F),
                CtrlKind::PitchBend => BEND,
                CtrlKind::ChannelPressure => PRESSURE,
                CtrlKind::Program => PROGRAM,
                CtrlKind::PolyPressure(_) => continue,
            };
            let at = s.tempo.tick_to_samples(base.saturating_add(c.tick.saturating_add(delay).max(0)), sr);
            if at < until
                && let Some(l) = last.get_mut(slot)
                && at >= l.0
            {
                *l = (at, c.value);
            }
        }
    }
    for (slot, &(at, value)) in last.iter().enumerate() {
        let kind = match slot {
            BEND => CtrlKind::PitchBend,
            PRESSURE => CtrlKind::ChannelPressure,
            PROGRAM => CtrlKind::Program,
            n => CtrlKind::Cc(u8::try_from(n).unwrap_or(0)),
        };
        if at != i64::MIN {
            target.midi(0, ctrl_message(kind, value, 0));
            if slot < 128 {
                sent |= 1u128 << slot;
            }
        }
    }
    sent
}

/// Session audio shared with a sample-playing instrument.
struct PoolSample(Arc<SourceAudio>);

impl SampleSource for PoolSample {
    fn sample_rate(&self) -> f32 {
        self.0.buffer.sample_rate as f32
    }
    fn num_channels(&self) -> usize {
        self.0.buffer.channels.len()
    }
    fn channel(&self, ch: usize) -> Option<&[f32]> {
        self.0.channel(ch)
    }
}

/// Hands a strip's instrument the audio of its insert's sample source when it changed (a new
/// sample, a cleared one, or a new instance). Missing media plays nothing.
pub(crate) fn sync_sample(strip: &mut Strip, want: Option<&soundcraft_model::Insert>, s: &Session) {
    let audio = want.and_then(|i| i.sample).and_then(|id| s.pool.get(id));
    let same = match (strip.sample.as_ref(), audio) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    };
    if same {
        return;
    }
    if let Some(inst) = strip.instrument.as_mut() {
        let shared = audio.map(|a| Arc::new(PoolSample(Arc::clone(a))) as Arc<dyn SampleSource>);
        inst.plugin.set_sample(shared);
    }
    strip.sample = audio.cloned();
}
