//! What a shell needs of a display (SPEC 10.4, ADR 0030, ADR 0032): how a surface is described, what the display reports, and
//! the two backends without one (`Headless`, `NoDisplay`).

use std::collections::{BTreeMap, HashMap};
use std::os::fd::OwnedFd;

use kachel_ir::Anchor;
use kachel_lock::Granted;
use kachel_render::{DrawList, FontSystem, RenderError};

use crate::{Align, Bounds, Keyboard, Placement, Position};

/// A surface in its backend: an id the backend gives it when it opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SurfaceId(pub u64);

/// What a backend needs to open a surface: its output, its anchor, and its logical size and scale (the size of the output's
/// width, and the height of the bar).
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceDesc {
    pub output: String,
    pub anchor: Anchor,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    /// The popup this surface shows, or None for a bar (#118).
    pub popup: Option<PopupDesc>,
    /// The panel this surface shows, or None (#120).
    pub panel: Option<PanelDesc>,
    /// The window this surface shows, or None (ADR 0099).
    pub window: Option<WindowDesc>,
}

impl SurfaceDesc {
    /// Whether the surface is a bar or a background: no popup, panel or window, and not the element of `shell.window`.
    pub fn is_bar(&self) -> bool {
        self.anchor != Anchor::Nowhere && self.popup.is_none() && self.panel.is_none() && self.window.is_none()
    }
}

/// Where a popup surface sits (#118): its parent surface, and the top left corner of the popup in the parent's coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct PopupDesc {
    pub parent: SurfaceId,
    pub x: f32,
    pub y: f32,
    /// Whether the popup grabs the pointer and the keyboard: it has an `on_dismiss` (#118). Wayland uses it in M5-12.
    pub grab: bool,
    /// The rectangle of the anchor, in the parent's coordinates: the input of the positioner (#119, ADR 0072 point 3).
    pub anchor: Bounds,
    pub placement: Placement,
    pub align: Align,
    pub offset: f32,
    /// The margin of the popup's effects, in logical pixels on each side (ADR 0083, point 2): the surface is the
    /// content with it on every side, and the content's place, size and bounds are those without it. 0 without an
    /// effect.
    pub margin: f32,
}

/// Where a panel surface sits and how it is shown (#120): its place on the output, its margin, its keyboard mode and the
/// space it reserves. `width` and `height` are the props when they are set. Wayland uses it in part B of M5-13.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelDesc {
    pub position: Position,
    pub margin: f32,
    pub keyboard: Keyboard,
    pub exclusive_zone: f32,
    /// The pointer passes the panel to what is below it (ADR 0114): its surface takes no pointer input.
    pub click_through: bool,
    pub width: Option<f32>,
    pub height: Option<f32>,
}

/// What a window tells the compositor (ADR 0099). The `width` and `height` of its `SurfaceDesc` are its first size when it is
/// opened, and the size it has after that. `min` is its smallest size, 0 where it has none.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowDesc {
    pub title: String,
    pub app_id: String,
    pub min: (f32, f32),
}

/// A pointer action on a surface (SPEC 11.4): the `action` of a `pointer` request and of `BackendEvent::Pointer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerAction {
    /// The pointer moved onto the surface or over it: the hover follows it.
    Move,
    /// The button was pressed (`Button`, ADR 0109): the node under the pointer becomes pressed, for the left one.
    Down,
    /// The button was released: over the pressed node, its `on_click` runs (`on_right_click` or `on_middle_click` for
    /// the other buttons, ADR 0109).
    Up,
    /// The pointer left the surface: nothing is hovered or pressed.
    Leave,
}

/// The button of a press or a release (ADR 0109). A `Move` or a `Leave` has none; it is the left button.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

impl Button {
    /// The name of the button in a request and in the answer of the inspector: `left`, `right` or `middle`.
    pub const fn name(self) -> &'static str {
        match self {
            Button::Left => "left",
            Button::Right => "right",
            Button::Middle => "middle",
        }
    }
}

/// What a paste of the clipboard gives (ADR 0101, #255, point 10): the text now, or `Later` the number under which the
/// backend reports it as `BackendEvent::Pasted`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Paste {
    /// The text of the clipboard, or None when it holds none.
    Now(Option<String>),
    /// The text comes later, as `BackendEvent::Pasted` with this number.
    Later(u64),
}

/// What an activation token (ADR 0103, point 5 and its Details) is at a request: the token now, or `Later` the number
/// under which the backend reports it as `BackendEvent::Token`. None, now, is no token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    /// The token, or None when the compositor gives none.
    Now(Option<String>),
    /// The token comes later, as `BackendEvent::Token` with this number.
    Later(u64),
}

