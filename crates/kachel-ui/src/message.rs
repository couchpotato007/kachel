//! What the two sides of a shell say to each other (ADR 0078). The program side (`Shell`) owns the runtime, the tree and
//! the facts of the program; the render side (`RenderSide`) owns the surfaces and everything that is drawn. Neither holds a
//! reference into the other: they exchange the two enums of this module, whose types are plain data that a thread can send.

use std::collections::BTreeMap;
use std::sync::Arc;

use kachel_ir::Anchor;
use kachel_render::{DrawList, Frame, RenderError};

use crate::backend::{Button, PointerAction, SurfaceDesc, SurfaceId};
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
    /// The program was replaced by the rescue of a lock program (ADR 0117, #309): the `TextField`s of the shown trees are not the
    /// next program's, so they take no state and the autofocus of the next program's field counts as new.
    Rescued,
    /// The logical sizes of the outputs, by name, when they changed.
    Outputs(BTreeMap<String, (f32, f32)>),
    /// The frame that the render side asked for (`ToProgram::NextFrame`) is due.
    FrameDue,
    /// What the program changed since the last commit.
    Commit(Commit),
    /// A question of the inspector, which gets one `Answer`.
    Ask(Question),
    /// A request for an activation token (ADR 0103, point 5 and its Details): the backend answers it, now or later,
    /// with `ToProgram::Token`.
    Token { number: u64 },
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
    /// The numbers of the handled `Action::Key` events with `waits` that no `on_key` took (#251, #253): the render side
    /// does their default action, a move of the focus or a scroll, for them.
    pub(crate) untaken: Vec<u64>,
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
    /// `shell.move_bar`: the bar is anchored to `anchor` in place (ADR 0120).
    Move {
        bar: BarId,
        anchor: Anchor,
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
    /// The activation token that the request `number` waits for (ADR 0103, point 5 and its Details): None when there is
    /// none.
    Token { number: u64, token: Option<String> },
    /// The computed pictures that a frame shows and that are not read yet, or were kept too small for it, with how large they
    /// are shown (ADR 0091).
    Pictures(Vec<(String, kachel_image::Need)>),
    /// The largest side of a texture the device draws, sent once when its GPU exists (M7-12): a computed picture over
    /// it fails.
    TextureLimit(u32),
    /// The chord that gives a lock program up (Ctrl+Alt+Escape on a lock surface, ADR 0117, #309): the program does not get
    /// the key. The shell replaces the program with the built-in fallback, if it has one.
    Rescue,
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
    /// `on_right_click` or `on_middle_click` of the node, by the button that was released over the pressed node (ADR 0109).
    OtherButton { node: NodeRef, button: Button },
    /// `on_wheel` of the node (ADR 0109): the way of the wheel in logical pixels, positive towards the end.
    Wheel { node: NodeRef, way: (f32, f32) },
    /// `on_hover` of the node: the pointer entered it, or left it.
    Hover { node: NodeRef, entered: bool },
    /// `on_drag` of the node (ADR 0096): the way since the press, and where in the node the press was.
    Drag { node: NodeRef, phase: DragPhase, way: (f32, f32), at: (f32, f32) },
    /// `on_key` of the `nodes`, from the focus to the root, until one returns `true`. When none does, `click` (the
    /// focused node of an Enter or a Space, #251) runs its `on_click`. With `waits`, the key has a default action when
    /// no handler takes it (a Tab moves the focus, an arrow scrolls, #251, #253): the number is listed in
    /// `Commit.untaken` as the program answers. When none does and the press dismisses the surface (an `Escape`),
    /// `on_dismiss` of the node `dismiss`.
    Key { press: KeyPress, nodes: Vec<NodeRef>, dismiss: Option<NodeRef>, click: Option<NodeRef>, waits: bool },
    /// `on_dismiss` of the node, the root of a popup or a panel.
    Dismiss(NodeRef),
    /// `on_close` of the node, the root of a window that is asked to close (ADR 0099).
    Close(NodeRef),
    /// `on_change` of a `TextField`, with the whole new text (ADR 0101, point 5). It is answered like a key: the commit
    /// that follows names it as handled, and the field then shows the program's text.
    Edit { node: NodeRef, text: String },
    /// `on_submit` of a `TextField`, with its text, when Return is pressed in it (ADR 0101, point 6).
    Submit { node: NodeRef, text: String },
}

