//! The state of the Wayland client and the handlers of its protocols (sctk): the outputs, the layer surfaces of the bars and
//! the pointer (ADR 0032). The handlers only record what happened; the shell applies it between two iterations of the loop
//! (`BackendEvent`, `SurfaceBackend::take_events`).

use crate::lock::LockState;
use crate::repeat::Repeat;
use crate::transfer::Transfers;
use kachel_ui::{Align, BackendEvent, Button, Paste, Placement, PointerAction, PopupDesc, SurfaceId, Token};
use niri_ipc::{LogicalOutput, Output};
use smithay_client_toolkit::activation::{ActivationHandler, ActivationState, RequestData};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::data_device_manager::data_device::{DataDevice, DataDeviceHandler};
use smithay_client_toolkit::data_device_manager::data_offer::{DataOfferHandler, DragOffer};
use smithay_client_toolkit::data_device_manager::data_source::{CopyPasteSource, DataSourceHandler};
use smithay_client_toolkit::data_device_manager::{DataDeviceManagerState, WritePipe};
use smithay_client_toolkit::output::{OutputHandler, OutputInfo, OutputState};
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_positioner::{
    Anchor, ConstraintAdjustment, Gravity,
};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers, RepeatInfo};
use smithay_client_toolkit::seat::pointer::{AxisScroll, PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::session_lock::{SessionLockState, SessionLockSurface};
use smithay_client_toolkit::shell::wlr_layer::{LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure};
use smithay_client_toolkit::shell::xdg::popup::{Popup, PopupConfigure, PopupHandler};
use smithay_client_toolkit::shell::xdg::window::{Window, WindowConfigure, WindowHandler};
use smithay_client_toolkit::shell::xdg::XdgShell;
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shm::Shm;
use smithay_client_toolkit::{delegate_registry, registry_handlers};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;
use wayland_client::protocol::{
    wl_data_device, wl_data_device_manager::DndAction, wl_data_source, wl_keyboard, wl_output, wl_pointer, wl_seat,
    wl_surface,
};
use wayland_client::{Connection, QueueHandle};
use xkbcommon::xkb;

/// `BTN_LEFT` of linux/input-event-codes.h: the button that clicks (ADR 0032).
const BTN_LEFT: u32 = 0x110;
/// `BTN_RIGHT` and `BTN_MIDDLE` of linux/input-event-codes.h: the buttons of `on_right_click` and `on_middle_click` (ADR 0109).
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

/// The button of the shell that the code `code` of a press or a release is (ADR 0109). Another button is none of them.
fn button_of(code: u32) -> Option<Button> {
    match code {
        BTN_LEFT => Some(Button::Left),
        BTN_RIGHT => Some(Button::Right),
        BTN_MIDDLE => Some(Button::Middle),
        _ => None,
    }
}

/// The types of a copy of ours, in the order the compositor is offered them (ADR 0101, #255, point 12).
const COPY_TYPES: [&str; 5] = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING", "TEXT"];

/// The types a paste takes, the first one that the selection offers (ADR 0101, #255, point 12).
const PASTE_TYPES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

/// The logical pixels that one notch of the wheel scrolls by (ADR 0100, point 6).
const WHEEL_STEP: f32 = 48.0;

/// The way of a scroll event in logical pixels, positive towards the end, as `(dx, dy)` (ADR 0100, point 6). Per axis, a
/// wheel (a wheel or tilt source, or a `value120` or `discrete` step) moves `WHEEL_STEP` per notch; anything else moves
/// by its pixels. An axis that did not move is 0.
fn scroll_way(horizontal: &AxisScroll, vertical: &AxisScroll, source: Option<wl_pointer::AxisSource>) -> (f32, f32) {
    let wheel = matches!(source, Some(wl_pointer::AxisSource::Wheel | wl_pointer::AxisSource::WheelTilt));
    let along = |axis: &AxisScroll| {
        if wheel || axis.value120 != 0 || axis.discrete != 0 {
            let notches = if axis.value120 != 0 { axis.value120 as f32 / 120.0 } else { axis.discrete as f32 };
            notches * WHEEL_STEP
        } else {
            axis.absolute as f32
        }
    };
    (along(horizontal), along(vertical))
}

/// The GPU surface of a bar in the GPU renderer (ADR 0063): the surface, and the size and format it is configured for.
pub(crate) struct GpuSurface {
    pub(crate) surface: wgpu::Surface<'static>,
    pub(crate) size: Option<(u32, u32)>,
    pub(crate) format: wgpu::TextureFormat,
}

/// How a surface comes to the keyboard focus, as far as its popups need to know (ADR 0072, #272).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Keys {
    /// A bar: it has no keyboard, but gets it lent while a popup that grabs is open on it.
    Lent,
    /// A panel with `keyboard = Exclusive`: the compositor gives it the focus once it is shown.
    Exclusive,
    /// Any other surface: its popups change nothing and wait for nothing.
    Other,
}

