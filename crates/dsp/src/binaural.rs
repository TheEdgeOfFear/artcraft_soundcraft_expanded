//! Physically modeled Binaural Headphone Renderer with optional custom stereo HRTF/BRIR
//! impulse-response convolution.
//!
//! Renders any speaker layout (`SpeakerPos` azimuth/elevation up to [`MAX_SPEAKERS`]) to stereo
//! headphones using Woodworth spherical-head ITD fractional delay lines, frequency-dependent
//! ILD head-shadowing filters, and front/back + elevation pinna cues. Zero allocations in
//! [`BinauralRenderer::render`].

use crate::pan::{MAX_SPEAKERS, SpeakerPos};
use std::f32::consts::PI;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

static HRTF_GEN: AtomicU64 = AtomicU64::new(0);
static GLOBAL_HRTF: OnceLock<Mutex<Option<Arc<CustomHrtf>>>> = OnceLock::new();

/// Sets the process-wide custom stereo HRTF/BRIR impulse response used by binaural monitoring.
pub fn set_global_hrtf(hrtf: Option<Arc<CustomHrtf>>) {
    let lock = GLOBAL_HRTF.get_or_init(|| Mutex::new(None));
    *lock.lock().unwrap_or_else(PoisonError::into_inner) = hrtf;
    HRTF_GEN.fetch_add(1, Ordering::Release);
}

/// Generation counter bumped whenever [`set_global_hrtf`] changes (lock-free audio-thread poll).
pub fn global_hrtf_generation() -> u64 {
    HRTF_GEN.load(Ordering::Acquire)
}

/// Clones the current custom stereo HRTF (if any) without blocking the audio thread when contended.
pub fn try_global_hrtf() -> Option<Option<Arc<CustomHrtf>>> {
    let lock = GLOBAL_HRTF.get_or_init(|| Mutex::new(None));
    lock.try_lock().ok().map(|g| g.clone())
}

const DELAY_CAP: usize = 128;
const MAX_HRTF_TAPS: usize = 2048;
/// Average human head radius (m) / speed of sound (m/s).
const HEAD_TIME_SEC: f32 = 0.0875 / 343.0;

#[derive(Clone)]
struct EarPath {
    ring: [f32; DELAY_CAP],
    write: usize,
    lp_state: f32,
    delay_samples: f32,
    gain: f32,
    lp_coeff: f32,
}

impl Default for EarPath {
    fn default() -> Self {
        Self { ring: [0.0; DELAY_CAP], write: 0, lp_state: 0.0, delay_samples: 0.0, gain: 1.0, lp_coeff: 0.0 }
    }
}

impl EarPath {
    fn reset(&mut self) {
        self.ring.fill(0.0);
        self.write = 0;
        self.lp_state = 0.0;
    }

    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        self.ring[self.write] = x;
        let d = self.delay_samples.clamp(0.0, (DELAY_CAP - 2) as f32);
        let d0 = d.floor() as usize;
        let frac = d - d0 as f32;
        let idx0 = (self.write + DELAY_CAP - d0) % DELAY_CAP;
        let idx1 = (self.write + DELAY_CAP - (d0 + 1)) % DELAY_CAP;
        let delayed = self.ring[idx0] * (1.0 - frac) + self.ring[idx1] * frac;
        self.write = (self.write + 1) % DELAY_CAP;
        // One-pole low-pass head shadow / pinna damping: y = (1 - a) * x + a * y_prev.
        let y = (1.0 - self.lp_coeff) * delayed + self.lp_coeff * self.lp_state;
        self.lp_state = if y.is_finite() { y } else { 0.0 };
        self.lp_state * self.gain
    }
}

