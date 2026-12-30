//! Pointer, press, focus and keys on the open surfaces (SPEC 11.4, ADR 0033, ADR 0071), and what a press outside, an `Escape`
//! or a lost focus dismisses (ADR 0072, ADR 0073). The display and the inspector use the same functions. All of it is decided
//! from the trees that are shown; a node that has a handler for what happened is named to the program in an `Event`.

use std::ops::Range;
use std::sync::Arc;

use super::{is_rescue_chord, DefaultKey, FieldPress, Open, PendingKey, RenderSide, SurfaceKind};
use crate::backend::{Button, Paste, PointerAction, SurfaceBackend, SurfaceId};
use crate::field::{self, field_key, one_line, FieldEdit, FieldKey};
use crate::message::{Action, BarId, DragPhase, Event, Input, InputDone, KeyPress, NodeRef, Point, ToProgram};
use crate::render_tree::{
    button_at, chain, contains, cut_off_on_way, field_at, focus_at, focus_from, has, hit, next_stop,
    next_stop_from_left, node_at, path_of_ident, pointed_at, pressed_at, restyles, root_element, scroll_key,
    takes_button, thumb_at, Pointer, ScrollKey, WheelTaker,
};
use crate::tree::Birth;
use crate::{bar_offset, node_id, Kind, Node};

const NO_FRAME: &str = "the surface has no frame yet";

/// How far the pointer moves from the press before it is a drag, in logical pixels (ADR 0096).
const DRAG_WAY: f32 = 4.0;

/// A press on a node with an `on_drag` (ADR 0096). It is a drag once the pointer has moved `DRAG_WAY` from it.
pub(super) struct Drag {
    ident: Arc<str>,
    birth: Birth,
    /// Where the press was, on the surface: the way counts from there, also when the node moves.
    from: (f32, f32),
    /// Where the press was in the node.
    at: (f32, f32),
    /// The way the program knows.
    way: (f32, f32),
    started: bool,
}

impl Drag {
    /// The press at (x, y): on the topmost node there, or its nearest ancestor, that has an `on_drag`.
    fn press(root: &Node, (x, y): (f32, f32)) -> Option<Drag> {
        // A field takes the press, so no node above it gets a drag (ADR 0101, #254).
        let node = pointed_at(root, x, y)
            .iter()
            .rev()
            .filter_map(|path| node_at(root, path))
            .take_while(|node| !matches!(node.data.kind, Kind::TextField { .. }))
            .find(|node| !node.exiting && node.data.handlers.drag)?;
        Some(Drag {
            ident: Arc::clone(&node.ident),
            birth: node.birth,
            from: (x, y),
            at: (x - node.painted.x, y - node.painted.y),
            way: (0.0, 0.0),
            started: false,
        })
    }

    /// The node, if it is still there: one that is gone gets no call, and neither does another node in its place.
    fn node(&self, root: &Node) -> Option<NodeRef> {
        let path = path_of_ident(root, "0", &self.ident)?;
        node_at(root, &path).filter(|node| node.birth == self.birth).map(|node| named(node, &path))
    }

    /// The pointer is at (x, y): the phases this makes. A press that is no drag yet starts one far enough from it.
    fn follow(&mut self, (x, y): (f32, f32), released: bool) -> Vec<DragPhase> {
        let way = (x - self.from.0, y - self.from.1);
        let moved = way != self.way;
        let mut phases = Vec::new();
        if !self.started {
            if way.0.hypot(way.1) < DRAG_WAY {
                return phases;
            }
            self.started = true;
            phases.push(DragPhase::Start);
        } else if moved && !released {
            phases.push(DragPhase::Move);
        }
        self.way = way;
        if released {
            phases.push(DragPhase::End);
        }
        phases
    }

    fn action(&self, node: NodeRef, phase: DragPhase) -> Action {
        Action::Drag { node, phase, way: self.way, at: self.at }
    }
}

/// The scale that a box `laid` long is painted with, `painted` long. 1 when one of them is empty: a way divided by a scale
/// of 0 is no number, and an offset that is no number never scrolls again (#257).
pub(super) fn painted_scale(laid: f32, painted: f32) -> f32 {
    if laid > 0.0 && painted > 0.0 {
        painted / laid
    } else {
        1.0
    }
}

/// A press on the thumb of a `Scroll` (ADR 0100, point 5, #253): the bar is dragged, and no node gets the press. The
/// offset follows the way of the pointer along the bar, from the offset the `Scroll` had at the press.
pub(super) struct BarDrag {
    ident: Arc<str>,
    birth: Birth,
    /// Where the press was, on the surface.
    from: (f32, f32),
    /// The offset of the `Scroll` at the press.
    offset: f32,
}

impl BarDrag {
    /// The press at `at` on the `Scroll` at `path`, which has a thumb there.
    fn press(root: &Node, path: &str, at: (f32, f32)) -> Option<BarDrag> {
        let node = node_at(root, path)?;
        let scroll = node.scroll?;
        Some(BarDrag { ident: Arc::clone(&node.ident), birth: node.birth, from: at, offset: scroll.offset })
    }

    /// The offset that the pointer at `(x, y)` gives, with the identity of the `Scroll`. The way on the surface is
    /// divided by the scale of the node (its painted box over its box before the transforms). None when the `Scroll` is
    /// gone or leaving.
    fn offset_at(&self, root: &Node, (x, y): (f32, f32)) -> Option<(Arc<str>, f32)> {
        let path = path_of_ident(root, "0", &self.ident)?;
        let node = node_at(root, &path).filter(|node| node.birth == self.birth && !node.exiting)?;
        let (Kind::Scroll { horizontal }, Some(scroll)) = (&node.data.kind, node.scroll) else {
            return None;
        };
        let (b, p) = (node.bounds, node.painted);
        let (scale, along) = if *horizontal {
            (painted_scale(b.w, p.w), x - self.from.0)
        } else {
            (painted_scale(b.h, p.h), y - self.from.1)
        };
        Some((Arc::clone(&self.ident), bar_offset(scroll, self.offset, along / scale)))
    }
}

impl Open {
    /// Whether the surface is a popup that grabs (#118): it has an `on_dismiss`, so an outside press or `Escape` dismisses it.
    pub(super) fn grabs(&self) -> bool {
        self.kind.grabs(&self.desc)
    }

    /// The margin of the surface around its content (ADR 0083, point 2): 0 for a bar or a popup without an effect.
    pub(super) fn margin(&self) -> f32 {
        self.desc.popup.as_ref().map_or(0.0, |popup| popup.margin)
    }