/// What a surface of the backend is (ADR 0032, ADR 0073, #119, ADR 0099): a layer surface (a bar or a panel) on an output, an
/// `xdg_popup` of another surface, or an `xdg_toplevel`.
pub(crate) enum Role {
    Layer(LayerSurface),
    /// The lock surface of an output of the session lock (ADR 0117). The surface belongs to the output's `LockScreen`, so
    /// closing this bar keeps it on the screen. `scale` is the buffer scale of the frames the GPU draws on it. `shown` is
    /// whether the bar has drawn a frame: its nodes take keys only then (#308).
    Lock {
        surface: SessionLockSurface,
        scale: i32,
        shown: bool,
    },
    /// The popup, whether it holds a grab (its parent is grabbed too, and the seat's serial was there when it opened), and
    /// the surface it is a popup of.
    Popup {
        popup: Popup,
        grabbed: bool,
        parent: SurfaceId,
    },
    /// The window, the size it takes where the compositor leaves it open (the first one, then the last it had while it was
    /// neither tiled nor maximized), and the scale the compositor wants it at, once it told one.
    Window {
        window: Window,
        own_size: (f32, f32),
        scale: Option<i32>,
    },
}

/// A surface of the backend with the state of its frames. The name is historical: it holds a bar, a panel, a popup or a window.
pub(crate) struct Bar {
    /// The GPU surface, if the bar is drawn by the GPU. It is the first field: it is dropped before the role's surface.
    pub(crate) gpu: Option<GpuSurface>,
    pub(crate) id: SurfaceId,
    pub(crate) role: Role,
    pub(crate) keys: Keys,
    /// The logical size of the content: the size the bar or popup was asked for. A popup's surface is larger by
    /// `margin` on each side (ADR 0083); the compositor's configure gives no size of a popup, so this stays the
    /// content's.
    pub(crate) size: (f32, f32),
    /// The margin of a popup's surface around its content, in logical pixels (ADR 0083, point 3); 0 for a layer surface
    /// and for a popup without an effect. A pointer position of the compositor is relative to the surface: it is less
    /// this margin.
    pub(crate) margin: f32,
    /// Whether the popup's window geometry and input region were set (`set_margin`): from then on they follow every size,
    /// also when the margin goes away.
    pub(crate) windowed: bool,
    /// The rounded size last asked for at the layer surface (its `Layout.size`): a resize waits for a configure only when it
    /// changes this (#182). The size the compositor gave is in `size`, not here.
    pub(crate) asked: (u32, u32),
    /// The compositor has configured the surface, so it may be drawn.
    pub(crate) configured: bool,
    /// A frame was committed and its callback has not come yet (ADR 0032: one frame in flight).
    pub(crate) frame_pending: bool,
    /// The compositor closed the surface; it is not drawn again.
    pub(crate) closed: bool,
}

/// The most keys that a lock screen keeps until its bar shows its first frame (#308).
pub(crate) const EARLY_KEYS_LIMIT: usize = 256;

/// The keys that came while the keyboard was on a lock screen that no bar drew on yet (#308): name, text and the modifiers of
/// that moment. The bar of the screen gets them in order, once, after its first frame; keys over the limit are dropped.
#[derive(Default)]
pub(crate) struct EarlyKeys {
    keys: Vec<(String, String, Modifiers)>,
}

impl EarlyKeys {
    /// Keeps a key, unless the limit is reached. Whether it was kept.
    pub(crate) fn keep(&mut self, name: String, text: String, modifiers: Modifiers) -> bool {
        if self.keys.len() >= EARLY_KEYS_LIMIT {
            return false;
        }
        self.keys.push((name, text, modifiers));
        true
    }

    /// The kept keys, in the order they came; none is kept after this.
    pub(crate) fn take(&mut self) -> Vec<(String, String, Modifiers)> {
        std::mem::take(&mut self.keys)
    }

    /// Drops the kept keys: a half password must not reach a later screen.
    pub(crate) fn clear(&mut self) {
        self.keys.clear();
    }
}

/// The dispatch state of the client.
pub(crate) struct App {
    pub(crate) registry_state: RegistryState,
    pub(crate) output_state: OutputState,
    pub(crate) seat_state: SeatState,
    pub(crate) compositor: CompositorState,
    /// The layer shell: bars and panels need it. A session lock does not, so it is absent when the backend only locks.
    pub(crate) layer_shell: Option<LayerShell>,
    /// The `ext_session_lock_manager_v1` of the compositor, bound only by `connect_lock` (ADR 0117).
    pub(crate) session_lock_state: Option<SessionLockState>,
    /// `wl_shm`, bound only by `connect_lock`: the black frames of the lock screens are shm buffers.
    pub(crate) shm: Option<Shm>,
    /// The session lock of `connect_lock`, from its start until the backend is dropped or unlocked.
    pub(crate) lock: Option<LockState>,
    /// The `xdg_wm_base` of the compositor, if it has one, with its decorations: popups (#119) and windows need it.
    pub(crate) xdg_shell: Option<XdgShell>,
    /// The seat, for the grab of a popup (#119).
    pub(crate) seat: Option<wl_seat::WlSeat>,
    /// The serial of the last button press or key press: a popup takes its grab with it (#119).
    pub(crate) input_serial: Option<u32>,
    /// The surface of the last button press or key press, the surface an activation token is asked for (ADR 0103,
    /// point 5). It is used only while a bar of the shell has it.
    pub(crate) input_surface: Option<wl_surface::WlSurface>,
    pub(crate) pointer: Option<wl_pointer::WlPointer>,
    /// The keyboard of the seat, with the keymap the compositor sends (ADR 0071, #116).
    pub(crate) keyboard: Option<wl_keyboard::WlKeyboard>,
    /// The bar that has the keyboard focus: the layer surface the compositor entered last (#116).
    pub(crate) focus: Option<SurfaceId>,
    /// The surface the compositor entered last with the keyboard, also when it is no bar yet: a lock screen gets the keyboard
    /// with the lock, before the program that draws it is open (#307). `open_lock` takes the focus from here.
    pub(crate) entered: Option<wl_surface::WlSurface>,
    /// The modifiers of the keyboard, as the compositor last reported them.
    pub(crate) modifiers: Modifiers,
    /// The keys typed while the keyboard is on a lock screen that no bar drew on yet (#308): `lock_shown` gives them to the bar.
    pub(crate) early: EarlyKeys,
    /// The key that the keyboard repeats while it is held (#251).
    pub(crate) repeat: Repeat,
    pub(crate) bars: Vec<Bar>,
    /// What the handlers saw since the last `take_events`, in order.
    pub(crate) events: Vec<BackendEvent>,
    /// The data device manager, if the compositor has one; without it there is no clipboard (ADR 0101, #255, point 12).
    pub(crate) data_device_manager: Option<DataDeviceManagerState>,
    /// The data device of the seat, made with its keyboard.
    pub(crate) data_device: Option<DataDevice>,
    /// The pipes of the clipboard: the reads of a paste and the writes of a copy (ADR 0101, #255, point 12).
    pub(crate) transfers: Transfers,
    /// Our own copy: its source, which the compositor asks for the text, and the text. A paste of ours takes the text
    /// from memory; the compositor's selection is not read then.
    pub(crate) copy_source: Option<CopyPasteSource>,
    pub(crate) clipboard: Option<Arc<str>>,
    /// The number of the next paste that comes later (ADR 0101, #255, point 10).
    pub(crate) next_paste: u64,
    /// The `xdg_activation_v1` of the compositor, if it has one: without it there are no activation tokens (ADR 0103,
    /// point 5). An absent global is no failed start.
    pub(crate) activation: Option<ActivationState>,
    /// The number of the next activation token that comes later (ADR 0103, point 5 and its Details).
    pub(crate) next_token: u64,
}

