//! The surfaces of a shell (SPEC 10.4, 10.6, ADR 0030). `shell.bar` asks for a surface and `shell.each_output` watches the
//! outputs of niri. The runtime only queues what the program asks for: the UI (`kachel-ui`) takes the events, builds the
//! trees of the surfaces and presents them. A surface that is open keeps the loop running.

use kachel_diag::Span;

use crate::event::Sched;
use crate::Owned;

/// The edge a surface is anchored to: the prelude enum `Anchor` (SPEC 10.6). Left and Right come with vertical bars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    Top,
    Bottom,
}

impl Anchor {
    /// The anchor of a variant of the prelude enum `Anchor`, by its tag (Top is 0, in declaration order).
    pub(crate) fn from_tag(tag: usize) -> Anchor {
        if tag == 0 {
            Anchor::Top
        } else {
            Anchor::Bottom
        }
    }
}

/// A surface that `shell.bar` asked for: its id, its output with the logical size and scale of that output, its anchor and
/// height, and its root element (built by the UI in a scope of its own).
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

/// A change of the surfaces that the UI makes, in order: a surface to open, or one to close (SPEC 10.4).
#[derive(Debug, Clone, PartialEq)]
pub enum SurfaceEvent {
    Open(SurfaceRequest),
    Close(u64),
}

/// A call of `shell.each_output`: its callback, the span of the call (for panics), and the outputs it has been called for.
pub(crate) struct Watcher {
    pub callback: Owned,
    pub span: Span,
    pub known: Vec<String>,
}

/// The surface state of the runtime. `enabled` is set by a UI that takes the surfaces; without one a bar is not opened.
#[derive(Default)]
pub(crate) struct Surfaces {
    pub enabled: bool,
    next: u64,
    /// The events not taken by the UI yet.
    pub events: Vec<SurfaceEvent>,
    /// The surfaces that are open: their id, and the output whose `each_output` call opened them, if one did.
    pub open: Vec<(u64, Option<String>)>,
    pub watchers: Vec<Watcher>,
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
    /// `shell.bar`: asks for a surface on `output`, `height` logical pixels tall and anchored to `anchor`. A height below
    /// 1px gives W0009 and no surface, and so does an output that niri does not list (W0007). Without a UI to take surfaces
    /// it gives E0016 (W0008 before ADR 0032). Returns whether it was queued.
    pub(crate) fn open_surface(&mut self, output: &str, anchor: Anchor, height: f64, root: Owned) -> bool {
        if height < 1.0 {
            crate::logged_eprintln!(
                "warning[W0009]: shell.bar: height {height}px is less than 1px; the bar is not opened"
            );
            return false;
        }
        self.niri_start();
        let Some((width, _height, scale)) = self.niri.output_geometry(output) else {
            let known = self.niri.output_names().join(", ");
            crate::logged_eprintln!(
                "warning[W0007]: shell.bar: there is no output `{output}` (outputs: {known}); the bar is not opened"
            );
            return false;
        };
        if !self.surfaces.enabled {
            crate::logged_eprintln!(
                "error[E0016]: shell.bar: this run has no surface backend (use --headless); the bar is not opened"
            );
            return false;
        }
        self.surfaces.next += 1;
        let id = self.surfaces.next;
        let group = self.surfaces.group.clone();
        self.surfaces.open.push((id, group));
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

    /// Closes the surfaces that were opened for `output` by `each_output` (the output disappeared).
    pub(crate) fn close_group(&mut self, output: &str) {
        let (closed, open): (Vec<_>, Vec<_>) = std::mem::take(&mut self.surfaces.open)
            .into_iter()
            .partition(|(_, group)| group.as_deref() == Some(output));
        self.surfaces.open = open;
        for (id, _) in closed {
            self.surfaces.events.push(SurfaceEvent::Close(id));
        }
    }
}