    /// Whether the point (x, y), in the content's coordinates (as the tree's bounds are), lies in the margin: outside
    /// the content, negative coordinates included (ADR 0083, point 5). Only a popup with a margin has one.
    fn in_margin(&self, (x, y): (f32, f32)) -> bool {
        self.margin() > 0.0 && (x < 0.0 || y < 0.0 || x >= self.desc.width || y >= self.desc.height)
    }

    /// The root of the surface, if a press outside, `Escape` or a lost focus can dismiss it (#125, ADR 0073): a grabbing
    /// popup, or a panel with an `on_dismiss`. A surface whose root is leaving is never dismissed, and neither is one whose
    /// dismissal is on its way to the program.
    fn dismissable(&self) -> Option<&Node> {
        let root = self.view.root().filter(|root| !root.exiting && root.data.handlers.dismiss)?;
        let shown = match self.kind {
            SurfaceKind::Popup { .. } => self.grabs(),
            SurfaceKind::Panel { .. } => true,
            SurfaceKind::Bar | SurfaceKind::Host | SurfaceKind::Window { .. } => false,
        };
        (shown && self.dismissing.is_none()).then_some(root)
    }
}

/// The node of an event.
fn named(node: &Node, path: &str) -> NodeRef {
    NodeRef { ident: Arc::clone(&node.ident), birth: node.birth, path: path.to_string() }
}

/// The hovers that a change of the hovered paths from `before` to `after` causes (#117): the nodes the pointer left, deepest
/// first, then the nodes it entered, from the root down. A node without an `on_hover`, a path that is not in `root` and a
/// leaving node are skipped.
fn hovers(root: &Node, before: &[String], after: &[String]) -> Vec<Action> {
    let left = before.iter().rev().filter(|path| !has(after, path)).map(|path| (path, false));
    let entered = after.iter().filter(|path| !has(before, path)).map(|path| (path, true));
    left.chain(entered)
        .filter_map(|(path, entered)| {
            let node = node_at(root, path).filter(|node| !node.exiting && node.data.handlers.hover)?;
            Some(Action::Hover { node: named(node, path), entered })
        })
        .collect()
}

impl<B: SurfaceBackend> RenderSide<B> {
    /// Sends an event of `bar` to the program. Returns its number.
    fn send(&mut self, bar: BarId, action: Action) -> u64 {
        self.events += 1;
        self.out.push(ToProgram::Event(Event { number: self.events, bar, action }));
        self.events
    }

    /// A pointer event of the backend on the open surface `id` (ADR 0032, SPEC 11.4): the same as a `pointer` request at that
    /// point, with the `button` of a press or a release (ADR 0109). A surface that has no frame yet, or is not open, does
    /// nothing.
    pub(super) fn pointer_event(&mut self, id: SurfaceId, action: PointerAction, button: Button, x: f32, y: f32) {
        if let Some(index) = self.open.iter().position(|open| open.id == id) {
            let _ = self.pointer(index, action, button, (action != PointerAction::Leave).then_some((x, y)));
        }
    }

    /// A key press of the keyboard focus of the backend on the open surface `id` (#116, ADR 0071): the same as a `key`
    /// request. A surface that is not open does nothing.
    pub(super) fn key_event(&mut self, id: SurfaceId, press: KeyPress) {
        if let Some(index) = self.open.iter().position(|open| open.id == id) {
            let _ = self.key(index, press);
        }
    }

    /// A scroll of the wheel on the open surface `id`, at (x, y) by (dx, dy) (ADR 0100, point 6). A surface that is not open
    /// does nothing.
    pub(super) fn scroll_event(&mut self, id: SurfaceId, at: (f32, f32), way: (f32, f32)) {
        if let Some(index) = self.open.iter().position(|open| open.id == id) {
            let _ = self.scroll(index, at, way);
        }
    }

    /// The input of the inspector on the surface named `surface`, with the events it caused.
    pub(super) fn input(&mut self, surface: &str, input: Input) -> Result<InputDone, String> {
        let index = self.open_index(surface)?;
        let sent = self.out.len();
        let done = match input {
            Input::Click(point, button) => self.click(index, point, button),
            Input::Pointer(action, button, point) => {
                let at = match point {
                    Point::At(x, y) => Some((x, y)),
                    Point::Last => None,
                    Point::Node(path) => {
                        let b = path_in(self.open[index].view.root().ok_or(NO_FRAME)?, &path)?.1.painted;
                        Some((b.x + b.w / 2.0, b.y + b.h / 2.0))
                    }
                };
                self.pointer(index, action, button, at)
            }
            Input::Scroll(point, way) => {
                let at = match point {
                    Point::At(x, y) => (x, y),
                    Point::Node(path) => {
                        let b = path_in(self.open[index].view.root().ok_or(NO_FRAME)?, &path)?.1.painted;
                        (b.x + b.w / 2.0, b.y + b.h / 2.0)
                    }
                    Point::Last => self.open[index].view.pointer().at.ok_or(NO_FRAME)?,
                };
                self.scroll(index, at, way)
            }
            Input::Key(press) => self.key(index, press),
            Input::Close | Input::Resize(_) if !self.open[index].kind.is_window() => {
                Err(format!("`{surface}` is not a window"))
            }
            Input::Close => Ok(InputDone { done: self.ask_to_close(index), ..InputDone::default() }),
            Input::Resize(size) => {
                let id = self.open[index].id;
                let done = self.backend.resize_window(id, size);
                if done {
                    self.resized(id);
                }
                Ok(InputDone { done, ..InputDone::default() })
            }
        };
        let mut done = done?;
        for message in self.out.split_off(sent) {
            match message {
                ToProgram::Event(event) => done.events.push(event),
                other => self.out.push(other),
            }
        }
        Ok(done)
    }

    /// A scroll at the point `at` by `way` on the open surface at `index` (ADR 0100, points 6 and 9). The `Scroll`s there
    /// move (`RenderTree::scroll`), and the hover is found again at the pointer's last place, unless a drag holds the
    /// pointer. No program is asked, and no popup is dismissed.
    fn scroll(&mut self, index: usize, at: (f32, f32), way: (f32, f32)) -> Result<InputDone, String> {
        if self.open[index].view.root().is_none() {
            return Err(NO_FRAME.into());
        }
        match self.open[index].view.wheel(at, way) {
            Some(WheelTaker::Handler(path)) => Ok(self.wheel_handler(index, path, way)),
            Some(WheelTaker::Scroll(path, offset)) => self.moved_by_scroll(index, Some((path, offset))),
            None => self.moved_by_scroll(index, None),
        }
    }

