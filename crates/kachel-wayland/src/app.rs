//! The state of the Wayland client and the handlers of its protocols (sctk): the outputs, the layer surfaces of the bars and
//! the pointer (ADR 0032). The handlers only record what happened; the shell applies it between two iterations of the loop
//! (`BackendEvent`, `SurfaceBackend::take_events`).

use kachel_ui::{BackendEvent, PointerAction, SurfaceId};
use niri_ipc::{LogicalOutput, Output};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::output::{OutputHandler, OutputInfo, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers};
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::wlr_layer::{LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::{delegate_registry, registry_handlers};
use std::collections::BTreeMap;
use wayland_client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_surface};
use wayland_client::{Connection, QueueHandle};
use xkbcommon::xkb;

/// `BTN_LEFT` of linux/input-event-codes.h: the button that clicks (ADR 0032).
const BTN_LEFT: u32 = 0x110;

/// The GPU surface of a bar in the GPU renderer (ADR 0063): the surface, and the size and format it is configured for.
pub(crate) struct GpuSurface {
    pub(crate) surface: wgpu::Surface<'static>,
    pub(crate) size: Option<(u32, u32)>,
    pub(crate) format: wgpu::TextureFormat,
}

/// A bar: a layer surface on an output, with the state of its frames.
pub(crate) struct Bar {
    /// The GPU surface, if the bar is drawn by the GPU. It is the first field: it is dropped before the layer surface.
    pub(crate) gpu: Option<GpuSurface>,
    pub(crate) id: SurfaceId,
    pub(crate) layer: LayerSurface,
    /// The logical size: the size the bar was asked for, until the compositor configures it.
    pub(crate) size: (f32, f32),
    /// The compositor has configured the surface, so it may be drawn.
    pub(crate) configured: bool,
    /// A frame was committed and its callback has not come yet (ADR 0032: one frame in flight).
    pub(crate) frame_pending: bool,
    /// The compositor closed the surface; it is not drawn again.
    pub(crate) closed: bool,
}

/// The dispatch state of the client.
pub(crate) struct App {
    pub(crate) registry_state: RegistryState,
    pub(crate) output_state: OutputState,
    pub(crate) seat_state: SeatState,
    pub(crate) compositor: CompositorState,
    pub(crate) layer_shell: LayerShell,
    pub(crate) pointer: Option<wl_pointer::WlPointer>,
    /// The keyboard of the seat, with the keymap the compositor sends (ADR 0071, #116).
    pub(crate) keyboard: Option<wl_keyboard::WlKeyboard>,
    /// The bar that has the keyboard focus: the layer surface the compositor entered last (#116).
    pub(crate) focus: Option<SurfaceId>,
    /// The modifiers of the keyboard, as the compositor last reported them.
    pub(crate) modifiers: Modifiers,
    pub(crate) bars: Vec<Bar>,
    /// What the handlers saw since the last `take_events`, in order.
    pub(crate) events: Vec<BackendEvent>,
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
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: i32) {
        // The scale of a bar is the one it was opened with; following a change is not done yet (ADR 0032).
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
        if let Some(bar) = self.bars.iter_mut().find(|bar| bar.layer.wl_surface() == surface) {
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

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.outputs_changed(None);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.outputs_changed(None);
    }

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.outputs_changed(Some(&output));
    }
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        // The compositor removed the bar (its output is gone). The shell closes it when the output leaves the outputs.
        if let Some(bar) = self.bars.iter_mut().find(|bar| bar.layer.wl_surface() == layer.wl_surface()) {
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
        let Some(bar) = self.bars.iter_mut().find(|bar| bar.layer.wl_surface() == layer.wl_surface()) else {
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

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            // The keymap is the one the compositor sends: the user's layout (ADR 0071).
            self.keyboard = self.seat_state.get_keyboard(qh, &seat, None).ok();
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Pointer {
            if let Some(pointer) = self.pointer.take() {
                pointer.release();
            }
        }
        if capability == Capability::Keyboard {
            if let Some(keyboard) = self.keyboard.take() {
                keyboard.release();
            }
            self.focus = None;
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
            let action = match &event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => PointerAction::Move,
                PointerEventKind::Press { button, .. } if *button == BTN_LEFT => PointerAction::Down,
                PointerEventKind::Release { button, .. } if *button == BTN_LEFT => PointerAction::Up,
                PointerEventKind::Leave { .. } => PointerAction::Leave,
                _ => continue,
            };
            if let Some(bar) = self.bars.iter().find(|bar| bar.layer.wl_surface() == &event.surface) {
                self.events.push(BackendEvent::Pointer {
                    surface: bar.id,
                    action,
                    x: event.position.0 as f32,
                    y: event.position.1 as f32,
                });
            }
        }
    }
}

impl App {
    /// The shell id of the bar whose layer surface is `surface`, if it is one.
    fn bar_id(&self, surface: &wl_surface::WlSurface) -> Option<SurfaceId> {
        self.bars.iter().find(|bar| bar.layer.wl_surface() == surface).map(|bar| bar.id)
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
        // The keyboard focus goes to the bar the compositor entered; a surface that is not a bar takes none.
        self.focus = self.bar_id(surface);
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
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        // The key goes to the focused surface; a key without a focused bar is dropped. Releases and repeats are ignored
        // (no repeat in M5, ADR 0032 amendment).
        let Some(surface) = self.focus else {
            return;
        };
        self.events.push(BackendEvent::Key {
            surface,
            name: xkb::keysym_get_name(event.keysym),
            text: event.utf8.unwrap_or_default(),
            ctrl: self.modifiers.ctrl,
            alt: self.modifiers.alt,
            shift: self.modifiers.shift,
            super_: self.modifiers.logo,
        });
    }

    fn repeat_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}

    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {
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

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }

    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
smithay_client_toolkit::delegate_dispatch2!(App);
