//! The render tree of one surface (ADR 0078): plain data between the program's tree and the renderer, with the layout,
//! the
//! motion and the pointer state of the surface, and the walks that answer a pointer or a key with node paths. A node
//! path
//! is the index path from the surface root (`0/2/1`). It holds no program value: the shell takes a handler from the
//! facts.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use kachel_render::paint::Layer;
use kachel_render::{DrawList, FontSystem, Measure, Painter};

use crate::backend::Button;
use crate::field::{self, FieldEdit, Fields};
use crate::layout::{computed, lay_out, resolve, set_painted, Laid, LayoutPass, Offsets};
use crate::motion::{Animation, Field, LeavingRuns, Motion, PaintRun, Value};
use crate::paint::PaintItem;
use crate::paint_nodes::{grab_of, paint_with};
use crate::raster::Rasters;
use crate::style::{self, Folded, ModifierKind};
use crate::tree::Handed;
use crate::{Bounds, Kind, Node};

/// The render tree of one surface (ADR 0078): plain data between the program's tree and the renderer. It owns the
/// layout, the paint, the motion and the pointer state of the surface, and answers a pointer or a key with node
/// identities. It holds no program value. A bar, a popup and a panel each have a tree of their own.
pub(crate) struct RenderTree {
    /// The nodes as they were drawn last. `None` before the first frame.
    root: Option<Node>,
    /// The nodes of a frame that the backend did not take: the program does not hand them over again.
    unshown: Option<Node>,
    /// The nodes as the program committed them last, bare, until a frame is made of them (`receive`).
    received: Option<Node>,
    /// The nodes that the last frame touched (`touched`).
    touched: usize,
    /// The draw list of the last frame.
    list: Option<DrawList>,
    motion: Motion,
    pointer: Pointer,
    focus: Option<Arc<str>>,
    /// The focus is shown: the keyboard moved it, and a pointer press has not taken it back (#251, ADR 0101).
    focus_shown: bool,
    /// The path the focused node had when it left the shown tree (#270): the next Tab goes on from there, not from the
    /// start. None as soon as a focus is set.
    focus_left: Option<String>,
    laid: Laid,
    /// The offsets of the `Scroll`s of the shown tree, by identity (ADR 0100, point 2): kept across frames and hot
    /// reloads, and limited again by every layout. A `Scroll` that is gone is dropped at `show`.
    offsets: Offsets,
    /// The state of the `TextField`s of the shown tree, by identity (ADR 0101, point 4): kept across frames and hot
    /// reloads, and rebuilt from the shown tree at `show`. A field that is gone is dropped there.
    fields: Fields,
    pass: LayoutPass,
    /// The pointer or the focus changed what the nodes show, and no frame has drawn it yet (#143).
    stale: bool,
    /// The layer of the panel drawn last, kept while the panel moves as a texture (M7-05). `None` for a frame that is
    /// not drawn as a texture.
    layer: Option<Arc<Layer>>,
    /// Where the shown tree of a popup or a panel had its `in_view` elements when `begin_child` took it, for
    /// `finish_child` (#286).
    child_in_view: InViewPlaces,
    /// How the last frame shown drew its panel as a texture (M7-05).
    texture: TextureUse,
    /// Reduce Motion (#124): the shaders get the time 0 and do not keep the surface drawing.
    reduced: bool,
    /// The time of the first frame of this tree: the shaders' time counts from it (M7-07).
    origin: Option<i64>,
    /// The time the frame being drawn gives the shaders that read it, in seconds (`set_time`).
    time: f32,
    /// Whether the shown frame has a shader that reads the time (`DrawList::draws_time`): the surface keeps drawing.
    ticking: bool,
    /// Whether the shown frame has a shader that reads the pointer: a move of the pointer draws the surface again
    /// (M7-07).
    reads_pointer: bool,
    /// The rasters of the SVG pictures the elements show, kept from frame to frame (M7-11).
    rasters: RefCell<Rasters>,
}

/// How a frame draws its panel as a texture (M7-05): not at all, with a new layer (`Drawn`), or with the layer of the
/// frame before, whose content did not change (`Moved`). The frame log names it with `name`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TextureUse {
    #[default]
    None,
    Drawn,
    Moved,
}

impl TextureUse {
    /// The name of the use in the frame log: `none`, `drawn` or `moved`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            TextureUse::None => "none",
            TextureUse::Drawn => "drawn",
            TextureUse::Moved => "moved",
        }
    }
}

/// What a surface is drawn for when the program does not hand its nodes over (#143): the pointer or the focus changed
/// them (`Restyle`), or only time passed (`Motion`).
#[derive(Clone, Copy)]
pub(crate) enum Reason {
    Restyle,
    Motion,
    /// A shader that reads `in.time` is drawn again while the surface is visible (M7-07, ADR 0079): no run is stepped.
    Time,
}

/// What a popup or a panel shows while it leaves (#143): the values of its node when it left, which its last tree
/// keeps.
pub(crate) struct Exit {
    pub(crate) folded: Option<Folded>,
    pub(crate) animations: Vec<Animation>,
    pub(crate) paint_shown: Option<Vec<(PaintItem, f32)>>,
    pub(crate) paint_run: Option<PaintRun>,
    /// The effect the motion shows while its stack runs (#174).
    pub(crate) effect_shown: Option<crate::paint::EffectItem>,
    /// The runs of its ghost, from which it glides back when it returns (ADR 0077).
    pub(crate) runs: Option<LeavingRuns>,
}

impl Exit {
    /// The values the ghost `node` shows in its parent's tree, whose motion is `motion`.
    pub(crate) fn of(node: &Node, motion: &Motion) -> Exit {
        Exit {
            folded: node.folded.clone(),
            animations: node.animations.clone(),
            paint_shown: node.paint_shown.clone(),
            paint_run: node.paint_run.clone(),
            effect_shown: node.effect_shown.clone(),
            runs: motion.leaving_runs(&node.ident),
        }
    }
}

/// A frame that is laid out and painted, and waits for the backend (`RenderTree::show` after it was presented).
pub(crate) struct Drawn {
    pub(crate) node: Node,
    pub(crate) list: DrawList,
    /// The new layout, `None` when the last one was reused and still holds (ADR 0064).
    pub(crate) laid: Option<Laid>,
    pub(crate) pass: LayoutPass,
    /// The width, height and scale the frame was laid out and painted at.
    pub(crate) size: (f32, f32, f32),
    /// The layer of the panel, when the frame draws it as a texture (M7-05): its list is the content of the panel. The
    /// list of the frame holds it too; `RenderTree::show` keeps it.
    pub(crate) layer: Option<Arc<Layer>>,
    /// How the frame draws its panel as a texture (M7-05).
    pub(crate) texture: TextureUse,
}

impl RenderTree {
    /// The tree of a surface with no frame yet. `reduced` is Reduce Motion (#124).
    pub(crate) fn new(reduced: bool) -> RenderTree {
        RenderTree {
            root: None,
            unshown: None,
            received: None,
            touched: 0,
            list: None,
            motion: Motion::new(reduced),
            pointer: Pointer::default(),
            focus: None,
            focus_shown: false,
            focus_left: None,
            laid: Laid::default(),
            offsets: Offsets::new(),
            fields: Fields::new(),
            pass: LayoutPass::Full,
            stale: false,
            layer: None,
            child_in_view: HashMap::new(),
            texture: TextureUse::None,
            reduced,
            origin: None,
            time: 0.0,
            ticking: false,
            reads_pointer: false,
            rasters: RefCell::new(Rasters::default()),
        }
    }

    /// The tree of a popup or panel opened again after it was closed: its motion goes on, and it has no last tree
    /// (#125).
    /// The time the shaders count from (`set_time`), which a surface that is opened again keeps (M7-07, ADR 0079).
    pub(crate) fn time_origin(&self) -> Option<i64> {
        self.origin
    }

    /// The tree with the time origin `origin`: a surface reopened on the same backend surface keeps its time.
    pub(crate) fn with_time_origin(mut self, origin: Option<i64>) -> RenderTree {
        self.origin = origin;
        self
    }

    /// The offsets of the `Scroll`s of the tree, by identity (ADR 0100, point 10): a hot reload carries them to the new tree.
    pub(crate) fn offsets(&self) -> Offsets {
        self.offsets.clone()
    }

    /// Gives the tree the offsets of the `Scroll`s of the tree it replaces (ADR 0100, point 10): the first layout limits them,
    /// and what is not there is dropped (`keep_offsets`).
    pub(crate) fn with_offsets(mut self, offsets: Offsets) -> RenderTree {
        self.offsets = offsets;
        self
    }

    pub(crate) fn reopened(self) -> RenderTree {
        RenderTree {
            motion: self.motion,
            touched: self.touched,
            reduced: self.reduced,
            origin: self.origin,
            rasters: RefCell::new(self.rasters.into_inner().emptied()),
            ..RenderTree::new(false)
        }
    }

    /// The tree whose large rasters are made on a worker (M7-12), as a display's surface has them; `on` false keeps the
    /// rasters of the frame.
    pub(crate) fn with_worker(mut self, on: bool) -> RenderTree {
        if on {
            self.rasters = RefCell::new(Rasters::default().with_worker());
        }
        self
    }

    /// Test only: whether the rasters of this tree are made on a worker.
    #[cfg(test)]
    pub(crate) fn rasters_on_worker(&self) -> bool {
        self.rasters.borrow().on_worker()
    }

    /// The nodes that the last frame touched: the nodes added, removed or changed in it (0 for a frame that only
    /// moves).
    pub(crate) fn touched(&self) -> usize {
        self.touched
    }

    /// How many SVG rasters this surface has made (M7-11), for the tests.
    #[cfg(test)]
    pub(crate) fn rasters_made(&self) -> usize {
        self.rasters.borrow().made()
    }

    /// The nodes drawn last, `None` before the first frame.
    pub(crate) fn root(&self) -> Option<&Node> {
        self.root.as_ref()
    }

    /// The draw list of the last frame, `None` before the first frame.
    pub(crate) fn list(&self) -> Option<&DrawList> {
        self.list.as_ref()
    }

    /// How the last frame shown drew its panel: as a texture, drawn or moved, or not at all (M7-05).
    pub(crate) fn texture(&self) -> TextureUse {
        self.texture
    }

    /// Whether the last layout was taffy's (`Full`) or the reuse of the one before (`Reused`, ADR 0064).
    pub(crate) fn pass(&self) -> LayoutPass {
        self.pass
    }

    /// The transitions of the surface (ADR 0067).
    pub(crate) fn motion(&self) -> &Motion {
        &self.motion
    }

    /// Whether a transition of the surface still runs.
    pub(crate) fn is_running(&self) -> bool {
        self.motion.is_running()
    }

    /// The layout of the last frame: its size and the boxes of its nodes (ADR 0064).
    pub(crate) fn laid(&self) -> &Laid {
        &self.laid
    }

    /// The pointer over the surface (SPEC 11.4).
    pub(crate) fn pointer(&self) -> &Pointer {
        &self.pointer
    }

    /// Sets the pointer over the surface.
    pub(crate) fn set_pointer(&mut self, pointer: Pointer) {
        self.pointer = pointer;
    }

    /// The identity of the focused node (#115), `None` for the surface root.
    pub(crate) fn focus(&self) -> Option<&Arc<str>> {
        self.focus.as_ref()
    }

    /// Sets the focused node (#115).
    pub(crate) fn set_focus(&mut self, focus: Option<Arc<str>>) {
        self.focus = focus;
        self.focus_left = None;
    }

    /// The path the focused node had when it left the shown tree, while nothing has the focus since (#270).
    pub(crate) fn focus_left(&self) -> Option<&str> {
        self.focus_left.as_deref()
    }

    /// Whether the focus is shown (#251): the `focused` look only holds then.
    pub(crate) fn focus_shown(&self) -> bool {
        self.focus_shown
    }

    /// Sets whether the focus is shown (#251).
    pub(crate) fn set_focus_shown(&mut self, shown: bool) {
        self.focus_shown = shown;
    }

    /// Marks the surface stale: the pointer or the focus changed what its nodes show (#143). Its next frame restyles
    /// the nodes it has, without the program.
    pub(crate) fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// Sets the hovered, pressed and focused flags of the drawn nodes from the pointer and the focus, for a change that
    /// paints nothing: the ancestors of a hovered node show it in the tree (#143). Nothing is laid out or painted.
    pub(crate) fn remark(&mut self) {
        if let Some(root) = self.root.as_mut() {
            mark(root, "0", &self.pointer, self.focus.as_deref(), self.focus_shown);
        }
    }

    /// Whether the surface is stale (`mark_stale`) and no frame has drawn it yet.
    pub(crate) fn is_stale(&self) -> bool {
        self.stale
    }

    /// Whether the surface has nodes to draw from: the nodes drawn last, or a frame that was not shown.
    pub(crate) fn has_nodes(&self) -> bool {
        self.root.is_some() || self.unshown.is_some() || self.received.is_some()
    }

    /// Adds the identities of all nodes the surface holds to `out`: those shown, and those that wait for a frame.
    pub(crate) fn identities(&self, out: &mut HashSet<Arc<str>>) {
        for node in [&self.root, &self.unshown, &self.received].into_iter().flatten() {
            crate::identities(node, out);
        }
    }