    /// The wheel of `way` that the node at `path` with an `on_wheel` takes (ADR 0109): the node is told the way, and nothing
    /// moves. The answer has the hovered and pressed paths as they are.
    fn wheel_handler(&mut self, index: usize, path: String, way: (f32, f32)) -> InputDone {
        let open = &self.open[index];
        let pointer = open.view.pointer().clone();
        let bar = open.bar;
        let node = open.view.root().and_then(|root| node_at(root, &path)).map(|node| named(node, &path));
        if let Some(node) = node {
            self.send(bar, Action::Wheel { node, way });
        }
        InputDone { hovered: pointer.hovered, pressed: pointer.pressed, ..InputDone::default() }
    }

    /// The answer to a scroll that moved `scrolled` on the open surface at `index`: the hover is found again at the
    /// pointer's last place, unless a drag holds the pointer (ADR 0100, point 9). Nothing is asked of the program.
    pub(super) fn moved_by_scroll(
        &mut self,
        index: usize,
        scrolled: Option<(String, f32)>,
    ) -> Result<InputDone, String> {
        let pointer = self.open[index].view.pointer().clone();
        let mut done =
            InputDone { scrolled, hovered: pointer.hovered, pressed: pointer.pressed, ..InputDone::default() };
        let dragged = self.open[index].drag.is_some()
            || self.open[index].bar_drag.is_some()
            || self.open[index].field_drag.is_some();
        if done.scrolled.is_some() && pointer.at.is_some() && !dragged {
            let moved = self.pointer(index, PointerAction::Move, Button::Left, pointer.at)?;
            done.hovered = moved.hovered;
            done.pressed = moved.pressed;
        }
        Ok(done)
    }

    /// Feeds one pointer action into the open surface at `index` (SPEC 11.4, ADR 0033 point 5): the hover and the
    /// pressed node follow it. `at` is the point in logical pixels of the content (ADR 0083: a point of the margin is
    /// negative or past the content), or None to keep the last one. `up` over the pressed node clicks it, so a click
    /// is a `down` and an `up`. A press in the margin is a press outside the popup (`margin_press`).
    fn pointer(
        &mut self,
        index: usize,
        action: PointerAction,
        button: Button,
        at: Option<(f32, f32)>,
    ) -> Result<InputDone, String> {
        if self.open[index].view.root().is_none() {
            return Err(NO_FRAME.into());
        }
        // A leave ends the press of the other buttons too: a release after it is no click (ADR 0109).
        if action == PointerAction::Leave {
            self.open[index].other_press = None;
        }
        if let (PointerAction::Down, Some(point)) = (action, at) {
            if self.open[index].in_margin(point) {
                return Ok(self.margin_press(index));
            }
        }
        // The right and the middle button have presses and releases of their own (ADR 0109).
        if button != Button::Left && matches!(action, PointerAction::Down | PointerAction::Up) {
            return self.other_button(index, action, button, at);
        }
        let before = self.open[index].view.pointer().clone();
        let now = self.now();
        if action == PointerAction::Down {
            // A press takes the shown focus back: the focus stays, the `focused` look goes (#251).
            self.set_focus_shown(index, false);
            // A press outside a grabbing popup dismisses it and is consumed, as a Wayland grab does (#118).
            let dismissed = self.dismiss_outside(index);
            if !dismissed.is_empty() {
                let Pointer { hovered, pressed, .. } = before;
                return Ok(InputDone { hovered, pressed, dismissed, ..InputDone::default() });
            }
        }
        self.follow_field(index, action, at.or(before.at));
        let (drags, dragged) = self.follow_drag(index, action, at.or(before.at));
        let open = &self.open[index];
        let root = open.view.root().ok_or(NO_FRAME)?;
        // A press on the thumb finds the hover at its place; from there the hover rests until the release (#253). The
        // hover of a selection by the pointer rests in the same way (#255).
        let resting = (open.bar_drag.is_some() || open.field_drag.is_some()) && action != PointerAction::Down;
        let mut pointer = before.clone();
        let mut clicked = None;
        let mut focus = None;
        if action == PointerAction::Leave {
            pointer = Pointer::default();
        } else if let Some((x, y)) = at {
            pointer.at = Some((x, y));
            if !resting {
                pointer.hovered = pointed_at(root, x, y);
            }
        }
        match (action, pointer.at) {
            // A press on a thumb presses no node: the bar takes it (#253).
            (PointerAction::Down, at) => {
                pointer.pressed = match at {
                    Some((x, y)) if open.bar_drag.is_none() => pressed_at(root, x, y),
                    _ => None,
                };
            }
            (PointerAction::Up, at) => {
                let pressed = pointer.pressed.take();
                let node = pressed.as_deref().and_then(|path| node_at(root, path));
                if let (Some(path), Some(node), Some((x, y))) = (pressed, node, at) {
                    if !dragged && contains(node.painted, x, y) && !cut_off_on_way(root, &path, x, y) {
                        focus = Some(focus_at(root, x, y));
                        clicked = node.data.handlers.click.then(|| named(node, &path));
                    }
                }
            }
            _ => {}
        }
        // A press on a field focuses it and places its cursor at the press, before the release (ADR 0101, #254).
        let field_press = match (action, pointer.at) {
            (PointerAction::Down, Some((x, y))) if open.bar_drag.is_none() => field_at(root, x, y, &mut self.fonts),
            _ => None,
        };
        let restyle = restyles(root, "0", &before, &pointer);
        // The hovers come before the drag or the click that the same action makes.
        let mut actions = hovers(root, &before.hovered, &pointer.hovered);
        let drag = drags.last().and_then(|action| match action {
            Action::Drag { node, phase, .. } => Some((node.path.clone(), *phase)),
            _ => None,
        });
        actions.extend(drags);
        let clicked_path = clicked.as_ref().map(|node| node.path.clone());
        actions.extend(clicked.map(Action::Click));
        let bar = open.bar;
        if let Some(focus) = focus {
            self.set_focus(index, focus);
        }
        if let Some((ident, cursor)) = field_press {
            self.set_focus(index, Some(Arc::clone(&ident)));
            // The second press of a double click selects the word under the pointer; the press starts a drag (#255).
            let word = at.and_then(|point| self.double_click(index, &ident, point, now));
            self.open[index].field_drag = Some(Arc::clone(&ident));
            let view = &mut self.open[index].view;
            match word {
                Some(word) => view.set_field_selection(&ident, word.start, word.end),
                None => view.set_field_cursor(&ident, cursor),
            }
        }
        let view = &mut self.open[index].view;
        // A move of the pointer draws a shader that reads it again, without the program (M7-07, ADR 0079).
        let moved = before.at != pointer.at && view.reads_pointer();
        view.set_pointer(pointer.clone());
        // A restyle is drawn by the next frame of the surface, without the program (#143). A change of the hovered or
        // pressed nodes that paints nothing, such as the hover of an ancestor, only moves the flags of the drawn nodes.
        if restyle || moved {
            view.mark_stale();
        } else if before.hovered != pointer.hovered || before.pressed != pointer.pressed {
            view.remark();
        }
        for action in actions {
            self.send(bar, action);
        }
        let Pointer { hovered, pressed, .. } = pointer;
        Ok(InputDone { hovered, pressed, clicked: clicked_path, dragged: drag, ..InputDone::default() })
    }