impl Bar {
    /// The surface that this one is a popup with a grab of, if it is one.
    pub(crate) fn grab_parent(&self) -> Option<SurfaceId> {
        match self.role {
            Role::Popup { grabbed: true, parent, .. } => Some(parent),
            _ => None,
        }
    }

    /// The `wl_surface` of the surface, whatever its role.
    pub(crate) fn wl_surface(&self) -> &wl_surface::WlSurface {
        match &self.role {
            Role::Layer(layer) => layer.wl_surface(),
            Role::Lock { surface, .. } => surface.wl_surface(),
            Role::Popup { popup, .. } => popup.wl_surface(),
            Role::Window { window, .. } => window.wl_surface(),
        }
    }

    /// Whether the surface is the layer surface `layer`.
    fn is_layer(&self, layer: &LayerSurface) -> bool {
        matches!(&self.role, Role::Layer(own) if own.wl_surface() == layer.wl_surface())
    }

    /// Whether the surface is the window `window`.
    fn is_window(&self, window: &Window) -> bool {
        matches!(&self.role, Role::Window { window: own, .. } if own == window)
    }

    /// Whether the surface is the popup `popup`.
    pub(crate) fn is_popup(&self, popup: &Popup) -> bool {
        matches!(&self.role, Role::Popup { popup: own, .. } if own == popup)
    }
}

impl App {
    /// The outputs that have a name and a logical size, by name, as niri describes them. `gone` is an output that is being
    /// destroyed and is left out.
    pub(crate) fn output_records(&self, gone: Option<&wl_output::WlOutput>) -> BTreeMap<String, Output> {
        let mut records = BTreeMap::new();
        for output in self.output_state.outputs() {
            if gone == Some(&output) {
                continue;
            }
            let Some(info) = self.output_state.info(&output) else {
                continue;
            };
            if let Some(name) = info.name.clone() {
                records.insert(name.clone(), record(&info, name));
            }
        }
        records
    }

    /// The `wl_output` with the name `name`, if the display has it.
    pub(crate) fn output_named(&self, name: &str) -> Option<wl_output::WlOutput> {
        self.output_state
            .outputs()
            .find(|output| self.output_state.info(output).and_then(|info| info.name).as_deref() == Some(name))
    }

    /// Records that the outputs changed, with the output `gone` left out.
    fn outputs_changed(&mut self, gone: Option<&wl_output::WlOutput>) {
        let outputs = self.output_records(gone);
        self.events.push(BackendEvent::Outputs(outputs));
    }
}

/// The niri record of an output (`niri_ipc::Output`, the record `niri.outputs` gives). Modes and VRR are not tracked by the
/// Wayland backend; they are empty and false.
fn record(info: &OutputInfo, name: String) -> Output {
    let logical = match (info.logical_position, info.logical_size) {
        (Some((x, y)), Some((width, height))) => Some(LogicalOutput {
            x,
            y,
            width: width.max(0) as u32,
            height: height.max(0) as u32,
            scale: f64::from(info.scale_factor),
            transform: transform(info.transform),
        }),
        _ => None,
    };
    let (w, h) = info.physical_size;
    Output {
        name,
        make: info.make.clone(),
        model: info.model.clone(),
        serial: None,
        physical_size: (w > 0 && h > 0).then_some((w as u32, h as u32)),
        modes: Vec::new(),
        current_mode: None,
        is_custom_mode: false,
        vrr_supported: false,
        vrr_enabled: false,
        logical,
    }
}