    /// Marks the pointer and the focus on a snapshot `node`, the paths of the pointer being those of the tree drawn
    /// last (#125).
    fn mark_snapshot(&self, node: &mut Node) {
        let pointer = match &self.root {
            Some(last) => follow(&self.pointer, last, node),
            None => self.pointer.clone(),
        };
        let taken = self.autofocus(node);
        mark(node, "0", &pointer, taken.as_ref().or(self.focus.as_ref()).map(|ident| &**ident), self.focus_shown);
    }

    /// The `TextField` of `node`, the tree of the next frame, that takes the focus because it is new and has `autofocus`
    /// (ADR 0101, point 8): the first in tree order that is not leaving. New is a field without a state, or one that was
    /// leaving in the tree drawn last. The answer holds until `show`, which sets the focus: a frame that is not shown
    /// leaves the focus alone, and the next one finds the same field.
    fn autofocus(&self, node: &Node) -> Option<Arc<str>> {
        fn first(tree: &RenderTree, node: &Node) -> Option<Arc<str>> {
            if node.exiting {
                return None;
            }
            if matches!(node.data.kind, Kind::TextField { autofocus: true, .. }) && tree.is_new_field(&node.ident) {
                return Some(Arc::clone(&node.ident));
            }
            node.children.iter().filter(|child| !child.data.kind.is_own_surface()).find_map(|child| first(tree, child))
        }
        first(self, node)
    }

    /// Whether the `TextField` `ident` of the next frame is new on the surface (`autofocus`).
    fn is_new_field(&self, ident: &str) -> bool {
        !self.fields.contains_key(ident)
            || self.root.as_ref().is_some_and(|root| path_of_ident(root, "0", ident).is_none())
    }

    /// Takes a tree the program committed: the shape of `handed`, with the data it hands over and the data of the old
    /// node
    /// of each other node. The old tree is the one committed before, if no frame was made of it yet, else the frame
    /// that was
    /// not shown, else the one drawn last. The next `frame` shows it.
    pub(crate) fn receive(&mut self, handed: Handed) {
        let waiting = self.received.take();
        let old = waiting.as_ref().or(self.unshown.as_ref()).or(self.root.as_ref());
        let mut finder = Finder { root: old, by_ident: None };
        let matched = old.filter(|old| *old.ident == *handed.ident);
        self.received = Some(finder.build(handed, matched));
    }

    /// `receive`, and the tree that the next `frame` would show, with `touched` set.
    #[cfg(test)]
    fn update(&mut self, handed: Handed) -> Node {
        self.receive(handed);
        let node = self.received.take().expect("a tree was received");
        self.touched = count_touched(self.unshown.as_ref().or(self.root.as_ref()), &node);
        node
    }

    /// Marks, folds, steps the motion of, lays out and paints the tree the program committed (`receive`), or the nodes
    /// the
    /// surface has when nothing was committed since, for a bar at `size` (width, height, scale) logical pixels, at the
    /// time
    /// `now`. Sets `touched`. None when the surface has no nodes (`has_nodes`) or is empty after scaling (E0029). The
    /// frame
    /// is not shown until `show` is called with it, after the backend took it.
    pub(crate) fn frame(
        &mut self,
        size: (f32, f32, f32),
        now: i64,
        fonts: &mut FontSystem,
        measure: &mut Measure,
        background: [u8; 4],
    ) -> Option<Drawn> {
        let received = self.received.take();
        // The motion steps from the frame it saw last: the one not shown, else the one drawn last.
        let last = self.unshown.as_ref().or(self.root.as_ref());
        let mut node = received.or_else(|| last.map(bare))?;
        self.touched = count_touched(last, &node);
        self.mark_snapshot(&mut node);
        resolve(&mut node, style::Inherit::default());
        self.motion.step(&mut node, last, now);
        self.unshown = None;
        self.stale = false;
        self.set_time(now);
        let before = in_view_places(self.root.as_ref());
        self.paint_frame(node, size, 0.0, fonts, measure, background, Some(before)).ok()
    }

    /// The time the shaders of the frame at `now` read (M7-07, ADR 0079): the seconds since the first frame of this
    /// tree, from 0 again after 4096 s, since a `f32` loses its precision; 0 under Reduce Motion.
    fn set_time(&mut self, now: i64) {
        let origin = *self.origin.get_or_insert(now);
        self.time = if self.reduced { 0.0 } else { (now - origin).rem_euclid(4_096_000) as f32 / 1000.0 };
    }

    /// The pictures that the frames painted since the last call need the program to read (ADR 0091).
    pub(crate) fn take_wants(&self) -> Vec<(String, kachel_image::Need)> {
        self.rasters.borrow_mut().take_wants()
    }

    /// Whether the surface keeps drawing, because the shown frame has a shader that reads the time (M7-07).
    pub(crate) fn ticking(&self) -> bool {
        self.ticking
    }

    /// Whether the shown frame has a shader that reads the pointer: a move of the pointer draws it again (M7-07).
    pub(crate) fn reads_pointer(&self) -> bool {
        self.reads_pointer
    }

    /// The layers of the effects of the frame shown last, which a new frame keeps where their content is equal (#174).
    fn shown_effects(&self) -> Vec<Arc<Layer>> {
        self.list.as_ref().map_or_else(Vec::new, DrawList::effect_layers)
    }

    /// The second half of every frame (`frame`, `own_frame`, `finish_child`): the node is laid out at `size` (its last
    /// layout is reused when it holds) and painted on a surface of `background`. Gives the node back when the surface
    /// is empty after scaling (E0029), so that the caller can keep it. `before` is where the shown tree has its `in_view`
    /// elements, for the `in_view` step (#286); None for a popup or a panel that leaves, which has no such step.
    #[allow(clippy::too_many_arguments)]
    fn paint_frame(
        &self,
        mut node: Node,
        size: (f32, f32, f32),
        margin: f32,
        fonts: &mut FontSystem,
        measure: &mut Measure,
        background: [u8; 4],
        before: Option<InViewPlaces>,
    ) -> Result<Drawn, Node> {
        let (width, height, scale) = size;
        let (pass, laid) = lay_out(&mut node, size, fonts, measure, &self.laid, &self.offsets);
        self.place_fields(&mut node, laid.as_ref(), fonts);
        // The `in_view` step (ADR 0100, settled in #286): after the layout, before the painting.
        if let Some(before) = before {
            if let Some(path) = in_view_target(&node, &before) {
                if !show_in(&mut node, &path).is_empty() {
                    set_painted(&mut node, (1.0, 0.0, 0.0));
                }
            }
        }
        if !is_texture_motion(&node) {
            // The surface is the content with `margin` on each side (ADR 0083, point 3); the content is painted at the
            // margin.
            let surface = (width + 2.0 * margin, height + 2.0 * margin);
            let Some(mut painter) = Painter::new(fonts, surface.0 as u32, surface.1 as u32, scale, background) else {
                return Err(node);
            };
            painter.shift(margin, margin);
            painter.set_clock(self.time, self.pointer.at);
            painter.keep_effects(self.shown_effects());
            paint_with(&node, &mut painter, &mut self.rasters.borrow_mut());
            self.rasters.borrow_mut().finish_frame();
            let list = painter.finish();
            return Ok(Drawn { node, list, laid, pass, size, layer: None, texture: TextureUse::None });
        }
        // The panel moves as a texture (M7-05): its content is painted once, at rest and at full opacity, and the
        // surface shows that layer at the translate of the panel, blended with its opacity.
        // The content is painted at rest (`content_list`), so the pointer is less the slide of the panel (M7-07).
        let slide = node.folded.as_ref().map_or([0.0, 0.0], |folded| folded.computed.translate);
        let pointer = self.pointer.at.map(|(x, y)| (x - slide[0], y - slide[1]));
        let kept = self.layer.as_ref().map_or_else(Vec::new, |layer| layer.list.effect_layers());
        let mut rasters = self.rasters.borrow_mut();
        let Some(content) = content_list(&mut node, fonts, size, (self.time, pointer), kept, &mut rasters) else {
            return Err(node);
        };
        rasters.finish_frame();
        let (offset, opacity) = {
            let folded = node.folded.as_ref().expect("a panel that moves as a texture is laid out");
            let [x, y] = folded.computed.translate;
            ([(x * scale).round() as i32, (y * scale).round() as i32], folded.computed.opacity)
        };
        let (layer, texture) = match &self.layer {
            Some(kept) if kept.list == content => (Arc::clone(kept), TextureUse::Moved),
            _ => (Arc::new(Layer { list: content }), TextureUse::Drawn),
        };
        let Some(mut painter) = Painter::new(fonts, width as u32, height as u32, scale, background) else {
            return Err(node);
        };
        painter.layer(Arc::clone(&layer), offset, opacity);
        let list = painter.finish();
        Ok(Drawn { node, list, laid, pass, size, layer: Some(layer), texture })
    }

    /// The nodes of a frame that the program does not hand over (#143): a restyle takes the nodes of the last tree
    /// bare, marks them, and folds and steps them as `frame` does; a motion advances the nodes of the last tree in
    /// place. Sets `touched` to 0. None when the surface has no nodes (`has_nodes`).
    fn own_nodes(&mut self, reason: Reason, now: i64) -> Option<Node> {
        self.stale = false;
        self.touched = 0;
        match reason {
            Reason::Restyle => {
                let mut node = bare(self.unshown.as_ref().or(self.root.as_ref())?);
                self.mark_snapshot(&mut node);
                resolve(&mut node, style::Inherit::default());
                let last = self.unshown.as_ref().or(self.root.as_ref());
                self.motion.step(&mut node, last, now);
                self.unshown = None;
                Some(node)
            }
            // The nodes stand still for a time shader: no run is there to step (`advance_nodes` steps none).
            Reason::Motion | Reason::Time => self.advance_nodes(now),
        }
    }

    /// Draws the surface for `reason` without the program (#143): its own nodes are laid out and painted at `size`.
    /// None when the surface has no nodes, or when it is empty after scaling (E0029).
    pub(crate) fn own_frame(
        &mut self,
        reason: Reason,
        size: (f32, f32, f32),
        now: i64,
        fonts: &mut FontSystem,
        measure: &mut Measure,
        background: [u8; 4],
    ) -> Option<Drawn> {
        self.set_time(now);
        // Read first: a motion takes the shown nodes out and moves them in place (`advance_nodes`).
        let before = in_view_places(self.root.as_ref());
        let node = self.own_nodes(reason, now)?;
        self.paint_frame(node, size, 0.0, fonts, measure, background, Some(before))
            .map_err(|node| self.not_shown(node))
            .ok()
    }

    /// Lays out the nodes of a surface that is not drawn, which has a run in a popup or a panel of it (#143): the run
    /// of the popup or panel is the one the parent has to know for the ghost that starts from it. Nothing is painted.
    pub(crate) fn advance_unseen(
        &mut self,
        size: (f32, f32, f32),
        now: i64,
        fonts: &mut FontSystem,
        measure: &mut Measure,
    ) {
        let Some(mut node) = self.advance_nodes(now) else {
            return;
        };
        let (pass, laid) = lay_out(&mut node, size, fonts, measure, &self.laid, &self.offsets);
        self.place_fields(&mut node, laid.as_ref(), fonts);
        if let Some(taken) = self.autofocus(&node) {
            self.focus = Some(taken);
        }
        self.root = Some(node);
        self.pass = pass;
        if let Some(laid) = laid {
            self.laid = laid;
        }
        self.keep_offsets();
        self.keep_fields();
    }

    /// Records that the surface was not drawn and its nodes did not change (#143): its last layout still holds.
    pub(crate) fn rest(&mut self) {
        self.pass = LayoutPass::Reused;
    }

    /// The first half of a popup or a panel's frame (#125, #143): its nodes are stepped by its motion, and laid out and
    /// painted by `finish_child`. `node` is the tree the program handed over for the child, if it did. Without one, the
    /// child's own nodes are drawn again (`own_nodes`): a restyle when it is stale, else a motion. `exit` is set when
    /// the child or a node above it leaves: its last tree then leaves with the values of `exit`. None when there are no
    /// nodes to draw from; the program hands them over again.
    pub(crate) fn begin_child(&mut self, node: Option<Node>, exit: Option<Exit>, now: i64) -> Option<Node> {
        self.child_in_view = in_view_places(self.root.as_ref());
        // The shaders of the child read the time of this frame, also when its nodes are drawn again from its own (#414).
        self.set_time(now);
        if let Some(exit) = exit {
            if let Some(mut shown) = self.root.take() {
                if let Some(runs) = exit.runs {
                    self.motion.leave(&shown.ident, runs);
                }
                shown.folded = exit.folded;
                shown.animations = exit.animations;
                shown.paint_shown = exit.paint_shown;
                shown.paint_run = exit.paint_run;
                shown.effect_shown = exit.effect_shown;
                shown.exiting = true;
                self.touched = 0;
                self.stale = false;
                return Some(shown);
            }
        }
        match node {
            Some(mut node) => {
                self.touched = count_touched(self.root.as_ref(), &node);
                self.mark_snapshot(&mut node);
                resolve(&mut node, style::Inherit::default());
                let last = self.unshown.as_ref().or(self.root.as_ref());
                self.motion.step(&mut node, last, now);
                self.unshown = None;
                self.stale = false;
                Some(node)
            }
            None => {
                let reason = if self.stale { Reason::Restyle } else { Reason::Motion };
                self.own_nodes(reason, now)
            }
        }
    }