    /// A press or a release of the right or the middle button on the open surface at `index` (ADR 0109). A release over the
    /// node that the press took runs its `on_right_click` or `on_middle_click`, and no other node does. The press takes no
    /// focus, no pressed look and no drag, and a left drag that runs goes on. A press outside a grabbing popup dismisses
    /// it, as the left button does.
    fn other_button(
        &mut self,
        index: usize,
        action: PointerAction,
        button: Button,
        at: Option<(f32, f32)>,
    ) -> Result<InputDone, String> {
        if self.open[index].view.root().is_none() {
            return Err(NO_FRAME.into());
        }
        if action == PointerAction::Down {
            let dismissed = self.dismiss_outside(index);
            if !dismissed.is_empty() {
                let Pointer { hovered, pressed, .. } = self.open[index].view.pointer().clone();
                return Ok(InputDone { hovered, pressed, dismissed, ..InputDone::default() });
            }
        }
        let before = self.open[index].view.pointer().clone();
        let at = at.or(before.at);
        let open = &self.open[index];
        let root = open.view.root().ok_or(NO_FRAME)?;
        let resting = open.bar_drag.is_some() || open.field_drag.is_some();
        let mut pointer = before.clone();
        pointer.at = at;
        if let Some((x, y)) = at {
            if !resting {
                pointer.hovered = pointed_at(root, x, y);
            }
        }
        let here = at.and_then(|(x, y)| button_at(root, x, y, button));
        // The press keeps the node it took; the release clicks it when it is the node under the release.
        let mut next_press = open.other_press.clone();
        let mut clicked = None;
        match action {
            PointerAction::Down => {
                next_press = here.and_then(|path| Some((button, Arc::clone(&node_at(root, &path)?.ident))));
            }
            PointerAction::Up => {
                if let (Some((pressed, ident)), Some(path), Some((x, y))) = (next_press.take(), here, at) {
                    let same = node_at(root, &path).is_some_and(|node| node.ident == ident);
                    if pressed == button && same && !cut_off_on_way(root, &path, x, y) {
                        clicked = Some(path);
                    }
                }
            }
            _ => {}
        }
        let event = clicked.as_ref().and_then(|path| node_at(root, path).map(|node| named(node, path)));
        let restyle = restyles(root, "0", &before, &pointer);
        let mut actions = hovers(root, &before.hovered, &pointer.hovered);
        let bar = open.bar;
        actions.extend(event.map(|node| Action::OtherButton { node, button }));
        self.open[index].other_press = next_press;
        let view = &mut self.open[index].view;
        let moved = before.at != pointer.at && view.reads_pointer();
        view.set_pointer(pointer.clone());
        if restyle || moved {
            view.mark_stale();
        } else if before.hovered != pointer.hovered {
            view.remark();
        }
        for action in actions {
            self.send(bar, action);
        }
        let Pointer { hovered, pressed, .. } = pointer;
        Ok(InputDone { hovered, pressed, clicked, button, ..InputDone::default() })
    }

    /// Follows the drag of the surface at `index` with a pointer action at the point `at` (ADR 0096): the calls it makes, and
    /// whether the action ends a drag, which never clicks. It goes on outside of the node and of the surface, as the display
    /// sends the pointer there until the button is released. A pointer that leaves is lost, and so is a drag whose release
    /// never came.
    fn follow_drag(&mut self, index: usize, action: PointerAction, at: Option<(f32, f32)>) -> (Vec<Action>, bool) {
        let open = &mut self.open[index];
        let Some(root) = open.view.root() else {
            return (Vec::new(), false);
        };
        let mut actions = Vec::new();
        // A press or a leave ends a bar drag: once the pointer is lost, the display sends no more moves (#253).
        if matches!(action, PointerAction::Down | PointerAction::Leave) {
            open.bar_drag = None;
        }
        if matches!(action, PointerAction::Down | PointerAction::Leave) {
            if let Some(lost) = open.drag.take().filter(|drag| drag.started) {
                actions.extend(lost.node(root).map(|node| lost.action(node, DragPhase::Cancel)));
            }
        }
        if action == PointerAction::Down {
            if let Some(at) = at {
                if let Some(bar) = thumb_at(root, at.0, at.1).and_then(|path| BarDrag::press(root, &path, at)) {
                    open.bar_drag = Some(bar);
                    return (actions, false);
                }
            }
            open.drag = at.and_then(|at| Drag::press(root, at));
            return (actions, false);
        }
        // A bar drag takes the pointer where it goes, outside the surface too. It ends at the release, which clicks
        // nothing, and a `Scroll` that is gone ends it too.
        if let Some(bar) = open.bar_drag.take() {
            let released = action == PointerAction::Up;
            let moved = at.and_then(|at| bar.offset_at(root, at));
            let alive = moved.is_some();
            if let Some((ident, offset)) = moved {
                open.view.set_offset(&ident, offset);
            }
            if alive && !released {
                open.bar_drag = Some(bar);
            }
            return (actions, released);
        }
        let (Some(mut drag), Some(at)) = (open.drag.take(), at) else {
            return (actions, false);
        };
        let released = action == PointerAction::Up;
        for phase in drag.follow(at, released) {
            actions.extend(drag.node(root).map(|node| drag.action(node, phase)));
        }
        let ended = released && drag.started;
        if !released {
            open.drag = Some(drag);
        }
        (actions, ended)
    }