/// What a drag does (ADR 0096), as the prelude enum `Drag` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DragPhase {
    Start,
    Move,
    End,
    Cancel,
}

impl DragPhase {
    /// The variant of the prelude enum `Drag`.
    pub(crate) fn variant(self) -> &'static str {
        match self {
            DragPhase::Start => "DragStart",
            DragPhase::Move => "DragMove",
            DragPhase::End => "DragEnd",
            DragPhase::Cancel => "DragCancel",
        }
    }
}

/// Drops each move of a drag that another move of the same drag follows: a program that was busy gets the newest one (ADR 0096).
/// The way counts from the press, so nothing is lost. Everything else stays, in its order.
pub(crate) fn join_moves(messages: &mut Vec<ToProgram>) {
    join_drag_moves(messages);
    join_wheels(messages);
}

/// Adds up the wheels of one element that wait while its handler is busy (ADR 0109): the newest of them gets the sum of
/// the ways, and the others go. Any other event in between keeps the wheels apart, so nothing is added across it.
fn join_wheels(messages: &mut Vec<ToProgram>) {
    // The elements whose wheels are being added up, each with the index of its newest wheel, which gets the sum.
    let mut waiting: Vec<(BarId, Birth, usize)> = Vec::new();
    let mut gone = vec![false; messages.len()];
    for at in (0..messages.len()).rev() {
        let ToProgram::Event(Event { bar, action: Action::Wheel { node, way }, .. }) = &messages[at] else {
            waiting.clear();
            continue;
        };
        let (bar, birth, older) = (*bar, node.birth, *way);
        let Some(&(_, _, newest)) = waiting.iter().find(|known| (known.0, known.1) == (bar, birth)) else {
            waiting.push((bar, birth, at));
            continue;
        };
        if let ToProgram::Event(Event { action: Action::Wheel { way, .. }, .. }) = &mut messages[newest] {
            *way = (way.0 + older.0, way.1 + older.1);
        }
        gone[at] = true;
    }
    let mut at = 0;
    messages.retain(|_| {
        at += 1;
        !gone[at - 1]
    });
}

/// Drops each move of a drag that another move of the same drag follows (ADR 0096).
fn join_drag_moves(messages: &mut Vec<ToProgram>) {
    let mut newest: Vec<(BarId, Birth)> = Vec::new();
    let mut at = messages.len();
    while at > 0 {
        at -= 1;
        let ToProgram::Event(Event { bar, action: Action::Drag { node, phase, .. }, .. }) = &messages[at] else {
            continue;
        };
        let drag = (*bar, node.birth);
        if *phase != DragPhase::Move {
            newest.retain(|known| *known != drag);
        } else if newest.contains(&drag) {
            messages.remove(at);
        } else {
            newest.push(drag);
        }
    }
}

/// A node as an event names it: its identity and its birth, and its path in the tree that was shown (what the inspector answers).
pub(crate) struct NodeRef {
    pub(crate) ident: Arc<str>,
    pub(crate) birth: Birth,
    pub(crate) path: String,
}