    /// The second half of a popup or a panel's frame, at its `size` (width, height, scale) (#125): laid out with the
    /// values its motion shows, and painted on a transparent surface. The surface is the content with `margin` on each
    /// side (ADR 0083). None when the surface is empty after scaling (E0029); the node is kept then.
    pub(crate) fn finish_child(
        &mut self,
        node: Node,
        size: (f32, f32, f32),
        margin: f32,
        fonts: &mut FontSystem,
        measure: &mut Measure,
    ) -> Option<Drawn> {
        // A child that leaves keeps what it shows.
        let before = std::mem::take(&mut self.child_in_view);
        let before = (!node.exiting).then_some(before);
        match self.paint_frame(node, size, margin, fonts, measure, [0, 0, 0, 0], before) {
            Ok(drawn) => Some(drawn),
            Err(node) => {
                self.not_shown(node);
                None
            }
        }
    }

    /// Whether `drawn` shows what the surface shows: its list and size are those of the last frame and no motion runs.
    /// A
    /// panel that leaves is always presented: its run is its parent's, and a paced backend answers only a present
    /// (#128).
    pub(crate) fn unchanged(&self, drawn: &Drawn) -> bool {
        !drawn.node.exiting
            && !self.motion.is_running()
            && self.laid.is_at(drawn.size)
            && self.list.as_ref() == Some(&drawn.list)
    }

    /// Takes the nodes out to move their runs in place with `Motion::advance` (ADR 0078): the frame that was not shown,
    /// else the one drawn last. The drawn tree is dropped with the frame that was not shown, which it is the older root
    /// of. The paths of the pointer are those of the drawn tree: they are placed again when a ghost goes, or when the
    /// nodes
    /// are those of the frame that was not shown. The caller gives the nodes back with `show` or `not_shown`.
    pub(crate) fn advance_nodes(&mut self, now: i64) -> Option<Node> {
        let unshown = self.unshown.take();
        let other_tree = unshown.is_some();
        let names = match &self.root {
            Some(old) if other_tree || self.motion.has_ghosts() => Some(named(&self.pointer, old)),
            _ => None,
        };
        let drawn = self.root.take();
        let mut node = unshown.or(drawn)?;
        let ghost_left = self.motion.advance(&mut node, now);
        if let (true, Some(names)) = (other_tree || ghost_left, names) {
            self.pointer = placed(&names, &node);
        }
        Some(node)
    }

    /// Records a frame that the backend did not take: the program does not hand its nodes over again, so the next frame
    /// is made from them (`update`). The surface stays stale, so that it is drawn again (#143). When `advance_nodes`
    /// has taken the drawn tree out, they take its place; a surface that has shown no frame yet still has no drawn
    /// tree.
    pub(crate) fn not_shown(&mut self, node: Node) {
        self.stale = true;
        if self.root.is_none() && self.list.is_some() {
            self.root = Some(node);
        } else {
            self.unshown = Some(node);
        }
    }

    /// Sets the offset of the `Scroll` with the identity `ident` (ADR 0100, point 2), limited to its extent. The shown
    /// tree moves at once (`set_painted`, no layout), so the hits, the popups' anchors and the hover are right before
    /// the next frame; the next frame paints it.
    pub(crate) fn set_offset(&mut self, ident: &Arc<str>, offset: f32) {
        let mut applied = offset;
        if let Some(root) = self.root.as_mut() {
            if let Some(limited) = set_scroll(root, ident, offset) {
                applied = limited;
                set_painted(root, (1.0, 0.0, 0.0));
            }
        }
        self.offsets.insert(Arc::clone(ident), applied);
        self.mark_stale();
    }

    /// The state of the `TextField`s of the shown tree, by identity (ADR 0101, point 4): a hot reload carries them.
    pub(crate) fn fields(&self) -> Fields {
        self.fields.clone()
    }

    /// Gives the tree the state of the `TextField`s of the tree it replaces. No answer is pending in them any more: the
    /// new program does not answer an edit of the old one (ADR 0101, point 4).
    pub(crate) fn with_fields(mut self, fields: Fields) -> RenderTree {
        self.fields =
            fields.into_iter().map(|(ident, field)| (ident, field::Field { pending: false, ..field })).collect();
        self
    }

    /// The state of the `TextField` with the identity `ident`, as the render side keeps it.
    pub(crate) fn field(&self, ident: &str) -> Option<&field::Field> {
        self.fields.get(ident)
    }

    /// Applies `edit` to the `TextField` `ident` (ADR 0101, point 5): the text it shows changes at once, and the
    /// surface is drawn again from its nodes. Gives whether the text changed and the text. None when there is no such
    /// field.
    pub(crate) fn edit_field(&mut self, ident: &str, edit: &FieldEdit) -> Option<(bool, Arc<str>)> {
        let field = self.fields.get_mut(ident)?;
        let before = (field.cursor, field.anchor);
        let changed = field.apply(edit);
        let text = Arc::clone(&field.text);
        if changed || (field.cursor, field.anchor) != before {
            self.mark_stale();
        }
        Some((changed, text))
    }

    /// Moves the cursor of the `TextField` `ident` to the end of its text.
    pub(crate) fn field_to_end(&mut self, ident: &str) {
        if self.fields.get_mut(ident).map(field::Field::move_to_end).is_some() {
            self.mark_stale();
        }
    }

    /// Places the cursor of the `TextField` `ident` at `cursor` (a press places it, ADR 0101, #254), with the anchor
    /// there too: no selection.
    pub(crate) fn set_field_cursor(&mut self, ident: &str, cursor: usize) {
        self.set_field_selection(ident, cursor, cursor);
    }

    /// Moves the cursor of the `TextField` `ident` to `cursor` and keeps the anchor: the drag of a selection (#255).
    pub(crate) fn drag_field_cursor(&mut self, ident: &str, cursor: usize) {
        if let Some(anchor) = self.fields.get(ident).map(|field| field.anchor) {
            self.set_field_selection(ident, anchor, cursor);
        }
    }

    /// Selects the text of the `TextField` `ident` from `anchor` to `cursor`: a double click selects a word (#255). The
    /// surface is drawn again when it changed.
    pub(crate) fn set_field_selection(&mut self, ident: &str, anchor: usize, cursor: usize) {
        if let Some(field) = self.fields.get_mut(ident) {
            if field.select(anchor, cursor) {
                self.mark_stale();
            }
        }
    }

    /// The text that the program gave the `TextField` `ident` in the newest tree (ADR 0101, point 5): the tree
    /// committed and not drawn yet, else the one not shown, else the one drawn. None when no such tree holds the field.
    pub(crate) fn program_text(&self, ident: &str) -> Option<String> {
        let newest = self.received.as_ref().or(self.unshown.as_ref()).or(self.root.as_ref());
        newest.and_then(|node| text_of(node, ident))
    }

    /// The program answered the last edit of the `TextField` `ident` with `text` (ADR 0101, point 5): the field shows
    /// that text, whatever the program did with the edit.
    pub(crate) fn answer_field(&mut self, ident: &str, text: &str) {
        if self.fields.get_mut(ident).map(|field| field.answer(text)).is_some() {
            self.mark_stale();
        }
    }

    /// Places the state of the `TextField`s of `node`, which `lay_out` has laid out (`field::place`). Nothing is walked
    /// when the tree has no field and the render side keeps none.
    fn place_fields(&self, node: &mut Node, laid: Option<&Laid>, fonts: &mut FontSystem) {
        if self.fields.is_empty() && !laid.unwrap_or(&self.laid).has_field() {
            return;
        }
        let taken = self.autofocus(node);
        field::place(node, &self.fields, taken.as_deref(), fonts);
    }

    /// Rebuilds the state of the `TextField`s from the shown tree (ADR 0101, point 4): each field that is there, the
    /// leaving ones too. A tree with no field and no state is not walked.
    fn keep_fields(&mut self) {
        if self.fields.is_empty() && !self.laid.has_field() {
            return;
        }
        let mut fields = Fields::new();
        if let Some(root) = &self.root {
            field_states(root, &mut fields);
        }
        self.fields = fields;
    }

    /// Scrolls at the point (x, y) by the way `way` in logical pixels, positive towards the end (ADR 0100, point 6). The
    /// `Scroll`s on the way from the topmost node there up to the root are asked, innermost first: the first that can
    /// still move on its own axis in that direction takes all of it, limited to its range, and nothing goes on to the
    /// next one. Gives the path of the node that moved and its new offset. See `wheel` for the nodes with `on_wheel`.
    #[cfg(test)]
    pub(crate) fn scroll(&mut self, at: (f32, f32), way: (f32, f32)) -> Option<(String, f32)> {
        match self.wheel(at, way)? {
            WheelTaker::Scroll(path, offset) => Some((path, offset)),
            WheelTaker::Handler(_) => None,
        }
    }

    /// Gives the wheel of `way` at (x, y) to the first node on the way from the topmost node there up to the root that takes
    /// it (ADR 0100, point 6; ADR 0109): a `Scroll` that can still move on its own axis, which moves, or a node with an
    /// `on_wheel`, which is named and moves nothing. The rule for the `Scroll`s is that of `scroll`: `dy` moves the vertical
    /// ones, and a horizontal one takes `dy` only when `dx` is 0 and no vertical one is under the point. A leaving node takes
    /// nothing. None when no node takes the way.
    pub(crate) fn wheel(&mut self, at: (f32, f32), way: (f32, f32)) -> Option<WheelTaker> {
        let root = self.root.as_ref()?;
        let mut found = None;
        topmost(root, "0", at.0, at.1, &mut found);
        let under: Vec<String> = chain(&found?);
        let nodes: Vec<(String, &Node)> =
            under.iter().filter_map(|path| node_at(root, path).map(|node| (path.clone(), node))).collect();
        let vertical_under = nodes
            .iter()
            .any(|(_, node)| matches!(node.data.kind, Kind::Scroll { horizontal: false }) && node.scroll.is_some());
        let target = nodes.iter().rev().find_map(|(path, node)| {
            let (Kind::Scroll { horizontal }, Some(scroll)) = (&node.data.kind, node.scroll) else {
                return (node.data.handlers.wheel && !node.exiting).then(|| (path.clone(), None));
            };
            if node.exiting {
                return None;
            }
            let along = match (horizontal, way.0 != 0.0, vertical_under) {
                (true, true, _) => way.0,
                (true, false, false) => way.1,
                (true, false, true) => 0.0,
                (false, _, _) => way.1,
            };
            let start = self.offsets.get(&node.ident).copied().unwrap_or(0.0);
            let max = (scroll.content - scroll.visible).max(0.0);
            moves_along(start, max, along)
                .then(|| (path.clone(), Arc::clone(&node.ident), (start + along).clamp(0.0, max)))
                .map(|(path, ident, offset)| (path, Some((ident, offset))))
        });
        match target? {
            (path, Some((ident, offset))) => {
                self.set_offset(&ident, offset);
                Some(WheelTaker::Scroll(path, self.offsets.get(&ident).copied().unwrap_or(offset)))
            }
            (path, None) => Some(WheelTaker::Handler(path)),
        }
    }

    /// The path of the `Scroll` that takes `key` (ADR 0100, point 6, #253): from the node at `focus` upwards, the
    /// innermost one that can still move that way. Without a focus, or with a focus in no `Scroll`, the first one in
    /// tree order that can. A leaving `Scroll` takes nothing.
    pub(crate) fn scroll_key_taker(&self, focus: Option<&str>, key: ScrollKey) -> Option<String> {
        let root = self.root.as_ref()?;
        let takes = |path: &str| -> bool {
            let Some(node) = node_at(root, path).filter(|node| !node.exiting) else {
                return false;
            };
            let (Kind::Scroll { horizontal }, Some(scroll)) = (&node.data.kind, node.scroll) else {
                return false;
            };
            let start = self.offsets.get(&node.ident).copied().unwrap_or(0.0);
            let max = (scroll.content - scroll.visible).max(0.0);
            key.takes_axis(*horizontal) && moves_along(start, max, key.along(scroll.visible))
        };
        let is_scroll =
            |path: &str| node_at(root, path).is_some_and(|node| matches!(node.data.kind, Kind::Scroll { .. }));
        let within: Vec<String> =
            focus.map(chain).unwrap_or_default().into_iter().rev().filter(|p| is_scroll(p)).collect();
        if focus.is_some() && !within.is_empty() {
            return within.into_iter().find(|path| takes(path));
        }
        let mut all = Vec::new();
        scroll_paths(root, "0", &mut all);
        all.into_iter().find(|path| takes(path))
    }

    /// Moves the `Scroll` that takes `key` from the focus (`scroll_key_taker`) by the step of the key, as a wheel moves
    /// a `Scroll` (`set_offset` limits it). Gives the path of the `Scroll` that moved and its new offset, or None when
    /// none can.
    pub(crate) fn scroll_by_key(&mut self, focus: Option<&str>, key: ScrollKey) -> Option<(String, f32)> {
        let path = self.scroll_key_taker(focus, key)?;
        let node = node_at(self.root.as_ref()?, &path)?;
        let (ident, visible) = (Arc::clone(&node.ident), node.scroll?.visible);
        let start = self.offsets.get(&ident).copied().unwrap_or(0.0);
        self.set_offset(&ident, start + key.along(visible));
        Some((path, self.offsets.get(&ident).copied().unwrap_or(start)))
    }

