//! What the two sides of a shell say to each other (ADR 0078). The program side (`Shell`) owns the runtime, the tree and
//! the facts of the program; the render side (`RenderSide`) owns the surfaces and everything that is drawn. Neither holds a
//! reference into the other: they exchange the two enums of this module, whose types are plain data that a thread can send.

use std::collections::BTreeMap;
use std::sync::Arc;

use kachel_ir::Anchor;
use kachel_render::{DrawList, Frame, RenderError};

use crate::backend::{PointerAction, SurfaceDesc, SurfaceId};
use crate::layout::LayoutPass;
use crate::render_side::SurfaceKind;
use crate::tree::{Birth, Handed};
use crate::Node;

/// The name of a bar between the sides: the id of its request in the runtime, which is never used again in a generation. The
/// popups and the panels of a bar share its name, as their nodes are in its tree.
pub(crate) type BarId = u64;

/// What the program side tells the render side, in order.
pub(crate) enum ToRender {
    /// The time of a fake clock, in ms. On a real clock the render side has its own.
    Tick(i64),
    /// The logical sizes of the outputs, by name, when they changed.
    Outputs(BTreeMap<String, (f32, f32)>),
    /// The frame that the render side asked for (`ToProgram::NextFrame`) is due.
    FrameDue,
    /// What the program changed since the last commit.
    Commit(Commit),
    /// A question of the inspector, which gets one `Answer`.
    Ask(Question),
}

/// Everything that one turn of the program changed. Commits are applied in order, and none is left out: a node without data
/// keeps what the commit before gave it.
#[derive(Default)]
pub(crate) struct Commit {
    /// The generation of the program (ADR 0034). The first commit of a new one replaces everything that is shown.
    pub(crate) generation: u64,
    /// The number of the commit, counted from 1 in each generation.
    pub(crate) number: u64,
    /// The number of the last event the program has handled (`Event::number`); 0 before the first.
    pub(crate) handled: u64,
    /// The bars opened and closed, in order.
    pub(crate) bars: Vec<BarChange>,
    /// The changed trees, by bar.
    pub(crate) trees: Vec<(BarId, Handed)>,
}

pub(crate) enum BarChange {
    /// `shell.bar`: the bar with its size, and the scale of its output.
    Open {
        bar: BarId,
        output: String,
        anchor: Anchor,
        width: f32,
        height: f32,
        scale: f32,
    },
    /// The output of the bar has a new size or scale: the bar with its new size.
    Fit {
        bar: BarId,
        width: f32,
        height: f32,
        scale: f32,
    },
    Close(BarId),
}

/// What the render side tells the program side, in order.
pub(crate) enum ToProgram {
    /// Something happened to a node that has a handler for it.
    Event(Event),
    /// The outputs the display has now, as niri describes them.
    Outputs(BTreeMap<String, niri_ipc::Output>),
    /// The surface of a bar is open.
    Opened,
    /// The backend did not open the bar (E0016 is printed).
    Refused(BarId),
    /// The nodes that no surface of the bar shows any more, after the commit `commit`: the program drops their facts.
    Left { bar: BarId, nodes: Vec<Arc<str>>, commit: u64 },
    /// Every open surface has shown a frame of this generation (once per generation).
    AllShown,
    /// The first frame was presented (once, for the memory release of ADR 0058).
    Presented,
    /// The first frame that could not be drawn, with its error: the run ends.
    Failed(RenderError),
    /// A motion runs and the backend does not pace it: the render side wants `ToRender::FrameDue` after a frame's time.
    NextFrame,
    /// The answer to `ToRender::Ask`.
    Answer(Answer),
    /// The computed pictures that a frame shows and that are not read yet, or were kept too small for it, with how large they
    /// are shown (ADR 0091).
    Pictures(Vec<(String, kachel_image::Need)>),
    /// The largest side of a texture the device draws, sent once when its GPU exists (M7-12): a computed picture over
    /// it fails.
    TextureLimit(u32),
}

impl ToProgram {
    /// Whether the message holds for the program whatever its generation: it names no bar and no node of an older one.
    pub(crate) fn outlives_generation(&self) -> bool {
        matches!(self, ToProgram::Outputs(_) | ToProgram::Failed(_) | ToProgram::Answer(_) | ToProgram::TextureLimit(_))
    }
}

/// An event for the handlers of the program. Each has a number, counted from 1; the commit that follows its handling names it.
pub(crate) struct Event {
    pub(crate) number: u64,
    pub(crate) bar: BarId,
    pub(crate) action: Action,
}