/// A key press as the `on_key` handlers get it (#115): the xkb key name, the text it produces and the modifiers. `logo`
/// is the `super` modifier. `repeat` is a key the keyboard repeats while it is held (#251): it neither clicks nor dismisses.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeyPress {
    pub(crate) name: String,
    pub(crate) text: String,
    pub(crate) ctrl: bool,
    pub(crate) alt: bool,
    pub(crate) shift: bool,
    pub(crate) logo: bool,
    pub(crate) repeat: bool,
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
    /// The path of the focused node of the surface, once the program has answered the Tabs: `Answer::Focused` (#251).
    Focused { surface: String },
    /// The `Scroll` that the last key of the surface moved once the program has answered it, and its new offset:
    /// `Answer::Scrolled` (#253).
    Scrolled { surface: String },
    /// The focused `TextField` of the surface, once the program has answered: `Answer::Field` (`type`, ADR 0101, point 10).
    Field { surface: String },
    /// The clipboard of the run: read, or set to `set` first; `Answer::Clipboard` (ADR 0101, #255, point 13).
    Clipboard { set: Option<String> },
    /// The draw list of each surface shown, as it was drawn last: `Answer::Lists` (`record`, ADR 0085).
    Lists,
    /// The picture of a draw list, drawn now: `Answer::Drawn` (`record`, ADR 0085).
    Draw { list: DrawList },
}

/// Input of the inspector.
pub(crate) enum Input {
    /// A click of `button` on the topmost node with its handler at the point, or on the node at the path. Never `Point::Last`.
    Click(Point, Button),
    /// A pointer action of `button` (ADR 0109; a move or a leave is the left one's) at the point.
    Pointer(PointerAction, Button, Point),
    /// A scroll of the wheel at the point, by the way (dx, dy) in logical pixels (ADR 0100, point 6).
    Scroll(Point, (f32, f32)),
    Key(KeyPress),
    /// The compositor asks the window to close (ADR 0099).
    Close,
    /// The compositor gives the window this size, in logical pixels.
    Resize((f32, f32)),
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
    Input(Result<Box<InputDone>, AskError>),
    Lists(Vec<Listed>),
    Drawn(Result<Frame, RenderError>),
    Focused(Option<String>),
    Scrolled(Option<(String, f32)>),
    /// The focused `TextField`, or None when the focus is on no field; an error text when the surface is not open.
    Field(Result<Option<FocusedField>, String>),
    /// The clipboard of the run as it is now (ADR 0101, #255, point 13); None where the backend has none, as on a
    /// display.
    Clipboard(Option<Option<String>>),
}

/// The focused `TextField` of a surface: its identity, its text and its cursor in clusters (`type`, ADR 0101, point 10).
pub(crate) struct FocusedField {
    pub(crate) ident: Arc<str>,
    pub(crate) text: String,
    pub(crate) cursor: usize,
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
    /// The button of the click or of the release that `clicked` names (ADR 0109): the left one unless it says otherwise.
    pub(crate) button: Button,
    /// The path of the `Scroll` that moved and its new offset, if a scroll moved one (ADR 0100, point 9).
    pub(crate) scrolled: Option<(String, f32)>,
    /// The path of the node whose drag went on, and how it did last (ADR 0096).
    pub(crate) dragged: Option<(String, DragPhase)>,
    pub(crate) focused: Option<String>,
    /// The names of the popups and panels that a press outside dismissed.
    pub(crate) dismissed: Vec<String>,
    /// The name of the surface that an `Escape` dismisses if no handler takes the key.
    pub(crate) escape: Option<String>,
    /// The path of the `TextField` that took the key itself (ADR 0101, point 6): no `on_key` ran for it.
    pub(crate) taken: Option<String>,
    /// Whether a key was sent and waits for the program's answer (#251, #253): the focus, and the scroll, are then
    /// asked after the events.
    pub(crate) waits: bool,
    /// Whether the window was asked to close, or has its new size: `Input::Close`, `Input::Resize`.
    pub(crate) done: bool,
    pub(crate) events: Vec<Event>,
}

/// The build fails when a type that crosses the boundary cannot be sent to another thread.
const _: () = {
    const fn crosses<T: Send + 'static>() {}
    crosses::<ToRender>();
    crosses::<ToProgram>();
};

#[cfg(test)]
mod tests {
    use super::*;