    /// Scrolls the `Scroll`s above the node at `path` so that its box is shown (ADR 0100, point 8, #253): innermost
    /// first, each by the least way on its axis (`show_in`). Gives the `Scroll`s that moved, innermost first, with their
    /// new offsets.
    pub(crate) fn scroll_into_view(&mut self, path: &str) -> Vec<(String, f32)> {
        let Some(root) = self.root.as_mut() else {
            return Vec::new();
        };
        let moved = show_in(root, path);
        if moved.is_empty() {
            return Vec::new();
        }
        set_painted(root, (1.0, 0.0, 0.0));
        for (_, ident, after) in &moved {
            self.offsets.insert(Arc::clone(ident), *after);
        }
        self.mark_stale();
        moved.into_iter().map(|(path, _, after)| (path, after)).collect()
    }

    /// Rebuilds the offsets from the shown tree (ADR 0100, point 2): the limited offset of each `Scroll` that is there,
    /// the leaving ones too. A tree with no `Scroll` and no offsets is not walked.
    fn keep_offsets(&mut self) {
        if self.offsets.is_empty() && !self.laid.has_scroll() {
            return;
        }
        let mut offsets = Offsets::new();
        if let Some(root) = &self.root {
            scroll_offsets(root, &mut offsets);
        }
        self.offsets = offsets;
    }

    /// Records a frame that was shown, and moves the paths of the pointer to its tree (#125).
    pub(crate) fn show(&mut self, drawn: Drawn) {
        if let Some(last) = &self.root {
            self.pointer = follow(&self.pointer, last, &drawn.node);
        }
        // Asked before the tree and the states are replaced: they tell which field is new.
        if let Some(taken) = self.autofocus(&drawn.node) {
            self.focus = Some(taken);
            self.focus_left = None;
        }
        let last = self.root.replace(drawn.node);
        self.unshown = None;
        // A focused node that is gone from the shown tree, or leaves it, loses the focus for good (#251): a node that comes
        // back with the same identity does not get it. Its place stays, for the next Tab (#270).
        if let (Some(focus), Some(root)) = (&self.focus, &self.root) {
            if path_of_ident(root, "0", focus).is_none() {
                self.focus_left = last.as_ref().and_then(|last| path_of_ident(last, "0", focus));
                self.focus = None;
                self.focus_shown = false;
            }
        }
        self.ticking = !self.reduced && (drawn.list.draws_time() || self.rasters.borrow().stretched());
        self.reads_pointer = drawn.list.draws_pointer();
        self.list = Some(drawn.list);
        if let Some(laid) = drawn.laid {
            self.laid = laid;
        }
        self.pass = drawn.pass;
        self.keep_offsets();
        self.keep_fields();
        self.layer = drawn.layer;
        self.texture = drawn.texture;
    }
}

/// Sets the offset of the `Scroll` with the identity `ident` in the shown tree, limited to its extent, and gives the
/// limited offset. None when the tree has no such `Scroll`.
fn set_scroll(node: &mut Node, ident: &str, offset: f32) -> Option<f32> {
    if &*node.ident == ident {
        let scroll = node.scroll.as_mut()?;
        let limited = offset.clamp(0.0, (scroll.content - scroll.visible).max(0.0));
        scroll.offset = limited;
        return Some(limited);
    }
    node.children.iter_mut().find_map(|child| set_scroll(child, ident, offset))
}

/// Moves the `Scroll`s above the node at `path` in `root` so that its box is shown (ADR 0100, point 8, #253): innermost
/// first, each by the least way on its axis. A box longer than the visible part is shown from its start. The places are
/// those the node has after the inner `Scroll`s moved, and the limits are those of `set_scroll`. Gives the path, the
/// identity and the new offset of each `Scroll` that moved, innermost first.
fn show_in(root: &mut Node, path: &str) -> Vec<(String, Arc<str>, f32)> {
    let mut moved = Vec::new();
    for (scroll_path, ident, horizontal) in scrolls_above(root, path) {
        let (Some(scroll), Some(target)) = (node_at(root, &scroll_path).and_then(|n| n.scroll), node_at(root, path))
        else {
            break;
        };
        let window = shown_start(root, &scroll_path, horizontal);
        let start = shown_start(root, path, horizontal);
        let len = along(target.bounds, horizontal);
        let end = window + scroll.visible;
        let before = scroll.offset;
        let delta = if len > scroll.visible || start < window {
            start - window
        } else if start + len > end {
            start + len - end
        } else {
            0.0
        };
        if delta == 0.0 {
            continue;
        }
        let after = set_scroll(root, &ident, before + delta).unwrap_or(before);
        if after != before {
            moved.push((scroll_path, ident, after));
        }
    }
    moved
}

/// The `Scroll`s above the node at `path` that are not leaving, innermost first, with their identity and axis.
fn scrolls_above(root: &Node, path: &str) -> Vec<(String, Arc<str>, bool)> {
    chain(path)
        .into_iter()
        .filter(|p| p != path)
        .rev()
        .filter_map(|p| {
            let node = node_at(root, &p).filter(|node| !node.exiting)?;
            match (&node.data.kind, node.scroll) {
                (Kind::Scroll { horizontal }, Some(_)) => Some((p, Arc::clone(&node.ident), *horizontal)),
                _ => None,
            }
        })
        .collect()
}

/// The place of an `in_view` element in the content of its innermost `Scroll` (#286): its layout box less the origin of
/// that `Scroll`, with its size. The offset of the `Scroll` is not part of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Calls `visit` with the path, the node and the place (None without a `Scroll` above) of each node with `in_view` that
/// is not leaving, in tree order (#286). `origin` is the layout origin of the innermost `Scroll` above `node`.
fn each_in_view(
    node: &Node,
    path: &mut String,
    origin: Option<(f32, f32)>,
    visit: &mut impl FnMut(&str, &Node, Option<Place>),
) {
    if node.exiting {
        return;
    }
    if node.data.handlers.in_view {
        let place = origin.map(|(x, y)| Place {
            x: node.bounds.x - x,
            y: node.bounds.y - y,
            w: node.bounds.w,
            h: node.bounds.h,
        });
        visit(path, node, place);
    }
    let inner = match (&node.data.kind, node.scroll) {
        (Kind::Scroll { .. }, Some(_)) => Some((node.bounds.x, node.bounds.y)),
        _ => origin,
    };
    for (i, child) in node.children.iter().enumerate() {
        let len = path.len();
        path.push('/');
        path.push_str(&i.to_string());
        each_in_view(child, path, inner, visit);
        path.truncate(len);
    }
}

/// The places of the `in_view` elements of a tree, by identity (#286): None for one without a `Scroll` above it.
type InViewPlaces = HashMap<Arc<str>, Option<Place>>;

/// The places of the `in_view` elements of the shown tree `root` (#286), none when no tree is shown.
fn in_view_places(root: Option<&Node>) -> InViewPlaces {
    let mut places = HashMap::new();
    if let Some(root) = root {
        each_in_view(root, &mut "0".to_string(), None, &mut |_, node, place| {
            places.insert(Arc::clone(&node.ident), place);
        });
    }
    places
}

/// The path of the `in_view` element that a frame scrolls into view (ADR 0100, settled in #286), if any: the first in tree
/// order of those that are new as such. An element is new when it was not `in_view` in the shown tree, whose places are
/// `before`, when it did not exist there, or when its place in the content of its innermost `Scroll` or its size changed.
/// Elements without a `Scroll` above them are never new. A leaving element does not count.
fn in_view_target(node: &Node, before: &InViewPlaces) -> Option<String> {
    let mut target = None;
    each_in_view(node, &mut "0".to_string(), None, &mut |path, node, place| {
        if target.is_none() && place.is_some() && before.get(&node.ident) != Some(&place) {
            target = Some(path.to_string());
        }
    });
    target
}

/// Whether an offset `start`, in 0..=`max`, moves by `along` (ADR 0100, point 6): only towards the part that is not
/// shown yet.
fn moves_along(start: f32, max: f32, along: f32) -> bool {
    (along > 0.0 && start < max) || (along < 0.0 && start > 0.0)
}

/// The length of `bounds` along the axis of a `Scroll`.
fn along(bounds: Bounds, horizontal: bool) -> f32 {
    if horizontal {
        bounds.w
    } else {
        bounds.h
    }
}

/// The start of the box at `path` on an axis, as it is shown: its layout start less the offsets of the `Scroll`s above
/// it on that axis, before the transforms (ADR 0100, point 3). A `Scroll` shows its own start unmoved by its own
/// offset.
fn shown_start(root: &Node, path: &str, horizontal: bool) -> f32 {
    let Some(node) = node_at(root, path) else {
        return 0.0;
    };
    let shift: f32 = chain(path)
        .into_iter()
        .filter(|p| p != path)
        .filter_map(|p| node_at(root, &p))
        .filter_map(|n| match (&n.data.kind, n.scroll) {
            (Kind::Scroll { horizontal: h }, Some(scroll)) if *h == horizontal => Some(scroll.offset),
            _ => None,
        })
        .sum();
    let start = if horizontal { node.bounds.x } else { node.bounds.y };
    start - shift
}

/// The paths of the `Scroll`s of `node` in tree order, `path` being the path of `node`.
fn scroll_paths(node: &Node, path: &str, out: &mut Vec<String>) {
    if matches!(node.data.kind, Kind::Scroll { .. }) {
        out.push(path.to_string());
    }
    for (i, child) in node.children.iter().enumerate() {
        scroll_paths(child, &format!("{path}/{i}"), out);
    }
}

/// A key that scrolls a `Scroll` (ADR 0100, point 6, #253), as `scroll_key` reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ScrollKey {
    /// The axis the key moves along: `Some(horizontal)` for an arrow, None for the keys that take the axis of the
    /// `Scroll`.
    horizontal: Option<bool>,
    /// -1 towards the start, 1 towards the end.
    dir: f32,
    step: KeyStep,
}

/// How far a key scrolls: a line, a page, or to the ends.
#[derive(Clone, Copy, Debug, PartialEq)]
enum KeyStep {
    Line,
    Page,
    Ends,
}

/// The key `name` as a scroll, if it is one (ADR 0100, point 6): the arrows, Page Up and Page Down, Home and End, and
/// their keypad names (`KP_`).
pub(crate) fn scroll_key(name: &str) -> Option<ScrollKey> {
    let name = name.strip_prefix("KP_").unwrap_or(name);
    let (horizontal, dir, step) = match name {
        "Up" => (Some(false), -1.0, KeyStep::Line),
        "Down" => (Some(false), 1.0, KeyStep::Line),
        "Left" => (Some(true), -1.0, KeyStep::Line),
        "Right" => (Some(true), 1.0, KeyStep::Line),
        "Prior" => (None, -1.0, KeyStep::Page),
        "Next" => (None, 1.0, KeyStep::Page),
        "Home" => (None, -1.0, KeyStep::Ends),
        "End" => (None, 1.0, KeyStep::Ends),
        _ => return None,
    };
    Some(ScrollKey { horizontal, dir, step })
}

impl ScrollKey {
    /// The way the key makes along a `Scroll` of `visible` px: a line is 48 px, a page is 90 % of the visible part, and
    /// the ends are as far as the content goes (infinite; `set_offset` limits it).
    fn along(self, visible: f32) -> f32 {
        match self.step {
            KeyStep::Line => self.dir * 48.0,
            KeyStep::Page => self.dir * visible * 0.9,
            KeyStep::Ends => self.dir * f32::INFINITY,
        }
    }

    /// Whether a `Scroll` of the axis `horizontal` takes the key.
    fn takes_axis(self, horizontal: bool) -> bool {
        self.horizontal.is_none_or(|axis| axis == horizontal)
    }
}

/// The state of the `TextField`s of `node`, by identity (`keep_fields`): the state each field has when it is shown.
fn field_states(node: &Node, out: &mut Fields) {
    if let Some(state) = &node.field {
        out.insert(Arc::clone(&node.ident), state.clone());
    }
    for child in &node.children {
        field_states(child, out);
    }
}

/// The text the `TextField` with the identity `ident` in `node` shows as the program has it, if there is such a field.
fn text_of(node: &Node, ident: &str) -> Option<String> {
    if &*node.ident == ident {
        return match &node.data.kind {
            Kind::TextField { text, .. } => Some(text.clone()),
            _ => None,
        };
    }
    node.children.iter().find_map(|child| text_of(child, ident))
}

/// The offsets of the `Scroll`s of `node`, by identity (`keep_offsets`). A leaving one keeps its offset until it is gone:
/// its ghost is laid out on every frame, and its content must not jump back to the start while it fades.
fn scroll_offsets(node: &Node, out: &mut Offsets) {
    if let Some(scroll) = node.scroll {
        out.insert(Arc::clone(&node.ident), scroll.offset);
    }
    for child in &node.children {
        scroll_offsets(child, out);
    }
}

/// The nodes of `node` as the program hands them over, without the ghosts (the leaving nodes) and without the values of
/// a frame: the identities and the data of the nodes. A restyle is drawn from them (`own_nodes`).
fn bare(node: &Node) -> Node {
    let children = node.children.iter().filter(|child| !child.exiting).map(bare).collect();
    Node::new(node.ident.clone(), Arc::clone(&node.data), children).born(node.birth)
}

