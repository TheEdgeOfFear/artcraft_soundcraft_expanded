//! Offline 4-stem audio separation (Vocals, Drums, Bass, Other) using STFT Harmonic-Percussive
//! Source Separation (HPSS) and Mid-Side vocal isolation.
//!
//! Runs 100% locally in pure Rust with `rustfft` and phase-coherent soft Wiener masks whose
//! weights sum to 1.0 at every time-frequency bin so the four stems sum cleanly back to the input.

use rustfft::{FftPlanner, num_complex::Complex};
use std::f32::consts::PI;

const FFT_SIZE: usize = 2048;
const HOP_SIZE: usize = 512;
const HALF_BINS: usize = FFT_SIZE / 2 + 1;
/// Median-filter half-widths for HPSS (time frames and frequency bins).
const HPSS_TIME_HALF: usize = 5;
const HPSS_FREQ_HALF: usize = 5;

/// The four separated stems, each planar `[channels][frames]` matching the input length.
#[derive(Debug, Clone)]
pub struct SeparatedStems {
    pub vocals: Vec<Vec<f32>>,
    pub drums: Vec<Vec<f32>>,
    pub bass: Vec<Vec<f32>>,
    pub other: Vec<Vec<f32>>,
}

/// Separates planar `input` (`1` or `2+` channels) at `sample_rate` into 4 phase-coherent stems:
/// Vocals, Drums, Bass, and Other.
pub fn separate_4_stems(input: &[Vec<f32>], sample_rate: f32) -> SeparatedStems {
    let ch_count = input.len().min(2);
    let len = input.first().map_or(0, Vec::len);
    if ch_count == 0 || len == 0 {
        return SeparatedStems { vocals: Vec::new(), drums: Vec::new(), bass: Vec::new(), other: Vec::new() };
    }
    let sr = if sample_rate.is_finite() && sample_rate > 0.0 { sample_rate } else { 48_000.0 };
    let window = hann_window(FFT_SIZE);
    let mut planner = FftPlanner::<f32>::new();
    let fft_fwd = planner.plan_fft_forward(FFT_SIZE);
    let fft_inv = planner.plan_fft_inverse(FFT_SIZE);

    let num_frames = (len + FFT_SIZE) / HOP_SIZE + 1;

    // Step 1: Forward STFT per channel (keep only positive-frequency bins 0..HALF_BINS).
    let mut specs: Vec<Vec<Complex<f32>>> = Vec::with_capacity(ch_count);
    let mut scratch = vec![Complex::new(0.0, 0.0); FFT_SIZE];
    for c in 0..ch_count {
        let src = input.get(c).map(Vec::as_slice).unwrap_or(&[]);
        let mut ch_spec = vec![Complex::new(0.0, 0.0); num_frames * HALF_BINS];
        for f in 0..num_frames {
            let start = f * HOP_SIZE;
            for i in 0..FFT_SIZE {
                let s = (start + i).checked_sub(FFT_SIZE / 2).and_then(|idx| src.get(idx)).copied().unwrap_or(0.0);
                let s = if s.is_finite() { s } else { 0.0 };
                scratch[i] = Complex::new(s * window[i], 0.0);
            }
            fft_fwd.process(&mut scratch);
            if let Some(dst) = ch_spec.get_mut(f * HALF_BINS..(f + 1) * HALF_BINS) {
                dst.copy_from_slice(&scratch[..HALF_BINS]);
            }
        }
        specs.push(ch_spec);
    }

    // Step 2: Combined magnitude spectrogram + stereo center-pan ratio per (frame, bin).
    let mut mag = vec![0.0f32; num_frames * HALF_BINS];
    let mut center_ratio = vec![0.5f32; num_frames * HALF_BINS];
    for idx in 0..(num_frames * HALF_BINS) {
        if ch_count == 2 {
            let l = specs[0][idx];
            let r = specs[1][idx];
            let mid = (l + r) * 0.5;
            let side = (l - r) * 0.5;
            let mid_e = mid.norm_sqr();
            let side_e = side.norm_sqr();
            mag[idx] = (l.norm_sqr() + r.norm_sqr()).sqrt() * std::f32::consts::FRAC_1_SQRT_2;
            let total = mid_e + side_e + 1e-12;
            // High when signal is strongly center-panned (lead vocals, kick, bass).
            center_ratio[idx] = (mid_e / total).clamp(0.0, 1.0);
        } else {
            mag[idx] = specs[0][idx].norm();
            center_ratio[idx] = 0.75;
        }
    }

    // Step 3: HPSS harmonic (time median) and percussive (frequency median) envelopes.
    let mut harm = vec![0.0f32; num_frames * HALF_BINS];
    let mut perc = vec![0.0f32; num_frames * HALF_BINS];
    let mut tmp_t = [0.0f32; HPSS_TIME_HALF * 2 + 1];
    let mut tmp_f = [0.0f32; HPSS_FREQ_HALF * 2 + 1];

    for f in 0..num_frames {
        let f_lo = f.saturating_sub(HPSS_TIME_HALF);
        let f_hi = (f + HPSS_TIME_HALF).min(num_frames - 1);
        for b in 0..HALF_BINS {
            let mut nt = 0usize;
            for ff in f_lo..=f_hi {
                tmp_t[nt] = mag[ff * HALF_BINS + b];
                nt += 1;
            }
            harm[f * HALF_BINS + b] = median_small(&mut tmp_t[..nt]);

            let b_lo = b.saturating_sub(HPSS_FREQ_HALF);
            let b_hi = (b + HPSS_FREQ_HALF).min(HALF_BINS - 1);
            let mut nf = 0usize;
            for bb in b_lo..=b_hi {
                tmp_f[nf] = mag[f * HALF_BINS + bb];
                nf += 1;
            }
            perc[f * HALF_BINS + b] = median_small(&mut tmp_f[..nf]);
        }
    }

    // Step 4: Build 4 soft masks per (frame, bin) that sum cleanly to 1.0.
    let bin_hz = sr / FFT_SIZE as f32;
    let mut mask_v = vec![0.0f32; num_frames * HALF_BINS];
    let mut mask_d = vec![0.0f32; num_frames * HALF_BINS];
    let mut mask_b = vec![0.0f32; num_frames * HALF_BINS];
    let mut mask_o = vec![0.0f32; num_frames * HALF_BINS];

    for f in 0..num_frames {
        for b in 0..HALF_BINS {
            let idx = f * HALF_BINS + b;
            let hz = b as f32 * bin_hz;
            let h2 = harm[idx] * harm[idx];
            let p2 = perc[idx] * perc[idx];
            let eps = 1e-12;
            let p_mask = p2 / (h2 + p2 + eps);
            let h_mask = 1.0 - p_mask;

            // Smooth frequency weights.
            let bass_band = smooth_step(260.0, 150.0, hz);
            let vocal_lo = smooth_step(160.0, 320.0, hz);
            let vocal_hi = smooth_step(7200.0, 4800.0, hz);
            let vocal_band = vocal_lo * vocal_hi;
            let c = center_ratio[idx];
            let vocal_center = smooth_step(0.55, 0.88, c);

            let w_drums = p_mask;
            let w_bass = h_mask * bass_band;
            let w_vocals = h_mask * (1.0 - bass_band) * vocal_band * vocal_center;
            let w_other = (h_mask - w_bass - w_vocals).max(0.0);

            let sum = w_drums + w_bass + w_vocals + w_other + eps;
            mask_d[idx] = w_drums / sum;
            mask_b[idx] = w_bass / sum;
            mask_v[idx] = w_vocals / sum;
            mask_o[idx] = w_other / sum;
        }
    }

    // Step 5: Inverse STFT (overlap-add with Hann synthesis window normalization).
    let vocals = synthesize(&specs, &mask_v, &window, num_frames, len, fft_inv.as_ref());
    let drums = synthesize(&specs, &mask_d, &window, num_frames, len, fft_inv.as_ref());
    let bass = synthesize(&specs, &mask_b, &window, num_frames, len, fft_inv.as_ref());
    let other = synthesize(&specs, &mask_o, &window, num_frames, len, fft_inv.as_ref());

    SeparatedStems { vocals, drums, bass, other }
}

