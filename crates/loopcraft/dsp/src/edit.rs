//! Sample editing: every edit is a pure function of the audio and a range of its frames, and
//! returns new audio. Most are arithmetic on samples: gains, ramps along a few shapes, a mean, a
//! mirror, a crossfade, a gate that opens and closes in 10 ms windows, a cubic Hermite curve drawn
//! across a click from the slopes on either side of it. The rest hand the range to the stretcher
//! (time and pitch), the resampler (rate) or the loudness measure (BS.1770, [`crate::loudness`]).

use std::f32::consts::{FRAC_PI_2, PI};

use crate::{AudioBuffer, Quality, db_to_gain, gain_to_db, loudness};

/// The longest audio an edit makes, as the decoder caps the longest file.
pub const MAX_FRAMES: usize = 1 << 28;
/// The sample rates a file can be converted to, in Hz.
pub const RATES: (u32, u32) = (8000, 192_000);
/// The longest range [`Edit::Repair`] draws over: a click, not a passage.
pub const MAX_REPAIR: usize = 4096;

/// The shape of a fade.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Curve {
    #[default]
    Linear,
    /// A quarter sine: two of them crossing keep the power of unrelated material steady.
    EqualPower,
    /// Half a cosine: slow at both ends, quick through the middle.
    SCurve,
    /// Quick at first, then slower (the square, turned over).
    Fast,
    /// Slow at first, then quicker (the square).
    Slow,
}

/// Every curve with the name commands take and the caption the editor shows.
pub const CURVES: [(Curve, &str, &str); 5] = [
    (Curve::Linear, "linear", "Linear"),
    (Curve::EqualPower, "equalPower", "Equal power"),
    (Curve::SCurve, "sCurve", "S-curve"),
    (Curve::Fast, "fast", "Fast start"),
    (Curve::Slow, "slow", "Slow start"),
];