/// Whether a change from `before` to `after` restyles the nodes: a node whose hovered or pressed state changes and
/// whose style has a modifier (a node without one looks the same). A change that restyles nothing schedules no frame.
pub(crate) fn restyles(node: &Node, path: &str, before: &Pointer, after: &Pointer) -> bool {
    let hover_changed = has(&before.hovered, path) != has(&after.hovered, path);
    let press_changed = (before.pressed.as_deref() == Some(path)) != (after.pressed.as_deref() == Some(path));
    if (hover_changed || press_changed) && style::node_has_modifier(node, None) {
        return true;
    }
    node.children.iter().enumerate().any(|(i, child)| restyles(child, &format!("{path}/{i}"), before, after))
}

/// The old nodes that a frame matches its new nodes against (ADR 0078): the child at the same index of the matched old
/// parent first, else the old node with the same identity, found in a map of the old tree that is built on the first
/// miss.
struct Finder<'o> {
    /// The old tree: the frame that was not shown, else the one drawn last.
    root: Option<&'o Node>,
    by_ident: Option<HashMap<Arc<str>, &'o Node>>,
}

impl<'o> Finder<'o> {
    /// The new node of `handed`, whose old node is `old` (`None` for a node that is new), with its children.
    fn build(&mut self, handed: Handed, old: Option<&'o Node>) -> Node {
        let data = match (handed.data, old) {
            (Some(data), _) => data,
            (None, Some(old)) => Arc::clone(&old.data),
            (None, None) => unreachable!("a node that was not handed over"),
        };
        let mut children = Vec::with_capacity(handed.children.len());
        for (index, child) in handed.children.into_iter().enumerate() {
            let matched = self.child(old, index, &child.ident);
            children.push(self.build(child, matched));
        }
        Node::new(handed.ident, data, children).born(handed.birth)
    }

    /// The old node of the child with the identity `ident` at `index` of the old node `parent`, if there is one.
    fn child(&mut self, parent: Option<&'o Node>, index: usize, ident: &str) -> Option<&'o Node> {
        if let Some(child) = parent.and_then(|parent| parent.children.get(index)) {
            if &*child.ident == ident && !child.exiting {
                return Some(child);
            }
        }
        let root = self.root?;
        let by_ident = self.by_ident.get_or_insert_with(|| {
            let mut map = HashMap::new();
            index_nodes(root, &mut map);
            map
        });
        by_ident.get(ident).copied()
    }
}

/// The nodes of `node` by identity, leaving out a leaving node with what is below it (a ghost is not a node of the
/// program).
fn index_nodes<'o>(node: &'o Node, out: &mut HashMap<Arc<str>, &'o Node>) {
    if node.exiting {
        return;
    }
    out.insert(node.ident.clone(), node);
    for child in &node.children {
        index_nodes(child, out);
    }
}

/// The nodes a frame touched (`touched`), against the old tree `old`: a new node with no old node, a node whose data
/// differs from its old one, and an old node that the new tree lacks. A popup or a panel below the root and a leaving
/// node
/// with what is below it are not counted on either side. With no old tree every new node counts.
fn count_touched(old: Option<&Node>, new: &Node) -> usize {
    let mut old_nodes = HashMap::new();
    if let Some(old) = old {
        collect_counted(old, true, &mut old_nodes);
    }
    let mut count = 0;
    count_new(new, true, &mut old_nodes, &mut count);
    count + old_nodes.len()
}

/// The counted nodes of `node` (see `count_touched`), by identity.
fn collect_counted<'o>(node: &'o Node, root: bool, out: &mut HashMap<Arc<str>, &'o Node>) {
    if node.exiting || (!root && node.data.kind.is_own_surface()) {
        return;
    }
    out.insert(node.ident.clone(), node);
    for child in &node.children {
        collect_counted(child, false, out);
    }
}

/// Counts the nodes of `new` that are touched against `old`, and takes the old nodes they match out of `old`.
fn count_new(new: &Node, root: bool, old: &mut HashMap<Arc<str>, &Node>, count: &mut usize) {
    if new.exiting || (!root && new.data.kind.is_own_surface()) {
        return;
    }
    match old.remove(&new.ident) {
        None => *count += 1,
        Some(prev) => {
            if !Arc::ptr_eq(&prev.data, &new.data) && *prev.data != *new.data {
                *count += 1;
            }
        }
    }
    for child in &new.children {
        count_new(child, false, old, count);
    }
}

/// The node at an index path from the surface root: `0` is the root, `0/2/1` the first child of the third child of the
/// root's child 0 (the indices of the scene JSON, ADR 0031). None when the path is not a node of the tree.
pub(crate) fn node_at<'n>(root: &'n Node, path: &str) -> Option<&'n Node> {
    let mut parts = path.split('/');
    if parts.next() != Some("0") {
        return None;
    }
    parts.try_fold(root, |node, part| node.children.get(part.parse::<usize>().ok()?))
}

/// The node that takes a wheel: a `Scroll` that moved, with its path and new offset, or a node with an `on_wheel`, with its
/// path (ADR 0109).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum WheelTaker {
    Scroll(String, f32),
    Handler(String),
}

/// The pointer of a surface (SPEC 11.4, ADR 0033 point 5): its last position, the paths of the hovered nodes (the
/// topmost node under the pointer and its ancestors, from the root) and the path of the pressed node. The surface
/// session keeps it; program code cannot read it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Pointer {
    pub(crate) at: Option<(f32, f32)>,
    pub(crate) hovered: Vec<String>,
    pub(crate) pressed: Option<String>,
}

/// The topmost node at (x, y) that has an `on_click` handler, as its index path. Paint order is the tree's pre-order,
/// so the last match is the topmost one (ADR 0031). The handler is the program's: the caller takes it from the facts of
/// the node (#142).
pub(crate) fn hit(node: &Node, path: &str, x: f32, y: f32, found: &mut Option<String>) {
    if node.exiting || is_popup_below_root(node, path) || is_click_through_root(node, path) {
        return;
    }
    if node.data.handlers.click && contains(node.painted, x, y) {
        *found = Some(path.to_string());
    }
    // A field covers what is under it: no `on_click` of a node below it takes the point (ADR 0101, #254).
    if matches!(node.data.kind, Kind::TextField { .. }) && contains(node.painted, x, y) {
        *found = None;
    }
    if cut_off(node, x, y) {
        return;
    }
    for (i, child) in node.children.iter().enumerate() {
        hit(child, &format!("{path}/{i}"), x, y, found);
    }
}

/// Whether the point (x, y) lies outside the box of a `Scroll` (ADR 0100, point 5): what the scroll cuts off takes no
/// pointer, so its children are not searched.
fn cut_off(node: &Node, x: f32, y: f32) -> bool {
    matches!(node.data.kind, Kind::Scroll { .. }) && !contains(node.painted, x, y)
}

/// Whether the point (x, y) lies outside a `Scroll` above the node at `path` (ADR 0100, point 5): a press there does not
/// reach the node, so its release there is no click.
pub(crate) fn cut_off_on_way(root: &Node, path: &str, x: f32, y: f32) -> bool {
    let chain = chain(path);
    chain[..chain.len().saturating_sub(1)]
        .iter()
        .filter_map(|ancestor| node_at(root, ancestor))
        .any(|ancestor| cut_off(ancestor, x, y))
}

/// The innermost `Scroll` whose thumb lies at (x, y) (ADR 0100, point 5, #253), as its index path. It is looked for
/// among the nodes under the point, from the topmost one up: a thumb that a box placed over it covers takes no press,
/// and what an outer `Scroll` cuts off, a popup below the root and a leaving node are not under the point at all.
pub(crate) fn thumb_at(root: &Node, x: f32, y: f32) -> Option<String> {
    pointed_at(root, x, y).into_iter().rev().find(|path| {
        node_at(root, path).is_some_and(|node| grab_of(node, &computed(node)).is_some_and(|grab| contains(grab, x, y)))
    })
}

pub(crate) fn contains(b: Bounds, x: f32, y: f32) -> bool {
    x >= b.x && x < b.x + b.w && y >= b.y && y < b.y + b.h
}

/// Whether `node` at `path` is a popup or a panel inside its surface (#118, #120). It is out of its parent's flow and
/// gets no input there; the root of its own surface (path `0`) is an input node of that surface.
pub(crate) fn is_popup_below_root(node: &Node, path: &str) -> bool {
    path != "0" && node.data.kind.is_own_surface()
}

/// Whether `node` is the root of a `Panel` with `click_through` (ADR 0114): its surface takes no pointer input, so no node
/// of it is hit, and a point of the panel is a point of what lies below it.
pub(crate) fn is_click_through_root(node: &Node, path: &str) -> bool {
    path == "0" && matches!(node.data.kind, Kind::Panel { click_through: true, .. })
}

/// The topmost node at (x, y), of any kind, as its index path: the last one in paint order (pre-order), as `hit` walks.
pub(crate) fn topmost(node: &Node, path: &str, x: f32, y: f32, found: &mut Option<String>) {
    if node.exiting || is_popup_below_root(node, path) || is_click_through_root(node, path) {
        return;
    }
    if contains(node.painted, x, y) {
        *found = Some(path.to_string());
    }
    if cut_off(node, x, y) {
        return;
    }
    for (i, child) in node.children.iter().enumerate() {
        topmost(child, &format!("{path}/{i}"), x, y, found);
    }
}

/// A node path and its ancestors, from the root: `0/1/2` gives `0`, `0/1` and `0/1/2`.
pub(crate) fn chain(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for (i, part) in path.split('/').enumerate() {
        if i > 0 {
            current.push('/');
        }
        current.push_str(part);
        out.push(current.clone());
    }
    out
}

/// The hovered paths at (x, y): the topmost node there and its ancestors, from the root (none outside the surface).
pub(crate) fn pointed_at(root: &Node, x: f32, y: f32) -> Vec<String> {
    let mut found = None;
    topmost(root, "0", x, y, &mut found);
    found.map_or_else(Vec::new, |path| chain(&path))
}

/// The node a press at (x, y) presses: the topmost node there that has a pressed modifier or a handler, searched from
/// it up through its ancestors (the first one found).
pub(crate) fn pressed_at(root: &Node, x: f32, y: f32) -> Option<String> {
    let mut found = None;
    topmost(root, "0", x, y, &mut found);
    // A field takes the press: it is pressed when it has a pressed block, and no node above it is (ADR 0101, #254).
    for path in chain(&found?).into_iter().rev() {
        let node = node_at(root, &path)?;
        let pressed = style::node_has_modifier(node, Some(ModifierKind::Pressed));
        if matches!(node.data.kind, Kind::TextField { .. }) {
            return pressed.then_some(path);
        }
        if pressed || node.data.handlers.click {
            return Some(path);
        }
    }
    None
}

/// Whether the node has the handler of `button`: `on_click` for the left one, `on_right_click` or `on_middle_click` (ADR 0109).
pub(crate) fn takes_button(node: &Node, button: Button) -> bool {
    let handlers = node.data.handlers;
    match button {
        Button::Left => handlers.click,
        Button::Right => handlers.right,
        Button::Middle => handlers.middle,
    }
}

/// The node that a press of `button` at (x, y) takes (ADR 0109): the topmost node there, or its nearest ancestor, that has
/// the handler of the button, as the left button's press takes its `on_click`. A field takes the press of any button, and
/// has no such handler, so none is taken below it.
pub(crate) fn button_at(root: &Node, x: f32, y: f32, button: Button) -> Option<String> {
    let mut found = None;
    topmost(root, "0", x, y, &mut found);
    for path in chain(&found?).into_iter().rev() {
        let node = node_at(root, &path)?;
        if matches!(node.data.kind, Kind::TextField { .. }) {
            return None;
        }
        if takes_button(node, button) {
            return Some(path);
        }
    }
    None
}

/// The `TextField` the point (x, y) is on, the topmost node there: its identity and the cursor a press there places
/// (ADR 0101, #254). None when the topmost node is no field or is leaving.
pub(crate) fn field_at(root: &Node, x: f32, y: f32, fonts: &mut FontSystem) -> Option<(Arc<str>, usize)> {
    let mut found = None;
    topmost(root, "0", x, y, &mut found);
    let node = node_at(root, &found?)?;
    matches!(node.data.kind, Kind::TextField { .. })
        .then(|| (Arc::clone(&node.ident), field::cursor_at(node, x, fonts)))
}

pub(crate) fn has(paths: &[String], path: &str) -> bool {
    paths.iter().any(|p| p == path)
}

/// The pointer with its paths, which are paths of `old`, as paths of `new` (#125): a sibling that comes or leaves moves
/// the index of a node, and its identity stays. A node that is not in `new` is left out.
pub(crate) fn follow(pointer: &Pointer, old: &Node, new: &Node) -> Pointer {
    placed(&named(pointer, old), new)
}

/// A pointer whose paths are replaced by the identities of the nodes behind them (`named`).
struct NamedPointer {
    at: Option<(f32, f32)>,
    hovered: Vec<Arc<str>>,
    pressed: Option<Arc<str>>,
}

/// The identities of the nodes that the paths of `pointer` point at in `old`. A path that is not in `old` is left out.
fn named(pointer: &Pointer, old: &Node) -> NamedPointer {
    let identity = |path: &String| node_at(old, path).map(|node| Arc::clone(&node.ident));
    NamedPointer {
        at: pointer.at,
        hovered: pointer.hovered.iter().filter_map(identity).collect(),
        pressed: pointer.pressed.as_ref().and_then(identity),
    }
}