fn hann_window(n: usize) -> Vec<f32> {
    (0..n).map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 / n as f32).cos())).collect()
}

fn smooth_step(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn median_small(vals: &mut [f32]) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    vals[vals.len() / 2]
}

fn synthesize(
    specs: &[Vec<Complex<f32>>],
    mask: &[f32],
    window: &[f32],
    num_frames: usize,
    len: usize,
    fft_inv: &dyn rustfft::Fft<f32>,
) -> Vec<Vec<f32>> {
    let mut out = vec![vec![0.0f32; len]; specs.len()];
    let mut norm = vec![0.0f32; len];
    for f in 0..num_frames {
        let start = f * HOP_SIZE;
        for (i, &w) in window.iter().enumerate().take(FFT_SIZE) {
            if let Some(pos) = (start + i).checked_sub(FFT_SIZE / 2)
                && let Some(n) = norm.get_mut(pos)
            {
                *n += w * w;
            }
        }
    }
    let inv_scale = 1.0 / FFT_SIZE as f32;
    let mut buf = vec![Complex::new(0.0, 0.0); FFT_SIZE];
    for (c, ch_spec) in specs.iter().enumerate() {
        for f in 0..num_frames {
            for b in 0..HALF_BINS {
                let idx = f * HALF_BINS + b;
                let val = ch_spec[idx] * mask[idx];
                buf[b] = val;
                if b > 0 && b < FFT_SIZE / 2 {
                    buf[FFT_SIZE - b] = val.conj();
                }
            }
            fft_inv.process(&mut buf);
            let start = f * HOP_SIZE;
            for i in 0..FFT_SIZE {
                if let Some(pos) = (start + i).checked_sub(FFT_SIZE / 2)
                    && let Some(dst) = out[c].get_mut(pos)
                {
                    *dst += buf[i].re * inv_scale * window[i];
                }
            }
        }
        for (sample, &n) in out[c].iter_mut().zip(&norm) {
            if n > 1e-6 {
                *sample /= n;
            }
            if !sample.is_finite() {
                *sample = 0.0;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_stems_sum_back_to_original_signal() {
        let sr = 48_000.0;
        let len = 8192;
        let mut l = vec![0.0f32; len];
        let mut r = vec![0.0f32; len];
        for i in 0..len {
            let t = i as f32 / sr;
            // Center vocal-range tone + low bass + stereo pad + transient click
            let bass = 0.3 * (2.0 * PI * 90.0 * t).sin();
            let vox = 0.3 * (2.0 * PI * 800.0 * t).sin();
            let pad_l = 0.2 * (2.0 * PI * 1400.0 * t).sin();
            let pad_r = -0.2 * (2.0 * PI * 1400.0 * t).sin();
            let hit = if i == 4096 { 0.8 } else { 0.0 };
            l[i] = bass + vox + pad_l + hit;
            r[i] = bass + vox + pad_r + hit;
        }
        let stems = separate_4_stems(&[l.clone(), r.clone()], sr);
        assert_eq!(stems.vocals[0].len(), len);
        // Check interior away from edge tapering: sum of 4 stems should reconstruct original closely.
        let mut max_err = 0.0f32;
        for (i, &orig) in l.iter().enumerate().take(len - 1024).skip(1024) {
            let sum_l = stems.vocals[0][i] + stems.drums[0][i] + stems.bass[0][i] + stems.other[0][i];
            max_err = max_err.max((sum_l - orig).abs());
        }
        assert!(max_err < 1e-3, "sum of stems diverged from input by {max_err}");
        // Bass stem should carry significant energy from the 90 Hz sine.
        let bass_rms: f32 = (stems.bass[0][2048..6144].iter().map(|x| x * x).sum::<f32>() / 4096.0).sqrt();
        assert!(bass_rms > 0.1, "bass stem should isolate low-frequency energy: {bass_rms}");
    }
}