fn transform(t: wl_output::Transform) -> niri_ipc::Transform {
    use niri_ipc::Transform as T;
    use wl_output::Transform as W;
    match t {
        W::_90 => T::_90,
        W::_180 => T::_180,
        W::_270 => T::_270,
        W::Flipped => T::Flipped,
        W::Flipped90 => T::Flipped90,
        W::Flipped180 => T::Flipped180,
        W::Flipped270 => T::Flipped270,
        _ => T::Normal,
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        // The scale of a layer surface follows its output, which `OutputHandler` reports (ADR 0032). A window can be on any
        // output, so it is drawn at the scale the compositor asks for here (ADR 0099).
        if let Some(bar) = self.bars.iter_mut().find(|bar| bar.wl_surface() == surface) {
            if let Role::Window { scale, .. } = &mut bar.role {
                *scale = Some(factor.max(1));
                self.events.push(BackendEvent::Resized(bar.id));
            }
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, surface: &wl_surface::WlSurface, _: u32) {
        if let Some(bar) = self.bars.iter_mut().find(|bar| bar.wl_surface() == surface) {
            bar.frame_pending = false;
            // The compositor is ready for the next frame of the bar: the frame clock of its animations (ADR 0032).
            let id = bar.id;
            self.events.push(BackendEvent::Frame(id));
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        // While the session is locked, the output gets its lock surface before the program hears of it (ADR 0117).
        self.make_lock_screen(&output, qh);
        self.outputs_changed(None);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.outputs_changed(None);
    }

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        if let Some(lock) = self.lock.as_mut() {
            lock.screens.retain(|screen| screen.output != output);
        }
        self.outputs_changed(Some(&output));
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        // The compositor removed the bar (its output is gone). The shell closes it when the output leaves the outputs.
        if let Some(bar) = self.bars.iter_mut().find(|bar| bar.is_layer(layer)) {
            bar.closed = true;
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        // A zero size means the bar may pick it; the size it was asked for is kept then (the width of its output, the height).
        let Some(bar) = self.bars.iter_mut().find(|bar| bar.is_layer(layer)) else {
            return;
        };
        let (w, h) = configure.new_size;
        if w > 0 {
            bar.size.0 = w as f32;
        }
        if h > 0 {
            bar.size.1 = h as f32;
        }
        bar.configured = true;
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        self.seat = Some(seat);
    }

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        // The seat of a popup's grab (#119). The seat bound at the start gets no `new_seat`, so it is taken here too.
        if self.seat.is_none() {
            self.seat = Some(seat.clone());
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            // The keymap is the one the compositor sends: the user's layout (ADR 0071).
            self.keyboard = self.seat_state.get_keyboard(qh, &seat, None).ok();
            // The data device is made with the keyboard: the seat's selection comes through it (ADR 0101, #255, point
            // 12).
            if self.data_device.is_none() {
                self.data_device = self.data_device_manager.as_ref().map(|manager| manager.get_data_device(qh, &seat));
            }
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer {
            if let Some(pointer) = self.pointer.take() {
                pointer.release();
            }
            // No leave comes from a pointer that is gone: what is hovered, pressed or dragged is let go (ADR 0096).
            for bar in &self.bars {
                let (surface, action) = (bar.id, PointerAction::Leave);
                self.events.push(BackendEvent::Pointer { surface, action, button: Button::Left, x: 0.0, y: 0.0 });
            }
        }
        if capability == Capability::Keyboard {
            if let Some(keyboard) = self.keyboard.take() {
                keyboard.release();
            }
            self.focus = None;
            self.entered = None;
            self.early.clear();
            self.repeat.stop();
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        // In order: the shell applies them in this order (ADR 0032). Other buttons and axis events are ignored.
        for event in events {
            if let PointerEventKind::Axis { horizontal, vertical, source, .. } = &event.kind {
                // A scroll that moves nothing (a stop) is no event. The point is the pointer's, as a press's is.
                let (dx, dy) = scroll_way(horizontal, vertical, *source);
                if let Some(bar) = self.bars.iter().find(|bar| bar.wl_surface() == &event.surface) {
                    if (dx, dy) != (0.0, 0.0) {
                        self.events.push(BackendEvent::Scroll {
                            surface: bar.id,
                            x: event.position.0 as f32 - bar.margin,
                            y: event.position.1 as f32 - bar.margin,
                            dx,
                            dy,
                        });
                    }
                }
                continue;
            }
            // A press of any of the three buttons sets the serial, so that its handlers may ask for a token (ADR 0109).
            if let PointerEventKind::Press { button, serial, .. } = &event.kind {
                if button_of(*button).is_some() {
                    self.input_serial = Some(*serial);
                    self.input_surface = Some(event.surface.clone());
                }
            }
            let (action, button) = match &event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => (PointerAction::Move, Button::Left),
                PointerEventKind::Press { button, .. } => match button_of(*button) {
                    Some(button) => (PointerAction::Down, button),
                    None => continue,
                },
                PointerEventKind::Release { button, .. } => match button_of(*button) {
                    Some(button) => (PointerAction::Up, button),
                    None => continue,
                },
                PointerEventKind::Leave { .. } => (PointerAction::Leave, Button::Left),
                _ => continue,
            };
            if let Some(bar) = self.bars.iter().find(|bar| bar.wl_surface() == &event.surface) {
                // The shell's points are the content's (ADR 0083): the surface's point less the margin of a popup.
                self.events.push(BackendEvent::Pointer {
                    surface: bar.id,
                    action,
                    button,
                    x: event.position.0 as f32 - bar.margin,
                    y: event.position.1 as f32 - bar.margin,
                });
            }
        }
    }
}

impl App {
    /// Copies `text` as the selection of the seat, with the serial of the last press or key. Without a serial or a data
    /// device nothing is copied (ADR 0101, #255, point 10).
    pub(crate) fn copy(&mut self, text: String, qh: &QueueHandle<Self>) {
        let (Some(serial), Some(manager), Some(device)) =
            (self.input_serial, self.data_device_manager.as_ref(), self.data_device.as_ref())
        else {
            return;
        };
        let source = manager.create_copy_paste_source(qh, COPY_TYPES);
        source.set_selection(device, serial);
        self.copy_source = Some(source);
        self.clipboard = Some(Arc::from(text));
    }

    /// The text of the clipboard for a paste (ADR 0101, #255, point 10). Our own copy answers from memory (point 12).
    /// Else the selection's first offered type of `PASTE_TYPES` is read through a pipe, which the transfers read.
    pub(crate) fn paste(&mut self) -> Paste {
        if let Some(text) = &self.clipboard {
            return Paste::Now(Some(text.to_string()));
        }
        let Some(offer) = self.data_device.as_ref().and_then(|device| device.data().selection_offer()) else {
            return Paste::Now(None);
        };
        let mime = offer.with_mime_types(|types| {
            PASTE_TYPES.into_iter().find(|wanted| types.iter().any(|offered| offered.as_str() == *wanted))
        });
        let Some(mime) = mime else {
            return Paste::Now(None);
        };
        match offer.receive(mime.to_string()) {
            Ok(pipe) => {
                let number = self.next_paste;
                self.next_paste += 1;
                self.transfers.read(number, pipe.into(), Instant::now());
                Paste::Later(number)
            }
            Err(_) => Paste::Now(None),
        }
    }

    /// An activation token for the program that the user's input is for (ADR 0103, point 5 and its Details). The
    /// request carries the seat and the serial of the last press or key, and the surface of that press or key while a
    /// bar of the shell has it: an empty token of the compositor is None. Without the global or a serial nothing is
    /// asked, and the answer is None now. The token comes later as `ActivationHandler::new_token`, with the number the
    /// request was given.
    pub(crate) fn activation_token(&mut self, qh: &QueueHandle<Self>) -> Token {
        let (Some(serial), Some(seat)) = (self.input_serial, self.seat.clone()) else {
            return Token::Now(None);
        };
        let surface =
            self.input_surface.clone().filter(|surface| self.bars.iter().any(|bar| bar.wl_surface() == surface));
        let Some(activation) = self.activation.as_ref() else {
            return Token::Now(None);
        };
        let number = self.next_token;
        self.next_token += 1;
        activation.request_token(
            qh,
            RequestData { app_id: None, seat_and_serial: Some((seat, serial)), surface, udata: number },
        );
        Token::Later(number)
    }

    /// The shell id of the bar whose layer surface is `surface`, if it is one.
    fn bar_id(&self, surface: &wl_surface::WlSurface) -> Option<SurfaceId> {
        self.bars.iter().find(|bar| bar.wl_surface() == surface).map(|bar| bar.id)
    }

    /// The key event of a press or a repeat on `surface`, with the modifiers the compositor last reported (#251).
    pub(crate) fn key_event(&self, surface: SurfaceId, name: String, text: String, repeat: bool) -> BackendEvent {
        Self::key_event_with(surface, name, text, self.modifiers, repeat)
    }

    /// A key event of `surface` with the modifiers `modifiers` (the kept keys of a lock screen have their own, #308).
    pub(crate) fn key_event_with(
        surface: SurfaceId,
        name: String,
        text: String,
        modifiers: Modifiers,
        repeat: bool,
    ) -> BackendEvent {
        BackendEvent::Key {
            surface,
            name,
            text,
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            super_: modifiers.logo,
            repeat,
        }
    }

    /// Whether the keyboard is on a lock screen whose bar is not open or has drawn no frame yet (#308): no node takes the keys,
    /// so they are kept.
    fn keyboard_on_unshown_lock(&self) -> bool {
        let (Some(lock), Some(entered)) = (self.lock.as_ref(), self.entered.as_ref()) else {
            return false;
        };
        let shown = |bar: &Bar| bar.wl_surface() == entered && matches!(bar.role, Role::Lock { shown: true, .. });
        lock.screens.iter().any(|screen| screen.surface.wl_surface() == entered) && !self.bars.iter().any(shown)
    }

    /// The bar `id` has drawn a frame. With the first one of a lock screen its field has the focus, so the keys typed before
    /// come now, in order, with the modifiers of their moment (#308), if the keyboard is on this screen.
    pub(crate) fn lock_shown(&mut self, id: SurfaceId) {
        let Some(bar) = self.bars.iter_mut().find(|bar| bar.id == id) else {
            return;
        };
        let Role::Lock { shown, .. } = &mut bar.role else {
            return;
        };
        if std::mem::replace(shown, true) || self.focus != Some(id) {
            return;
        }
        for (name, text, modifiers) in self.early.take() {
            self.events.push(Self::key_event_with(id, name, text, modifiers, false));
        }
    }

    /// The repeat of the held key that is due now, as a key event of the focused surface (#251).
    pub(crate) fn due_repeat(&mut self) {
        let Some(surface) = self.focus else {
            return;
        };
        if let Some((name, text)) = self.repeat.due(Instant::now()) {
            let key = self.key_event(surface, name, text, true);
            self.events.push(key);
        }
    }
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        // The keyboard focus goes to the surface the compositor entered, a bar or a panel of the shell; another surface takes
        // none (#125).
        self.focus = self.bar_id(surface);
        self.entered = Some(surface.clone());
        self.repeat.stop();
        self.events.push(BackendEvent::Focus(self.focus));
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        self.focus = None;
        self.entered = None;
        self.early.clear();
        self.repeat.stop();
        self.events.push(BackendEvent::Focus(None));
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        // The serial of the key is the one a popup grabs with (#119).
        self.input_serial = Some(serial);
        let name = xkb::keysym_get_name(event.keysym);
        let text = event.utf8.unwrap_or_default();
        // A lock screen without a frame of its bar keeps the key for it (#308).
        if self.keyboard_on_unshown_lock() {
            self.early.keep(name, text, self.modifiers);
            return;
        }
        // The key goes to the focused surface; a key without a focused bar is dropped. It repeats while it is held (#251).
        let Some(surface) = self.focus else {
            return;
        };
        self.input_surface = self.bars.iter().find(|bar| bar.id == surface).map(|bar| bar.wl_surface().clone());
        self.repeat.press(event.raw_code, event.keysym.is_modifier_key(), &name, &text, Instant::now());
        let key = self.key_event(surface, name, text, false);
        self.events.push(key);
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        // A repeat that the compositor's own timer sent: it is an event like the repeats of the loop (#251).
        let Some(surface) = self.focus else {
            return;
        };
        let key = self.key_event(surface, xkb::keysym_get_name(event.keysym), event.utf8.unwrap_or_default(), true);
        self.events.push(key);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.repeat.release(event.raw_code);
    }

    fn update_repeat_info(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        info: RepeatInfo,
    ) {
        self.repeat.info(match info {
            RepeatInfo::Repeat { rate, delay } => Some((rate.get(), delay)),
            RepeatInfo::Disable => None,
        });
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
    }
}

impl DataDeviceHandler for App {
    // Drag and drop is not used: the handlers see the events and do nothing with them (ADR 0101, #255, point 12).
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_device::WlDataDevice,
        _: f64,
        _: f64,
        _: &wl_surface::WlSurface,
    ) {
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice) {}

    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice, _: f64, _: f64) {}

    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice) {}

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_device::WlDataDevice) {}
}

