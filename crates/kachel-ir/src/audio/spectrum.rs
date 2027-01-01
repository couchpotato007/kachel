//! The spectrum of the default output (ADR 0113, amended for M17, #355): a frame of the samples that the output plays becomes one
//! level per frequency band. Pure: the thread feeds it the samples of its ring buffer and sends the values on.
//!
//! The frame is `FRAME` samples at `RATE` (48 kHz), mono (the mean of the channels), with a Hann window. The bands are spaced
//! evenly in the logarithm of the frequency from `LOW_HZ` to `HIGH_HZ`. A value is the loudest bin of its band in dB, from
//! `FLOOR_DB` (0.0) to 0 dB, full scale (1.0), linear in dB. A band narrower than a bin takes the value interpolated between
//! the two bins around its centre. A fall is limited to `FALL_PER_SECOND`; a rise is at once.

/// The samples of one frame (a power of two).
pub const FRAME: usize = 2048;
/// The sample rate the frame is taken at.
pub const RATE: u32 = 48_000;
/// The lowest band edge, in Hz.
pub const LOW_HZ: f64 = 50.0;
/// The highest band edge, in Hz.
pub const HIGH_HZ: f64 = 16_000.0;
/// The level that is 0.0, in dB.
pub const FLOOR_DB: f64 = -70.0;
/// How fast a value falls, in units of the full scale per second.
pub const FALL_PER_SECOND: f64 = 2.0;

/// A radix-2 complex FFT in place: `re` and `im` have the same power-of-two length.
pub fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    // Bit reversal of the indices.
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -2.0 * std::f64::consts::PI / len as f64;
        let (step_re, step_im) = (angle.cos(), angle.sin());
        for start in (0..n).step_by(len) {
            let (mut w_re, mut w_im) = (1.0, 0.0);
            for k in 0..len / 2 {
                let (a, b) = (start + k, start + k + len / 2);
                let t_re = re[b] * w_re - im[b] * w_im;
                let t_im = re[b] * w_im + im[b] * w_re;
                re[b] = re[a] - t_re;
                im[b] = im[a] - t_im;
                re[a] += t_re;
                im[a] += t_im;
                let next_re = w_re * step_re - w_im * step_im;
                w_im = w_re * step_im + w_im * step_re;
                w_re = next_re;
            }
        }
        len <<= 1;
    }
}

/// The level of each bin of the frame, 0.0 to 1.0 (bins 0 to `FRAME / 2`), from the Hann-windowed mono samples. A full-scale sine
/// at a bin's centre is 1.0; silence is 0.0. `samples` has `FRAME` values; a shorter slice is padded with silence.
pub fn bin_levels(samples: &[f32]) -> Vec<f64> {
    let mut re = vec![0.0; FRAME];
    let mut im = vec![0.0; FRAME];
    for (i, slot) in re.iter_mut().enumerate() {
        let window = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / FRAME as f64).cos();
        *slot = f64::from(samples.get(i).copied().unwrap_or(0.0)) * window;
    }
    fft(&mut re, &mut im);
    // The Hann window has a coherent gain of one half: the magnitude of a sine at a bin's centre is its amplitude times FRAME / 4.
    let scale = 4.0 / FRAME as f64;
    (0..=FRAME / 2)
        .map(|k| {
            let magnitude = (re[k] * re[k] + im[k] * im[k]).sqrt() * scale;
            let db = if magnitude > 0.0 { 20.0 * magnitude.log10() } else { f64::NEG_INFINITY };
            level_of_db(db)
        })
        .collect()
}