/// Optional custom stereo HRTF/BRIR impulse response (L and R taps, capped at [`MAX_HRTF_TAPS`]).
#[derive(Debug, Clone)]
pub struct CustomHrtf {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl CustomHrtf {
    /// Builds a normalized custom stereo HRTF from decoded L/R samples.
    pub fn from_stereo(left: &[f32], right: &[f32]) -> Option<Arc<Self>> {
        let len = left.len().min(right.len()).min(MAX_HRTF_TAPS);
        if len == 0 {
            return None;
        }
        let mut l = left.get(..len)?.to_vec();
        let mut r = right.get(..len)?.to_vec();
        let energy: f32 = l.iter().chain(&r).map(|x| x * x).sum::<f32>().sqrt();
        if energy.is_finite() && energy > 1e-6 {
            let norm = (1.0 / energy).min(4.0);
            for x in l.iter_mut().chain(r.iter_mut()) {
                *x = if x.is_finite() { *x * norm } else { 0.0 };
            }
        }
        Some(Arc::new(Self { left: l, right: r }))
    }
}

/// Realtime binaural headphone renderer for stereo, surround, and immersive layouts.
pub struct BinauralRenderer {
    sample_rate: f32,
    channels: usize,
    left_paths: Vec<EarPath>,
    right_paths: Vec<EarPath>,
    hrtf: Option<Arc<CustomHrtf>>,
    fir_l: Vec<f32>,
    fir_r: Vec<f32>,
    fir_pos: usize,
}

impl BinauralRenderer {
    pub fn new(sample_rate: f32) -> Self {
        let sr = if sample_rate.is_finite() && sample_rate > 0.0 { sample_rate } else { 48_000.0 };
        Self {
            sample_rate: sr,
            channels: 0,
            left_paths: (0..MAX_SPEAKERS).map(|_| EarPath::default()).collect(),
            right_paths: (0..MAX_SPEAKERS).map(|_| EarPath::default()).collect(),
            hrtf: None,
            fir_l: vec![0.0; MAX_HRTF_TAPS],
            fir_r: vec![0.0; MAX_HRTF_TAPS],
            fir_pos: 0,
        }
    }

    pub fn reset(&mut self) {
        for p in self.left_paths.iter_mut().chain(self.right_paths.iter_mut()) {
            p.reset();
        }
        self.fir_l.fill(0.0);
        self.fir_r.fill(0.0);
        self.fir_pos = 0;
    }

    pub fn set_custom_hrtf(&mut self, hrtf: Option<Arc<CustomHrtf>>) {
        self.hrtf = hrtf;
        self.fir_l.fill(0.0);
        self.fir_r.fill(0.0);
        self.fir_pos = 0;
    }

    /// Configures per-speaker ITD/ILD/shadowing filters for `speakers`.
    pub fn configure(&mut self, speakers: &[SpeakerPos]) {
        let n = speakers.len().min(MAX_SPEAKERS);
        self.channels = n;
        let sr = self.sample_rate;
        let norm_gain = if n <= 2 { 0.85 } else { (1.0 / (n as f32).sqrt()).clamp(0.32, 0.75) };
        for (i, sp) in speakers.iter().take(n).enumerate() {
            let (Some(lp), Some(rp)) = (self.left_paths.get_mut(i), self.right_paths.get_mut(i)) else { continue };
            if sp.lfe {
                lp.delay_samples = 0.0;
                rp.delay_samples = 0.0;
                lp.gain = 0.5 * norm_gain;
                rp.gain = 0.5 * norm_gain;
                lp.lp_coeff = pole_from_hz(120.0, sr);
                rp.lp_coeff = pole_from_hz(120.0, sr);
                continue;
            }
            let az_rad = sp.az.clamp(-180.0, 180.0).to_radians();
            let el_rad = sp.el.clamp(-45.0, 90.0).to_radians();
            // Lateral angle from midline: positive = right, negative = left.
            let lateral = az_rad.sin() * el_rad.cos();
            let abs_theta = az_rad.abs().min(PI * 0.5);
            let itd_sec = HEAD_TIME_SEC * (abs_theta + abs_theta.sin()) * el_rad.cos();
            let itd_samples = (itd_sec * sr).clamp(0.0, (DELAY_CAP - 2) as f32);

            // Rear and overhead pinna high-frequency shading.
            let rear_factor = ((-az_rad.cos()).max(0.0)) * 0.35;
            let height_boost = 1.0 + el_rad.sin().max(0.0) * 0.12;

            // Near vs far ear gain (ILD) and low-pass cutoff (head shadow).
            let shadow = lateral.abs();
            let near_gain = (1.0 + 0.22 * shadow) * height_boost * norm_gain;
            let far_gain = (1.0 - 0.52 * shadow) * height_boost * norm_gain;
            let near_hz = (18_000.0 * (1.0 - rear_factor)).clamp(4_500.0, 18_000.0);
            let far_hz = (18_000.0 * (1.0 - 0.88 * shadow) * (1.0 - rear_factor)).clamp(1_600.0, 18_000.0);

            if lateral >= 0.0 {
                // Source on right: right ear is near, left ear is delayed & shadowed.
                rp.delay_samples = 0.0;
                lp.delay_samples = itd_samples;
                rp.gain = near_gain;
                lp.gain = far_gain;
                rp.lp_coeff = pole_from_hz(near_hz, sr);
                lp.lp_coeff = pole_from_hz(far_hz, sr);
            } else {
                // Source on left: left ear is near, right ear is delayed & shadowed.
                lp.delay_samples = 0.0;
                rp.delay_samples = itd_samples;
                lp.gain = near_gain;
                rp.gain = far_gain;
                lp.lp_coeff = pole_from_hz(near_hz, sr);
                rp.lp_coeff = pole_from_hz(far_hz, sr);
            }
        }
    }