    /// Follows the drag of a selection by the pointer on the field `field_drag` of the surface at `index` (ADR 0101,
    /// #255, point 5): a move puts the cursor where the pointer is and keeps the anchor. A press, a release or a leave
    /// ends it, and so does a field that is gone or leaving: its drag is dropped without a move.
    fn follow_field(&mut self, index: usize, action: PointerAction, at: Option<(f32, f32)>) {
        let open = &mut self.open[index];
        if matches!(action, PointerAction::Down | PointerAction::Up | PointerAction::Leave) {
            open.field_drag = None;
        }
        let (Some(ident), Some((x, _)), PointerAction::Move) = (open.field_drag.clone(), at, action) else {
            return;
        };
        let cursor = open.view.root().and_then(|root| {
            let path = path_of_ident(root, "0", &ident)?;
            let node = node_at(root, &path)?;
            let live = !node.exiting && matches!(node.data.kind, Kind::TextField { .. });
            live.then(|| field::cursor_at(node, x, &mut self.fonts))
        });
        match cursor {
            Some(cursor) => self.open[index].view.drag_field_cursor(&ident, cursor),
            None => self.open[index].field_drag = None,
        }
    }

    /// Whether a press on the field `ident` at `point` at `now` is the second of a double click (ADR 0101, #255, point
    /// 6, #255): a press on the same field within 400 ms of the first, and at most 5 px away from it. It is kept as the
    /// last press, and the word it selects is returned for the second one. A third press starts again as a first one.
    fn double_click(&mut self, index: usize, ident: &Arc<str>, point: (f32, f32), now: i64) -> Option<Range<usize>> {
        const WITHIN_MS: i64 = 400;
        const NEAR_PX: f32 = 5.0;
        let open = &mut self.open[index];
        let last = open.field_press.take();
        let second = last.is_some_and(|last| {
            let (dx, dy) = (point.0 - last.point.0, point.1 - last.point.1);
            !last.second
                && last.ident == *ident
                && (0..=WITHIN_MS).contains(&(now - last.at))
                && dx * dx + dy * dy <= NEAR_PX * NEAR_PX
        });
        open.field_press = Some(FieldPress { ident: Arc::clone(ident), at: now, point, second });
        if !second {
            return None;
        }
        let root = open.view.root()?;
        let path = path_of_ident(root, "0", ident)?;
        let node = node_at(root, &path)?;
        Some(field::segment_at(node, point.0, &mut self.fonts))
    }

    /// The surface at `index` goes away: its drag is cancelled (ADR 0096). The program drops the call when the node is gone.
    pub(super) fn lose_drag(&mut self, index: usize) {
        let open = &mut self.open[index];
        open.bar_drag = None;
        open.field_drag = None;
        let Some(drag) = open.drag.take().filter(|drag| drag.started) else {
            return;
        };
        let (bar, path) = (open.bar, String::from("0"));
        let node = NodeRef { ident: Arc::clone(&drag.ident), birth: drag.birth, path };
        self.send(bar, drag.action(node, DragPhase::Cancel));
    }

    /// A click of the inspector on the surface at `index` (ADR 0031): on the topmost node with a handler at the point, or on
    /// the node at the path. The pointer does not move.
    fn click(&mut self, index: usize, point: Point, button: Button) -> Result<InputDone, String> {
        if self.open[index].view.root().is_none() {
            return Err(NO_FRAME.into());
        }
        if let Point::At(x, y) = point {
            if self.open[index].in_margin((x, y)) {
                return Ok(self.margin_press(index));
            }
        }
        let dismissed = self.dismiss_outside(index);
        if !dismissed.is_empty() {
            return Ok(InputDone { dismissed, ..InputDone::default() });
        }
        if button != Button::Left {
            return self.click_button(index, point, button);
        }
        let open = &self.open[index];
        let root = open.view.root().ok_or(NO_FRAME)?;
        // On a field the click places its cursor where a press there would (ADR 0101, #254): at the centre of the box for
        // a node, at the point for a point.
        let (path, focus, placed) = match point {
            Point::Node(path) => {
                let path = path_in(root, &path)?.0;
                let focus = focus_from(root, &path);
                let placed =
                    node_at(root, &path).filter(|node| matches!(node.data.kind, Kind::TextField { .. })).map(|node| {
                        let b = node.painted;
                        (Arc::clone(&node.ident), field::cursor_at(node, b.x + b.w / 2.0, &mut self.fonts))
                    });
                (Some(path), focus, placed)
            }
            Point::At(x, y) => {
                let mut found = None;
                hit(root, "0", x, y, &mut found);
                (found, focus_at(root, x, y), field_at(root, x, y, &mut self.fonts))
            }
            Point::Last => (None, None, None),
        };
        let node = path.and_then(|path| {
            node_at(root, &path).filter(|node| node.data.handlers.click).map(|node| named(node, &path))
        });
        let bar = open.bar;
        self.set_focus(index, focus);
        if let Some((ident, cursor)) = placed {
            self.set_focus(index, Some(Arc::clone(&ident)));
            self.open[index].view.set_field_cursor(&ident, cursor);
        }
        self.set_focus_shown(index, false);
        let clicked = node.as_ref().map(|node| node.path.clone());
        if let Some(node) = node {
            self.send(bar, Action::Click(node));
        }
        Ok(InputDone { clicked, ..InputDone::default() })
    }

    /// A click of the right or the middle button (ADR 0109): the handler of the button runs at the node of the point, or at
    /// the node at the path. It takes no focus, and the field of the point gets no cursor.
    fn click_button(&mut self, index: usize, point: Point, button: Button) -> Result<InputDone, String> {
        let open = &self.open[index];
        let root = open.view.root().ok_or(NO_FRAME)?;
        let path = match point {
            Point::Node(path) => {
                let path = path_in(root, &path)?.0;
                node_at(root, &path).filter(|node| takes_button(node, button)).map(|_| path)
            }
            Point::At(x, y) => button_at(root, x, y, button),
            Point::Last => None,
        };
        let event = path.as_ref().and_then(|path| node_at(root, path).map(|node| named(node, path)));
        let bar = open.bar;
        if let Some(node) = event {
            self.send(bar, Action::OtherButton { node, button });
        }
        Ok(InputDone { clicked: path, button, ..InputDone::default() })
    }

    /// The path of the focused node of the open surface at `index`, if it has one in the shown tree (#251).
    pub(super) fn focused_path(&self, index: usize) -> Option<String> {
        let open = &self.open[index];
        let root = open.view.root()?;
        open.view.focus().and_then(|ident| path_of_ident(root, "0", ident))
    }