/// What a backend reports between two iterations of the loop, in order (ADR 0032). The shell applies it.
#[derive(Debug)]
pub enum BackendEvent {
    /// The outputs are now these, by name, as niri describes them.
    Outputs(BTreeMap<String, niri_ipc::Output>),
    /// The pointer did `action` at (x, y), in logical pixels of the surface (SPEC 11.4). `x` and `y` are not used by
    /// `Leave`. The shell feeds it into the same session entry points as a `pointer` request.
    Pointer { surface: SurfaceId, action: PointerAction, button: Button, x: f32, y: f32 },
    /// The wheel or the touchpad scrolled at (x, y) on `surface`, by (dx, dy) in logical pixels, positive towards the end
    /// (ADR 0100, point 6). The shell feeds it into the same session entry point as the `scroll` request.
    Scroll { surface: SurfaceId, x: f32, y: f32, dx: f32, dy: f32 },
    /// A frame callback of the surface arrived: the compositor is ready for its next frame (ADR 0032). Only a backend that
    /// `paces_frames` reports these.
    Frame(SurfaceId),
    /// A key was pressed while `surface` had the keyboard focus (#116, ADR 0071): `name` is the xkb keysym name (`Escape`,
    /// `Down`, `a`), `text` what the key produces (empty if none), and the modifiers. The shell delivers it as a `key`
    /// request does. Releases are not reported. `repeat` is a key that the keyboard repeats while it is held (#251): it
    /// reaches `on_key` and moves the focus with Tab, but does not click or dismiss.
    Key {
        surface: SurfaceId,
        name: String,
        text: String,
        ctrl: bool,
        alt: bool,
        shift: bool,
        super_: bool,
        repeat: bool,
    },
    /// The compositor placed the popup `surface` at (x, y), in its parent's coordinates (#119, ADR 0072 point 6). The shell
    /// reports that position from now on; the popup is not opened again.
    PopupPlaced { surface: SurfaceId, x: f32, y: f32 },
    /// The compositor dismissed the popup `surface`: an outside click on another client's surface, or a press the compositor
    /// took for its grab (#119). The shell runs the dismissal of the popup as a press outside does (ADR 0072 point 9).
    PopupDone(SurfaceId),
    /// The keyboard focus is now on `surface` (one of the shell's surfaces), or on None when it is on no surface of the shell
    /// (#125, ADR 0073). The shell applies only the last one of a batch, after the other events of the batch.
    Focus(Option<SurfaceId>),
    /// The compositor asks the window to close (ADR 0099). The shell runs its `on_close`, and nothing else.
    CloseRequested(SurfaceId),
    /// The compositor gave the window another size: `ready` has it. The window is laid out in it and drawn.
    Resized(SurfaceId),
    /// The paste that the backend answered `Paste::Later` with `number` has its text (ADR 0101, #255, point 10): None
    /// when the clipboard holds no text.
    Pasted { number: u64, text: Option<String> },
    /// The activation token that the backend answered `Token::Later` with `number` (ADR 0103, point 5 and its Details):
    /// None when the compositor gives none.
    Token { number: u64, token: Option<String> },
}

/// Where the surfaces are presented (SPEC 10.4, ADR 0030): offscreen for `kachel run --headless`; the Wayland backend
/// presents them as layer-shell surfaces (ADR 0032).
pub trait SurfaceBackend {
    /// Opens a surface and returns its id. An error is shown and the surface is not opened.
    fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String>;
    /// Whether the backend shows surfaces at all: the element of `shell.window` is asked for before its first window (ADR 0099).
    fn shows(&self) -> Result<(), String> {
        Ok(())
    }
    /// What a bar is drawn on, where it paints nothing or something translucent: opaque black, as `kachel render` does
    /// it, or nothing, when a compositor puts the surface over what is behind it (ADR 0091).
    fn bar_ground(&self) -> [u8; 4] {
        [0, 0, 0, 0xff]
    }
    /// The scale a surface is rendered at, for the scale its output asks for. The default is the scale itself; a display
    /// whose buffers have whole-number scales renders at the next whole number (ADR 0032).
    fn render_scale(&self, scale: f32) -> f32 {
        scale
    }
    /// Closes a surface: it is not presented again.
    fn close(&mut self, id: SurfaceId);
    /// Unlocks the session with the proof of a successful check (ADR 0117). The backend is consumed: a lock backend ends its
    /// lock here, and every other backend has no lock to end, so the default only drops the proof.
    fn unlock(self, _granted: Granted) -> Result<(), String>
    where
        Self: Sized,
    {
        Ok(())
    }
    /// Frees the textures of the layers that are gone (M7-05): the shell calls it after a frame that draws no layer was
    /// shown, and after a surface closed. A backend that draws no texture does nothing.
    fn free_layers(&mut self) {}