    /// Renders multichannel planar `input` (`channels` >= 2) into stereo `out_l` and `out_r`.
    pub fn render(&mut self, input: &[Vec<f32>], frames: usize, out_l: &mut [f32], out_r: &mut [f32]) {
        let n_ch = self.channels.min(input.len());
        let n = frames.min(out_l.len()).min(out_r.len());
        if n == 0 || n_ch == 0 {
            return;
        }
        for i in 0..n {
            let mut sum_l = 0.0f32;
            let mut sum_r = 0.0f32;
            for c in 0..n_ch {
                let s = input.get(c).and_then(|b| b.get(i)).copied().unwrap_or(0.0);
                let s = if s.is_finite() { s } else { 0.0 };
                if let Some(lp) = self.left_paths.get_mut(c) {
                    sum_l += lp.tick(s);
                }
                if let Some(rp) = self.right_paths.get_mut(c) {
                    sum_r += rp.tick(s);
                }
            }
            if let Some(hrtf) = &self.hrtf {
                let taps = hrtf.left.len().min(self.fir_l.len());
                if taps > 0 {
                    let pos = self.fir_pos % self.fir_l.len();
                    if let (Some(dl), Some(dr)) = (self.fir_l.get_mut(pos), self.fir_r.get_mut(pos)) {
                        *dl = sum_l;
                        *dr = sum_r;
                    }
                    let mut conv_l = 0.0f32;
                    let mut conv_r = 0.0f32;
                    let len = self.fir_l.len();
                    for k in 0..taps {
                        let idx = (pos + len - k) % len;
                        if let (Some(&xl), Some(&hl), Some(&xr), Some(&hr)) =
                            (self.fir_l.get(idx), hrtf.left.get(k), self.fir_r.get(idx), hrtf.right.get(k))
                        {
                            conv_l += xl * hl;
                            conv_r += xr * hr;
                        }
                    }
                    self.fir_pos = (pos + 1) % len;
                    sum_l = conv_l;
                    sum_r = conv_r;
                }
            }
            if let Some(dst) = out_l.get_mut(i) {
                *dst = if sum_l.is_finite() { sum_l } else { 0.0 };
            }
            if let Some(dst) = out_r.get_mut(i) {
                *dst = if sum_r.is_finite() { sum_r } else { 0.0 };
            }
        }
    }
}

fn pole_from_hz(hz: f32, sr: f32) -> f32 {
    let w = (-2.0 * PI * hz.clamp(20.0, sr * 0.45) / sr).exp();
    w.clamp(0.0, 0.999)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_right_speaker_arrives_louder_and_earlier_in_right_ear() {
        let mut r = BinauralRenderer::new(48_000.0);
        let speakers = [SpeakerPos { az: -90.0, el: 0.0, lfe: false }, SpeakerPos { az: 90.0, el: 0.0, lfe: false }];
        r.configure(&speakers);
        let mut input = vec![vec![0.0; 256]; 2];
        input[1][10] = 1.0; // Impulse on right speaker only
        let mut out_l = vec![0.0; 256];
        let mut out_r = vec![0.0; 256];
        r.render(&input, 256, &mut out_l, &mut out_r);
        let peak_l = out_l.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let peak_r = out_r.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak_r > peak_l, "right ear ({peak_r}) should be louder than shadowed left ear ({peak_l})");
        let onset_l = out_l.iter().position(|x| x.abs() > 1e-4).unwrap();
        let onset_r = out_r.iter().position(|x| x.abs() > 1e-4).unwrap();
        assert!(onset_l > onset_r, "left ear onset ({onset_l}) should be delayed after right ear ({onset_r})");
    }

    #[test]
    fn custom_hrtf_convolves_without_nan() {
        let mut r = BinauralRenderer::new(48_000.0);
        r.configure(&[SpeakerPos { az: -30.0, el: 0.0, lfe: false }, SpeakerPos { az: 30.0, el: 0.0, lfe: false }]);
        let hrtf = CustomHrtf::from_stereo(&[0.5, 0.25, 0.1], &[0.5, 0.25, 0.1]).unwrap();
        r.set_custom_hrtf(Some(hrtf));
        let mut input = vec![vec![0.0; 64]; 2];
        input[0][0] = 1.0;
        let mut out_l = vec![0.0; 64];
        let mut out_r = vec![0.0; 64];
        r.render(&input, 64, &mut out_l, &mut out_r);
        assert!(out_l.iter().chain(&out_r).all(|x| x.is_finite()));
        assert!(out_l.iter().any(|x| x.abs() > 1e-4));
    }
}