/// A level in dB as a value from 0.0 (at `FLOOR_DB` or below) to 1.0 (0 dB and above).
pub fn level_of_db(db: f64) -> f64 {
    ((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0)
}

/// The frequency of bin `k` in Hz.
pub fn bin_hz(k: usize) -> f64 {
    k as f64 * f64::from(RATE) / FRAME as f64
}

/// The edges of the bands: `bands + 1` frequencies, evenly spaced in the logarithm from `LOW_HZ` to `HIGH_HZ`.
pub fn band_edges(bands: usize) -> Vec<f64> {
    let ratio = (HIGH_HZ / LOW_HZ).ln();
    (0..=bands).map(|b| LOW_HZ * (ratio * b as f64 / bands as f64).exp()).collect()
}

/// One value per band (0.0 to 1.0, low to high) for a frame of samples, before any fall. A band takes the loudest bin whose
/// centre is in it; a band with no bin centre in it takes the level interpolated at its centre frequency.
pub fn band_values(samples: &[f32], bands: usize) -> Vec<f64> {
    let levels = bin_levels(samples);
    let edges = band_edges(bands);
    (0..bands)
        .map(|b| {
            let (low, high) = (edges[b], edges[b + 1]);
            let loudest = (0..levels.len())
                .map(|k| (bin_hz(k), levels[k]))
                .filter(|(hz, _)| *hz >= low && *hz < high)
                .map(|(_, level)| level)
                .fold(None, |best: Option<f64>, level| Some(best.map_or(level, |b| b.max(level))));
            loudest.unwrap_or_else(|| interpolated(&levels, (low * high).sqrt()))
        })
        .collect()
}

/// The level at frequency `hz`, interpolated linearly between the two bins around it.
fn interpolated(levels: &[f64], hz: f64) -> f64 {
    let position = hz / bin_hz(1);
    let k = (position.floor() as usize).min(levels.len() - 2);
    let frac = (position - k as f64).clamp(0.0, 1.0);
    levels[k] * (1.0 - frac) + levels[k + 1] * frac
}

/// The value after `seconds` of a band that was `previous`, and is now `target`: a rise is at once, a fall is at most
/// `FALL_PER_SECOND` a second.
pub fn fall(previous: f64, target: f64, seconds: f64) -> f64 {
    if target >= previous {
        target
    } else {
        target.max(previous - FALL_PER_SECOND * seconds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sine of `hz` at `amplitude`, `FRAME` samples at `RATE`.
    fn sine(hz: f64, amplitude: f64) -> Vec<f32> {
        (0..FRAME)
            .map(|i| (amplitude * (2.0 * std::f64::consts::PI * hz * i as f64 / f64::from(RATE)).sin()) as f32)
            .collect()
    }

    /// The band that holds `hz`, for `bands` bands.
    fn band_of(hz: f64, bands: usize) -> usize {
        let edges = band_edges(bands);
        (0..bands).find(|&b| hz >= edges[b] && hz < edges[b + 1]).expect("the frequency is in a band")
    }

    #[test]
    fn the_fft_of_an_impulse_is_flat_and_of_a_constant_is_in_bin_zero() {
        let mut re = vec![0.0; 8];
        let mut im = vec![0.0; 8];
        re[0] = 1.0;
        fft(&mut re, &mut im);
        assert!(re.iter().all(|v| (v - 1.0).abs() < 1e-12) && im.iter().all(|v| v.abs() < 1e-12));
        let mut re = vec![1.0; 8];
        let mut im = vec![0.0; 8];
        fft(&mut re, &mut im);
        assert!((re[0] - 8.0).abs() < 1e-12 && re[1..].iter().all(|v| v.abs() < 1e-12));
    }

    #[test]
    fn silence_is_zero_in_every_band() {
        let values = band_values(&vec![0.0; FRAME], 24);
        assert_eq!(values.len(), 24);
        assert!(values.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn full_scale_is_near_one_in_its_band() {
        let values = band_values(&sine(1000.0, 1.0), 24);
        let loudest = values.iter().cloned().fold(0.0, f64::max);
        assert!(loudest > 0.95 && loudest <= 1.0, "found {loudest}");
        assert!(values[band_of(1000.0, 24)] > 0.95);
    }

    #[test]
    fn a_tone_of_a_known_pitch_is_in_its_band_and_not_in_a_far_one() {
        for bands in [4, 8, 24, 64] {
            for hz in [100.0, 440.0, 1000.0, 4000.0, 12000.0] {
                let values = band_values(&sine(hz, 0.5), bands);
                let loudest = (0..bands).max_by(|a, b| values[*a].total_cmp(&values[*b])).unwrap();
                let wanted = band_of(hz, bands);
                // A band narrower than a bin is read by interpolation between the bins around it, so its neighbour may be louder.
                let narrow = band_edges(bands)[1] - band_edges(bands)[0] < bin_hz(1);
                let near = if narrow { loudest.abs_diff(wanted) <= 1 } else { loudest == wanted };
                assert!(near, "{hz} Hz with {bands} bands: loudest {loudest}, wanted {wanted}");
            }
        }
    }

    #[test]
    fn a_quieter_tone_is_lower_in_db() {
        let loud = band_values(&sine(1000.0, 1.0), 8)[band_of(1000.0, 8)];
        let half = band_values(&sine(1000.0, 0.5), 8)[band_of(1000.0, 8)];
        // Half the amplitude is 6 dB less: 6 / 70 of the scale.
        assert!((loud - half - 6.0 / 70.0).abs() < 0.01, "loud {loud}, half {half}");
    }

    #[test]
    fn the_level_is_linear_in_db_and_limited() {
        assert_eq!(level_of_db(-70.0), 0.0);
        assert_eq!(level_of_db(-200.0), 0.0);
        assert_eq!(level_of_db(0.0), 1.0);
        assert_eq!(level_of_db(6.0), 1.0);
        assert!((level_of_db(-35.0) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn the_bands_are_evenly_spaced_in_the_logarithm_from_50_to_16000_hz() {
        for bands in [4, 64] {
            let edges = band_edges(bands);
            assert_eq!(edges.len(), bands + 1);
            assert!((edges[0] - 50.0).abs() < 1e-9 && (edges[bands] - 16_000.0).abs() < 1e-6);
            let ratio = edges[1] / edges[0];
            assert!(edges.windows(2).all(|w| (w[1] / w[0] - ratio).abs() < 1e-9));
        }
    }

    #[test]
    fn a_band_narrower_than_a_bin_takes_the_interpolated_level() {
        // 64 bands over 50 Hz to 16 kHz: the lowest bands are narrower than a bin of 23.4 Hz, so they hold no bin centre.
        let values = band_values(&sine(60.0, 1.0), 64);
        assert!(values.iter().all(|v| (0.0..=1.0).contains(v)));
        let narrow = band_edges(64);
        assert!(narrow[1] - narrow[0] < bin_hz(1), "the test needs a band narrower than a bin");
        assert!(values[0] > 0.0 || values[1] > 0.0, "the tone at 60 Hz reaches the low bands");
    }

    #[test]
    fn a_fall_is_limited_and_a_rise_is_at_once() {
        assert_eq!(fall(0.2, 0.9, 0.1), 0.9);
        assert!((fall(1.0, 0.0, 0.1) - 0.8).abs() < 1e-12);
        assert_eq!(fall(1.0, 0.0, 1.0), 0.0);
        assert_eq!(fall(0.5, 0.45, 0.1), 0.45);
    }
}