impl DataOfferHandler for App {
    fn source_actions(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}

    fn selected_action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: DndAction) {}
}

impl DataSourceHandler for App {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_data_source::WlDataSource,
        _: Option<String>,
    ) {
    }

    /// The compositor asks for our text: it is written into the pipe by the transfers, which go on after this (ADR
    /// 0101, #255, point 12). A source that is not ours gets no text, and its pipe is closed.
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &wl_data_source::WlDataSource,
        _: String,
        fd: WritePipe,
    ) {
        if let (Some(ours), Some(text)) = (&self.copy_source, &self.clipboard) {
            if ours.inner() == source {
                self.transfers.write(text.clone(), fd.into(), Instant::now());
            }
        }
    }

    /// Another client took the selection: our text is gone. A write that runs keeps its own copy of the text.
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &wl_data_source::WlDataSource) {
        if self.copy_source.as_ref().is_some_and(|ours| ours.inner() == source) {
            self.copy_source = None;
            self.clipboard = None;
        }
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_source::WlDataSource) {}

    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_source::WlDataSource) {}

    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_data_source::WlDataSource, _: DndAction) {}
}

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, window: &Window) {
        if let Some(bar) = self.bars.iter().find(|bar| bar.is_window(window)) {
            self.events.push(BackendEvent::CloseRequested(bar.id));
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        window: &Window,
        configure: WindowConfigure,
        _: u32,
    ) {
        let Some(bar) = self.bars.iter_mut().find(|bar| bar.is_window(window)) else {
            return;
        };
        let Role::Window { own_size, .. } = &mut bar.role else {
            return;
        };
        let (width, height) = configure.new_size;
        let size = (
            width.map_or(own_size.0, |width| width.get() as f32),
            height.map_or(own_size.1, |height| height.get() as f32),
        );
        if !(configure.is_tiled() || configure.is_maximized() || configure.is_fullscreen()) {
            *own_size = size;
        }
        // A configure that only changes the state, such as the focus, needs no frame.
        let changed = std::mem::replace(&mut bar.size, size) != size;
        if !std::mem::replace(&mut bar.configured, true) || changed {
            self.events.push(BackendEvent::Resized(bar.id));
        }
    }
}

