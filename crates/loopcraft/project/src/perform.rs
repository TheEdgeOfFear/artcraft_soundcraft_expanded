//! Performance mode's words: how a launched clip plays, and the lines launches wait for. What is
//! launched is the session's and the renderer's, never the document's; these are here because both
//! of those, and the commands, speak them.

use serde::{Deserialize, Serialize};

use crate::{Bars, MAX_TICK, Tick};

/// How a clip plays once it is launched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LaunchMode {
    /// Plays once, to its end; launched again, it starts over.
    Trigger,
    /// Repeats while its pad is held, and stops as it is let go.
    Gate,
    /// Repeats until stopped; launched again, it starts over.
    Retrigger,
    /// Repeats until stopped; launched again, it plays on.
    #[default]
    Loop,
}

impl LaunchMode {
    pub const ALL: [LaunchMode; 4] = [LaunchMode::Trigger, LaunchMode::Gate, LaunchMode::Retrigger, LaunchMode::Loop];

    /// Whether the clip goes round again at its end.
    pub fn loops(self) -> bool {
        self != LaunchMode::Trigger
    }

    /// Whether launching it while it plays starts it over.
    pub fn restarts(self) -> bool {
        matches!(self, LaunchMode::Trigger | LaunchMode::Retrigger)
    }

    pub fn label(self) -> &'static str {
        match self {
            LaunchMode::Trigger => "Trigger",
            LaunchMode::Gate => "Gate",
            LaunchMode::Retrigger => "Retrigger",
            LaunchMode::Loop => "Loop",
        }
    }
}

/// The lines a launch, a stop or a scene waits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quantize {
    /// At once, from the next block.
    #[serde(rename = "none")]
    None,
    #[serde(rename = "beat")]
    Beat,
    #[default]
    #[serde(rename = "bar")]
    Bar,
    #[serde(rename = "2bars")]
    Bars2,
    #[serde(rename = "4bars")]
    Bars4,
}

impl Quantize {
    pub const ALL: [Quantize; 5] = [Quantize::None, Quantize::Beat, Quantize::Bar, Quantize::Bars2, Quantize::Bars4];

    pub fn label(self) -> &'static str {
        match self {
            Quantize::None => "None",
            Quantize::Beat => "1 beat",
            Quantize::Bar => "1 bar",
            Quantize::Bars2 => "2 bars",
            Quantize::Bars4 => "4 bars",
        }
    }

    /// The first line at or after `tick` of the song (bars counted from its start, by `bars`).
    pub fn next(self, bars: &Bars, tick: f64) -> f64 {
        let at = tick.clamp(0.0, f64::from(MAX_TICK)).ceil() as Tick;
        let every = match self {
            Quantize::None => return tick.max(0.0),
            Quantize::Beat => {
                let s = bars.at(at);
                return f64::from(s.tick.saturating_add((at - s.tick).div_ceil(s.beat).saturating_mul(s.beat)));
            }
            Quantize::Bar => 1,
            Quantize::Bars2 => 2,
            Quantize::Bars4 => 4,
        };
        let bar = bars.locate(bars.ceil(at)).0;
        f64::from(bars.bar_tick(bar.div_ceil(every).saturating_mul(every)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Marker, PPQ, Project};

    #[test]
    fn launches_wait_for_the_next_line_of_their_kind() {
        let bars = Project::default().bars();
        let bar = f64::from(4 * PPQ);
        assert_eq!(Quantize::None.next(&bars, 100.5), 100.5);
        assert_eq!(Quantize::Beat.next(&bars, 100.5), 192.0);
        assert_eq!(Quantize::Beat.next(&bars, 192.0), 192.0, "a line that is now is the one");
        assert_eq!(Quantize::Bar.next(&bars, 1.0), bar);
        assert_eq!(Quantize::Bar.next(&bars, 0.0), 0.0);
        assert_eq!(Quantize::Bars2.next(&bars, bar + 1.0), 2.0 * bar);
        assert_eq!(Quantize::Bars4.next(&bars, bar + 1.0), 4.0 * bar);
        assert_eq!(Quantize::Bars4.next(&bars, 4.0 * bar), 4.0 * bar);
        // In 3/4 from bar 2 on, the bars that follow are shorter.
        let mut p = Project::default();
        p.markers.push(Marker::signature(4 * PPQ, 3, 4));
        p.settle_signatures();
        let bars = p.bars();
        assert_eq!(Quantize::Bar.next(&bars, bar + 1.0), bar + f64::from(3 * PPQ));
        assert_eq!(Quantize::Bars2.next(&bars, bar + 1.0), bar + f64::from(3 * PPQ), "bar 2 is an even one");
        assert_eq!(Quantize::Bars4.next(&bars, bar + 1.0), bar + f64::from(9 * PPQ));
        assert!(Quantize::Bar.next(&bars, f64::NAN).is_finite() && Quantize::Bar.next(&bars, f64::MAX) >= 0.0);
        assert!(LaunchMode::Loop.loops() && !LaunchMode::Trigger.loops() && LaunchMode::Retrigger.restarts() && !LaunchMode::Gate.restarts());
    }
}