impl Curve {
    /// The gain `t` (0..1) of the way through a fade in.
    pub fn gain(self, t: f32) -> f32 {
        match self {
            Curve::Linear => t,
            Curve::EqualPower => (t * FRAC_PI_2).sin(),
            Curve::SCurve => 0.5 - 0.5 * (t * PI).cos(),
            Curve::Fast => 1.0 - (1.0 - t) * (1.0 - t),
            Curve::Slow => t * t,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edit {
    /// Keeps the range and drops the rest.
    Trim,
    /// Drops the range and closes the gap.
    Delete,
    Silence,
    FadeIn(Curve),
    FadeOut(Curve),
    Reverse,
    /// Scales the range so its peak is at this level in dBFS (at most 0).
    Normalize(f32),
    /// Decibels.
    Gain(f32),
    /// Takes each channel's mean out of the range.
    RemoveDc,
    /// Makes the range loop seamlessly: its last frames (this many, see [`loop_fade`]) cross over
    /// into its first ones, so the loop that starts after those ends where it starts.
    CrossfadeLoop(usize),
    /// Averages the channels of the whole file into one.
    Mono,
    /// This many frames of silence where the range starts.
    InsertSilence(usize),
    /// The range made this many times as long, at its own pitch.
    Stretch(f64, Quality),
    /// The range this many semitones higher (or lower), as long as it was.
    Pitch(f32, Quality),
    /// Scales the range so its integrated loudness is this many LUFS, its peak held to full scale.
    Loudness(f32),
    /// Silences what in the range stays under this level (dBFS), in 10 ms windows that open a
    /// window early and close a window late, with a ramp across each.
    Gate(f32),
    /// The whole file at this sample rate (held to [`RATES`]).
    Resample(u32),
    /// Drops what lies under this level (dBFS) at both ends of the whole file.
    TrimSilence(f32),
    /// Draws a smooth curve across the range (at most [`MAX_REPAIR`] frames) from the audio on
    /// either side of it: what a click leaves when it is taken out.
    Repair,
}

impl Edit {
    /// Whether the edit moves audio in time, so positions in the old file mean nothing in the new one.
    pub fn changes_length(self) -> bool {
        matches!(self, Edit::Trim | Edit::Delete | Edit::InsertSilence(_) | Edit::Stretch(..) | Edit::Resample(_) | Edit::TrimSilence(_))
    }

    /// Whether the edit works on the whole file, whatever range it is given.
    pub fn whole_file(self) -> bool {
        matches!(self, Edit::Mono | Edit::Resample(_) | Edit::TrimSilence(_))
    }

    /// Whether an empty range is enough: the place where it starts.
    pub fn at_a_point(self) -> bool {
        self.whole_file() || matches!(self, Edit::InsertSilence(_))
    }
}

/// The frames `from..to` of `buf` (held to it).
pub fn cut(buf: &AudioBuffer, from: usize, to: usize) -> AudioBuffer {
    let channels = buf.channels.iter().map(|c| c.get(from.min(c.len())..to.min(c.len()).max(from.min(c.len()))).unwrap_or(&[]).to_vec()).collect();
    AudioBuffer { sample_rate: buf.sample_rate, channels }
}

/// `clip` with `channels` channels at `rate`: resampled, its channels averaged into one or dealt
/// out round and round. What is pasted into a sample is made like it first.
pub fn fit(clip: &AudioBuffer, channels: usize, rate: u32) -> AudioBuffer {
    let clip = if rate > 0 && clip.sample_rate != rate { crate::resample(clip, rate) } else { clip.clone() };
    let frames = clip.frames();
    let count = clip.channels.len();
    let channels = match (channels.max(1), count) {
        (_, 0) => vec![vec![0.0; frames]; channels.max(1)],
        (wanted, have) if wanted == have => clip.channels,
        (1, have) => vec![(0..frames).map(|i| clip.channels.iter().filter_map(|c| c.get(i)).sum::<f32>() / have as f32).collect()],
        (wanted, have) => (0..wanted).map(|c| clip.channels.get(c % have).cloned().unwrap_or_default()).collect(),
    };
    AudioBuffer { sample_rate: clip.sample_rate, channels }
}

/// `buf` with the frames `from..to` replaced by `with` (made like `buf` first, [`fit`]): the
/// range dropped and `with` put in its place, so an empty range inserts it.
pub fn splice(buf: &AudioBuffer, from: usize, to: usize, with: &AudioBuffer) -> AudioBuffer {
    let frames = buf.frames();
    let (from, to) = (from.min(to).min(frames), from.max(to).min(frames));
    let with = fit(with, buf.channels.len(), buf.sample_rate);
    let room = MAX_FRAMES.saturating_sub(frames - (to - from));
    let channels = buf
        .channels
        .iter()
        .zip(&with.channels)
        .map(|(c, w)| {
            let (head, tail) = (c.get(..from).unwrap_or(c), c.get(to..).unwrap_or(&[]));
            head.iter().chain(w.iter().take(room)).chain(tail).copied().collect()
        })
        .collect();
    AudioBuffer { sample_rate: buf.sample_rate, channels }
}

/// `buf` with `with` (made like it first, [`fit`]) mixed in from frame `at`: what runs past the
/// end makes the file longer.
pub fn mix(buf: &AudioBuffer, at: usize, with: &AudioBuffer) -> AudioBuffer {
    let at = at.min(buf.frames());
    let with = fit(with, buf.channels.len(), buf.sample_rate);
    let len = (at + with.frames()).max(buf.frames()).min(MAX_FRAMES);
    let mut out = buf.clone();
    for (c, w) in out.channels.iter_mut().zip(&with.channels) {
        c.resize(len, 0.0);
        for (s, x) in c.iter_mut().skip(at).zip(w) {
            *s = (*s + x).clamp(-1.0, 1.0);
        }
    }
    out
}

/// `buf` under a gain envelope: `points` are (frame, decibels), in any order; the gain runs
/// straight in decibels from one to the next, and stays at the first before it and at the last
/// after it. No points, no change.
pub fn envelope(buf: &AudioBuffer, points: &[(usize, f32)]) -> AudioBuffer {
    let mut points: Vec<(usize, f32)> = points.iter().copied().filter(|(_, db)| db.is_finite()).collect();
    points.sort_by_key(|(frame, _)| *frame);
    let (Some(first), Some(last)) = (points.first().copied(), points.last().copied()) else { return buf.clone() };
    let db_at = |i: usize| match points.partition_point(|(frame, _)| *frame <= i) {
        0 => first.1,
        n => match (points.get(n - 1), points.get(n)) {
            (Some(&(a, da)), Some(&(b, db))) => da + (db - da) * i.saturating_sub(a) as f32 / b.saturating_sub(a).max(1) as f32,
            _ => last.1,
        },
    };
    let gains: Vec<f32> = (0..buf.frames()).map(|i| db_to_gain(db_at(i))).collect();
    let mut out = buf.clone();
    for c in &mut out.channels {
        for (s, g) in c.iter_mut().zip(&gains) {
            *s = (*s * g).clamp(-1.0, 1.0);
        }
    }
    out
}

/// The frame nearest `frame` (no further than `reach` away) where the sound crosses zero, its
/// channels summed: where a cut or a splice makes no click. `frame` itself when there is none.
pub fn zero_crossing(buf: &AudioBuffer, frame: usize, reach: usize) -> usize {
    let at = |i: usize| buf.channels.iter().filter_map(|c| c.get(i)).sum::<f32>();
    let crosses = |i: usize| i == 0 || i >= buf.frames() || at(i) == 0.0 || (at(i - 1) < 0.0) != (at(i) < 0.0);
    (0..=reach).flat_map(|d| [frame.checked_sub(d), frame.checked_add(d)]).flatten().find(|&i| i <= buf.frames() && crosses(i)).unwrap_or(frame)
}

/// How loud a range is: its peak and RMS in dBFS (over all channels), and its integrated loudness in LUFS.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Levels {
    pub peak: f32,
    pub rms: f32,
    pub lufs: f64,
}

/// The [`Levels`] of the frames `from..to` of `buf`.
pub fn levels(buf: &AudioBuffer, from: usize, to: usize) -> Levels {
    let part = cut(buf, from, to);
    let samples = part.channels.iter().flatten().filter(|s| s.is_finite());
    let (count, sum) = samples.clone().fold((0usize, 0.0f64), |(n, sum), s| (n + 1, sum + f64::from(*s) * f64::from(*s)));
    let peak = samples.fold(0.0f32, |m, s| m.max(s.abs()));
    Levels { peak: gain_to_db(peak), rms: gain_to_db((sum / count.max(1) as f64).sqrt() as f32), lufs: loudness::integrated(&part) }
}

/// The first and last frame (end exclusive) of `buf` at or above `db` on any channel; an empty
/// range for a file that never gets there.
pub fn audible(buf: &AudioBuffer, db: f32) -> (usize, usize) {
    let floor = db_to_gain(db);
    let loud = |i: &usize| buf.channels.iter().any(|c| c.get(*i).is_some_and(|s| s.abs() >= floor));
    match (0..buf.frames()).find(loud) {
        Some(first) => (first, (first..buf.frames()).rev().find(loud).map_or(first, |last| last + 1)),
        None => (0, 0),
    }
}

/// The length of a gate window, in seconds.
const GATE_SECS: f32 = 0.01;

/// The gain the gate gives each frame of `from..to`: a window open where any channel reaches
/// `db` in it or in a window beside it, the gain running straight from one window's middle to the
/// next one's.
fn gate_gains(buf: &AudioBuffer, from: usize, to: usize, db: f32) -> Vec<f32> {
    let window = ((buf.sample_rate as f32 * GATE_SECS) as usize).max(1);
    let floor = db_to_gain(db);
    let windows = (to - from).div_ceil(window);
    let loud: Vec<bool> = (0..windows)
        .map(|w| {
            buf.channels
                .iter()
                .any(|c| c.get(from + w * window..(from + (w + 1) * window).min(to)).is_some_and(|s| s.iter().any(|s| s.abs() >= floor)))
        })
        .collect();
    let open: Vec<f32> = (0..windows).map(|w| f32::from(u8::from((w.saturating_sub(1)..=w + 1).any(|n| loud.get(n) == Some(&true))))).collect();
    let at = |w: usize| open.get(w.min(windows.saturating_sub(1))).copied().unwrap_or(1.0);
    (0..to - from)
        .map(|i| {
            let x = (i as f32 + 0.5) / window as f32 - 0.5;
            let w = x.max(0.0) as usize;
            at(w) + (at(w + 1) - at(w)) * (x - w as f32).clamp(0.0, 1.0)
        })
        .collect()
}

/// Draws a cubic Hermite curve over `channel[from..to]` from the sample before the range to the one
/// after it, with the slopes the sound has there.
fn repair(channel: &mut [f32], from: usize, to: usize) {
    let at = |i: Option<usize>| i.and_then(|i| channel.get(i)).copied().filter(|s| s.is_finite());
    let before = at(from.checked_sub(1));
    let after = at(Some(to));
    let (p0, p1) = match (before, after) {
        (Some(a), Some(b)) => (a, b),
        (Some(a), None) => (a, a),
        (None, Some(b)) => (b, b),
        (None, None) => (0.0, 0.0),
    };
    let span = (to - from + 1) as f32;
    // Slopes per frame, times the span: per unit of the curve's parameter.
    let m0 = before.zip(at(from.checked_sub(2))).map_or(0.0, |(a, b)| a - b) * span;
    let m1 = after.zip(at(to.checked_add(1))).map_or(0.0, |(a, b)| b - a) * span;
    for (k, s) in channel.iter_mut().enumerate().skip(from).take(to - from) {
        let t = (k + 1 - from) as f32 / span;
        let (t2, t3) = (t * t, t * t * t);
        *s = (2.0 * t3 - 3.0 * t2 + 1.0) * p0 + (t3 - 2.0 * t2 + t) * m0 + (-2.0 * t3 + 3.0 * t2) * p1 + (t3 - t2) * m1;
    }
}

/// How many frames [`Edit::CrossfadeLoop`] crosses over when asked for `want` in a range of
/// `from..to`: at most half the range. The seamless loop is `from + loop_fade(..)..to`.
pub fn loop_fade(from: usize, to: usize, want: usize) -> usize {
    want.min(to.saturating_sub(from) / 2)
}

/// `buf` with `edit` applied to the frames `from..to` (held to the file, in either order). What
/// comes out is playable whatever went in: finite and within full scale.
pub fn apply(buf: &AudioBuffer, edit: Edit, from: usize, to: usize) -> AudioBuffer {
    let frames = buf.frames();
    let (from, to) = (from.min(to).min(frames), from.max(to).min(frames));
    let part = || cut(buf, from, to);
    let mut out = match edit {
        Edit::Mono => {
            let count = buf.channels.len().max(1) as f32;
            AudioBuffer {
                sample_rate: buf.sample_rate,
                channels: vec![(0..frames).map(|i| buf.channels.iter().filter_map(|c| c.get(i)).sum::<f32>() / count).collect()],
            }
        }
        Edit::Resample(rate) => crate::resample(buf, rate.clamp(RATES.0, RATES.1)),
        Edit::TrimSilence(db) => {
            let (first, last) = audible(buf, db);
            cut(buf, first, last)
        }
        Edit::InsertSilence(n) => splice(
            buf,
            from,
            from,
            &AudioBuffer { sample_rate: buf.sample_rate, channels: vec![vec![0.0; n.min(MAX_FRAMES - frames.min(MAX_FRAMES))]] },
        ),
        Edit::Stretch(ratio, quality) => splice(buf, from, to, &crate::stretch(&part(), ratio, quality)),
        Edit::Pitch(semitones, quality) => splice(buf, from, to, &crate::pitch(&part(), semitones, quality)),
        _ => buf.clone(),
    };
    // One gain for all channels, so the stereo image stays.
    let peak = buf.channels.iter().filter_map(|c| c.get(from..to)).flatten().fold(0.0f32, |m, s| m.max(s.abs()));
    let edit = match edit {
        // As loud as asked, or as loud as full scale lets it be.
        Edit::Loudness(target) => {
            let now = loudness::integrated(&part());
            let room = if peak > 0.0 { -gain_to_db(peak) } else { 0.0 };
            Edit::Gain(if now.is_finite() && target.is_finite() { ((f64::from(target) - now) as f32).min(room) } else { 0.0 })
        }
        edit => edit,
    };
    let gate = match edit {
        Edit::Gate(db) => gate_gains(buf, from, to, db),
        _ => Vec::new(),
    };
    for channel in &mut out.channels {
        match edit {
            Edit::Trim => {
                channel.truncate(to);
                channel.drain(..from.min(channel.len()));
            }
            Edit::Delete => drop(channel.drain(from.min(channel.len())..to.min(channel.len()))),
            Edit::Repair => repair(channel, from, to.min(from + MAX_REPAIR)),
            Edit::Gate(_) => channel.iter_mut().skip(from).zip(&gate).for_each(|(s, g)| *s *= g),
            _ => {
                if let Some(span) = channel.get_mut(from..to) {
                    shape(span, edit, peak);
                }
            }
        }
    }
    for s in out.channels.iter_mut().flatten() {
        *s = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
    }
    out
}

/// The edits that leave every frame where it is, on one channel's range. `peak` is the range's
/// peak over all channels.
fn shape(span: &mut [f32], edit: Edit, peak: f32) {
    let scale = |span: &mut [f32], gain: f32| span.iter_mut().for_each(|s| *s *= gain);
    let last = span.len().saturating_sub(1).max(1) as f32;
    match edit {
        Edit::Silence => span.fill(0.0),
        Edit::Reverse => span.reverse(),
        Edit::Gain(db) => scale(span, db_to_gain(db)),
        Edit::Normalize(db) if peak > 0.0 => scale(span, db_to_gain(db.min(0.0)) / peak),
        Edit::FadeIn(curve) => span.iter_mut().enumerate().for_each(|(i, s)| *s *= curve.gain(i as f32 / last)),
        Edit::FadeOut(curve) => span.iter_mut().enumerate().for_each(|(i, s)| *s *= curve.gain(1.0 - i as f32 / last)),
        Edit::RemoveDc => {
            let mean = (span.iter().map(|s| f64::from(*s)).sum::<f64>() / span.len().max(1) as f64) as f32;
            span.iter_mut().for_each(|s| *s -= mean);
        }
        Edit::CrossfadeLoop(want) => {
            let fade = loop_fade(0, span.len(), want);
            let (head, tail) = span.split_at_mut(span.len() - fade);
            // The tail ends on the frame before the loop's first: `head[fade - 1]`.
            for (i, (end, start)) in tail.iter_mut().zip(head.iter()).enumerate() {
                let t = (i + 1) as f32 / fade as f32;
                *end = *end * Curve::EqualPower.gain(1.0 - t) + *start * Curve::EqualPower.gain(t);
            }
        }
        // (Done by the file as a whole, or worked out beforehand.)
        Edit::Trim
        | Edit::Delete
        | Edit::Mono
        | Edit::Normalize(_)
        | Edit::InsertSilence(_)
        | Edit::Stretch(..)
        | Edit::Pitch(..)
        | Edit::Loudness(_)
        | Edit::Gate(_)
        | Edit::Resample(_)
        | Edit::TrimSilence(_)
        | Edit::Repair => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stereo(frames: usize) -> AudioBuffer {
        let wave = |phase: f32| (0..frames).map(|i| (i as f32 * 0.37 + phase).sin() * 0.5).collect();
        AudioBuffer { sample_rate: 8000, channels: vec![wave(0.0), wave(1.3)] }
    }

    #[test]
    fn trim_and_delete_keep_and_drop_the_range() {
        let buf = stereo(100);
        let kept = apply(&buf, Edit::Trim, 20, 50);
        let cut = apply(&buf, Edit::Delete, 20, 50);
        assert_eq!((kept.frames(), cut.frames(), kept.sample_rate), (30, 70, 8000));
        for c in 0..2 {
            assert_eq!(kept.channels[c][..], buf.channels[c][20..50]);
            assert_eq!((&cut.channels[c][..20], &cut.channels[c][20..]), (&buf.channels[c][..20], &buf.channels[c][50..]));
        }
        // A range given backwards or past the end is the range it covers; an empty one changes nothing.
        assert_eq!(apply(&buf, Edit::Trim, 500, 80).frames(), 20);
        assert_eq!(apply(&buf, Edit::Delete, 40, 40), buf);
        assert!(Edit::Trim.changes_length() && Edit::Delete.changes_length() && !Edit::Reverse.changes_length());
    }

    #[test]
    fn silence_reverse_and_gain_touch_only_the_range() {
        let buf = stereo(100);
        for edit in [Edit::Silence, Edit::Reverse, Edit::Gain(-6.0206)] {
            let out = apply(&buf, edit, 10, 60);
            assert_eq!(out.frames(), 100);
            for (was, now) in buf.channels.iter().zip(&out.channels) {
                assert_eq!((&was[..10], &was[60..]), (&now[..10], &now[60..]), "{edit:?}");
                for i in 10..60 {
                    let want = match edit {
                        Edit::Silence => 0.0,
                        Edit::Reverse => was[69 - i],
                        _ => was[i] * 0.5,
                    };
                    assert!((now[i] - want).abs() < 1e-4, "{edit:?} at {i}");
                }
            }
        }
        assert_eq!(apply(&apply(&buf, Edit::Reverse, 0, 100), Edit::Reverse, 0, 100), buf);
    }

    #[test]
    fn fades_ramp_from_and_to_nothing_on_either_curve() {
        let flat = AudioBuffer { sample_rate: 8000, channels: vec![vec![1.0; 101]] };
        let fade = |edit| apply(&flat, edit, 0, 101).channels.swap_remove(0);
        let (line, power) = (fade(Edit::FadeIn(Curve::Linear)), fade(Edit::FadeIn(Curve::EqualPower)));
        assert_eq!((line[0], line[100], power[0]), (0.0, 1.0, 0.0));
        assert!((line[50] - 0.5).abs() < 1e-6 && (power[50] - 0.5f32.sqrt()).abs() < 1e-5 && (power[100] - 1.0).abs() < 1e-6);
        assert!(line.windows(2).chain(power.windows(2)).all(|w| w[1] >= w[0]));
        for curve in [Curve::Linear, Curve::EqualPower] {
            let (up, mut down) = (fade(Edit::FadeIn(curve)), fade(Edit::FadeOut(curve)));
            down.reverse();
            assert!(up.iter().zip(&down).all(|(a, b)| (a - b).abs() < 1e-6), "a fade out is a fade in, mirrored");
        }
        // One frame fades without dividing by nothing.
        assert!(apply(&flat, Edit::FadeOut(Curve::Linear), 5, 6).channels[0][5].is_finite());
    }

    #[test]
    fn normalise_reaches_the_peak_asked_for_and_dc_removal_centres_the_range() {
        let quiet = apply(&stereo(400), Edit::Gain(-20.0), 0, 400);
        let full = apply(&quiet, Edit::Normalize(0.0), 0, 400);
        let lower = apply(&quiet, Edit::Normalize(-6.0206), 0, 400);
        assert!((full.peak() - 1.0).abs() < 1e-5 && (lower.peak() - 0.5).abs() < 1e-4, "{} {}", full.peak(), lower.peak());
        // Both channels by the same gain; a level above full scale is full scale; silence stays silent.
        let ratio = |c: usize| full.channels[c][7] / quiet.channels[c][7];
        assert!((ratio(0) - ratio(1)).abs() < 1e-3);
        assert!((apply(&quiet, Edit::Normalize(12.0), 0, 400).peak() - 1.0).abs() < 1e-5);
        let silent = AudioBuffer { sample_rate: 8000, channels: vec![vec![0.0; 50]] };
        assert_eq!(apply(&silent, Edit::Normalize(0.0), 0, 50), silent);

        let mut offset = stereo(800);
        offset.channels[0].iter_mut().for_each(|s| *s += 0.25);
        let centred = apply(&offset, Edit::RemoveDc, 0, 800);
        let mean = |c: &[f32]| c.iter().sum::<f32>() / c.len() as f32;
        assert!(mean(&offset.channels[0]) > 0.2 && mean(&centred.channels[0]).abs() < 1e-5 && mean(&centred.channels[1]).abs() < 1e-5);
    }

    #[test]
    fn a_crossfaded_range_loops_without_a_step() {
        // 10.3 periods in the range: the wave is nowhere near where it began when the range ends.
        let frames = 1000;
        let wave: Vec<f32> = (0..frames + 200).map(|i| (i as f32 * std::f32::consts::TAU * 10.3 / frames as f32).sin() * 0.8).collect();
        let buf = AudioBuffer { sample_rate: 8000, channels: vec![wave.clone()] };
        let (from, to) = (100, 100 + frames);
        let out = apply(&buf, Edit::CrossfadeLoop(200), from, to).channels.swap_remove(0);
        let start = from + loop_fade(from, to, 200);
        assert_eq!(start, 300);
        let natural = wave.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!((wave[to - 1] - wave[start]).abs() > 3.0 * natural, "untouched, the loop steps at its seam");
        assert!((out[to - 1] - out[start]).abs() <= natural * 1.01, "crossfaded, it does not: {}", (out[to - 1] - out[start]).abs());
        let step = out[from..to].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(step < natural * 2.5, "and the crossfade itself is smooth: {step}");
        assert_eq!((&out[..to - 200], &out[to..]), (&wave[..to - 200], &wave[to..]), "only the tail of the range changed");
        // More than half the range is half the range; no frames at all changes nothing.
        assert_eq!(loop_fade(0, 10, 99), 5);
        assert_eq!(apply(&buf, Edit::CrossfadeLoop(0), from, to), buf);
        assert_eq!(apply(&buf, Edit::CrossfadeLoop(50), 7, 7), buf);
    }

    #[test]
    fn mono_averages_the_channels_and_broken_audio_comes_out_playable() {
        let mut buf = stereo(64);
        let mono = apply(&buf, Edit::Mono, 3, 9);
        assert_eq!((mono.channels.len(), mono.frames()), (1, 64));
        assert!((mono.channels[0][20] - (buf.channels[0][20] + buf.channels[1][20]) / 2.0).abs() < 1e-6);
        assert_eq!(apply(&mono, Edit::Mono, 0, 64), mono);

        buf.channels[0][5] = f32::NAN;
        buf.channels[1].truncate(10);
        for edit in
            [Edit::Trim, Edit::Delete, Edit::Gain(60.0), Edit::Normalize(0.0), Edit::RemoveDc, Edit::CrossfadeLoop(9), Edit::Mono, Edit::Reverse]
        {
            let out = apply(&buf, edit, 2, 40);
            assert!(out.channels.iter().flatten().all(|s| s.is_finite() && s.abs() <= 1.0), "{edit:?}");
        }
        assert_eq!(apply(&AudioBuffer::default(), Edit::Trim, 0, 9), AudioBuffer::default());
        for edit in [
            Edit::InsertSilence(1000),
            Edit::Stretch(f64::NAN, Quality::Tonal),
            Edit::Pitch(f32::INFINITY, Quality::Rhythmic),
            Edit::Loudness(f32::NAN),
            Edit::Gate(f32::NAN),
            Edit::Resample(0),
            Edit::TrimSilence(f32::NEG_INFINITY),
            Edit::Repair,
        ] {
            for buf in [&buf, &AudioBuffer::default()] {
                let out = apply(buf, edit, 2, 40);
                assert!(out.frames() <= MAX_FRAMES && out.channels.iter().flatten().all(|s| s.is_finite() && s.abs() <= 1.0), "{edit:?}");
            }
        }
    }

    #[test]
    fn the_curves_run_from_nothing_to_full_and_never_back() {
        for (curve, ..) in CURVES {
            assert!(curve.gain(0.0).abs() < 1e-6 && (curve.gain(1.0) - 1.0).abs() < 1e-6, "{curve:?}");
            assert!((0..=100).map(|i| curve.gain(i as f32 / 100.0)).collect::<Vec<_>>().windows(2).all(|w| w[1] >= w[0]), "{curve:?}");
        }
        assert!(Curve::Fast.gain(0.25) > Curve::Linear.gain(0.25) && Curve::Slow.gain(0.25) < Curve::Linear.gain(0.25));
        assert!((Curve::SCurve.gain(0.5) - 0.5).abs() < 1e-6 && Curve::SCurve.gain(0.1) < 0.1);
    }

    #[test]
    fn silence_goes_in_ranges_change_speed_or_pitch_and_the_rate_and_the_ends_change() {
        let buf = stereo(8000);
        let gap = apply(&buf, Edit::InsertSilence(500), 1000, 3000);
        assert_eq!(gap.frames(), 8500);
        assert!(gap.channels.iter().all(|c| c[1000..1500].iter().all(|s| *s == 0.0)));
        assert_eq!((&gap.channels[1][..1000], &gap.channels[1][1500..]), (&buf.channels[1][..1000], &buf.channels[1][1000..]));

        let longer = apply(&buf, Edit::Stretch(2.0, Quality::Tonal), 2000, 4000);
        assert_eq!(longer.frames(), 10000);
        assert_eq!((&longer.channels[0][..2000], &longer.channels[0][6000..]), (&buf.channels[0][..2000], &buf.channels[0][4000..]));
        let higher = apply(&buf, Edit::Pitch(12.0, Quality::Tonal), 2000, 4000);
        assert_eq!(higher.frames(), 8000);
        assert_eq!(&higher.channels[0][4000..], &buf.channels[0][4000..]);
        let crossings = |c: &[f32]| c.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32;
        let ratio = crossings(&higher.channels[0][2400..3600]) / crossings(&buf.channels[0][2400..3600]);
        assert!((ratio - 2.0).abs() < 0.15, "an octave up crosses zero twice as often: {ratio}");

        let rate = apply(&buf, Edit::Resample(16000), 7, 7);
        assert_eq!((rate.sample_rate, rate.frames()), (16000, 16000));
        assert_eq!(apply(&buf, Edit::Resample(1), 0, 0).sample_rate, RATES.0);

        let mut padded = buf.clone();
        for c in &mut padded.channels {
            c[..300].fill(0.0001);
            c[7000..].fill(0.0);
        }
        let trimmed = apply(&padded, Edit::TrimSilence(-60.0), 0, 0);
        assert_eq!(trimmed.frames(), 7000 - 300 - audible(&cut(&padded, 300, 7000), -60.0).0);
        assert_eq!(apply(&cut(&padded, 7000, 8000), Edit::TrimSilence(-60.0), 0, 0).frames(), 0);
        assert!(Edit::TrimSilence(-60.0).whole_file() && Edit::InsertSilence(1).at_a_point() && !Edit::Gain(1.0).at_a_point());
    }

    #[test]
    fn loudness_is_reached_unless_full_scale_is_in_the_way() {
        let tone = |level: f32| AudioBuffer {
            sample_rate: 48000,
            channels: vec![(0..96000).map(|i| (i as f32 * 997.0 * std::f32::consts::TAU / 48000.0).sin() * level).collect(); 2],
        };
        let quiet = tone(0.05);
        let out = apply(&quiet, Edit::Loudness(-14.0), 0, 96000);
        assert!((loudness::integrated(&out) + 14.0).abs() < 0.1, "{}", loudness::integrated(&out));
        // Asked for more than full scale allows: the peak stops at full scale, and nothing clips.
        let loud = apply(&quiet, Edit::Loudness(6.0), 0, 96000);
        assert!((loud.peak() - 1.0).abs() < 1e-3 && loudness::integrated(&loud) < 1.0);
        assert_eq!(apply(&tone(0.0), Edit::Loudness(-14.0), 0, 96000), tone(0.0));
        let levels = levels(&quiet, 0, 96000);
        assert!((levels.peak - gain_to_db(0.05)).abs() < 0.01 && (levels.rms - gain_to_db(0.05 / 2f32.sqrt())).abs() < 0.05, "{levels:?}");
        assert!((levels.lufs - loudness::integrated(&quiet)).abs() < 1e-9);
        assert_eq!(super::levels(&quiet, 5, 5).peak, gain_to_db(0.0));
    }

    #[test]
    fn the_gate_silences_what_stays_quiet_and_keeps_what_does_not() {
        // A loud burst in the middle of a quiet hiss.
        let mut x: Vec<f32> = (0..8000).map(|i| (i as f32 * 1.7).sin() * 0.001).collect();
        x[4000..4400].iter_mut().enumerate().for_each(|(i, s)| *s = (i as f32 * 0.3).sin() * 0.8);
        let out = apply(&AudioBuffer { sample_rate: 8000, channels: vec![x.clone()] }, Edit::Gate(-40.0), 0, 8000).channels.swap_remove(0);
        assert!(out[..3700].iter().chain(&out[4800..]).all(|s| *s == 0.0), "the hiss is gone");
        assert_eq!(&out[4000..4400], &x[4000..4400], "the burst is untouched");
        assert!(out[3800..4000].iter().any(|s| *s != 0.0), "the gate opens a window early");
    }

    #[test]
    fn a_click_is_repaired_into_the_curve_around_it() {
        let wave: Vec<f32> = (0..1000).map(|i| (i as f32 * 0.02).sin() * 0.5).collect();
        let mut clicked = wave.clone();
        clicked[500..508].copy_from_slice(&[0.9, -0.9, 0.95, -0.8, 0.9, -0.9, 0.7, -0.6]);
        let buf = AudioBuffer { sample_rate: 8000, channels: vec![clicked.clone(), clicked] };
        let out = apply(&buf, Edit::Repair, 500, 508);
        let worst = out.channels[0][495..515].iter().zip(&wave[495..515]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(worst < 1e-3, "the repaired stretch follows the wave: off by {worst}");
        assert_eq!(&out.channels[1][..500], &wave[..500]);
        // At the very ends there is a side to draw from, or none.
        for (from, to) in [(0, 5), (995, 1000), (0, 1000)] {
            assert!(apply(&buf, Edit::Repair, from, to).channels[0].iter().all(|s| s.is_finite()));
        }
    }

    #[test]
    fn splices_mixes_envelopes_and_zero_crossings() {
        let buf = stereo(100);
        let mono = AudioBuffer { sample_rate: 4000, channels: vec![vec![0.25; 10]] };
        // A mono clip at half the rate goes in on both channels at the file's rate.
        let spliced = splice(&buf, 10, 20, &mono);
        assert_eq!((spliced.frames(), spliced.channels.len()), (110, 2));
        assert_eq!((&spliced.channels[0][..10], &spliced.channels[1][110 - 80..]), (&buf.channels[0][..10], &buf.channels[1][20..]));
        let mixed = mix(&buf, 95, &AudioBuffer { sample_rate: 8000, channels: vec![vec![0.25; 10]; 3] });
        assert_eq!(mixed.frames(), 105);
        assert!((mixed.channels[1][96] - (buf.channels[1][96] + 0.25)).abs() < 1e-6 && mixed.channels[0][104] == 0.25);
        assert_eq!(fit(&buf, 1, 8000).channels[0][3], (buf.channels[0][3] + buf.channels[1][3]) / 2.0);
        assert_eq!(fit(&AudioBuffer::default(), 2, 8000).channels.len(), 2);

        let flat = AudioBuffer { sample_rate: 8000, channels: vec![vec![0.5; 101]] };
        let shaped = envelope(&flat, &[(100, -6.0206), (0, 0.0)]).channels.swap_remove(0);
        assert!((shaped[0] - 0.5).abs() < 1e-6 && (shaped[100] - 0.25).abs() < 1e-4 && (shaped[50] - 0.5 * db_to_gain(-3.0103)).abs() < 1e-4);
        assert_eq!(envelope(&flat, &[]), flat);
        assert_eq!(envelope(&flat, &[(50, 12.0)]).channels[0][0], 1.0, "one point is a gain everywhere, held to full scale");

        let zero = zero_crossing(&buf, 40, 20);
        let sum = |i: usize| buf.channels[0][i] + buf.channels[1][i];
        assert!(zero.abs_diff(40) <= 20 && (sum(zero - 1) < 0.0) != (sum(zero) < 0.0), "{zero}");
        assert_eq!(zero_crossing(&flat, 40, 5), 40, "none near: where it was");
        assert_eq!(zero_crossing(&flat, 3, 5), 0);
    }
}
