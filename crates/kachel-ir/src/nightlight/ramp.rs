//! The colour of the night light (ADR 0121, #347): the gains of a colour temperature, the gamma ramp that a compositor takes for
//! them, and the steps of a glide. These are pure functions; the thread (`wayland.rs`) and the fake use them.
//!
//! The curve is the published fit of the black body's colour by Tanner Helland (in sRGB, so no matrix is needed), divided by
//! its own value at 6500 K, so that 6500 K is exactly neutral. The red gain stays 1.0 below 6500 K, and the blue gain falls as the
//! temperature falls; the gains are scaled so that the largest is 1.0, since a gamma ramp cannot be brighter than its maximum.

/// The neutral temperature: every gain is 1.0 there.
pub const NEUTRAL: i64 = 6500;
/// The lowest temperature the package takes (a lower one counts as this).
pub const MIN_KELVIN: i64 = 1000;
/// The highest temperature the package takes (a higher one counts as this).
pub const MAX_KELVIN: i64 = 10000;
/// The longest time a glide keeps a temperature, in ms: the thread changes the ramp at most this often.
pub const STEP_MS: u64 = 50;

/// One step of a glide: the temperature that the ramp shows `after_ms` after the start of the glide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub after_ms: u64,
    pub kelvin: i64,
}

/// A temperature kept within `MIN_KELVIN` to `MAX_KELVIN`.
pub fn clamp(kelvin: i64) -> i64 {
    kelvin.clamp(MIN_KELVIN, MAX_KELVIN)
}

/// The raw sRGB colour of a black body at `kelvin` (0 to 255 per channel), by the fit of Tanner Helland.
fn raw(kelvin: i64) -> [f64; 3] {
    let t = clamp(kelvin) as f64 / 100.0;
    let red = if t <= 66.0 { 255.0 } else { 329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2) };
    let green = if t <= 66.0 {
        99.470_802_586_1 * t.ln() - 161.119_568_166_1
    } else {
        288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2)
    };
    let blue = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
    };
    [red, green, blue].map(|c| c.clamp(0.0, 255.0))
}

/// The colour of `kelvin` scaled so that its largest channel is 1.0.
fn normal(kelvin: i64) -> [f64; 3] {
    let c = raw(kelvin);
    let largest = c[0].max(c[1]).max(c[2]);
    c.map(|v| v / largest)
}

/// The gains of the three channels (red, green, blue) for a temperature: 1.0 at `NEUTRAL`, the red gain 1.0 below it, the blue
/// gain falling as it gets warmer, and the largest gain 1.0.
pub fn gains(kelvin: i64) -> [f64; 3] {
    let reference = normal(NEUTRAL);
    let wanted = normal(kelvin);
    let scaled = [0, 1, 2].map(|i| wanted[i] / reference[i]);
    let largest = scaled[0].max(scaled[1]).max(scaled[2]);
    scaled.map(|v| v / largest)
}

/// The gamma ramp of a temperature for an output with `size` entries per channel: the red entries, then the green, then the blue
/// (`3 * size` values, as the protocol takes them). Each entry is its index scaled by the gain, from 0 to 65535.
pub fn ramp(kelvin: i64, size: usize) -> Vec<u16> {
    let gains = gains(kelvin);
    let mut table = Vec::with_capacity(3 * size);
    for gain in gains {
        for index in 0..size {
            let fraction = if size > 1 { index as f64 / (size - 1) as f64 } else { 1.0 };
            table.push((fraction * gain * 65535.0).round().clamp(0.0, 65535.0) as u16);
        }
    }
    table
}

