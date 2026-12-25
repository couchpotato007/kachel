//! Changing a monitor (`niri.change_monitor`, ADR 0094): the changes of a call as requests to niri, what is refused before niri
//! is asked, and the monitors of the fake, which follow a change as they do on niri.

use std::collections::BTreeMap;

use kachel_rt::Owned;
use niri_ipc::{
    ConfiguredMode, ConfiguredPosition, LogicalOutput, ModeToSet, Output, OutputAction, PositionToSet, ScaleToSet,
    Transform, VrrToSet,
};

/// The changes of one call, in order. One that cannot be a request is its refusal, which ends the list at its turn.
pub(crate) type Changes = Vec<Result<OutputAction, String>>;

/// The scales niri takes; it moves any other to the nearest of them.
const SCALES: std::ops::RangeInclusive<f64> = 0.1..=10.0;

/// The changes of the argument of `change_monitor_raw`: tuples of a kind, two integers and a float (`raw` in `niri.kl`).
pub(crate) fn changes(list: &Owned) -> Changes {
    // SAFETY: the word is the argument of type [(int, int, int, float)], a live array while `list` lives.
    let words = unsafe { kachel_rt::array_words(list.words()[0]) };
    words.chunks_exact(4).map(|c| change(c[0], c[1] as i64, c[2] as i64, f64::from_bits(c[3]))).collect()
}

fn change(kind: u64, a: i64, b: i64, x: f64) -> Result<OutputAction, String> {
    Ok(match kind {
        0 => OutputAction::Off,
        1 => OutputAction::On,
        2 => {
            let (Ok(width), Ok(height)) = (u16::try_from(a), u16::try_from(b)) else {
                return Err(format!("niri: no monitor has the mode {a}x{b}"));
            };
            OutputAction::Mode { mode: ModeToSet::Specific(ConfiguredMode { width, height, refresh: Some(x) }) }
        }
        3 => OutputAction::Mode { mode: ModeToSet::Automatic },
        4 if SCALES.contains(&x) => OutputAction::Scale { scale: ScaleToSet::Specific(x) },
        4 => return Err(format!("niri: the scale {x} is not between 0.1 and 10")),
        5 => OutputAction::Scale { scale: ScaleToSet::Automatic },
        6 => OutputAction::Transform { transform: TRANSFORMS[a as usize] },
        7 => {
            let (Ok(x), Ok(y)) = (i32::try_from(a), i32::try_from(b)) else {
                return Err(format!("niri: the position {a}, {b} is out of range"));
            };
            OutputAction::Position { position: PositionToSet::Specific(ConfiguredPosition { x, y }) }
        }
        8 => OutputAction::Position { position: PositionToSet::Automatic },
        9 => OutputAction::Vrr { vrr: VrrToSet { vrr: a != 0, on_demand: false } },
        _ => unreachable!("`raw` of kachel/niri gives the kinds 0 to 9"),
    })
}

/// The transforms in the order of the enum `Transform` of `kachel/niri`.
pub(crate) const TRANSFORMS: [Transform; 8] = [
    Transform::Normal,
    Transform::_90,
    Transform::_180,
    Transform::_270,
    Transform::Flipped,
    Transform::Flipped90,
    Transform::Flipped180,
    Transform::Flipped270,
];

/// The error of a change that niri refuses.
pub(crate) fn refused(why: &str) -> String {
    format!("niri: the change was refused: {why}")
}

/// The error of a monitor that is not connected. niri would keep the change for later, so it is not asked.
pub(crate) fn unknown(name: &str) -> String {
    format!("niri: no monitor `{name}` is connected")
}

/// The request of `change` for `output`, or why it is refused. niri takes a mode the monitor does not report and gives it another
/// one, and takes VRR where there is none, so both are refused here.
pub(crate) fn admit(output: &Output, change: Result<OutputAction, String>) -> Result<OutputAction, String> {
    let action = change?;
    match &action {
        OutputAction::Mode { mode: ModeToSet::Specific(mode) } if mode_index(output, mode).is_none() => Err(format!(
            "niri: `{}` reports no mode {}x{} at {} Hz",
            output.name,
            mode.width,
            mode.height,
            mode.refresh.unwrap_or_default()
        )),
        OutputAction::Vrr { vrr } if vrr.vrr && !output.vrr_supported => {
            Err(format!("niri: `{}` has no variable refresh rate", output.name))
        }
        _ => Ok(action),
    }
}

