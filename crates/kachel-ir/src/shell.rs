//! The surfaces of a shell (SPEC 10.4, 10.6, ADR 0030). `shell.bar` asks for a surface and `shell.each_output` watches the
//! outputs of niri. The runtime only queues what the program asks for: the UI (`kachel-ui`) takes the events, builds the
//! trees of the surfaces and presents them. A surface that is open keeps the loop running.

use kachel_diag::Span;

use crate::event::Sched;
use crate::signal::NodeId;
use crate::Owned;

/// The edge a surface is anchored to: the prelude enum `Anchor` (SPEC 10.6), all edges for a background (ADR 0091), or nowhere.
/// Left and Right come with vertical bars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    Top,
    Bottom,
    /// A background: it covers its output, behind the windows and the bars.
    All,
    /// The element of `shell.window` (ADR 0099): it has no surface of its own and is on no output, but its windows have one.
    Nowhere,
    /// The lock screen of `kachel lock` (ADR 0117): it covers its output, has the keyboard and is drawn above all others.
    Lock,
}

impl Anchor {
    /// The anchor of a tag of `bar_raw`: a variant of the prelude enum `Anchor` in declaration order, 2 for a
    /// background, or 3 for the element of `shell.window`.
    pub(crate) fn from_tag(tag: usize) -> Anchor {
        match tag {
            0 => Anchor::Top,
            1 => Anchor::Bottom,
            2 => Anchor::All,
            4 => Anchor::Lock,
            _ => Anchor::Nowhere,
        }
    }

    /// The function of `kachel/shell` that opens a surface with this anchor, and what it opens.
    pub(crate) fn names(self) -> (&'static str, &'static str) {
        match self {
            Anchor::Top | Anchor::Bottom => ("shell.bar", "bar"),
            Anchor::All => ("shell.background", "background"),
            Anchor::Nowhere => ("shell.window", "window"),
            Anchor::Lock => ("lock.screen", "lock screen"),
        }
    }
}

/// A surface that `shell.bar` or `shell.background` asked for: its id, its output with the logical size and scale of
/// that output, its anchor and height, and its root element (built by the UI in a scope of its own).
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceRequest {
    pub id: u64,
    pub output: String,
    pub anchor: Anchor,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
    pub root: Owned,
}

/// A change of the surfaces that the UI makes, in order: a surface to open, one whose output has a new size or scale,
/// or one to close (SPEC 10.4).
#[derive(Debug, Clone, PartialEq)]
pub enum SurfaceEvent {
    Open(SurfaceRequest),
    Fit {
        id: u64,
        width: f64,
        height: f64,
        scale: f64,
    },
    /// A bar that `shell.move_bar` anchored to another edge: it keeps its surface (ADR 0120).
    Move {
        id: u64,
        anchor: Anchor,
    },
    Close(u64),
}

/// A call of `shell.each_output`: its callback, the span of the call (for panics), and the outputs it has been called for.
pub(crate) struct Watcher {
    pub callback: Owned,
    pub span: Span,
    pub known: Vec<String>,
}

/// A call of `shell.on_change` (ADR 0098): the binding of what it reads, its callback, and the span of the call (for panics).
pub(crate) struct Change {
    pub id: NodeId,
    pub callback: Owned,
    pub span: Span,
}

/// A call of `shell.activation_token` (ADR 0103, point 5) that waits for its answer: its number, its callback, and the
/// span of the call (for panics).
pub(crate) struct TokenAsk {
    pub number: u64,
    pub callback: Owned,
    pub span: Span,
}

/// The activation tokens of the runtime (ADR 0103, point 5 and its Details): whether an input handler runs, whether a
/// UI takes the requests, the numbers of the requests that the UI is not told about yet, and the requests that wait for
/// their answer.
#[derive(Default)]
pub(crate) struct Tokens {
    pub input: bool,
    pub taken: bool,
    pub next: u64,
    pub unsent: Vec<u64>,
    pub open: Vec<TokenAsk>,
}

/// An open surface: its output, the `each_output` call that opened it by its output (`group`), if one did, and its size
/// and the scale of its output.
pub(crate) struct OpenSurface {
    pub id: u64,
    pub group: Option<String>,
    output: String,
    anchor: Anchor,
    size: (f64, f64, f64),
}

/// The surface state of the runtime. `enabled` is set by a UI that takes the surfaces; without one a bar is not opened.
#[derive(Default)]
pub(crate) struct Surfaces {
    pub enabled: bool,
    next: u64,
    /// The events not taken by the UI yet.
    pub events: Vec<SurfaceEvent>,
    /// The surfaces that are open.
    pub open: Vec<OpenSurface>,
    pub watchers: Vec<Watcher>,
    pub changes: Vec<Change>,
    /// The output whose callback is running: the surfaces it opens belong to that output.
    pub group: Option<String>,
    /// The outputs come from the backend, not from niri (ADR 0032).
    pub external_outputs: bool,
}