/// The steps of a glide from `from` to `to` over `over_ms`: at most one step every `STEP_MS`, and at most one step per kelvin of
/// the difference (a glide of a year is no longer than one of a few kelvin), the last one at `over_ms` with `to`. A time of zero
/// is one step at once.
pub fn glide(from: i64, to: i64, over_ms: u64) -> Vec<Step> {
    if over_ms == 0 {
        return vec![Step { after_ms: 0, kelvin: clamp(to) }];
    }
    let (from, to) = (clamp(from), clamp(to));
    let count = over_ms.div_ceil(STEP_MS).min(from.abs_diff(to).max(1));
    (1..=count)
        .map(|i| Step {
            // The product is made in u128: a time of `u64::MAX` times a step does not overflow.
            after_ms: (over_ms as u128 * i as u128 / count as u128) as u64,
            kelvin: from + ((to - from) as f64 * i as f64 / count as f64).round() as i64,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A glide has at most one step per kelvin of difference: an hour, a year and `u64::MAX` give the steps of the difference
    /// (1000 to 10000 kelvin is 9000 at most), each at a later time, the last one at the time asked for with the target.
    #[test]
    fn a_glide_has_at_most_one_step_per_kelvin_and_a_huge_time_does_not_overflow() {
        let hour = glide(6500, 4500, 3_600_000);
        assert_eq!(hour.len(), 2000);
        assert_eq!(hour.last().map(|s| (s.after_ms, s.kelvin)), Some((3_600_000, 4500)));
        let year = glide(6500, 4500, 365 * 24 * 3_600_000);
        assert_eq!(year.len(), 2000);
        assert_eq!(year.last().map(|s| (s.after_ms, s.kelvin)), Some((365 * 24 * 3_600_000, 4500)));
        let huge = glide(1000, 10000, u64::MAX);
        assert_eq!(huge.len(), 9000);
        assert_eq!(huge.last().map(|s| (s.after_ms, s.kelvin)), Some((u64::MAX, 10000)));
        assert!(huge.windows(2).all(|w| w[0].after_ms <= w[1].after_ms), "the steps are in time order");
        let same = glide(6500, 6500, 5000);
        assert_eq!(same.len(), 1);
        assert_eq!(same[0].kelvin, 6500);
    }

    #[test]
    fn six_thousand_five_hundred_kelvin_is_exactly_neutral() {
        assert_eq!(gains(NEUTRAL), [1.0, 1.0, 1.0]);
    }

    #[test]
    fn red_stays_full_below_neutral_and_blue_falls_as_it_gets_warmer() {
        let mut last_blue = 0.0;
        for kelvin in (1000..=6500).step_by(100) {
            let g = gains(kelvin);
            assert_eq!(g[0], 1.0, "red at {kelvin} K");
            assert!(g[2] >= last_blue, "blue at {kelvin} K is not below the one of a warmer colour");
            last_blue = g[2];
        }
        assert!(gains(4000)[2] < gains(6500)[2], "4000 K is warmer than 6500 K");
    }

    #[test]
    fn the_largest_gain_is_one_for_every_temperature() {
        for kelvin in [1000, 2700, 4000, 6500, 9000, 10000] {
            let g = gains(kelvin);
            assert_eq!(g.iter().cloned().fold(0.0, f64::max), 1.0, "at {kelvin} K");
        }
    }

    #[test]
    fn a_temperature_outside_the_range_counts_as_the_nearest_end() {
        assert_eq!(clamp(500), MIN_KELVIN);
        assert_eq!(clamp(20000), MAX_KELVIN);
        assert_eq!(gains(500), gains(MIN_KELVIN));
    }

    #[test]
    fn a_ramp_has_three_channels_of_the_size_the_compositor_names() {
        let table = ramp(NEUTRAL, 256);
        assert_eq!(table.len(), 3 * 256);
        assert_eq!(table[0], 0, "red starts at zero");
        assert_eq!(table[255], 65535, "red ends at the full value");
        assert_eq!(table[256 + 255], 65535, "green ends at the full value");
        assert_eq!(table[512 + 255], 65535, "blue ends at the full value");
        assert_eq!(table[100], ramp(NEUTRAL, 256)[100], "a ramp is the same for the same input");
    }

    #[test]
    fn a_warm_ramp_lowers_blue_and_keeps_red() {
        let warm = ramp(4000, 256);
        assert_eq!(warm[255], 65535, "red keeps its full value");
        assert!(warm[512 + 255] < 65535, "blue ends below its full value");
    }

    #[test]
    fn a_glide_ends_at_its_target_and_steps_at_most_every_fifty_ms() {
        let steps = glide(6500, 4000, 2000);
        assert_eq!(steps.last(), Some(&Step { after_ms: 2000, kelvin: 4000 }));
        let mut last = 0;
        for step in &steps {
            assert!(step.after_ms - last <= STEP_MS, "a step of {} ms", step.after_ms - last);
            last = step.after_ms;
        }
        assert!(steps.windows(2).all(|w| w[1].kelvin <= w[0].kelvin), "the temperature falls on the way");
    }

    #[test]
    fn a_glide_of_no_time_is_one_step_at_once() {
        assert_eq!(glide(6500, 4000, 0), vec![Step { after_ms: 0, kelvin: 4000 }]);
    }
}