impl PopupHandler for App {
    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup, config: PopupConfigure) {
        // The compositor placed the popup at `config.position`, in its parent's coordinates (#119).
        let Some(bar) = self.bars.iter_mut().find(|bar| bar.is_popup(popup)) else {
            return;
        };
        bar.configured = true;
        let id = bar.id;
        let (x, y) = config.position;
        self.events.push(BackendEvent::PopupPlaced { surface: id, x: x as f32, y: y as f32 });
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        // The compositor dismissed the popup: it is not drawn again, and the shell runs its dismissal (#119).
        let Some(bar) = self.bars.iter_mut().find(|bar| bar.is_popup(popup)) else {
            return;
        };
        bar.closed = true;
        let id = bar.id;
        self.events.push(BackendEvent::PopupDone(id));
    }
}

/// The positioner of a popup (#119, ADR 0072 point 5): the anchor, the gravity and the constraint adjustment for `popup`,
/// from the table of the placements. `Stretch` is aligned as `Start`. The gap is not an offset: see `anchor_rect`.
pub(crate) fn positioner_params(popup: &PopupDesc) -> (Anchor, Gravity, ConstraintAdjustment) {
    use ConstraintAdjustment as C;
    // The anchor and the gravity of a placement, for its start, centre and end aligns.
    let (start, center, end) = match popup.placement {
        Placement::Below => (
            (Anchor::BottomLeft, Gravity::BottomRight),
            (Anchor::Bottom, Gravity::Bottom),
            (Anchor::BottomRight, Gravity::BottomLeft),
        ),
        Placement::Above => {
            ((Anchor::TopLeft, Gravity::TopRight), (Anchor::Top, Gravity::Top), (Anchor::TopRight, Gravity::TopLeft))
        }
        Placement::Right => (
            (Anchor::TopRight, Gravity::BottomRight),
            (Anchor::Right, Gravity::Right),
            (Anchor::BottomRight, Gravity::TopRight),
        ),
        Placement::Left => (
            (Anchor::TopLeft, Gravity::BottomLeft),
            (Anchor::Left, Gravity::Left),
            (Anchor::BottomLeft, Gravity::TopLeft),
        ),
    };
    let (anchor, gravity) = match popup.align {
        Align::Start | Align::Stretch => start,
        Align::Center => center,
        Align::End => end,
    };
    let adjustment = match popup.placement {
        Placement::Below | Placement::Above => C::FlipY | C::SlideX,
        Placement::Right | Placement::Left => C::FlipX | C::SlideY,
    };
    (anchor, gravity, adjustment)
}