impl Surfaces {
    /// Whether a surface is open, which keeps the loop running (ADR 0030).
    pub(crate) fn has_open(&self) -> bool {
        !self.open.is_empty()
    }
}

impl Sched {
    /// `shell.bar` and `shell.background`: asks for a surface on `output`, anchored to `anchor`, and `height` logical
    /// pixels tall if it is a bar. A second background of an output gives W0020 and no surface. A height below 1px
    /// gives W0009 and no surface, and so does an output that niri does not list (W0007). Without a UI to take surfaces
    /// it gives E0016 (W0008 before ADR 0032). The element of `shell.window` (`Nowhere`) needs no output. Returns whether it was queued.
    pub(crate) fn open_surface(&mut self, output: &str, anchor: Anchor, height: f64, root: Owned) -> bool {
        let (function, kind) = anchor.names();
        if matches!(anchor, Anchor::Top | Anchor::Bottom) && height < 1.0 {
            crate::logged_eprintln!(
                "warning[W0009]: shell.bar: height {height}px is less than 1px; the bar is not opened"
            );
            return false;
        }
        self.niri_start();
        // An element without a surface counts as one logical pixel: only its windows are shown (ADR 0099).
        let geometry =
            if anchor == Anchor::Nowhere { Some((1.0, 1.0, 1.0)) } else { self.niri.output_geometry(output) };
        let Some((width, output_height, scale)) = geometry else {
            let known = self.niri.output_names().join(", ");
            crate::logged_eprintln!(
                "warning[W0007]: {function}: there is no output `{output}` (outputs: {known}); the {kind} is not opened"
            );
            return false;
        };
        if !self.surfaces.enabled {
            crate::logged_eprintln!(
                "error[E0016]: {function}: this run has no surface backend (use --headless); the {kind} is not opened"
            );
            return false;
        }
        let height =
            if matches!(anchor, Anchor::All | Anchor::Nowhere | Anchor::Lock) { output_height } else { height };
        if anchor == Anchor::All && self.surfaces.open.iter().any(|o| o.anchor == anchor && o.output == output) {
            crate::logged_eprintln!(
                "warning[W0020]: shell.background: the output `{output}` has a background already; the second one is not opened"
            );
            return false;
        }
        self.surfaces.next += 1;
        let id = self.surfaces.next;
        let group = self.surfaces.group.clone();
        let size = (width, height, scale);
        self.surfaces.open.push(OpenSurface { id, group, output: output.to_string(), anchor, size });
        self.surfaces.events.push(SurfaceEvent::Open(SurfaceRequest {
            id,
            output: output.to_string(),
            anchor,
            width,
            height,
            scale,
            root,
        }));
        true
    }

    /// Tells the UI the new sizes of the surfaces whose output changed its size or scale.
    pub(crate) fn fit_surfaces(&mut self) {
        for surface in &mut self.surfaces.open {
            // The surface of an output that is gone is closed by its `each_output`.
            let Some((width, output_height, scale)) = self.niri.output_geometry(&surface.output) else {
                continue;
            };
            let height =
                if matches!(surface.anchor, Anchor::All | Anchor::Lock) { output_height } else { surface.size.1 };
            if surface.size != (width, height, scale) {
                surface.size = (width, height, scale);
                self.surfaces.events.push(SurfaceEvent::Fit { id: surface.id, width, height, scale });
            }
        }
    }

    /// `shell.move_bar` (ADR 0120): the bars of `output` anchored to `from` are anchored to `to` from now on, in place. An output
    /// that niri does not list gives W0007 and nothing moves. The same edge, or no bar at `from`, moves nothing and says nothing.
    pub(crate) fn move_bar(&mut self, output: &str, from: Anchor, to: Anchor) {
        if self.niri.output_geometry(output).is_none() {
            let known = self.niri.output_names().join(", ");
            crate::logged_eprintln!(
                "warning[W0007]: shell.move_bar: there is no output `{output}` (outputs: {known}); no bar is moved"
            );
            return;
        }
        if from == to {
            return;
        }
        for surface in self.surfaces.open.iter_mut().filter(|s| s.output == output && s.anchor == from) {
            surface.anchor = to;
            self.surfaces.events.push(SurfaceEvent::Move { id: surface.id, anchor: to });
        }
    }

    /// Closes the surfaces that were opened for `output` by `each_output` (the output disappeared).
    pub(crate) fn close_group(&mut self, output: &str) {
        let (closed, open): (Vec<_>, Vec<_>) = std::mem::take(&mut self.surfaces.open)
            .into_iter()
            .partition(|surface| surface.group.as_deref() == Some(output));
        self.surfaces.open = open;
        for surface in closed {
            self.surfaces.events.push(SurfaceEvent::Close(surface.id));
        }
    }
}