/// The place of `mode` in the modes of the monitor: the refresh rate is compared in mHz, as niri does.
fn mode_index(output: &Output, mode: &ConfiguredMode) -> Option<usize> {
    let refresh = (mode.refresh? * 1000.0).round();
    output
        .modes
        .iter()
        .position(|m| (m.width, m.height) == (mode.width, mode.height) && f64::from(m.refresh_rate) == refresh)
}

/// The configuration of the monitors of the fake, by name: what niri has in its configuration and from earlier changes. A monitor
/// is added with what the fake file says of it when the first change needs it.
#[derive(Default)]
pub(crate) struct Configured(BTreeMap<String, Config>);

struct Config {
    off: bool,
    /// The index of the mode; None is niri's choice.
    mode: Option<usize>,
    scale: Option<f64>,
    transform: Transform,
    position: Option<(i32, i32)>,
    vrr: bool,
    /// The physical size of a monitor whose file lists no modes.
    size: (f64, f64),
}

impl Config {
    fn of(output: &Output) -> Config {
        let logical = output.logical;
        let transform = logical.map_or(Transform::Normal, |l| l.transform);
        let size = logical.map_or((1920.0, 1080.0), |l| {
            turned(transform, (f64::from(l.width) * l.scale, f64::from(l.height) * l.scale))
        });
        Config {
            off: logical.is_none(),
            mode: output.current_mode,
            scale: logical.map(|l| l.scale),
            transform,
            position: logical.map(|l| (l.x, l.y)),
            vrr: output.vrr_enabled,
            size,
        }
    }
}

impl Configured {
    /// The monitor `name` was plugged in or out: what the file says of it counts again.
    pub(crate) fn forget(&mut self, name: &str) {
        self.0.remove(name);
    }

    /// Applies `action` to the monitor `name` of `monitors`, and places all monitors again, as niri does.
    pub(crate) fn apply(&mut self, monitors: &mut BTreeMap<String, Output>, name: &str, action: &OutputAction) {
        for (name, output) in monitors.iter() {
            self.0.entry(name.clone()).or_insert_with(|| Config::of(output));
        }
        let config = self.0.get_mut(name).expect("the monitor is connected");
        let output = monitors.get_mut(name).expect("the monitor is connected");
        match action {
            OutputAction::Off => config.off = true,
            OutputAction::On => config.off = false,
            OutputAction::Mode { mode: ModeToSet::Automatic } => config.mode = None,
            OutputAction::Mode { mode: ModeToSet::Specific(mode) } => config.mode = mode_index(output, mode),
            OutputAction::Scale { scale: ScaleToSet::Automatic } => config.scale = None,
            OutputAction::Scale { scale: ScaleToSet::Specific(scale) } => config.scale = Some(*scale),
            OutputAction::Transform { transform } => config.transform = *transform,
            OutputAction::Position { position: PositionToSet::Automatic } => config.position = None,
            OutputAction::Position { position: PositionToSet::Specific(at) } => config.position = Some((at.x, at.y)),
            OutputAction::Vrr { vrr } => config.vrr = vrr.vrr,
            OutputAction::CustomMode { .. } | OutputAction::Modeline { .. } => unreachable!("`change` makes none"),
        }
        show(output, config);
        self.place(monitors);
    }