/// The anchor rectangle of a popup, in its parent's coordinates (#119, ADR 0072 point 5): the anchor, rounded, and grown by
/// the gap `offset` on both sides of the main axis (up and down for Below and Above, left and right otherwise), at least
/// 1 by 1. The gap is in the rectangle and not in an offset of the positioner: a flip inverts the anchor and the gravity and
/// keeps the offset as it is (sway does), so an offset would put the gap on the wrong side of a flipped popup.
pub(crate) fn anchor_rect(popup: &PopupDesc) -> (i32, i32, i32, i32) {
    let a = popup.anchor;
    let o = popup.offset.round() as i32;
    let (x, y, w, h) = (a.x.round() as i32, a.y.round() as i32, a.w.round() as i32, a.h.round() as i32);
    let (x, y, w, h) = match popup.placement {
        Placement::Below | Placement::Above => (x, y - o, w, h + 2 * o),
        Placement::Left | Placement::Right => (x - o, y, w + 2 * o, h),
    };
    (x, y, w.max(1), h.max(1))
}

impl ActivationHandler for App {
    /// The number of the request, which the token answers (ADR 0103, point 5 and its Details).
    type RequestUdata = u64;

    /// The compositor issued the token of request `data.udata`. An empty token is none (ADR 0103, point 5 and its
    /// Details).
    fn new_token(&mut self, token: String, data: &RequestData<u64>) {
        let token = (!token.is_empty()).then_some(token);
        self.events.push(BackendEvent::Token { number: data.udata, token });
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }

    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
smithay_client_toolkit::delegate_dispatch2!(App);

#[cfg(test)]
mod tests {
    use super::{anchor_rect, button_of, positioner_params, scroll_way, EarlyKeys, EARLY_KEYS_LIMIT, WHEEL_STEP};
    use kachel_ui::{Align, Bounds, Button, Placement, PopupDesc, SurfaceId};
    use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_positioner::{
        Anchor, ConstraintAdjustment as C, Gravity,
    };
    use smithay_client_toolkit::seat::keyboard::Modifiers;
    use smithay_client_toolkit::seat::pointer::AxisScroll;
    use wayland_client::protocol::wl_pointer::AxisSource;

    /// A wheel notch is `WHEEL_STEP` px: a `value120` of 120 is one, and so is a `discrete` step of 1.
    #[test]
    fn a_wheel_notch_moves_a_step_and_a_finger_moves_its_pixels() {
        let notch = AxisScroll { value120: 120, ..Default::default() };
        assert_eq!(scroll_way(&AxisScroll::default(), &notch, Some(AxisSource::Wheel)), (0.0, WHEEL_STEP));
        let two = AxisScroll { value120: -240, ..Default::default() };
        assert_eq!(
            scroll_way(&AxisScroll::default(), &two, None),
            (0.0, -2.0 * WHEEL_STEP),
            "a value120 is a wheel even with no source"
        );
        let step = AxisScroll { discrete: 1, ..Default::default() };
        assert_eq!(scroll_way(&step, &AxisScroll::default(), Some(AxisSource::WheelTilt)), (WHEEL_STEP, 0.0));
        let finger = AxisScroll { absolute: 7.5, ..Default::default() };
        assert_eq!(scroll_way(&AxisScroll::default(), &finger, Some(AxisSource::Finger)), (0.0, 7.5));
    }

    /// A stop, or a scroll that moves nothing, is (0, 0) on both axes; each axis is its own.
    #[test]
    fn a_stop_moves_nothing_and_the_axes_are_separate() {
        let stop = AxisScroll { stop: true, ..Default::default() };
        assert_eq!(scroll_way(&stop, &stop, Some(AxisSource::Finger)), (0.0, 0.0));
        let both = AxisScroll { absolute: -3.0, ..Default::default() };
        let wheel = AxisScroll { value120: 120, ..Default::default() };
        assert_eq!(scroll_way(&both, &wheel, Some(AxisSource::Continuous)), (-3.0, WHEEL_STEP));
    }