/// The pointer of the identities in `names`, with the paths they have in `new` (`follow`). An identity that is not in
/// `new` is left out.
fn placed(names: &NamedPointer, new: &Node) -> Pointer {
    let path = |ident: &Arc<str>| path_of(new, ident, "0");
    Pointer {
        at: names.at,
        hovered: names.hovered.iter().filter_map(path).collect(),
        pressed: names.pressed.as_ref().and_then(path),
    }
}

/// The index path of the node with the identity `ident` in `node`, which is at `path`, and below.
pub(crate) fn path_of(node: &Node, ident: &str, path: &str) -> Option<String> {
    if &*node.ident == ident {
        return Some(path.to_string());
    }
    node.children.iter().enumerate().find_map(|(i, child)| path_of(child, ident, &format!("{path}/{i}")))
}

/// Sets the hovered, pressed and focused flags of a snapshot from the pointer and the focus of its surface, before
/// layout reads them. `shown` is whether the focus is shown: the focused node then has `focus_shown` (#251).
pub(crate) fn mark(node: &mut Node, path: &str, pointer: &Pointer, focus: Option<&str>, shown: bool) {
    node.hovered = has(&pointer.hovered, path);
    node.pressed = pointer.pressed.as_deref() == Some(path);
    node.focused = focus == Some(&*node.ident);
    // A focused field shows its cursor whether or not the focus is shown by the keyboard (ADR 0101, point 8).
    node.focus_shown = node.focused && (shown || matches!(node.data.kind, Kind::TextField { .. }));
    for (i, child) in node.children.iter_mut().enumerate() {
        mark(child, &format!("{path}/{i}"), pointer, focus, shown);
    }
}

/// The index path of a node as its numbers, so that `0/10` comes after `0/9` (#251).
fn indices(path: &str) -> Vec<usize> {
    path.split('/').skip(1).filter_map(|part| part.parse().ok()).collect()
}

/// The stops of the keyboard focus of the shown tree, in pre-order (#251, ADR 0101): the nodes with `stop`, as index
/// paths. A leaving node and its subtree are skipped, and so are the popups, panels and windows below the root, as `hit`
/// does.
pub(crate) fn stops(root: &Node) -> Vec<String> {
    fn walk(node: &Node, path: &str, out: &mut Vec<String>) {
        if node.exiting || is_popup_below_root(node, path) {
            return;
        }
        if node.data.handlers.stop {
            out.push(path.to_string());
        }
        for (i, child) in node.children.iter().enumerate() {
            walk(child, &format!("{path}/{i}"), out);
        }
    }
    let mut out = Vec::new();
    walk(root, "0", &mut out);
    out
}

/// The stop that Tab (or Shift+Tab, `back`) moves the focus to (#251): the first stop after the focused path in pre-order,
/// or the last one before it when `back`. A focused node that is no stop counts too. The order starts over at the end, and
/// without a focus the first stop (or the last, for `back`) is the one. None when there is no stop.
pub(crate) fn next_stop(root: &Node, focus: Option<&str>, back: bool) -> Option<String> {
    let all = stops(root);
    let Some(focus) = focus else {
        return if back { all.last().cloned() } else { all.first().cloned() };
    };
    let at = indices(focus);
    if back {
        all.iter().rev().find(|path| indices(path) < at).or(all.last()).cloned()
    } else {
        all.iter().find(|path| indices(path) > at).or(all.first()).cloned()
    }
}

/// The stop that Tab (or Shift+Tab, `back`) moves the focus to when the focused node has left the tree from the path
/// `left` (#270): the first stop at that place or after it, which is the one that moved up, or the last one before it when
/// `back`. It starts over as `next_stop` does.
pub(crate) fn next_stop_from_left(root: &Node, left: &str, back: bool) -> Option<String> {
    if back {
        return next_stop(root, Some(left), true);
    }
    let (all, at) = (stops(root), indices(left));
    all.iter().find(|path| indices(path) >= at).or(all.first()).cloned()
}

/// The focus a click at `path` sets (#115, #251): the identity of the nearest ancestor-or-self of that node with `on_key` or
/// that is a stop, or None (the surface root).
pub(crate) fn focus_from(root: &Node, path: &str) -> Option<Arc<str>> {
    chain(path).into_iter().rev().find_map(|p| {
        node_at(root, &p)
            .filter(|node| {
                !node.exiting
                    && (node.data.handlers.key
                        || node.data.handlers.stop
                        || matches!(node.data.kind, Kind::TextField { .. }))
            })
            .map(|node| node.ident.clone())
    })
}

/// The focus a click at (x, y) sets (#115): from the topmost node there. None outside the surface.
pub(crate) fn focus_at(root: &Node, x: f32, y: f32) -> Option<Arc<str>> {
    let mut found = None;
    topmost(root, "0", x, y, &mut found);
    found.and_then(|path| focus_from(root, &path))
}

/// The path of the surface's root element (#115): the root node, or below it the first node that is not a component. A
/// component is a wrapper, with no element of its own, so a key with no focus starts at the element the bar draws
/// first.
pub(crate) fn root_element(root: &Node) -> String {
    let mut path = "0".to_string();
    let mut node = root;
    while let (Kind::Component { .. }, Some(first)) = (&node.data.kind, node.children.first()) {
        node = first;
        path.push_str("/0");
    }
    path
}

/// The index path of the node with the identity `ident`, if it is in the tree and not leaving (#115).
pub(crate) fn path_of_ident(node: &Node, path: &str, ident: &str) -> Option<String> {
    if node.exiting || is_popup_below_root(node, path) {
        return None;
    }
    if &*node.ident == ident {
        return Some(path.to_string());
    }
    node.children.iter().enumerate().find_map(|(i, child)| path_of_ident(child, &format!("{path}/{i}"), ident))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::Look;
    use crate::tree::Birth;
    use crate::{Handlers, NodeData};

    fn data(kind: Kind) -> Arc<NodeData> {
        Arc::new(NodeData { kind, look: Look::default(), id: None, handlers: Handlers::default() })
    }

    fn text(label: &str) -> Arc<NodeData> {
        data(Kind::Text { text: label.to_string() })
    }

    fn row() -> Arc<NodeData> {
        data(Kind::Row)
    }

    fn hand(ident: &str, data: Option<Arc<NodeData>>, children: Vec<Handed>) -> Handed {
        Handed { ident: Arc::from(ident), birth: Birth::default(), data, children }
    }

    /// The text of a text node.
    fn label(node: &Node) -> String {
        match &node.data.kind {
            Kind::Text { text } => text.clone(),
            other => format!("{other:?}"),
        }
    }

    /// Updates the tree with `handed` and keeps the result as the tree drawn last, as a shown frame does.
    fn shown(tree: &mut RenderTree, handed: Handed) -> Node {
        let node = tree.update(handed);
        tree.root = Some(node.clone());
        node
    }

    /// A row `0` with the texts `a` and `b` below it, at `0/0` and `0/1`.
    fn first_frame() -> Handed {
        hand("0", Some(row()), vec![hand("0/0", Some(text("a")), vec![]), hand("0/1", Some(text("b")), vec![])])
    }

    #[test]
    fn an_update_takes_the_handed_data_and_keeps_the_rest() {
        let mut tree = RenderTree::new(false);
        shown(&mut tree, first_frame());
        assert_eq!(tree.touched(), 3, "the first frame adds the row and its two texts");
        let node = tree.update(hand("0", None, vec![hand("0/0", None, vec![]), hand("0/1", Some(text("c")), vec![])]));
        assert_eq!(label(&node.children[0]), "a", "a node without data keeps its data");
        assert_eq!(label(&node.children[1]), "c", "a node with data takes it");
        assert_eq!(tree.touched(), 1, "only the text that was handed over changed");
    }

    #[test]
    fn a_node_that_moves_keeps_its_data() {
        let mut tree = RenderTree::new(false);
        shown(
            &mut tree,
            hand(
                "0",
                Some(row()),
                vec![hand("0[a]0", Some(text("a")), vec![]), hand("0[b]0", Some(text("b")), vec![])],
            ),
        );
        let node = tree.update(hand("0", None, vec![hand("0[b]0", None, vec![]), hand("0[a]0", None, vec![])]));
        assert_eq!(label(&node.children[0]), "b", "the text moved with its identity");
        assert_eq!(label(&node.children[1]), "a", "the text moved with its identity");
        assert_eq!(tree.touched(), 0, "a node that only moves is not touched");
    }

    #[test]
    fn a_node_that_is_gone_is_touched() {
        let mut tree = RenderTree::new(false);
        shown(
            &mut tree,
            hand(
                "0",
                Some(row()),
                vec![hand("0[a]0", Some(text("a")), vec![]), hand("0[b]0", Some(text("b")), vec![])],
            ),
        );
        let node = tree.update(hand("0", None, vec![hand("0[a]0", None, vec![])]));
        assert_eq!(node.children.len(), 1, "the tree has the nodes that were handed over");
        assert_eq!(tree.touched(), 1, "the text that is gone is touched");
    }

    #[test]
    fn a_first_frame_that_was_not_shown_is_no_drawn_tree() {
        let mut tree = RenderTree::new(false);
        let node = tree.update(first_frame());
        tree.not_shown(node);
        assert!(tree.root().is_none(), "nothing was drawn yet");
        let node = tree.advance_nodes(0).expect("the nodes of the frame that was not shown");
        tree.not_shown(node);
        assert!(tree.root().is_none(), "still nothing was drawn");
    }

    #[test]
    fn the_pointer_follows_into_a_frame_that_was_not_shown() {
        let mut tree = RenderTree::new(false);
        let two = || vec![hand("0[a]0", Some(text("a")), vec![]), hand("0[b]0", Some(text("b")), vec![])];
        shown(&mut tree, hand("0", Some(row()), two()));
        let hovered = vec!["0".to_string(), "0/1".to_string()];
        tree.set_pointer(Pointer { at: Some((1.0, 1.0)), hovered, pressed: None });
        let node = tree.update(hand("0", None, vec![hand("0[b]0", None, vec![])]));
        tree.not_shown(node);
        tree.advance_nodes(0).expect("the nodes");
        assert_eq!(tree.pointer().hovered, ["0", "0/0"], "b is the first child now");
    }

    #[test]
    fn a_frame_that_was_not_shown_keeps_its_data() {
        let mut tree = RenderTree::new(false);
        shown(&mut tree, first_frame());
        let node = tree.update(hand("0", None, vec![hand("0/0", None, vec![]), hand("0/1", Some(text("c")), vec![])]));
        assert_eq!(label(&node.children[1]), "c");
        tree.not_shown(node);
        let node = tree.update(hand("0", None, vec![hand("0/0", None, vec![]), hand("0/1", None, vec![])]));
        assert_eq!(label(&node.children[1]), "c", "the frame that was not shown keeps its data");
    }
}

