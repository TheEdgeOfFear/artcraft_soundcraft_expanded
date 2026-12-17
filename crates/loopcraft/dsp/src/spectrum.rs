//! A spectrogram, a column at a time: the short-time Fourier transform (a Hann window over
//! [`Spectrogram::SIZE`] frames, the radix-2 [`Fft`]) read out on a logarithmic frequency axis, a
//! row per band of equal musical width from [`LOWEST_HZ`] to half the sample rate.

use crate::Fft;

/// Where the lowest row starts, in Hz.
pub const LOWEST_HZ: f32 = 30.0;
/// Levels at or under this read as nothing, in dB under full scale.
pub const FLOOR_DB: f32 = -96.0;

pub struct Spectrogram {
    fft: Fft,
    window: Vec<f32>,
    /// The bins each row reads, lowest row first.
    rows: Vec<(usize, usize)>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Spectrogram {
    /// The frames one column is transformed from.
    pub const SIZE: usize = 2048;

    /// For audio at `rate`, with `rows` rows.
    pub fn new(rate: u32, rows: usize) -> Self {
        let (size, rows) = (Self::SIZE, rows.clamp(1, 1024));
        let nyquist = (rate.max(2 * LOWEST_HZ as u32 + 2) / 2) as f32;
        let bin_hz = 2.0 * nyquist / size as f32;
        let hz = |row: usize| LOWEST_HZ * (nyquist / LOWEST_HZ).powf(row as f32 / rows as f32);
        // Each row reads the bins its band covers, and at least the one nearest its middle.
        let rows = (0..rows)
            .map(|row| {
                let (lo, hi) = (hz(row) / bin_hz, hz(row + 1) / bin_hz);
                let near = ((lo + hi) / 2.0).round() as usize;
                ((lo.ceil() as usize).min(near), (hi.floor() as usize).max(near).min(size / 2))
            })
            .collect();
        let window = (0..size).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / size as f32).cos()).collect();
        Spectrogram { fft: Fft::new(size), window, rows, re: vec![0.0; size], im: vec![0.0; size] }
    }

    /// The level of each row (lowest first) of `samples` around frame `centre`, in dB under full
    /// scale (a full-scale sine reads 0) and no lower than [`FLOOR_DB`]: written to `out`.
    pub fn column(&mut self, samples: &[f32], centre: usize, out: &mut [f32]) {
        let first = i64::try_from(centre).unwrap_or(i64::MAX).saturating_sub((Self::SIZE / 2) as i64);
        for (i, (re, (im, w))) in self.re.iter_mut().zip(self.im.iter_mut().zip(&self.window)).enumerate() {
            let s = usize::try_from(first.saturating_add(i as i64)).ok().and_then(|at| samples.get(at)).copied().unwrap_or(0.0);
            (*re, *im) = (if s.is_finite() { s * w } else { 0.0 }, 0.0);
        }
        self.fft.forward(&mut self.re, &mut self.im);
        // A sine of amplitude A peaks at A times half the window's sum.
        let scale = 4.0 / Self::SIZE as f32;
        for (level, &(lo, hi)) in out.iter_mut().zip(&self.rows) {
            let bins = self.re.get(lo..=hi).into_iter().flatten().zip(self.im.get(lo..=hi).into_iter().flatten());
            let peak = bins.map(|(re, im)| re.hypot(*im)).fold(0.0f32, f32::max) * scale;
            *level = (20.0 * peak.max(1e-12).log10()).max(FLOOR_DB);
        }
    }

    /// The frequency in the middle of `row`, of `rows`, at `rate`.
    pub fn row_hz(row: f32, rows: usize, rate: u32) -> f32 {
        let nyquist = (rate.max(2 * LOWEST_HZ as u32 + 2) / 2) as f32;
        LOWEST_HZ * (nyquist / LOWEST_HZ).powf((row + 0.5) / rows.max(1) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sine_lights_the_row_of_its_frequency_at_its_level() {
        let rate = 44100;
        let sine: Vec<f32> = (0..8192).map(|i| (i as f32 * 1000.0 * std::f32::consts::TAU / rate as f32).sin() * 0.5).collect();
        let mut s = Spectrogram::new(rate, 96);
        let mut out = vec![0.0; 96];
        s.column(&sine, 4096, &mut out);
        let loudest = (0..96).max_by(|a, b| out[*a].total_cmp(&out[*b])).unwrap();
        let hz = Spectrogram::row_hz(loudest as f32, 96, rate);
        assert!((hz / 1000.0 - 1.0).abs() < 0.06, "the loudest row is at {hz} Hz");
        assert!((out[loudest] + 6.02).abs() < 1.5, "a half-scale sine reads -6 dB: {}", out[loudest]);
        assert!(out[5] < -60.0 && out[90] < -60.0, "far from it, nothing: {} {}", out[5], out[90]);
    }

    #[test]
    fn silence_the_edges_and_odd_rates_are_survived() {
        let mut out = vec![1.0; 40];
        for rate in [0, 1, 8000, 384_000] {
            let mut s = Spectrogram::new(rate, 40);
            s.column(&[], 0, &mut out);
            assert!(out.iter().all(|l| *l == FLOOR_DB), "{rate}");
            s.column(&[f32::NAN, 1.0, f32::INFINITY], usize::MAX / 2, &mut out);
            s.column(&[f32::NAN, 1.0, f32::INFINITY], 1, &mut out);
            assert!(out.iter().all(|l| l.is_finite()));
        }
        // More rows than room: none of them reads past the last bin.
        let mut s = Spectrogram::new(8000, 2000);
        let mut out = vec![0.0; 2000];
        s.column(&[0.5; 4096], 2048, &mut out);
    }
}