    fn popup(placement: Placement, align: Align) -> PopupDesc {
        PopupDesc {
            parent: SurfaceId(1),
            x: 0.0,
            y: 0.0,
            grab: false,
            anchor: Bounds::default(),
            placement,
            align,
            offset: 4.0,
            margin: 0.0,
        }
    }

    /// The twelve rows of the table of ADR 0072 (#119): each placement with each align.
    #[test]
    fn the_positioner_of_each_placement_and_align_is_the_table() {
        let rows = [
            (Placement::Below, Align::Start, Anchor::BottomLeft, Gravity::BottomRight, C::FlipY | C::SlideX),
            (Placement::Below, Align::Center, Anchor::Bottom, Gravity::Bottom, C::FlipY | C::SlideX),
            (Placement::Below, Align::End, Anchor::BottomRight, Gravity::BottomLeft, C::FlipY | C::SlideX),
            (Placement::Above, Align::Start, Anchor::TopLeft, Gravity::TopRight, C::FlipY | C::SlideX),
            (Placement::Above, Align::Center, Anchor::Top, Gravity::Top, C::FlipY | C::SlideX),
            (Placement::Above, Align::End, Anchor::TopRight, Gravity::TopLeft, C::FlipY | C::SlideX),
            (Placement::Right, Align::Start, Anchor::TopRight, Gravity::BottomRight, C::FlipX | C::SlideY),
            (Placement::Right, Align::Center, Anchor::Right, Gravity::Right, C::FlipX | C::SlideY),
            (Placement::Right, Align::End, Anchor::BottomRight, Gravity::TopRight, C::FlipX | C::SlideY),
            (Placement::Left, Align::Start, Anchor::TopLeft, Gravity::BottomLeft, C::FlipX | C::SlideY),
            (Placement::Left, Align::Center, Anchor::Left, Gravity::Left, C::FlipX | C::SlideY),
            (Placement::Left, Align::End, Anchor::BottomLeft, Gravity::TopLeft, C::FlipX | C::SlideY),
        ];
        for (placement, align, anchor, gravity, adjustment) in rows {
            assert_eq!(
                positioner_params(&popup(placement, align)),
                (anchor, gravity, adjustment),
                "{placement:?} {align:?}"
            );
        }
    }

    /// The gap is grown into the anchor rectangle on both sides of the main axis, so a flipped popup keeps it (#119).
    #[test]
    fn the_gap_is_in_the_anchor_rectangle_on_both_sides_of_the_main_axis() {
        let anchored = |placement| PopupDesc {
            anchor: Bounds { x: 2.0, y: 2.0, w: 48.0, h: 26.0 },
            offset: 4.0,
            ..popup(placement, Align::Center)
        };
        assert_eq!(anchor_rect(&anchored(Placement::Below)), (2, -2, 48, 34));
        assert_eq!(anchor_rect(&anchored(Placement::Above)), (2, -2, 48, 34));
        assert_eq!(anchor_rect(&anchored(Placement::Right)), (-2, 2, 56, 26));
        assert_eq!(anchor_rect(&anchored(Placement::Left)), (-2, 2, 56, 26));
        let none = PopupDesc { offset: 0.0, ..anchored(Placement::Below) };
        assert_eq!(anchor_rect(&none), (2, 2, 48, 26), "no gap: the anchor itself");
    }

    #[test]
    fn stretch_is_aligned_as_start() {
        assert_eq!(
            positioner_params(&popup(Placement::Below, Align::Stretch)),
            positioner_params(&popup(Placement::Below, Align::Start))
        );
    }

    /// The codes of linux/input-event-codes.h that the pointer maps to a button (ADR 0109): left, right and middle. A side
    /// button is none of them, and gets no event.
    #[test]
    fn the_codes_of_the_buttons_map_to_them() {
        assert_eq!(button_of(0x110), Some(Button::Left), "BTN_LEFT");
        assert_eq!(button_of(0x111), Some(Button::Right), "BTN_RIGHT");
        assert_eq!(button_of(0x112), Some(Button::Middle), "BTN_MIDDLE");
        assert_eq!(button_of(0x113), None, "BTN_SIDE is no button of the shell");
    }

    #[test]
    fn the_early_keys_are_kept_in_order_and_taken_once() {
        let mut early = EarlyKeys::default();
        let modifiers = Modifiers::default();
        assert!(early.keep("l".to_string(), "l".to_string(), modifiers));
        assert!(early.keep("Return".to_string(), String::new(), modifiers));
        let taken = early.take();
        let names: Vec<&str> = taken.iter().map(|(name, _, _)| name.as_str()).collect();
        assert_eq!(names, ["l", "Return"]);
        assert!(early.take().is_empty(), "the keys come once");
    }

    #[test]
    fn a_key_over_the_limit_is_dropped_and_the_kept_ones_stay() {
        let mut early = EarlyKeys::default();
        let modifiers = Modifiers::default();
        for _ in 0..EARLY_KEYS_LIMIT {
            assert!(early.keep("a".to_string(), "a".to_string(), modifiers));
        }
        assert!(!early.keep("b".to_string(), "b".to_string(), modifiers));
        let kept = early.take();
        assert_eq!(kept.len(), EARLY_KEYS_LIMIT);
        assert!(kept.iter().all(|(name, _, _)| name == "a"), "the key over the limit is not among them");
    }

    #[test]
    fn clear_drops_the_kept_keys_so_that_a_later_screen_gets_none() {
        let mut early = EarlyKeys::default();
        early.keep("a".to_string(), "a".to_string(), Modifiers::default());
        early.clear();
        assert!(early.take().is_empty());
    }
}
