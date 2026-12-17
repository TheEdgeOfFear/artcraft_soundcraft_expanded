//! Zero-allocation ASIO audio bridge for the embedded LoopCraft Studio (`loopcraft_studio`).
//!
//! Allows LoopCraft's lock-free `Callback` + `Renderer` to stream stereo audio directly inside
//! SoundCraft's single ASIO audio callback (solving single-instance Windows ASIO driver locking),
//! pass through SoundCraft's mixer inserts, sidechain routing, and Batch Stem Bounce.

use std::sync::{Mutex, OnceLock};

use crate::params::{Params, lin, param_plumbing};
use crate::util::{Smoother, frames_in, sane_channels, sane_sr};
use crate::{Category, ParamInfo, Plugin, PluginInfo, Unit, db_to_gain};

static BRIDGE_PARAMS: [ParamInfo; 1] = [lin("gain_db", "Output Gain", -48.0, 12.0, 0.0, Unit::Db)];

pub static LOOPCRAFT_STUDIO_INFO: PluginInfo = PluginInfo {
    id: "loopcraft_studio",
    name: "LoopCraft Studio Bridge",
    short_name: "LoopCrft",
    category: Category::Instrument,
    params: &BRIDGE_PARAMS,
    is_instrument: true,
    audiosuite: false,
};

/// External stereo renderer installed by `soundcraft-ui-egui` for the active LoopCraft Studio.
pub trait ExternalStereoRenderer: Send {
    fn set_sample_rate(&mut self, sr: f32);
    fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32], frames: usize);
}

static RENDERER: OnceLock<Mutex<Option<Box<dyn ExternalStereoRenderer>>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<Box<dyn ExternalStereoRenderer>>> {
    RENDERER.get_or_init(|| Mutex::new(None))
}

/// Installs or clears the global external stereo renderer for `LoopcraftStudio`.
pub fn set_renderer(renderer: Option<Box<dyn ExternalStereoRenderer>>) {
    if let Ok(mut guard) = slot().lock() {
        *guard = renderer;
    }
}

pub struct LoopcraftStudio {
    p: Params,
    sr: f32,
    ch: usize,
    gain: Smoother,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
}

impl Default for LoopcraftStudio {
    fn default() -> Self {
        Self::new()
    }
}

impl LoopcraftStudio {
    pub fn new() -> Self {
        Self { p: Params::new(&BRIDGE_PARAMS), sr: 48_000.0, ch: 2, gain: Smoother::new(1.0), buf_l: vec![0.0; 1024], buf_r: vec![0.0; 1024] }
    }

    fn update(&mut self) {
        self.gain.set(db_to_gain(self.p.v(0)));
    }
}

impl Plugin for LoopcraftStudio {
    param_plumbing!(LOOPCRAFT_STUDIO_INFO);

    fn prepare(&mut self, sample_rate: f32, max_block: usize, channels: usize) {
        self.sr = sane_sr(sample_rate);
        self.ch = sane_channels(channels);
        self.gain.set_time(8.0, self.sr);
        let cap = max_block.max(512);
        if self.buf_l.len() < cap {
            self.buf_l.resize(cap, 0.0);
            self.buf_r.resize(cap, 0.0);
        }
        if let Ok(mut guard) = slot().lock()
            && let Some(ext) = guard.as_mut()
        {
            ext.set_sample_rate(self.sr);
        }
    }

    fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
    }

    fn process(&mut self, io: &mut [Vec<f32>], frames: usize) {
        let ch = self.ch.min(io.len());
        let frames = frames_in(io, frames, ch);
        if frames == 0 || ch == 0 {
            return;
        }
        let n = frames.min(self.buf_l.len()).min(self.buf_r.len());
        let Some(bl) = self.buf_l.get_mut(..n) else { return };
        let Some(br) = self.buf_r.get_mut(..n) else { return };
        bl.fill(0.0);
        br.fill(0.0);

        if let Ok(mut guard) = slot().try_lock()
            && let Some(ext) = guard.as_mut()
        {
            ext.render_stereo(bl, br, n);
        }

        self.gain.set(db_to_gain(self.p.v(0)));
        for i in 0..n {
            let g = self.gain.next();
            let l = bl.get(i).copied().filter(|x| x.is_finite()).unwrap_or(0.0) * g;
            let r = br.get(i).copied().filter(|x| x.is_finite()).unwrap_or(0.0) * g;
            if ch == 1 {
                if let Some(s) = io.first_mut().and_then(|b| b.get_mut(i)) {
                    *s = 0.5 * (l + r);
                }
            } else {
                if let Some(s) = io.first_mut().and_then(|b| b.get_mut(i)) {
                    *s = l;
                }
                if let Some(s) = io.get_mut(1).and_then(|b| b.get_mut(i)) {
                    *s = r;
                }
                for chan in io.iter_mut().skip(2).take(ch.saturating_sub(2)) {
                    if let Some(s) = chan.get_mut(i) {
                        *s = 0.0;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestTone;
    impl ExternalStereoRenderer for TestTone {
        fn set_sample_rate(&mut self, _sr: f32) {}
        fn render_stereo(&mut self, left: &mut [f32], right: &mut [f32], frames: usize) {
            for i in 0..frames {
                left[i] = 0.5;
                right[i] = -0.5;
            }
        }
    }

    #[test]
    fn loopcraft_bridge_renders_external_audio_and_clears_when_unset() {
        let mut plug = LoopcraftStudio::new();
        plug.prepare(48_000.0, 128, 2);
        let mut io = vec![vec![1.0; 128], vec![1.0; 128]];

        set_renderer(None);
        plug.process(&mut io, 128);
        assert!(io[0].iter().all(|&x| x == 0.0));

        set_renderer(Some(Box::new(TestTone)));
        plug.process(&mut io, 128);
        assert!((io[0][64] - 0.5).abs() < 0.05);
        assert!((io[1][64] + 0.5).abs() < 0.05);

        set_renderer(None);
    }
}