    /// The largest side of a texture the device draws, once its GPU exists (M7-12); None before that. A computed
    /// picture larger than it fails.
    fn texture_limit(&self) -> Option<u32> {
        kachel_render::texture_limit()
    }
    /// Moves an open surface to `desc` in place, if the backend can (ADR 0073): a panel's place, size or margin on
    /// Wayland, a popup's anchor and placement (#119). False when it cannot; the shell then closes the surface and
    /// opens it again. The surface is drawn again after it.
    fn resize(&mut self, _id: SurfaceId, _desc: &SurfaceDesc) -> bool {
        false
    }
    /// Moves an open bar to the anchor of `desc` in place (ADR 0120): its surface, its size and its contents stay. False when
    /// it cannot; the bar then stays where it is.
    fn move_bar(&mut self, _id: SurfaceId, _desc: &SurfaceDesc) -> bool {
        false
    }
    /// The scale the open window `id` is drawn at, once the compositor told one: a window can be on another output than its bar
    /// (ADR 0099). None: the scale it was opened with.
    fn window_scale(&self, _id: SurfaceId) -> Option<f32> {
        None
    }
    /// Gives the open window `id` another size, as a compositor does (ADR 0099): the inspector asks for it. False when the
    /// backend has a compositor, which alone decides the size.
    fn resize_window(&mut self, _id: SurfaceId, _size: (f32, f32)) -> bool {
        false
    }
    /// The logical size of the next frame of the surface, if the backend can take one now. A surface that is not ready
    /// keeps its damage until it is (a Wayland surface is ready once it is configured and its last frame was shown).
    fn ready(&self, id: SurfaceId) -> Option<(f32, f32)>;
    /// Presents what the surface paints: its draw list, at the surface's size in pixels (its logical size times the
    /// scale). A backend draws it on the GPU, or counts it (`Headless`). Ok(false) when
    /// the surface could not take the frame now (the damage stays, the frame is not counted); an error is the first one
    /// of the shell, and the surface then gets no frame.
    fn present(&mut self, id: SurfaceId, list: &DrawList, fonts: &mut FontSystem) -> Result<bool, RenderError>;
    /// What happened in the backend since the last call.
    fn take_events(&mut self) -> Vec<BackendEvent> {
        Vec::new()
    }
    /// Whether the backend paces the frames of an animation with its own callbacks (`BackendEvent::Frame`, ADR 0032). Such
    /// a backend gets no timer for the next frame: a callback damages the animating surface instead.
    fn paces_frames(&self) -> bool {
        false
    }
    /// Whether the rasters of SVG pictures over 512 device pixels a side are made on a worker thread (M7-12). A display
    /// does, so that the frame goes on while the raster is made; a backend whose frames must be complete makes them in
    /// the frame.
    fn rasters_on_worker(&self) -> bool {
        false
    }
    /// Puts `text` on the clipboard (ADR 0101, #255, point 10). A backend without a clipboard of its own does nothing.
    fn copy(&mut self, _text: String) {}
    /// Gives the clipboard's text, now or later (ADR 0101, #255, point 10). Without a clipboard: no text, now.
    fn paste(&mut self) -> Paste {
        Paste::Now(None)
    }
    /// Asks for an activation token (ADR 0103, point 5 and its Details): the token now, or later. A backend without one
    /// gives none, now.
    fn activation_token(&mut self) -> Token {
        Token::Now(None)
    }
    /// The clipboard of the run, which the inspector reads and sets (ADR 0101, #255, point 13). None where the
    /// clipboard belongs to the user, as on a display; `Headless` keeps one for its run.
    fn clipboard(&mut self) -> Option<&mut Option<String>> {
        None
    }
}

/// A backend that is connected to a display (ADR 0032). It lives on the render thread (ADR 0078) and paces the frames.
pub trait Display: SurfaceBackend {
    /// The outputs of the display, by name, as they are now.
    fn outputs(&self) -> BTreeMap<String, niri_ipc::Output>;
    /// The connection: it is readable when the display has sent something.
    fn connection(&self) -> OwnedFd;
    /// Reads and handles what the display has sent, without waiting, and sends what is queued for it.
    fn pump(&mut self);
    /// When the backend needs `woke` next without the display sending anything: the next key repeat (#251). None: the loop
    /// waits for the display and the program only.
    fn wake(&self) -> Option<std::time::Instant> {
        None
    }
    /// Reports the key repeat that is due, at most one. The loop calls it once in each turn.
    fn woke(&mut self) {}
}