    /// A drag event of the node `ident` on the bar `bar`, numbered `number`: its move or its phase. The way is
    /// `number` in x, so each event is told apart.
    fn drag(number: u64, bar: BarId, ident: &str, phase: DragPhase) -> ToProgram {
        let node = NodeRef { ident: Arc::from(ident), birth: Birth::default(), path: "0/0".to_string() };
        let way = (number as f32, 0.0);
        ToProgram::Event(Event { number, bar, action: Action::Drag { node, phase, way, at: (0.0, 0.0) } })
    }

    /// A click event, numbered `number`, of the node `ident` on the bar `bar`.
    fn click(number: u64, bar: BarId, ident: &str) -> ToProgram {
        let node = NodeRef { ident: Arc::from(ident), birth: Birth::default(), path: "0/0".to_string() };
        ToProgram::Event(Event { number, bar, action: Action::Click(node) })
    }

    /// The numbers of the events that are left, in their order.
    fn numbers(messages: &[ToProgram]) -> Vec<u64> {
        messages
            .iter()
            .map(|message| match message {
                ToProgram::Event(event) => event.number,
                _ => panic!("only events are joined"),
            })
            .collect()
    }

    /// The phases of the drag events that are left, in their order, with the number of each.
    fn phases(messages: &[ToProgram]) -> Vec<(u64, DragPhase)> {
        messages
            .iter()
            .filter_map(|message| match message {
                ToProgram::Event(Event { number, action: Action::Drag { phase, .. }, .. }) => Some((*number, *phase)),
                _ => None,
            })
            .collect()
    }

    /// Three moves of one drag: only the newest is kept, so a busy program gets the last way and no more.
    #[test]
    fn join_moves_keeps_only_the_last_of_several_moves() {
        let mut messages = vec![
            drag(1, 7, "knob", DragPhase::Move),
            drag(2, 7, "knob", DragPhase::Move),
            drag(3, 7, "knob", DragPhase::Move),
        ];
        join_moves(&mut messages);
        assert_eq!(numbers(&messages), vec![3], "the newest move is the one left");
    }

    /// A start, two moves and an end: the phases stay, and of the moves only the last one.
    #[test]
    fn join_moves_keeps_start_and_end_around_the_last_move() {
        let mut messages = vec![
            drag(1, 7, "knob", DragPhase::Start),
            drag(2, 7, "knob", DragPhase::Move),
            drag(3, 7, "knob", DragPhase::Move),
            drag(4, 7, "knob", DragPhase::End),
        ];
        join_moves(&mut messages);
        assert_eq!(
            phases(&messages),
            vec![(1, DragPhase::Start), (3, DragPhase::Move), (4, DragPhase::End)],
            "start, the last move and end, in this order"
        );
    }

    /// Moves of drags on two bars stay apart: a move of one bar does not join a move of the other. The birth of a node
    /// cannot be made here, so the drags differ by their bar.
    #[test]
    fn join_moves_keeps_the_moves_of_two_drags_apart() {
        let mut messages = vec![
            drag(1, 7, "knob", DragPhase::Move),
            drag(2, 8, "knob", DragPhase::Move),
            drag(3, 7, "knob", DragPhase::Move),
            drag(4, 8, "knob", DragPhase::Move),
        ];
        join_moves(&mut messages);
        assert_eq!(numbers(&messages), vec![3, 4], "the last move of each drag is left");
    }

    /// A click between two moves stays, and the earlier move goes: the click is not a move of the drag.
    #[test]
    fn join_moves_keeps_a_click_between_two_moves_and_drops_the_earlier_move() {
        let mut messages =
            vec![drag(1, 7, "knob", DragPhase::Move), click(2, 7, "knob"), drag(3, 7, "knob", DragPhase::Move)];
        join_moves(&mut messages);
        assert_eq!(numbers(&messages), vec![2, 3], "the click stays, the move before it goes");
    }

