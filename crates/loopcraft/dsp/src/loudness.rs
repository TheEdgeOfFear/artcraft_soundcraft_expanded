//! Loudness as ITU-R BS.1770-4 measures it: every channel through the K-weighting (a high shelf
//! and a high-pass), their mean squares summed over blocks of 400 ms that start every 100 ms, and
//! for the integrated figure the blocks under -70 LUFS and those more than 10 LU under the mean of
//! the rest left out. The two filters are made for the sample rate from the corner, gain and Q the
//! recommendation's 48 kHz coefficients stand for. The Loudness Meter runs the same sections on
//! the live sound; [`integrated`] measures a whole buffer at once.

use crate::AudioBuffer;

/// One second-order section of the K-weighting, in double precision: its high-pass sits at 38 Hz.
#[derive(Clone, Copy, Default)]
pub struct Section {
    b: [f64; 3],
    a: [f64; 2],
    /// Its memory: what the meter lets go once it has died away.
    pub z: [f64; 2],
}

impl Section {
    pub fn process(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z = [self.b[1] * x - self.a[0] * y + self.z[1], self.b[2] * x - self.a[1] * y];
        if !(self.z[0].is_finite() && self.z[1].is_finite()) {
            self.z = [0.0; 2];
        }
        y
    }
}

/// The K-weighting at `sr`: the shelf that stands for the head, then the high-pass.
pub fn k_weighting(sr: f32) -> [Section; 2] {
    let warp = |hz: f64| (std::f64::consts::PI * hz / f64::from(sr.max(1.0))).tan();
    let (k, q, lift) = (warp(1_681.974_450_955_533), 0.707_175_236_955_419_6, 10f64.powf(3.999_843_853_973_347 / 20.0));
    let (mid, a0) = (lift.powf(0.499_666_774_154_541_6), 1.0 + k / q + k * k);
    let shelf = Section {
        b: [(lift + mid * k / q + k * k) / a0, 2.0 * (k * k - lift) / a0, (lift - mid * k / q + k * k) / a0],
        a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
        z: [0.0; 2],
    };
    let (k, q) = (warp(38.135_470_876_024_44), 0.500_327_037_323_877_3);
    let a0 = 1.0 + k / q + k * k;
    [shelf, Section { b: [1.0, -2.0, 1.0], a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0], z: [0.0; 2] }]
}

/// The loudness of a weighted mean square, in LUFS; minus infinity for silence.
pub fn lufs(mean_square: f64) -> f64 {
    if mean_square > 0.0 { -0.691 + 10.0 * mean_square.log10() } else { f64::NEG_INFINITY }
}

/// Where the integrated loudness starts to count a block, in LUFS.
pub const GATE: f64 = -70.0;

/// The integrated loudness of `buf`, in LUFS (minus infinity for silence). Sound shorter than
/// one block of 400 ms counts as one block of what there is.
pub fn integrated(buf: &AudioBuffer) -> f64 {
    let step = ((buf.sample_rate as f32 / 10.0) as usize).max(1);
    // The weighted squares of every channel, summed per step of 100 ms.
    let mut steps = vec![0.0f64; buf.frames().div_ceil(step)];
    for channel in &buf.channels {
        let mut weighting = k_weighting(buf.sample_rate as f32);
        for (i, x) in channel.iter().enumerate() {
            let x = if x.is_finite() { f64::from(*x) } else { 0.0 };
            let weighted = weighting.iter_mut().fold(x, |x, section| section.process(x));
            if let Some(sum) = steps.get_mut(i / step) {
                *sum += weighted * weighted;
            }
        }
    }
    let whole = buf.frames() / step;
    let blocks: Vec<f64> = match steps.get(..whole).filter(|steps| steps.len() >= 4) {
        Some(steps) => steps.windows(4).map(|w| w.iter().sum::<f64>() / (4 * step) as f64).collect(),
        None => vec![steps.iter().sum::<f64>() / buf.frames().max(1) as f64],
    };
    let mean_over = |floor: f64| {
        let over: Vec<f64> = blocks.iter().copied().filter(|b| lufs(*b) > floor).collect();
        lufs(over.iter().sum::<f64>() / over.len().max(1) as f64)
    };
    let relative = mean_over(GATE) - 10.0;
    if relative.is_finite() { mean_over(relative.max(GATE)) } else { relative }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f64, secs: f64, level: f32, rate: u32, channels: usize) -> AudioBuffer {
        let wave =
            (0..(secs * f64::from(rate)) as usize).map(|i| (i as f64 * hz * std::f64::consts::TAU / f64::from(rate)).sin() as f32 * level).collect();
        AudioBuffer { sample_rate: rate, channels: vec![wave; channels] }
    }

    #[test]
    fn a_full_scale_1k_sine_on_both_sides_reads_as_the_recommendation_says() {
        // BS.1770's calibration: a 0 dBFS 997 Hz sine in both channels reads +0.0 LUFS give or take
        // the weighting's gain there (about +0.7 dB), less the -0.691 offset, plus 3 dB for two channels.
        let both = integrated(&sine(997.0, 3.0, 1.0, 48000, 2));
        let one = integrated(&sine(997.0, 3.0, 1.0, 48000, 1));
        assert!((both - 0.0).abs() < 0.1 && (both - one - 3.01).abs() < 0.05, "{both} {one}");
        // 20 dB quieter is 20 LU less; at another rate it is the same.
        let quiet = integrated(&sine(997.0, 3.0, 0.1, 44100, 2));
        assert!((quiet - (both - 20.0)).abs() < 0.1, "{quiet}");
    }

    #[test]
    fn silence_and_short_or_broken_sound_are_survived() {
        assert_eq!(integrated(&sine(997.0, 1.0, 0.0, 48000, 2)), f64::NEG_INFINITY);
        assert_eq!(integrated(&AudioBuffer::default()), f64::NEG_INFINITY);
        let short = integrated(&sine(997.0, 0.1, 1.0, 48000, 2));
        assert!((short - 0.0).abs() < 0.5, "a tenth of a second is measured whole: {short}");
        let mut broken = sine(997.0, 1.0, 0.5, 8000, 2);
        broken.channels[0][10] = f32::NAN;
        assert!(integrated(&broken).is_finite());
    }

    #[test]
    fn quiet_passages_are_gated_out() {
        // A second of loud tone then two seconds far quieter: the gate keeps the loud part (and the
        // blocks that straddle the change, a little quieter), where a plain mean would be 4.8 LU down.
        let mut buf = sine(997.0, 3.0, 0.5, 48000, 2);
        for channel in &mut buf.channels {
            channel.iter_mut().skip(48000).for_each(|s| *s *= 0.001);
        }
        let loud = integrated(&sine(997.0, 1.0, 0.5, 48000, 2));
        assert!((integrated(&buf) - loud).abs() < 1.0, "{} {loud}", integrated(&buf));
    }
}