/// The backend of a run without a display (`kachel run` with no `$WAYLAND_DISPLAY`, ADR 0032): no bar can be shown. Each
/// `shell.bar` is refused with E0016, and the run goes on without the bar.
pub struct NoDisplay;

impl SurfaceBackend for NoDisplay {
    fn open(&mut self, _desc: &SurfaceDesc) -> Result<SurfaceId, String> {
        Err("there is no Wayland display (WAYLAND_DISPLAY is not set): the bar is not opened; \
             `kachel run` shows bars on $WAYLAND_DISPLAY, `--headless` renders them offscreen"
            .into())
    }

    fn shows(&self) -> Result<(), String> {
        Err("there is no Wayland display (WAYLAND_DISPLAY is not set): the windows of `shell.window` are not opened; \
             `kachel run` shows them on $WAYLAND_DISPLAY, `--headless` renders them offscreen"
            .into())
    }

    fn close(&mut self, _id: SurfaceId) {}

    fn ready(&self, _id: SurfaceId) -> Option<(f32, f32)> {
        None
    }

    fn present(&mut self, _id: SurfaceId, _list: &DrawList, _fonts: &mut FontSystem) -> Result<bool, RenderError> {
        Ok(true)
    }
}

/// The headless backend: the surfaces are rendered and kept offscreen. It counts the frames it is given per surface.
/// Its clipboard is a value of the run (ADR 0101, #255, point 13): empty at the start, and kept across a hot reload.
#[derive(Default)]
pub struct Headless {
    next: u64,
    pub(crate) sizes: HashMap<SurfaceId, (f32, f32)>,
    presented: HashMap<SurfaceId, u64>,
    pub(crate) clipboard: Option<String>,
}

impl Headless {
    /// The number of frames presented on the surface `id`.
    pub fn presented(&self, id: SurfaceId) -> u64 {
        self.presented.get(&id).copied().unwrap_or(0)
    }
}

/// The texture size a headless run assumes (M7-12): the smallest side a WebGPU device must allow. A headless run draws
/// no picture and has no device, so a picture that no device could draw fails here too, the same on every machine.
pub const HEADLESS_TEXTURE_LIMIT: u32 = 8192;

impl SurfaceBackend for Headless {
    fn texture_limit(&self) -> Option<u32> {
        Some(HEADLESS_TEXTURE_LIMIT)
    }

    fn open(&mut self, desc: &SurfaceDesc) -> Result<SurfaceId, String> {
        self.next += 1;
        let id = SurfaceId(self.next);
        self.sizes.insert(id, (desc.width, desc.height));
        Ok(id)
    }

    fn resize(&mut self, id: SurfaceId, desc: &SurfaceDesc) -> bool {
        // A bar, a background or a panel is moved in place, as on Wayland (#269), so its name and its hover stay; a window
        // stays open. Popups are opened again, as before.
        let in_place = desc.is_bar() || desc.panel.is_some();
        if in_place {
            self.sizes.insert(id, (desc.width, desc.height));
        }
        in_place || desc.window.is_some()
    }

    fn resize_window(&mut self, id: SurfaceId, size: (f32, f32)) -> bool {
        self.sizes.insert(id, size);
        true
    }

    fn move_bar(&mut self, id: SurfaceId, desc: &SurfaceDesc) -> bool {
        // The anchor is not a size: the surface keeps the size it has (ADR 0120).
        self.sizes.contains_key(&id) && desc.is_bar()
    }

    fn close(&mut self, id: SurfaceId) {
        self.sizes.remove(&id);
        self.presented.remove(&id);
    }

    fn ready(&self, id: SurfaceId) -> Option<(f32, f32)> {
        self.sizes.get(&id).copied()
    }

    fn present(&mut self, id: SurfaceId, _list: &DrawList, _fonts: &mut FontSystem) -> Result<bool, RenderError> {
        *self.presented.entry(id).or_insert(0) += 1;
        Ok(true)
    }

    fn copy(&mut self, text: String) {
        self.clipboard = Some(text);
    }

    fn paste(&mut self) -> Paste {
        Paste::Now(self.clipboard.clone())
    }

    fn activation_token(&mut self) -> Token {
        Token::Now(Some("headless-token".to_string()))
    }

    fn clipboard(&mut self) -> Option<&mut Option<String>> {
        Some(&mut self.clipboard)
    }
}