/// Whether the panel `root` moves as a whole this frame, so that it is drawn as a texture (M7-05, ADR 0078): it is a
/// panel, its runs are on `translate_x`, `translate_y` or `opacity` only, its scale is 1, its opacity ends at 0 or 1,
/// and no node below it on this surface moves or has a paint stack that runs. Any other motion is drawn as before.
fn is_texture_motion(root: &Node) -> bool {
    if !matches!(root.data.kind, Kind::Panel { .. }) || root.paint_shown.is_some() || root.animations.is_empty() {
        return false;
    }
    let Some(folded) = &root.folded else {
        return false;
    };
    let computed = folded.computed;
    if computed.scale != 1.0 {
        return false;
    }
    let mut fades = false;
    for animation in &root.animations {
        match animation.field {
            Some(Field::TranslateX | Field::TranslateY) => {}
            Some(Field::Opacity) => {
                fades = true;
                if !matches!(animation.to, Value::Length(to) if to == 0.0 || to == 1.0) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    if !fades && computed.opacity != 0.0 && computed.opacity != 1.0 {
        return false;
    }
    !root.children.iter().any(moves_on_surface)
}

/// Whether `node`, or a node below it on the same surface, runs a motion or a paint stack (M7-05).
fn moves_on_surface(node: &Node) -> bool {
    if node.data.kind.is_own_surface() {
        return false;
    }
    !node.animations.is_empty()
        || node.paint_shown.is_some()
        || node.effect_shown.is_some()
        || node.children.iter().any(moves_on_surface)
}

/// The content of the panel `node` as a layer's list: the panel painted at rest and at full opacity, its boxes laid
/// out where they rest (M7-05). The values of the node are restored, and its boxes are set again, so that hit testing
/// and the painted boxes stay as they are. None when the surface is empty after scaling.
fn content_list(
    node: &mut Node,
    fonts: &mut FontSystem,
    size: (f32, f32, f32),
    clock: (f32, Option<(f32, f32)>),
    kept: Vec<Arc<Layer>>,
    rasters: &mut Rasters,
) -> Option<DrawList> {
    let (width, height, scale) = size;
    let folded = node.folded.as_mut()?;
    let (translate, opacity) = (folded.computed.translate, folded.computed.opacity);
    folded.computed.translate = [0.0, 0.0];
    folded.computed.opacity = 1.0;
    set_painted(node, (1.0, 0.0, 0.0));
    let list = Painter::new(fonts, width as u32, height as u32, scale, [0; 4]).map(|mut painter| {
        painter.set_clock(clock.0, clock.1);
        painter.keep_effects(kept);
        paint_with(node, &mut painter, rasters);
        painter.finish()
    });
    if let Some(folded) = node.folded.as_mut() {
        folded.computed.translate = translate;
        folded.computed.opacity = opacity;
    }
    set_painted(node, (1.0, 0.0, 0.0));
    list
}

#[cfg(test)]
mod text_field_state_tests {
    use super::*;
    use crate::field::Field as TextState;
    use crate::look::Look;
    use crate::tree::Birth;
    use crate::{Handlers, NodeData};

    /// The text of the `TextField`s of these tests, a size of 16 px.
    const SIZE: f32 = 16.0;

    /// A `TextField` with the identity `ident` that shows `text` and is 200 px wide (the layout gives it).
    fn text_field(ident: &str, text: &str) -> Node {
        let kind =
            Kind::TextField { text: text.to_string(), placeholder: String::new(), autofocus: false, secret: false };
        let data = Arc::new(NodeData { kind, look: Look::default(), id: None, handlers: Handlers::default() });
        let mut node = Node::new(Arc::from(ident), data, Vec::new());
        let c = style::Computed { text_size: SIZE, font_weight: 400, ..style::NONE };
        node.folded = Some(Folded { computed: c, inherited: Vec::new(), inherit: style::Inherit::default() });
        node
    }

    /// A box with the identity `ident`, to replace a tree that has no field.
    fn plain(ident: &str) -> Node {
        let data =
            Arc::new(NodeData { kind: Kind::Box, look: Look::default(), id: None, handlers: Handlers::default() });
        Node::new(Arc::from(ident), data, Vec::new())
    }

    /// Lays `root` out as the tree of a surface of 200 x 100 px and keeps it as the tree drawn last (`advance_unseen`).
    fn laid_out(tree: &mut RenderTree, root: Node) {
        tree.root = Some(root);
        tree.advance_unseen((200.0, 100.0, 1.0), 0, &mut kachel_render::font_system(), &mut Measure::default());
    }

    /// The text of the field `ident` in the tree drawn last, as the program's node has it.
    fn program_text(tree: &RenderTree, ident: &str) -> String {
        match &tree.root.as_ref().expect("a tree").data.kind {
            Kind::TextField { text, .. } => {
                assert_eq!(&*tree.root.as_ref().expect("a tree").ident, ident);
                text.clone()
            }
            other => panic!("not a text field: {other:?}"),
        }
    }

    /// A cursor and an offset survive a new tree of the program; a field that is gone drops its state, and it starts
    /// again at the start when it comes back (ADR 0101, point 4).
    #[test]
    fn the_state_of_a_field_is_kept_by_identity_and_dropped_with_its_node() {
        let mut tree = RenderTree::new(false);
        laid_out(&mut tree, text_field("f", "abc"));
        tree.field_to_end("f");
        assert_eq!(
            tree.edit_field("f", &FieldEdit::Left { word: false, select: false }),
            Some((false, Arc::from("abc")))
        );
        assert_eq!(tree.field("f").map(|f| f.cursor), Some(2), "the cursor moved, and nothing changed in the text");
        laid_out(&mut tree, text_field("f", "abc"));
        assert_eq!(tree.field("f").map(|f| f.cursor), Some(2), "a new tree of the program keeps the cursor");
        laid_out(&mut tree, plain("f"));
        assert!(tree.field("f").is_none(), "the field is gone with its node");
        laid_out(&mut tree, text_field("f", "abc"));
        assert_eq!(tree.field("f").map(|f| f.cursor), Some(0), "a field that comes back starts at the start");
    }

    /// The state comes through `fields` and `with_fields` to a tree of another surface, with no answer pending in it.
    #[test]
    fn the_state_is_carried_to_a_new_tree_with_nothing_pending() {
        let mut tree = RenderTree::new(false);
        laid_out(&mut tree, text_field("f", "ab"));
        tree.field_to_end("f");
        assert_eq!(tree.edit_field("f", &FieldEdit::Insert("c".into())).map(|(changed, _)| changed), Some(true));
        assert_eq!(tree.field("f").map(|f| f.pending), Some(true), "the edit waits for the program");
        let carried = RenderTree::new(false).with_fields(tree.fields());
        let kept: &TextState = carried.field("f").expect("the field is carried");
        assert_eq!((&*kept.text, kept.cursor, kept.pending), ("abc", 3, false));
    }

    /// An edit changes the shown text at once: the next frame of the tree the program has not changed draws the edited
    /// text, while the program's node still has its own (ADR 0101, point 5).
    #[test]
    fn an_edit_is_what_the_next_frame_without_the_program_shows() {
        let mut tree = RenderTree::new(false);
        laid_out(&mut tree, text_field("f", "ab"));
        let before = tree.own_frame(
            Reason::Restyle,
            (200.0, 100.0, 1.0),
            0,
            &mut kachel_render::font_system(),
            &mut Measure::default(),
            [0; 4],
        );
        assert!(before.is_some());
        tree.show(before.expect("a frame"));
        tree.field_to_end("f");
        assert_eq!(tree.edit_field("f", &FieldEdit::Insert("x".into())), Some((true, Arc::from("abx"))));
        assert!(tree.is_stale(), "the edit draws the surface again");
        let drawn = tree
            .own_frame(
                Reason::Restyle,
                (200.0, 100.0, 1.0),
                0,
                &mut kachel_render::font_system(),
                &mut Measure::default(),
                [0; 4],
            )
            .expect("a frame");
        let shown = match drawn.node.field.as_ref() {
            Some(field) => field.text.clone(),
            None => panic!("the field is placed"),
        };
        assert_eq!(&*shown, "abx");
        assert_eq!(program_text(&tree, "f"), "ab", "the program's tree still has its own text");
    }

    /// A long text with the cursor at its end is shifted, so that the caret is inside the box; with the cursor at the
    /// start the text is back at 0 (ADR 0101, point 3).
    #[test]
    fn a_long_text_is_shifted_to_keep_the_caret_in_the_box() {
        let long = "m".repeat(60);
        let mut tree = RenderTree::new(false);
        laid_out(&mut tree, text_field("f", &long));
        assert_eq!(tree.field("f").map(|f| f.offset), Some(0.0), "the cursor is at the start");
        tree.field_to_end("f");
        laid_out(&mut tree, text_field("f", &long));
        let width = kachel_render::text_size(&mut kachel_render::font_system(), &long, SIZE, 400).0;
        let offset = tree.field("f").expect("the field").offset;
        assert!(
            (offset - (width + 1.0 - 200.0)).abs() < 0.01,
            "the caret at the end: {offset} for a text {width} wide"
        );
        assert!(width - offset < 200.0, "the caret is inside the box");
        tree.edit_field("f", &FieldEdit::Home { select: false });
        laid_out(&mut tree, text_field("f", &long));
        assert_eq!(tree.field("f").map(|f| f.offset), Some(0.0), "with the cursor at the start the text is back");
    }

    /// The answer of the program takes its text, from the tree it committed and that no frame drew yet (ADR 0101,
    /// point 5): nothing is pending any more, and the cursor stays where the edit put it.
    #[test]
    fn an_answer_takes_the_text_of_the_newest_tree() {
        let mut tree = RenderTree::new(false);
        laid_out(&mut tree, text_field("f", "ab"));
        tree.field_to_end("f");
        tree.edit_field("f", &FieldEdit::Insert("c".into()));
        let handed = Handed {
            ident: Arc::from("f"),
            birth: Birth::default(),
            data: Some(Arc::new(NodeData {
                kind: Kind::TextField {
                    text: "abc".into(),
                    placeholder: String::new(),
                    autofocus: false,
                    secret: false,
                },
                look: Look::default(),
                id: None,
                handlers: Handlers::default(),
            })),
            children: Vec::new(),
        };
        tree.receive(handed);
        let text = tree.program_text("f").expect("the newest tree holds the field");
        tree.answer_field("f", &text);
        let kept = tree.field("f").expect("the field");
        assert_eq!((&*kept.text, kept.cursor, kept.pending), ("abc", 3, false));
    }
}

#[cfg(test)]
mod time_origin_tests {
    use super::*;

    /// A surface opened again keeps the origin of its time, so a reload does not start a shader's time again
    /// (M7-07).
    #[test]
    fn a_reopened_tree_keeps_its_time_origin() {
        let tree = RenderTree::new(false).with_time_origin(Some(500));
        assert_eq!(tree.reopened().time_origin(), Some(500));
    }

    /// M7-12: a display's tree makes its large rasters on a worker, and a tree that is opened again keeps that; a tree
    /// without a display (a headless run, `kachel render`) makes them in the frame.
    #[test]
    fn a_tree_of_a_display_makes_its_large_rasters_on_a_worker_and_keeps_it_when_reopened() {
        assert!(!RenderTree::new(false).rasters_on_worker());
        assert!(RenderTree::new(false).with_worker(true).rasters_on_worker());
        assert!(RenderTree::new(false).with_worker(true).reopened().rasters_on_worker());
        assert!(!RenderTree::new(false).with_worker(false).rasters_on_worker());
    }
}

/// The stops of the keyboard focus and the order Tab goes through them (#251, ADR 0101 point 2).
#[cfg(test)]
mod focus_order_tests {
    use super::*;
    use crate::look::Look;
    use crate::{Align, Handlers, NodeData, Placement};

    fn node(stop: bool, children: Vec<Node>) -> Node {
        let handlers = Handlers { stop, ..Handlers::default() };
        Node::new(
            Arc::from("n"),
            Arc::new(NodeData { kind: Kind::Box, look: Look::default(), id: None, handlers }),
            children,
        )
    }

    /// `0` (no stop) with children: a stop, a plain box with a stop inside, and a stop.
    fn tree() -> Node {
        node(false, vec![node(true, vec![]), node(false, vec![node(true, vec![])]), node(true, vec![])])
    }

    #[test]
    fn stops_are_in_pre_order() {
        assert_eq!(stops(&tree()), vec!["0/0", "0/1/0", "0/2"]);
    }

    #[test]
    fn tab_goes_to_the_next_stop_and_starts_over_at_the_end() {
        let root = tree();
        assert_eq!(next_stop(&root, Some("0/0"), false).as_deref(), Some("0/1/0"));
        assert_eq!(next_stop(&root, Some("0/1/0"), false).as_deref(), Some("0/2"));
        assert_eq!(next_stop(&root, Some("0/2"), false).as_deref(), Some("0/0"), "wraps at the end");
    }

    #[test]
    fn shift_tab_goes_back_and_starts_over_at_the_start() {
        let root = tree();
        assert_eq!(next_stop(&root, Some("0/2"), true).as_deref(), Some("0/1/0"));
        assert_eq!(next_stop(&root, Some("0/0"), true).as_deref(), Some("0/2"), "wraps at the start");
    }

    #[test]
    fn a_focus_on_no_stop_moves_to_the_next_or_previous_one() {
        let root = tree();
        assert_eq!(next_stop(&root, Some("0/1"), false).as_deref(), Some("0/1/0"));
        assert_eq!(next_stop(&root, Some("0/1"), true).as_deref(), Some("0/0"));
    }

    #[test]
    fn without_a_focus_tab_takes_the_first_and_shift_tab_the_last() {
        let root = tree();
        assert_eq!(next_stop(&root, None, false).as_deref(), Some("0/0"));
        assert_eq!(next_stop(&root, None, true).as_deref(), Some("0/2"));
    }

    #[test]
    fn a_focus_that_left_goes_on_from_its_place() {
        let root = tree();
        assert_eq!(next_stop_from_left(&root, "0/1/0", false).as_deref(), Some("0/1/0"), "the one that moved up");
        assert_eq!(next_stop_from_left(&root, "0/1/1", false).as_deref(), Some("0/2"), "it was the last of its row");
        assert_eq!(
            next_stop_from_left(&root, "0/3", false).as_deref(),
            Some("0/0"),
            "nothing after it: from the start"
        );
        assert_eq!(next_stop_from_left(&root, "0/1/0", true).as_deref(), Some("0/0"));
        assert_eq!(next_stop_from_left(&root, "0/0", true).as_deref(), Some("0/2"), "nothing before it: from the end");
    }

    #[test]
    fn no_stop_gives_no_next_one() {
        let root = node(false, vec![node(false, vec![])]);
        assert_eq!(next_stop(&root, None, false), None);
        assert_eq!(next_stop(&root, Some("0/0"), false), None);
    }

    #[test]
    fn indices_are_compared_as_numbers() {
        let root = node(false, (0..11).map(|_| node(true, vec![])).collect());
        assert_eq!(next_stop(&root, Some("0/9"), false).as_deref(), Some("0/10"));
        assert_eq!(next_stop(&root, Some("0/10"), true).as_deref(), Some("0/9"));
    }

    #[test]
    fn a_leaving_node_and_its_subtree_are_no_stops() {
        let mut leaving = node(true, vec![node(true, vec![])]);
        leaving.exiting = true;
        let root = node(false, vec![node(true, vec![]), leaving, node(true, vec![])]);
        assert_eq!(stops(&root), vec!["0/0", "0/2"]);
    }

    #[test]
    fn a_popup_below_the_root_is_no_stop() {
        let popup = Node::new(
            Arc::from("p"),
            Arc::new(NodeData {
                kind: Kind::Popup { placement: Placement::Below, align: Align::Start, offset: 0.0 },
                look: Look::default(),
                id: None,
                handlers: Handlers { stop: true, ..Handlers::default() },
            }),
            vec![],
        );
        let root = node(false, vec![node(true, vec![]), popup]);
        assert_eq!(stops(&root), vec!["0/0"]);
    }

    /// A node with the computed values `c`, which `advance_unseen` lays out as they are (it does not fold the look).
    fn boxed(kind: Kind, handlers: Handlers, c: style::Computed, ident: &str) -> Node {
        let data = Arc::new(NodeData { kind, look: Look::default(), id: None, handlers });
        let mut node = Node::new(Arc::from(ident), data, Vec::new());
        node.folded = Some(Folded { computed: c, inherited: Vec::new(), inherit: style::Inherit::default() });
        node
    }

    /// A box that takes a click (`on_click`) and is `w` x `h` px.
    fn clicked(ident: &str, w: f32, h: f32) -> Node {
        let handlers = Handlers { click: true, ..Handlers::default() };
        boxed(Kind::Box, handlers, style::Computed { width: Some(w), height: Some(h), ..style::NONE }, ident)
    }

    /// A `Scroll` of 100 x 50 px with the children `children`, the nodes with the identities `s/0`, `s/1`, ...
    fn scroll(children: Vec<Node>) -> Node {
        let c = style::Computed { width: Some(100.0), height: Some(50.0), ..style::NONE };
        let mut node = boxed(Kind::Scroll { horizontal: false }, Handlers::default(), c, "s");
        node.children = children;
        node
    }

    /// Lays `root` out as the render tree of a surface of 200 x 100 px, from the offsets it keeps (`advance_unseen`).
    fn laid_out(tree: &mut RenderTree, root: Node) -> Node {
        tree.root = Some(root);
        tree.advance_unseen((200.0, 100.0, 1.0), 0, &mut kachel_render::font_system(), &mut Measure::default());
        tree.root.clone().expect("a laid-out tree")
    }

    /// `set_offset` moves what `topmost` and `hit` find: a box that the offset moves away from the point is not there
    /// any more, and the box that comes to the point is (ADR 0100, point 5).
    #[test]
    fn an_offset_moves_what_the_pointer_finds() {
        let mut tree = RenderTree::new(false);
        let children = (0..3).map(|i| clicked(&format!("s/{i}"), 100.0, 30.0)).collect();
        let root = laid_out(&mut tree, scroll(children));
        let mut found = None;
        topmost(&root, "0", 5.0, 40.0, &mut found);
        assert_eq!(found.as_deref(), Some("0/1"), "the second box is under the point at first");
        tree.set_offset(&Arc::from("s"), 20.0);
        let root = laid_out(&mut tree, root);
        let mut found = None;
        topmost(&root, "0", 5.0, 40.0, &mut found);
        assert_eq!(found.as_deref(), Some("0/2"), "the offset of 20 px moves the third box under the point");
        let mut clicked_at = None;
        hit(&root, "0", 5.0, 40.0, &mut clicked_at);
        assert_eq!(clicked_at.as_deref(), Some("0/2"), "a click finds the moved box too");
    }

    /// A child that the scroll cuts off takes no pointer, even where it lies over a sibling of the scroll (ADR 0100,
    /// point 5): the point below the scroll's box finds the sibling, not the child.
    #[test]
    fn a_child_cut_off_by_its_scroll_takes_no_pointer() {
        let mut tree = RenderTree::new(false);
        let mut column = boxed(Kind::Column, Handlers::default(), style::NONE, "c");
        column.children =
            vec![scroll(vec![clicked("s/0", 100.0, 30.0), clicked("s/1", 100.0, 30.0)]), clicked("sib", 100.0, 30.0)];
        let root = laid_out(&mut tree, column);
        // The sibling is at y 50 to 80; the second child of the scroll is at 30 to 60, cut off at 50.
        let mut found = None;
        topmost(&root, "0", 5.0, 55.0, &mut found);
        assert_eq!(found.as_deref(), Some("0/1"), "the sibling is found, not the child cut off by the scroll");
        let mut clicked_at = None;
        hit(&root, "0", 5.0, 55.0, &mut clicked_at);
        assert_eq!(clicked_at.as_deref(), Some("0/1"));
        let mut inside = None;
        topmost(&root, "0", 5.0, 40.0, &mut inside);
        assert_eq!(inside.as_deref(), Some("0/0/1"), "a point inside the scroll still finds its child");
    }

    /// A point that the scroll cuts off finds no child of it with `hit` (ADR 0100, point 5): a click on the part of a
    /// child below the box of the scroll is no click of that child.
    #[test]
    fn a_point_that_the_scroll_cuts_off_clicks_no_child() {
        let mut tree = RenderTree::new(false);
        let root = laid_out(&mut tree, scroll(vec![clicked("s/0", 100.0, 30.0), clicked("s/1", 100.0, 30.0)]));
        // The second child is at 30 to 60 and the box of the scroll ends at 50: at 55 only the child is there.
        let mut clicked_at = None;
        hit(&root, "0", 5.0, 55.0, &mut clicked_at);
        assert_eq!(clicked_at, None, "the child that the scroll cuts off takes no click");
    }

    /// The offset survives a new tree of the program, and is limited again for good when the content gets shorter
    /// (ADR 0100, point 2): the offset kept is the limited one.
    #[test]
    fn the_offset_survives_a_new_tree_and_is_limited_when_the_content_gets_shorter() {
        let mut tree = RenderTree::new(false);
        let children = (0..3).map(|i| clicked(&format!("s/{i}"), 100.0, 30.0)).collect();
        laid_out(&mut tree, scroll(children));
        tree.set_offset(&Arc::from("s"), 30.0);
        let again = (0..3).map(|i| clicked(&format!("s/{i}"), 100.0, 30.0)).collect();
        let root = laid_out(&mut tree, scroll(again));
        assert_eq!(root.scroll.expect("an extent").offset, 30.0, "the new tree keeps the offset");
        // Two boxes: the content is 60 px, the offset is limited to 10 px, and the tree keeps that.
        let shorter = (0..2).map(|i| clicked(&format!("s/{i}"), 100.0, 30.0)).collect();
        let root = laid_out(&mut tree, scroll(shorter));
        assert_eq!(root.scroll.expect("an extent").offset, 10.0);
        assert_eq!(tree.offsets.get("s").copied(), Some(10.0), "the offset kept is the limited one");
    }

    /// The offsets are kept from the frame that is shown too (ADR 0100, point 2): a frame whose content got shorter
    /// limits the offset, and a longer content that comes later does not start from the offset from before.
    #[test]
    fn a_shown_frame_limits_the_offset_for_the_content_after_it() {
        let mut tree = RenderTree::new(false);
        // The offset of 30 px is kept before any layout; the tree that is drawn is laid out fresh, two boxes of 60 px.
        tree.set_offset(&Arc::from("s"), 30.0);
        let shorter = (0..2).map(|i| clicked(&format!("s/{i}"), 100.0, 30.0)).collect();
        let mut fonts = kachel_render::font_system();
        let mut node = scroll(shorter);
        let (pass, laid) =
            lay_out(&mut node, (200.0, 100.0, 1.0), &mut fonts, &mut Measure::default(), &tree.laid, &tree.offsets);
        assert_eq!(node.scroll.as_ref().map(|s| s.offset), Some(10.0), "the frame is laid out at the limit");
        let list = Painter::new(&mut fonts, 200, 100, 1.0, [0; 4]).expect("a painter").finish();
        let drawn = Drawn { node, list, laid, pass, size: (200.0, 100.0, 1.0), layer: None, texture: TextureUse::None };
        tree.show(drawn);
        assert_eq!(tree.offsets.get("s").copied(), Some(10.0), "the shown frame keeps the limited offset");
        let children = (0..3).map(|i| clicked(&format!("s/{i}"), 100.0, 30.0)).collect();
        let root = laid_out(&mut tree, scroll(children));
        assert_eq!(root.scroll.expect("an extent").offset, 10.0, "a longer content starts at the offset kept");
    }

    /// A scroll that is gone drops its offset: when it comes back, it starts at 0.
    #[test]
    fn a_scroll_that_comes_back_starts_at_zero() {
        let mut tree = RenderTree::new(false);
        let children = (0..3).map(|i| clicked(&format!("s/{i}"), 100.0, 30.0)).collect();
        laid_out(&mut tree, scroll(children));
        tree.set_offset(&Arc::from("s"), 20.0);
        let gone = clicked("box", 100.0, 30.0);
        laid_out(&mut tree, gone);
        assert!(tree.offsets.is_empty(), "a tree without a scroll keeps no offset");
        let children = (0..3).map(|i| clicked(&format!("s/{i}"), 100.0, 30.0)).collect();
        let root = laid_out(&mut tree, scroll(children));
        assert_eq!(root.scroll.expect("an extent").offset, 0.0, "the scroll that comes back starts at 0");
    }

    /// A scroll that is leaving keeps its offset: its ghost does not jump back to the start while it fades out.
    #[test]
    fn a_leaving_scroll_keeps_its_offset() {
        let mut tree = RenderTree::new(false);
        let children = (0..3).map(|i| clicked(&format!("s/{i}"), 100.0, 30.0)).collect();
        laid_out(&mut tree, scroll(children));
        tree.set_offset(&Arc::from("s"), 20.0);
        let children = (0..3).map(|i| clicked(&format!("s/{i}"), 100.0, 30.0)).collect();
        let mut leaving = scroll(children);
        leaving.exiting = true;
        for _ in 0..2 {
            let root = laid_out(&mut tree, leaving.clone());
            assert_eq!(root.scroll.expect("an extent").offset, 20.0);
        }
    }

    /// A `Scroll` of `w` x `h` px with the identity `ident` and the children `children`, horizontal or vertical.
    fn named_scroll(ident: &str, horizontal: bool, w: f32, h: f32, children: Vec<Node>) -> Node {
        let c = style::Computed { width: Some(w), height: Some(h), ..style::NONE };
        let mut node = boxed(Kind::Scroll { horizontal }, Handlers::default(), c, ident);
        node.children = children;
        node
    }

    /// The wheel moves the innermost vertical `Scroll` under the point to its end; the event that ends it does not move
    /// the outer one, and the next event moves the outer one (ADR 0100, point 6).
    #[test]
    fn a_wheel_moves_the_inner_scroll_to_its_end_and_then_the_outer_one() {
        let mut tree = RenderTree::new(false);
        let inner =
            named_scroll("t", false, 100.0, 50.0, (0..3).map(|i| clicked(&format!("t/{i}"), 100.0, 30.0)).collect());
        let outer = named_scroll("s", false, 100.0, 50.0, vec![inner, clicked("s/1", 100.0, 30.0)]);
        laid_out(&mut tree, outer);
        let at = (5.0, 10.0);
        assert_eq!(tree.scroll(at, (0.0, 30.0)), Some(("0/0".to_string(), 30.0)), "the inner one moves first");
        assert_eq!(tree.scroll(at, (0.0, 30.0)), Some(("0/0".to_string(), 40.0)), "the inner one stops at its end");
        assert_eq!(
            tree.offsets.get("s").copied(),
            Some(0.0),
            "the event that ends the inner one does not move the outer"
        );
        assert_eq!(
            tree.scroll(at, (0.0, 30.0)),
            Some(("0".to_string(), 30.0)),
            "the outer one moves when the inner cannot"
        );
        assert_eq!(tree.scroll(at, (0.0, 30.0)), None, "nothing moves at the end of both");
    }

    /// A horizontal `Scroll` in a vertical one takes `dx`; the vertical one does not move.
    #[test]
    fn a_horizontal_scroll_takes_dx_and_leaves_the_vertical_one() {
        let mut tree = RenderTree::new(false);
        let row =
            named_scroll("h", true, 100.0, 30.0, (0..4).map(|i| clicked(&format!("h/{i}"), 30.0, 30.0)).collect());
        let outer = named_scroll("s", false, 100.0, 50.0, vec![row, clicked("s/1", 100.0, 30.0)]);
        laid_out(&mut tree, outer);
        assert_eq!(tree.scroll((5.0, 5.0), (15.0, 0.0)), Some(("0/0".to_string(), 15.0)));
        assert_eq!(tree.offsets.get("s").copied(), Some(0.0));
    }

    /// A wheel over a horizontal `Scroll` with no vertical one under the point moves it by `dy`.
    #[test]
    fn a_wheel_over_a_horizontal_scroll_moves_it() {
        let mut tree = RenderTree::new(false);
        let row =
            named_scroll("h", true, 100.0, 30.0, (0..4).map(|i| clicked(&format!("h/{i}"), 30.0, 30.0)).collect());
        laid_out(&mut tree, row);
        assert_eq!(tree.scroll((5.0, 5.0), (0.0, 15.0)), Some(("0".to_string(), 15.0)));
    }

    /// Two events in one turn add up: the second starts from the offset the first one set.
    #[test]
    fn two_events_in_one_turn_add_up() {
        let mut tree = RenderTree::new(false);
        laid_out(&mut tree, scroll((0..3).map(|i| clicked(&format!("s/{i}"), 100.0, 30.0)).collect()));
        tree.scroll((5.0, 5.0), (0.0, 15.0));
        assert_eq!(tree.scroll((5.0, 5.0), (0.0, 15.0)), Some(("0".to_string(), 30.0)));
    }

    /// Nothing under the point is a `Scroll`: nothing moves.
    #[test]
    fn no_scroll_under_the_point_moves_nothing() {
        let mut tree = RenderTree::new(false);
        laid_out(&mut tree, clicked("b", 100.0, 30.0));
        assert_eq!(tree.scroll((5.0, 5.0), (0.0, 15.0)), None);
    }
}
