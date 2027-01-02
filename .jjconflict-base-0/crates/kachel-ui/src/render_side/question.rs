//! The answers of the render side to the inspector (ADR 0078): what the surfaces show, as they were drawn last.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use kachel_render::{crop, Frame, RenderError};
use unicode_segmentation::UnicodeSegmentation;

use super::input::path_in;
use super::{frame_of, RenderSide, SurfaceKind};
use crate::backend::SurfaceBackend;
use crate::field;
use crate::message::{Answer, AskError, FocusedField, Listed, Question, Shown};
use crate::{kind_of, node_id, Node};

/// The structure of a tree for the revision (#121): per node in pre-order its `ident`, its type, its id, whether it exits, and
/// its number of children, so that trees of another shape do not give the same sequence.
fn shape_of(node: &Node, hasher: &mut impl Hasher) {
    node.ident.hash(hasher);
    kind_of(node).0.hash(hasher);
    node_id(node).hash(hasher);
    node.exiting.hash(hasher);
    node.children.len().hash(hasher);
    for child in &node.children {
        shape_of(child, hasher);
    }
}

impl<B: SurfaceBackend> RenderSide<B> {
    pub(super) fn answer(&mut self, question: Question) -> Answer {
        self.catch_up();
        match question {
            Question::Structure => Answer::Structure(self.structure()),
            Question::Moving => Answer::Yes(self.open.iter().any(|open| open.view.motion().is_animating())),
            Question::Surfaces { frames } => Answer::Surfaces(self.shown(frames)),
            Question::Picture { surface, node } => Answer::Picture(self.picture(&surface, node.as_deref())),
            Question::Input { surface, input } => {
                Answer::Input(self.input(&surface, input).map(Box::new).map_err(AskError::Invalid))
            }
            Question::Focused { surface } => Answer::Focused(self.focused_on(&surface)),
            Question::Scrolled { surface } => Answer::Scrolled(self.scrolled_by_answer(&surface)),
            Question::Field { surface } => Answer::Field(self.field_on(&surface)),
            Question::Clipboard { set } => Answer::Clipboard(self.clipboard_of(set)),
            Question::Lists => Answer::Lists(self.listed()),
            Question::Draw { list } => Answer::Drawn(kachel_render::render(&list, &mut self.fonts)),
        }
    }

    /// The path of the focused node of the surface named `surface`; None without a focus or when it is not open (#251).
    fn focused_on(&self, surface: &str) -> Option<String> {
        self.focused_path(self.open_index(surface).ok()?)
    }

    /// The focused `TextField` of the surface named `surface`, with its text and its cursor in clusters (ADR 0101, point 10).
    /// None when the focus is on no field; an error text when the surface is not open.
    fn field_on(&self, surface: &str) -> Result<Option<FocusedField>, String> {
        let index = self.open_index(surface)?;
        let open = &self.open[index];
        let Some(ident) = open.view.focus() else {
            return Ok(None);
        };
        let Some(field) = open.view.field(ident) else {
            return Ok(None);
        };
        let cursor = field.text.get(..field.cursor).map_or(0, |before| before.graphemes(true).count());
        // A secret field's text is its dots, as the tree has them (ADR 0119, point 5).
        let text = field::shown(&field.text, field.secret).into_owned();
        Ok(Some(FocusedField { ident: Arc::clone(ident), text, cursor }))
    }

    /// The clipboard of the run, after `set` replaced it when given; None where the backend keeps none (ADR 0101, #255,
    /// point 13).
    fn clipboard_of(&mut self, set: Option<String>) -> Option<Option<String>> {
        let clipboard = self.backend.clipboard()?;
        if let Some(text) = set {
            *clipboard = Some(text);
        }
        Some(clipboard.clone())
    }

    /// The `Scroll` that the last answered key of the surface named `surface` moved (#253); None when it is not open.
    fn scrolled_by_answer(&self, surface: &str) -> Option<(String, f32)> {
        self.open[self.open_index(surface).ok()?].answered.clone()
    }

    /// The draw list of each surface that has one, in the order the surfaces were opened (ADR 0085).
    fn listed(&self) -> Vec<Listed> {
        self.open
            .iter()
            .filter(|open| open.kind != SurfaceKind::Host)
            .filter_map(|open| open.view.list().map(|list| Listed { name: open.name.clone(), list: list.clone() }))
            .collect()
    }

    /// The hash of the structure the revision follows (#121): per open surface in order, its id, its name and the shape of its
    /// last tree.
    fn structure(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for open in &self.open {
            (open.id, &open.name, open.view.root().is_some()).hash(&mut hasher);
            if let Some(node) = open.view.root() {
                shape_of(node, &mut hasher);
            }
        }
        hasher.finish()
    }

    /// The surfaces that have shown a frame, in the order they were opened. With `frames`, each picture is drawn now, from the
    /// last list of the surface, if it was not drawn yet (ADR 0063).
    fn shown(&mut self, frames: bool) -> Result<Vec<Shown>, RenderError> {
        let mut shown = Vec::new();
        for open in &mut self.open {
            let frame =
                if frames && open.kind != SurfaceKind::Host { frame_of(open, &mut self.fonts)?.cloned() } else { None };
            let Some(root) = open.view.root().cloned() else {
                continue;
            };
            shown.push(Shown {
                bar: open.bar,
                id: open.id,
                name: open.name.clone(),
                desc: open.desc.clone(),
                kind: open.kind.clone(),
                frames: open.frames,
                pass: open.view.pass(),
                reduced: open.view.motion().reduced(),
                root,
                frame,
            });
        }
        Ok(shown)
    }

    /// The last frame of the surface named `surface`, or the part of it that the node at the path covers (ADR 0031).
    fn picture(&mut self, surface: &str, node: Option<&str>) -> Result<Frame, AskError> {
        let index = self.open_index(surface).map_err(AskError::Invalid)?;
        let open = &mut self.open[index];
        if open.kind == SurfaceKind::Host {
            return Err(AskError::Invalid(format!("`{surface}` has no picture: only its windows are shown")));
        }
        let no_frame = || AskError::Invalid("the surface has no frame yet".into());
        let frame = frame_of(open, &mut self.fonts).map_err(AskError::Render)?.ok_or_else(no_frame)?.clone();
        let Some(path) = node else {
            return Ok(frame);
        };
        let b = path_in(open.view.root().ok_or_else(no_frame)?, path).map_err(AskError::Invalid)?.1.painted;
        let scale = open.desc.scale;
        let pixel = |v: f32| (v * scale).round().max(0.0) as u32;
        crop(&frame, pixel(b.x), pixel(b.y), pixel(b.w), pixel(b.h))
            .ok_or_else(|| AskError::Invalid(format!("the node `{path}` has no area on the surface")))
    }
}