    /// Moves the focus of the open surface at `index` to the next stop, or to the previous one when `back`, as Tab and
    /// Shift+Tab do (#251). The focus is shown, and the `Scroll`s above the new focus scroll it into view (#253, ADR
    /// 0100, point 8): the innermost one that moved is kept in `answered`. Returns the path of the focused node after
    /// the move.
    pub(super) fn step_focus(&mut self, index: usize, back: bool) -> Option<String> {
        let focused = self.focused_path(index);
        let view = &self.open[index].view;
        let root = view.root()?;
        let moved = match (&focused, view.focus_left()) {
            (None, Some(left)) => next_stop_from_left(root, left, back),
            _ => next_stop(root, focused.as_deref(), back),
        };
        let target = moved
            .as_ref()
            .and_then(|path| node_at(root, path))
            .map(|node| (Arc::clone(&node.ident), matches!(node.data.kind, Kind::TextField { .. })));
        if let Some((ident, is_field)) = target {
            if is_field {
                // A Tab into a `TextField` puts its cursor at the end (ADR 0101, point 8).
                self.open[index].view.field_to_end(&ident);
            }
            self.set_focus(index, Some(ident));
            self.set_focus_shown(index, true);
        }
        if let Some(path) = &moved {
            let scrolled = self.open[index].view.scroll_into_view(path);
            self.open[index].answered = scrolled.first().cloned();
        }
        moved.or(focused)
    }

    /// Delivers `press` to the open surface at `index` (#115, #118): it starts at the focused node, or at the root when none
    /// is focused, and bubbles to the root over the nodes that have an `on_key`. Leaving nodes are skipped. An `Escape` that
    /// none of them takes dismisses the surface, if it can be dismissed; the program decides that. Tab moves the focus
    /// when no `on_key` takes it, and Enter or Space clicks the focused stop (#251). An arrow, Page Up or Down, Home or
    /// End scrolls the `Scroll` that takes it when no `on_key` does (#253). When the program has to say whether it took
    /// the key, the press is sent and waits, and the keys behind it wait too.
    pub(super) fn key(&mut self, index: usize, press: KeyPress) -> Result<InputDone, String> {
        // The chord of a lock program (#309) is the shell's, and the program does not get the key.
        if is_rescue_chord(self.open[index].desc.anchor, &press) {
            self.out.push(ToProgram::Rescue);
            return Ok(InputDone { focused: self.focused_path(index), ..InputDone::default() });
        }
        // A repeat is dropped while the program has not answered an earlier repeat or a key: a busy handler gets no
        // flood afterwards. A press is never dropped; it waits behind a pending key.
        // A paste that the backend answers later holds the keys of the surface the same way (ADR 0101, #255, point 10).
        let held = |open: &Open| open.pending.is_some() || open.pasting.is_some();
        if press.repeat && (self.open[index].repeating.is_some() || held(&self.open[index])) {
            return Ok(InputDone { focused: self.focused_path(index), ..InputDone::default() });
        }
        if held(&self.open[index]) {
            self.open[index].waiting.push_back(press);
            return Ok(InputDone { focused: self.focused_path(index), ..InputDone::default() });
        }
        self.open[index].answered = None;
        let focused = self.focused_path(index);
        // A focused `TextField` takes the keys it edits before any `on_key` (ADR 0101, point 6).
        let field = self
            .focused_field(index, focused.as_deref())
            .and_then(|(node, ident, submits)| field_key(&press, submits).map(|key| (node, ident, key)));
        if let Some((node, ident, key)) = field {
            return Ok(self.take_field_key(index, focused, node, ident, key, press.repeat));
        }
        let open = &self.open[index];
        let root = open.view.root().ok_or(NO_FRAME)?;
        let start = focused.clone().unwrap_or_else(|| root_element(root));
        let nodes: Vec<NodeRef> = chain(&start)
            .iter()
            .rev()
            .filter_map(|path| {
                node_at(root, path).filter(|node| !node.exiting && node.data.handlers.key).map(|node| named(node, path))
            })
            .collect();
        let bare = !(press.ctrl || press.alt || press.logo);
        let tab = bare && matches!(press.name.as_str(), "Tab" | "ISO_Left_Tab");
        let back = press.name == "ISO_Left_Tab" || press.shift;
        if tab && nodes.is_empty() {
            let focused = self.step_focus(index, back);
            let scrolled = self.open[index].answered.clone();
            return Ok(InputDone { focused, ..self.moved_by_scroll(index, scrolled)? });
        }
        // A repeat neither dismisses nor clicks (#251).
        let dismiss =
            open.dismissable().filter(|_| press.name == "Escape" && !press.repeat).map(|root| named(root, "0"));
        let enter = bare && !press.repeat && matches!(press.name.as_str(), "Return" | "KP_Enter" | "space");
        let click = focused.as_ref().filter(|_| enter).and_then(|path| {
            node_at(root, path)
                .filter(|node| !node.exiting && node.data.handlers.stop && node.data.handlers.click)
                .map(|node| named(node, path))
        });
        // A key that scrolls, when neither Shift nor Ctrl, Alt or Super is down, and a `Scroll` can take it now (#253).
        let scroll = (bare && !press.shift).then(|| scroll_key(&press.name)).flatten();
        let taker = scroll.filter(|key| open.view.scroll_key_taker(focused.as_deref(), *key).is_some());
        let (bar, escapes) = (open.bar, dismiss.is_some());
        let escape = escapes.then(|| open.name.clone());
        if tab {
            let number = self.send(bar, Action::Key { press, nodes, dismiss: None, click: None, waits: true });
            self.open[index].pending = Some(PendingKey { number, default: DefaultKey::Tab { back } });
            return Ok(InputDone { focused, waits: true, ..InputDone::default() });
        }
        if let Some(key) = taker {
            if nodes.is_empty() {
                // Nothing is in the way: the scroll happens now, on the render side.
                let done = self.scroll_by_key(index, key)?;
                return Ok(InputDone { focused, ..done });
            }
            let repeat = press.repeat;
            let number = self.send(bar, Action::Key { press, nodes, dismiss: None, click: None, waits: true });
            self.open[index].pending = Some(PendingKey { number, default: DefaultKey::Scroll(key) });
            if repeat {
                self.open[index].repeating = Some(number);
            }
            return Ok(InputDone { focused, waits: true, ..InputDone::default() });
        }
        let shown = click.is_some();
        if escapes || !nodes.is_empty() || shown {
            let repeat = press.repeat;
            let number = self.send(bar, Action::Key { press, nodes, dismiss, click, waits: false });
            if escapes {
                self.open[index].dismissing = Some(number);
            }
            if repeat {
                self.open[index].repeating = Some(number);
            }
        }
        if shown {
            self.set_focus_shown(index, true);
        }
        Ok(InputDone { focused, escape, ..InputDone::default() })
    }