/// What happened to which node.
pub(crate) enum Action {
    /// `on_click` of the node.
    Click(NodeRef),
    /// `on_hover` of the node: the pointer entered it, or left it.
    Hover { node: NodeRef, entered: bool },
    /// `on_key` of the `nodes`, from the focus to the root, until one returns `true`. When none does and the press dismisses
    /// the surface (an `Escape`), `on_dismiss` of the node `dismiss`.
    Key { press: KeyPress, nodes: Vec<NodeRef>, dismiss: Option<NodeRef> },
    /// `on_dismiss` of the node, the root of a popup or a panel.
    Dismiss(NodeRef),
}

/// A node as an event names it: its identity and its birth, and its path in the tree that was shown (what the inspector answers).
pub(crate) struct NodeRef {
    pub(crate) ident: Arc<str>,
    pub(crate) birth: Birth,
    pub(crate) path: String,
}

/// A key press as the `on_key` handlers get it (#115): the xkb key name, the text it produces and the modifiers. `logo`
/// is the `super` modifier.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeyPress {
    pub(crate) name: String,
    pub(crate) text: String,
    pub(crate) ctrl: bool,
    pub(crate) alt: bool,
    pub(crate) shift: bool,
    pub(crate) logo: bool,
}

/// What the inspector asks the render side.
pub(crate) enum Question {
    /// The structure of the shown trees, for the revision: `Answer::Structure`.
    Structure,
    /// Whether a motion runs: `Answer::Yes`.
    Moving,
    /// The surfaces that have shown a frame: `Answer::Surfaces`. With `frames`, each with the picture of its last frame.
    Surfaces { frames: bool },
    /// The picture of the surface, or of its node at the path: `Answer::Picture`.
    Picture { surface: String, node: Option<String> },
    /// Input on a surface, as a pointer or a keyboard makes it: `Answer::Input`.
    Input { surface: String, input: Input },
    /// The draw list of each surface shown, as it was drawn last: `Answer::Lists` (`record`, ADR 0085).
    Lists,
    /// The picture of a draw list, drawn now: `Answer::Drawn` (`record`, ADR 0085).
    Draw { list: DrawList },
}

/// Input of the inspector.
pub(crate) enum Input {
    /// A click on the topmost node with a handler at the point, or on the node at the path. Never `Point::Last`.
    Click(Point),
    Pointer(PointerAction, Point),
    Key(KeyPress),
}

/// Where the pointer is.
pub(crate) enum Point {
    At(f32, f32),
    /// The centre of the node at the path.
    Node(String),
    /// Where it was.
    Last,
}

pub(crate) enum Answer {
    Yes(bool),
    Structure(u64),
    Surfaces(Result<Vec<Shown>, RenderError>),
    Picture(Result<Frame, AskError>),
    Input(Result<InputDone, AskError>),
    Lists(Vec<Listed>),
    Drawn(Result<Frame, RenderError>),
}

/// A surface and its draw list as it was drawn last (ADR 0085): what `record` samples.
pub(crate) struct Listed {
    pub(crate) name: String,
    pub(crate) list: DrawList,
}

/// Why a question has no answer.
pub(crate) enum AskError {
    /// A parameter does not fit what is shown.
    Invalid(String),
    Render(RenderError),
}

/// An open surface as it was shown last.
pub(crate) struct Shown {
    pub(crate) bar: BarId,
    pub(crate) id: SurfaceId,
    pub(crate) name: String,
    pub(crate) desc: SurfaceDesc,
    pub(crate) kind: SurfaceKind,
    pub(crate) frames: u64,
    pub(crate) pass: LayoutPass,
    pub(crate) reduced: bool,
    pub(crate) root: Node,
    /// The picture of the frame, when it was asked for.
    pub(crate) frame: Option<Frame>,
}

/// What an input did, and the events it caused, which the program handles before it replies.
#[derive(Default)]
pub(crate) struct InputDone {
    pub(crate) hovered: Vec<String>,
    pub(crate) pressed: Option<String>,
    pub(crate) clicked: Option<String>,
    pub(crate) focused: Option<String>,
    /// The names of the popups and panels that a press outside dismissed.
    pub(crate) dismissed: Vec<String>,
    /// The name of the surface that an `Escape` dismisses if no handler takes the key.
    pub(crate) escape: Option<String>,
    pub(crate) events: Vec<Event>,
}

/// The build fails when a type that crosses the boundary cannot be sent to another thread.
const _: () = {
    const fn crosses<T: Send + 'static>() {}
    crosses::<ToRender>();
    crosses::<ToProgram>();
};