    /// Places the monitors that are on (`reposition_outputs` of niri 26.04): those with a position first, then the others, each
    /// by make, model, serial number and connector. One without a position, or whose position overlaps a monitor placed before
    /// it, goes to the right of all placed ones, at the top.
    fn place(&self, monitors: &mut BTreeMap<String, Output>) {
        let known = |text: &str| (text != "Unknown").then(|| text.to_string());
        let mut order: Vec<_> = monitors
            .iter()
            .filter(|(_, output)| output.logical.is_some())
            .map(|(name, o)| {
                let id = (known(&o.make), known(&o.model), o.serial.clone());
                (self.0[name].position.is_none(), id == (None, None, None), id, name.clone())
            })
            .collect();
        order.sort();
        // The placed areas: left, top, right, bottom.
        let mut placed: Vec<(i32, i32, i32, i32)> = Vec::new();
        for (.., name) in order {
            let output = monitors.get_mut(&name).expect("the name is one of the monitors");
            let config = &self.0[&name];
            let logical = output.logical.expect("the monitor is on");
            let (w, h) = exact_size(output, config, logical.scale);
            let free = |&(x, y): &(i32, i32)| {
                let (right, bottom) = (x.saturating_add(w.round() as i32), y.saturating_add(h.round() as i32));
                !placed.iter().any(|&(l, t, r, b)| l < right && x < r && t < bottom && y < b)
            };
            let (x, y) = config
                .position
                .filter(free)
                .unwrap_or_else(|| (placed.iter().map(|&(_, _, right, _)| right).max().unwrap_or(0), 0));
            placed.push((x, y, x.saturating_add(w.ceil() as i32), y.saturating_add(h.ceil() as i32)));
            output.logical = Some(LogicalOutput { x, y, ..logical });
        }
    }
}

/// Gives the monitor the mode, scale, transform and VRR of its configuration. Its position is set by `place`.
fn show(output: &mut Output, config: &Config) {
    if config.off {
        output.logical = None;
        output.current_mode = None;
        output.vrr_enabled = false;
        return;
    }
    output.current_mode = config.mode.or_else(|| preferred(output));
    output.vrr_enabled = config.vrr && output.vrr_supported;
    // A scale is a multiple of 1/120 in the Wayland protocol.
    let scale = (config.scale.unwrap_or_else(|| usual_scale(output, config)) * 120.0).round() / 120.0;
    let (w, h) = exact_size(output, config, scale);
    let (x, y) = output.logical.map_or((0, 0), |l| (l.x, l.y));
    output.logical =
        Some(LogicalOutput { x, y, width: w as u32, height: h as u32, scale, transform: config.transform });
}

/// The mode niri picks: the preferred one with the highest refresh rate, else the first.
fn preferred(output: &Output) -> Option<usize> {
    let best = output.modes.iter().enumerate().filter(|(_, m)| m.is_preferred).max_by_key(|(_, m)| m.refresh_rate);
    best.map(|(index, _)| index).or((!output.modes.is_empty()).then_some(0))
}

/// The size of the picture in physical pixels, before the transform.
fn physical(output: &Output, config: &Config) -> (f64, f64) {
    let mode = output.current_mode.and_then(|index| output.modes.get(index));
    mode.map_or(config.size, |m| (f64::from(m.width), f64::from(m.height)))
}

/// The logical size, not rounded. niri rounds it up for the place it takes, and cuts it in its answer.
fn exact_size(output: &Output, config: &Config, scale: f64) -> (f64, f64) {
    let (w, h) = turned(config.transform, physical(output, config));
    (w / scale, h / scale)
}

fn turned(transform: Transform, (w, h): (f64, f64)) -> (f64, f64) {
    match transform {
        Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270 => (h, w),
        Transform::Normal | Transform::_180 | Transform::Flipped | Transform::Flipped180 => (w, h),
    }
}

/// The scale niri picks for a monitor without one: the quarter step from 1 to 4 whose density is nearest to 135 dpi (110 dpi from
/// 20 inches on), among those that leave an area of at least 800 by 480. It is 1 when the physical size is not known.
fn usual_scale(output: &Output, config: &Config) -> f64 {
    let Some((mm_w, mm_h)) = output.physical_size.filter(|(w, h)| *w > 0 && *h > 0) else {
        return 1.0;
    };
    let (w, h) = physical(output, config);
    let inches = f64::from(mm_w).hypot(f64::from(mm_h)) / 25.4;
    let ideal = w.hypot(h) / inches / if inches < 20.0 { 135.0 } else { 110.0 };
    let steps = (4..=16).map(|quarters| f64::from(quarters) / 4.0);
    steps
        .filter(|scale| (w / scale).round() * (h / scale).round() >= 800.0 * 480.0)
        .min_by(|a, b| (a - ideal).abs().total_cmp(&(b - ideal).abs()))
        .unwrap_or(1.0)
}