    /// The `TextField` at `path` of the open surface at `index`, when it is not leaving: its node, its identity and
    /// whether it has an `on_submit` (ADR 0101, point 6).
    fn focused_field(&self, index: usize, path: Option<&str>) -> Option<(NodeRef, Arc<str>, bool)> {
        let path = path?;
        let root = self.open[index].view.root()?;
        let node = node_at(root, path)?;
        if node.exiting || !matches!(node.data.kind, Kind::TextField { .. }) {
            return None;
        }
        Some((named(node, path), Arc::clone(&node.ident), node.data.handlers.submit))
    }

    /// The focused `TextField` of the open surface at `index` takes `key` (ADR 0101, points 5 and 6). An edit that
    /// changes the text is shown at once and sent as `Action::Edit`, a submit as `Action::Submit`; both wait for the
    /// answer, and the keys behind them wait too. A cursor move, or an edit that changes nothing, is the field's own:
    /// nothing is sent.
    fn take_field_key(
        &mut self,
        index: usize,
        focused: Option<String>,
        node: NodeRef,
        ident: Arc<str>,
        key: FieldKey,
        repeat: bool,
    ) -> InputDone {
        let taken = Some(node.path.clone());
        let bar = self.open[index].bar;
        let secret = self.open[index].view.field(&ident).is_some_and(|field| field.secret);
        let cut = key == FieldKey::Cut;
        let edit = match key {
            FieldKey::Edit(edit) => edit,
            FieldKey::Submit => {
                let text = self.open[index].view.field(&ident).map(|field| field.text.to_string()).unwrap_or_default();
                let number = self.send(bar, Action::Submit { node, text });
                self.open[index].pending = Some(PendingKey { number, default: DefaultKey::Field(ident) });
                if repeat {
                    self.open[index].repeating = Some(number);
                }
                return InputDone { focused, waits: true, taken, ..InputDone::default() };
            }
            // A repeat of Ctrl+C or Ctrl+X does nothing; a Ctrl+C or Ctrl+X without a selection leaves the clipboard
            // (ADR 0101, #255, point 9). A secret field keeps its text off the clipboard: they do nothing there (ADR 0119,
            // point 4).
            FieldKey::Copy | FieldKey::Cut if repeat || secret => {
                return InputDone { focused, taken, ..InputDone::default() }
            }
            FieldKey::Copy | FieldKey::Cut => {
                let Some(text) = self.selected_text(index, &ident) else {
                    return InputDone { focused, taken, ..InputDone::default() };
                };
                self.backend.copy(text);
                if !cut {
                    return InputDone { focused, taken, ..InputDone::default() };
                }
                FieldEdit::Backspace { word: false }
            }
            FieldKey::Paste => match self.backend.paste() {
                Paste::Now(text) => match text.map(|text| one_line(&text)).filter(|line| !line.is_empty()) {
                    Some(line) => FieldEdit::Insert(line),
                    None => return InputDone { focused, taken, ..InputDone::default() },
                },
                // The keys behind it wait until `pasted` (ADR 0101, #255, point 10).
                Paste::Later(number) => {
                    self.open[index].pasting = Some((number, ident));
                    return InputDone { focused, taken, ..InputDone::default() };
                }
            },
        };
        let Some((changed, text)) = self.open[index].view.edit_field(&ident, &edit) else {
            return InputDone { focused, taken, ..InputDone::default() };
        };
        if !changed {
            return InputDone { focused, taken, ..InputDone::default() };
        }
        let action = Action::Edit { node, text: text.to_string() };
        let number = self.send(bar, action);
        self.open[index].pending = Some(PendingKey { number, default: DefaultKey::Field(ident) });
        if repeat {
            self.open[index].repeating = Some(number);
        }
        InputDone { focused, waits: true, taken, ..InputDone::default() }
    }

    /// The text of the selection of the field `ident` of the open surface at `index`; None when nothing is selected.
    fn selected_text(&self, index: usize, ident: &str) -> Option<String> {
        let field = self.open[index].view.field(ident)?;
        Some(field.text[field.selection()?].to_string())
    }

    /// The backend answered the paste `number` with `text` (ADR 0101, #255, point 10). A paste that no surface waits
    /// for is ignored. The text goes in at the cursor of the field that asked, when it still has the focus, as one
    /// edit; then the keys that waited behind the paste go on, unless that edit is pending.
    pub(super) fn pasted(&mut self, number: u64, text: Option<String>) {
        let waits = |open: &Open| open.pasting.as_ref().is_some_and(|(waited, _)| *waited == number);
        let Some(index) = self.open.iter().position(waits) else {
            return;
        };
        let Some((_, ident)) = self.open[index].pasting.take() else {
            return;
        };
        let focused = self.focused_path(index);
        if let Some(line) = text.map(|text| one_line(&text)).filter(|line| !line.is_empty()) {
            if let Some((node, field, _)) = self.focused_field(index, focused.as_deref()) {
                if field == ident {
                    self.take_field_key(index, focused, node, ident, FieldKey::Edit(FieldEdit::Insert(line)), false);
                }
            }
        }
        if self.open[index].pending.is_none() {
            self.replay_waiting(index);
        }
    }

    /// Goes on with the keys that waited behind a key or a paste of the open surface at `index`, in order, as after an
    /// answer (ADR 0101, #255, point 10). A key that sets a pending one makes the keys after it wait again.
    pub(super) fn replay_waiting(&mut self, index: usize) {
        let waiting = std::mem::take(&mut self.open[index].waiting);
        for press in waiting {
            let _ = self.key(index, press);
        }
    }

    /// Scrolls the `Scroll` that takes `key` from the focus of the open surface at `index` by the step of the key
    /// (#253, ADR 0100, point 6), and finds the hover again as a wheel does.
    pub(super) fn scroll_by_key(&mut self, index: usize, key: ScrollKey) -> Result<InputDone, String> {
        let focused = self.focused_path(index);
        let moved = self.open[index].view.scroll_by_key(focused.as_deref(), key);
        self.moved_by_scroll(index, moved)
    }

    /// Asks the window at `index` to close, as the compositor does (ADR 0099): the program runs its `on_close`, and the window
    /// goes when it is no longer rendered. A window that leaves already is not asked, nor one whose program has not answered
    /// the last time. Whether it was asked.
    pub(super) fn ask_to_close(&mut self, index: usize) -> bool {
        let open = &self.open[index];
        let root = open.view.root().filter(|root| !root.exiting && root.data.handlers.close);
        let (Some(root), None) = (root, open.dismissing) else {
            return false;
        };
        let action = Action::Close(named(root, "0"));
        let number = self.send(open.bar, action);
        self.open[index].dismissing = Some(number);
        true
    }