    /// Two drags of one node, one after another, lose nothing: the end of the first and the start of the second keep
    /// the moves of each apart, so the last move of each is left.
    #[test]
    fn join_moves_loses_nothing_of_two_drags_one_after_another() {
        let mut messages = vec![
            drag(1, 7, "knob", DragPhase::Start),
            drag(2, 7, "knob", DragPhase::Move),
            drag(3, 7, "knob", DragPhase::End),
            drag(4, 7, "knob", DragPhase::Start),
            drag(5, 7, "knob", DragPhase::Move),
            drag(6, 7, "knob", DragPhase::End),
        ];
        join_moves(&mut messages);
        assert_eq!(
            phases(&messages),
            vec![
                (1, DragPhase::Start),
                (2, DragPhase::Move),
                (3, DragPhase::End),
                (4, DragPhase::Start),
                (5, DragPhase::Move),
                (6, DragPhase::End),
            ],
            "every phase of both drags stays"
        );
    }

    /// A wheel event of the node `ident` on the bar `bar`, numbered `number`, by `dy` px (ADR 0109).
    fn wheel(number: u64, bar: BarId, ident: &str, dy: f32) -> ToProgram {
        let node = NodeRef { ident: Arc::from(ident), birth: Birth::default(), path: "0/0".to_string() };
        ToProgram::Event(Event { number, bar, action: Action::Wheel { node, way: (0.0, dy) } })
    }

    /// The wheel events that are left, in their order, with the number and the way of each.
    fn wheels(messages: &[ToProgram]) -> Vec<(u64, (f32, f32))> {
        messages
            .iter()
            .filter_map(|message| match message {
                ToProgram::Event(Event { number, action: Action::Wheel { way, .. }, .. }) => Some((*number, *way)),
                _ => None,
            })
            .collect()
    }

    /// Three wheels of one element while its handler is busy: they are added up into the newest one, so the handler
    /// gets the whole way at once (ADR 0109).
    #[test]
    fn join_moves_adds_up_the_waiting_wheels_of_one_element() {
        let mut messages = vec![wheel(1, 7, "wf", 10.0), wheel(2, 7, "wf", 20.0), wheel(3, 7, "wf", 30.0)];
        join_moves(&mut messages);
        assert_eq!(numbers(&messages), vec![3], "only the newest wheel is left");
        assert_eq!(wheels(&messages), vec![(3, (0.0, 60.0))], "its way is the sum of the three");
    }

    /// A click of the same element between two wheels stays where it is, so the wheels are not added up across it.
    #[test]
    fn join_moves_keeps_a_click_between_two_wheels_apart() {
        let mut messages = vec![wheel(1, 7, "wf", 10.0), click(2, 7, "wf"), wheel(3, 7, "wf", 30.0)];
        join_moves(&mut messages);
        assert_eq!(numbers(&messages), vec![1, 2, 3], "nothing is dropped across the click");
        assert_eq!(wheels(&messages), vec![(1, (0.0, 10.0)), (3, (0.0, 30.0))]);
    }

    /// Wheels that wait after a click are added up too, and nothing of their way is lost at the click before them.
    #[test]
    fn join_moves_adds_up_the_wheels_after_a_click() {
        let mut messages =
            vec![wheel(1, 7, "wf", 5.0), click(2, 7, "wf"), wheel(3, 7, "wf", 10.0), wheel(4, 7, "wf", 20.0)];
        join_moves(&mut messages);
        assert_eq!(numbers(&messages), vec![1, 2, 4]);
        assert_eq!(wheels(&messages), vec![(1, (0.0, 5.0)), (4, (0.0, 30.0))]);
    }

    /// The wheels of two elements are added up apart: the wheel of `a` joins the next wheel of `a` only. The birth of a
    /// node cannot be made here, so the elements differ by their bar, as the drags of `join_moves` do.
    #[test]
    fn join_moves_keeps_the_wheels_of_two_elements_apart() {
        let mut messages = vec![wheel(1, 7, "a", 10.0), wheel(2, 8, "b", 20.0), wheel(3, 7, "a", 30.0)];
        join_moves(&mut messages);
        assert_eq!(numbers(&messages), vec![2, 3], "the first wheel of `a` is dropped into the second");
        assert_eq!(wheels(&messages), vec![(2, (0.0, 20.0)), (3, (0.0, 40.0))]);
    }
}