    /// Sets the focus of the open surface at `index` (#115). A change makes the surface stale, so its next frame shows it.
    fn set_focus(&mut self, index: usize, focus: Option<Arc<str>>) {
        let view = &mut self.open[index].view;
        let changed = view.focus() != focus.as_ref();
        // Also without a change: a press on nothing forgets the place of a focus that left (#270).
        view.set_focus(focus);
        if changed {
            view.mark_stale();
        }
    }

    /// Sets whether the focus of the open surface at `index` is shown (#251). A change makes the surface stale.
    fn set_focus_shown(&mut self, index: usize, shown: bool) {
        let view = &mut self.open[index].view;
        if view.focus_shown() != shown {
            view.set_focus_shown(shown);
            view.mark_stale();
        }
    }

    /// The index of the open surface named `name` in `open` (`bar-OUTPUT`).
    pub(super) fn open_index(&self, name: &str) -> Result<usize, String> {
        self.open.iter().position(|open| open.name == name).ok_or_else(|| format!("no open surface `{name}`"))
    }

    /// The surfaces from `id` up to its root, `id` first (#118).
    pub(super) fn ancestry(&self, id: SurfaceId) -> Vec<SurfaceId> {
        let mut chain = vec![id];
        let mut current = id;
        while let Some((parent, _)) =
            self.open.iter().find(|open| open.id == current).and_then(|open| open.kind.child())
        {
            chain.push(parent);
            current = parent;
        }
        chain
    }

    /// A press in the margin of the popup at `index` (ADR 0083, point 5): a press outside it. The surfaces it dismisses
    /// are those a press outside dismisses, with the popup itself among them (its strict ancestors are not). Nothing of
    /// the popup's nodes gets the press, whether it dismisses anything or not.
    fn margin_press(&mut self, index: usize) -> InputDone {
        let ancestors = self.ancestry(self.open[index].id)[1..].to_vec();
        let candidates: Vec<usize> =
            self.open.iter().enumerate().filter(|(_, open)| !ancestors.contains(&open.id)).map(|(at, _)| at).collect();
        let dismissed = self.dismiss(candidates);
        InputDone { dismissed, ..InputDone::default() }
    }

    /// A press on the surface at `index` (#118): every open popup that grabs and every panel with an `on_dismiss`, that is
    /// neither that surface nor one of its ancestors, is dismissed. Returns their names, in the order of the events.
    fn dismiss_outside(&mut self, index: usize) -> Vec<String> {
        let ancestors = self.ancestry(self.open[index].id);
        let outside = self.open.iter().enumerate().filter(|(_, open)| !ancestors.contains(&open.id));
        let candidates = outside.map(|(at, _)| at).collect();
        self.dismiss(candidates)
    }

    /// Asks the program to dismiss those of the open surfaces at `candidates` (indices of `open`) that can be dismissed (#118,
    /// #119): the deepest first, a popup's children before it. Returns their names, in the order of the events.
    pub(super) fn dismiss(&mut self, candidates: Vec<usize>) -> Vec<String> {
        let mut candidates: Vec<(usize, usize)> =
            candidates.into_iter().map(|at| (self.ancestry(self.open[at].id).len(), at)).collect();
        candidates.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth));
        let mut dismissed = Vec::new();
        for (_, at) in candidates {
            let open = &self.open[at];
            let Some(node) = open.dismissable().map(|root| named(root, "0")) else {
                continue;
            };
            dismissed.push(open.name.clone());
            let number = self.send(open.bar, Action::Dismiss(node));
            self.open[at].dismissing = Some(number);
        }
        dismissed
    }

    /// The keyboard focus moved to `surface` (#125, ADR 0073). The panels with an `on_dismiss` that hold the old focus and not
    /// the new one are dismissed, the deepest first. A focus that was on no surface dismisses nothing.
    pub(super) fn focus_changed(&mut self, surface: Option<SurfaceId>) {
        let old = std::mem::replace(&mut self.focused, surface);
        let Some(old) = old.filter(|_| old != surface) else {
            return;
        };
        let (held, holds) = (self.ancestry(old), surface.map_or_else(Vec::new, |new| self.ancestry(new)));
        let left = self.open.iter().enumerate().filter(|(_, open)| {
            matches!(open.kind, SurfaceKind::Panel { .. }) && held.contains(&open.id) && !holds.contains(&open.id)
        });
        let candidates = left.map(|(at, _)| at).collect();
        self.dismiss(candidates);
    }

    /// The surface a key of the keyboard focus of `surface` goes to (#119): the most recently opened grabbing popup of it, its
    /// descendants included, which holds the keys while it grabs; `surface` itself when it has none. Sway gives a popup of a
    /// layer surface no keyboard focus, so the keys go through the parent. Only the backend's keys are routed: the inspector's
    /// `key` names its surface.
    pub(super) fn key_target(&self, surface: SurfaceId) -> SurfaceId {
        let grabbing = |open: &&Open| open.id != surface && open.grabs() && self.ancestry(open.id).contains(&surface);
        self.open.iter().rev().find(grabbing).map_or(surface, |open| open.id)
    }
}

/// The node that a request names, with its index path from the surface root: `0` is the root, `0/2/1` the first child of the third
/// child of the root's child 0 (the indices of the scene JSON, ADR 0031), and `#ID` is the one node with this `id`.
pub(super) fn path_in<'n>(root: &'n Node, path: &str) -> Result<(String, &'n Node), String> {
    if let Some(id) = path.strip_prefix('#') {
        let mut found = Vec::new();
        with_id(root, id, "0", &mut found);
        return match found.len() {
            1 => Ok(found.remove(0)),
            0 => Err(format!("no node with the id `{id}`")),
            n => Err(format!("{n} nodes have the id `{id}`: name one by its path (`find id={id}`)")),
        };
    }
    let mut parts = path.split('/');
    if parts.next() != Some("0") {
        return Err(format!("the node path `{path}` starts with the root `0`, or is `#ID`"));
    }
    if parts.any(|part| part.parse::<usize>().is_err()) {
        return Err(format!("`{path}` is not an index path"));
    }
    node_at(root, path).map(|node| (path.to_string(), node)).ok_or_else(|| format!("no node at `{path}`"))
}

/// The nodes with the id `id` below `node`, in tree order. A node that plays its exit is on its way out and does not count.
fn with_id<'n>(node: &'n Node, id: &str, path: &str, found: &mut Vec<(String, &'n Node)>) {
    if node.exiting {
        return;
    }
    if node_id(node).as_deref() == Some(id) {
        found.push((path.to_string(), node));
    }
    for (i, child) in node.children.iter().enumerate() {
        with_id(child, id, &format!("{path}/{i}"), found);
    }
}
