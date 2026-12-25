//! The GPU path (ADR 0060): wgpu draws the rectangles and borders as instanced signed-distance quads into an offscreen
//! texture, glyphon draws the text with the `FontSystem` the caller laid it out with. Commands are drawn in paint order: the
//! rectangles between two lines of text form one draw call, each run of text its own text renderer.

use glyphon::cosmic_text::{Buffer, Ellipsize, EllipsizeHeightLimit, Metrics, Shaping, Wrap};
use glyphon::{
    Cache, Color, ColorMode, FontSystem, Resolution, SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer,
    Viewport,
};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Arc, Weak};

use wgpu::rwh;
use wgpu::util::DeviceExt;

use crate::image;
use crate::paint::{attrs_in, line_height, set_pieces, Command, DrawList, Layer, Pieces, MIN_TEXT_SIZE};
use crate::{chosen_drivers, DriverChoice, Frame, RenderError};
use kachel_image::Picture;

/// The end of an E0028 message when `choose_vulkan_drivers` hid the software drivers (ADR 0066).
const HIDDEN_DRIVERS_HINT: &str = "; kachel hid the software Vulkan drivers (lavapipe, dzn) because no VK_* driver variable is set: set VK_LOADER_DRIVERS_SELECT='*' to use them";

/// The E0028 error of a failed adapter or device request, with the hint of the driver choice when kachel made one.
fn no_adapter(error: impl std::fmt::Display) -> RenderError {
    let reason = error.to_string();
    match chosen_drivers() {
        Some(DriverChoice::Select(globs)) => RenderError::NoAdapter(format!(
            "{reason}; kachel loaded only the Vulkan drivers {globs} for this machine's GPU because no VK_* driver variable is set: set VK_LOADER_DRIVERS_SELECT='*' to load them all"
        )),
        Some(DriverChoice::Disable(_)) => RenderError::NoAdapter(format!("{reason}{HIDDEN_DRIVERS_HINT}")),
        None => RenderError::NoAdapter(reason),
    }
}

/// One rectangle, border, shadow or gradient in device pixels, as the vertex data of the quad pipeline. `params.w` is the
/// kind: 0 for a rectangle or border, 1 for a shadow, 2 for a gradient (ADR 0070).
/// - A rectangle or border: `params` is the outer radius, the radius of the hole, whether there is a hole (1.0 for a
///   border with an inner area) and the kind; `inner` is the hole.
/// - A shadow: `rect` is the quad, `inner` the shadow rectangle, `params` the radius of the shadow rectangle, its blur
///   sigma, the radius of the element and the kind; `extra[0]` is the element rectangle, which the shadow is not painted
///   under; `color` is the shadow colour.
/// - A gradient: `rect` is the rectangle, `params` the radius and the kind; `extra[0]` is the unit direction, the length
///   of the gradient line and whether there is a middle stop; `extra[1..4]` are the stops (from, middle, to) in
///   premultiplied OKLab with the alpha in the fourth component. `extra[2]` is the middle stop, or, when `extra[2][2]` is
///   1, the range `[t0, t1]` of a segment of a gradient with more than three stops (M6-04): then `extra[1]` and `extra[3]`
///   are the two stops of the segment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Quad {
    pub(crate) rect: [f32; 4],
    pub(crate) inner: [f32; 4],
    pub(crate) params: [f32; 4],
    pub(crate) color: [f32; 4],
    pub(crate) extra: [[f32; 4]; 4],
}

/// One line of text in device pixels: its text, its top left corner, its font size and line height, its weight and colour.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextRun {
    pub(crate) text: String,
    pub(crate) left: f32,
    pub(crate) top: f32,
    pub(crate) size: f32,
    pub(crate) line: f32,
    pub(crate) weight: i64,
    pub(crate) color: [u8; 4],
    /// The faces of the text: the bundled font, or the project's and system faces of its runs (M7-13, M7-14).
    pub(crate) faces: Pieces,
    /// The width the line is cut to, in device pixels (M7-15): the line ends in "…" inside it. None: not cut.
    pub(crate) width: Option<f32>,
}

/// A step of the GPU path, in paint order: the quads of consecutive rectangles, or the text of consecutive lines.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    Quads(Vec<Quad>),
    Text(Vec<TextRun>),
    /// A layer drawn at `offset` (device pixels) with `opacity`: its texture is drawn in this step (ADR 0078, M7-05).
    Layer {
        layer: Arc<Layer>,
        offset: [i32; 2],
        opacity: f32,
    },
    /// A `Shader` paint: one step, drawn over its box (ADR 0079).
    Shader(ShaderDraw),
    /// An effect: one step, drawn over its box and margin with the picture of its content (#174).
    Effect(EffectDraw),
    /// An `Image` paint: one draw per piece, in order (M7-10, ADR 0079).
    Image(ImageDraw),
    /// The scissor of the steps after it, `[x, y, w, h]` in device pixels of the texture; `None` is the whole texture
    /// (a clip, #252).
    Clip(Option<[u32; 4]>),
}

/// One `Image` paint in device pixels: its picture, its pieces (each the rectangle it covers on the surface and the
/// part of the picture it shows, in picture pixels), the box it is clipped to and the radius of its corners, and its
/// opacity.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ImageDraw {
    pub(crate) picture: Arc<Picture>,
    pub(crate) pieces: Vec<([f32; 4], [f32; 4])>,
    pub(crate) clip: [f32; 4],
    pub(crate) radius: f32,
    pub(crate) opacity: f32,
}

/// One effect in device pixels: its shader draw (the box, the margin in `style.w`), its content, the texture of the
/// content (a layer) and where the texture lies: `content_box` is the device pixel of the box's corner minus the
/// texture's corner, and the size of the texture, both in logical pixels (the `kachel_content_box` of the shader).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EffectDraw {
    pub(crate) draw: ShaderDraw,
    pub(crate) layer: Arc<Layer>,
    pub(crate) content_box: [f32; 4],
}

/// One `Shader` paint in device pixels: its box `rect`, the radius of its corners, its opacity, the scale of the list
/// (device pixels per logical pixel, so the shader reads `pos` and `size` in logical pixels), its compiled file and its
/// parameter block.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ShaderDraw {
    pub(crate) rect: [f32; 4],
    pub(crate) radius: f32,
    pub(crate) opacity: f32,
    pub(crate) scale: f32,
    pub(crate) shader: Arc<kachel_shader::Compiled>,
    pub(crate) params: Vec<u8>,
    /// `in.time` (seconds) and `in.pointer` (logical pixels, relative to the box), as the uniform's `clock` (M7-07).
    pub(crate) time: f32,
    pub(crate) pointer: [f32; 2],
    /// The margin of an effect in logical pixels, drawn around the box (0 for a paint) (#174).
    pub(crate) margin: f32,
}

/// The geometry of a list: the steps in paint order, in device pixels (a radius is clamped to half the smaller side
/// first, a border's hole has the radius less the widest side). Positions are absolute: `list.origin`, the device pixel
/// of the list's top left corner, is subtracted from each of them (#174).
pub(crate) fn plan(list: &DrawList) -> Vec<Step> {
    let s = list.scale;
    let [ox, oy] = list.origin.map(|v| v as f32);
    let mut steps: Vec<Step> = Vec::new();
    // Set by a clip that shows nothing: the commands up to the next clip are left out (#252).
    let mut hidden = false;
    for command in &list.commands {
        if let Command::Clip { rect } = command {
            hidden = false;
            match rect {
                None => steps.push(Step::Clip(None)),
                Some(rect) => match scissor(list, *rect) {
                    Some(device) => steps.push(Step::Clip(Some(device))),
                    None => hidden = true,
                },
            }
            continue;
        }
        if hidden {
            continue;
        }
        match command {
            Command::Clip { .. } => unreachable!("a clip is handled above"),
            Command::Rect { rect: [x, y, w, h], radius, color } => {
                let r = radius.clamp(0.0, (w.min(*h) / 2.0).max(0.0));
                let quad = Quad {
                    rect: [x * s - ox, y * s - oy, w * s, h * s],
                    inner: [0.0; 4],
                    params: [r * s, 0.0, 0.0, 0.0],
                    color: unit(*color),
                    extra: [[0.0; 4]; 4],
                };
                quads(&mut steps).push(quad);
            }
            Command::Border { rect: [x, y, w, h], radius, widths, color } => {
                let [top, right, bottom, left] = *widths;
                let r = radius.clamp(0.0, (w.min(*h) / 2.0).max(0.0));
                let (iw, ih) = (w - left - right, h - top - bottom);
                let (inner, inner_r, has_hole) = if iw > 0.0 && ih > 0.0 {
                    let widest = widths.iter().copied().fold(0.0_f32, f32::max);
                    let inner_r = (r - widest).clamp(0.0, (iw.min(ih) / 2.0).max(0.0));
                    ([(x + left) * s - ox, (y + top) * s - oy, iw * s, ih * s], inner_r * s, 1.0)
                } else {
                    ([0.0; 4], 0.0, 0.0)
                };
                let quad = Quad {
                    rect: [x * s - ox, y * s - oy, w * s, h * s],
                    inner,
                    params: [r * s, inner_r, has_hole, 0.0],
                    color: unit(*color),
                    extra: [[0.0; 4]; 4],
                };
                quads(&mut steps).push(quad);
            }
            Command::Shadow { rect: [x, y, w, h], radius, x: dx, y: dy, blur, spread, color } => {
                let blur = blur.max(0.0);
                let (sw, sh) = ((w + 2.0 * spread).max(0.0), (h + 2.0 * spread).max(0.0));
                let (sx, sy) = (x + dx - spread, y + dy - spread);
                let shadow_r = (radius + spread).clamp(0.0, (sw.min(sh) / 2.0).max(0.0));
                let element_r = radius.clamp(0.0, (w.min(*h) / 2.0).max(0.0));
                // The quad covers the blur: 1.5 sigma on each side is 3 sigma of the Gaussian (ADR 0070).
                let e = 1.5 * blur * s;
                let quad = Quad {
                    rect: [sx * s - e - ox, sy * s - e - oy, sw * s + 2.0 * e, sh * s + 2.0 * e],
                    inner: [sx * s - ox, sy * s - oy, sw * s, sh * s],
                    params: [shadow_r * s, blur * s / 2.0, element_r * s, 1.0],
                    color: unit(*color),
                    extra: [[x * s - ox, y * s - oy, w * s, h * s], [0.0; 4], [0.0; 4], [0.0; 4]],
                };
                quads(&mut steps).push(quad);
            }
            Command::Gradient { rect: [x, y, w, h], radius, direction, stops } => {
                let r = radius.clamp(0.0, (w.min(*h) / 2.0).max(0.0));
                let [dx, dy] = direction_vector(*direction, *w, *h);
                // The gradient line in device pixels: the projection of the rectangle on the direction (CSS).
                let length = (w * dx).abs() + (h * dy).abs();
                let from = stops.first().map_or([0; 4], |stop| stop.1);
                let to = stops.last().map_or([0; 4], |stop| stop.1);
                if stops.len() > 3 {
                    // More than three stops (M6-04): one quad per segment, each over the whole rectangle and mixing its two
                    // stops over its own range of the gradient line.
                    for pair in stops.windows(2) {
                        let (t0, t1) = (pair[0].0, pair[1].0);
                        let quad = Quad {
                            rect: [x * s - ox, y * s - oy, w * s, h * s],
                            inner: [0.0; 4],
                            params: [r * s, 0.0, 0.0, 2.0],
                            color: [0.0; 4],
                            extra: [
                                [dx, dy, length * s, 0.0],
                                premultiplied_oklab(pair[0].1),
                                [t0, t1, 1.0, 0.0],
                                premultiplied_oklab(pair[1].1),
                            ],
                        };
                        quads(&mut steps).push(quad);
                    }
                    continue;
                }
                let via = (stops.len() == 3).then(|| stops[1].1);
                let quad = Quad {
                    rect: [x * s - ox, y * s - oy, w * s, h * s],
                    inner: [0.0; 4],
                    params: [r * s, 0.0, 0.0, 2.0],
                    color: [0.0; 4],
                    extra: [
                        [dx, dy, length * s, f32::from(u8::from(via.is_some()))],
                        premultiplied_oklab(from),
                        premultiplied_oklab(via.unwrap_or([0; 4])),
                        premultiplied_oklab(to),
                    ],
                };
                quads(&mut steps).push(quad);
            }
            Command::Layer { layer, offset, opacity } => {
                let offset = [offset[0] - list.origin[0], offset[1] - list.origin[1]];
                steps.push(Step::Layer { layer: layer.clone(), offset, opacity: *opacity });
            }
            Command::Shader { rect: [x, y, w, h], radius, shader, params, opacity, time, pointer } => {
                let r = radius.clamp(0.0, (w.min(*h) / 2.0).max(0.0));
                steps.push(Step::Shader(ShaderDraw {
                    rect: [x * s - ox, y * s - oy, w * s, h * s],
                    radius: r * s,
                    opacity: *opacity,
                    scale: s,
                    shader: shader.clone(),
                    params: params.clone(),
                    time: *time,
                    pointer: *pointer,
                    margin: 0.0,
                }));
            }
            Command::Effect { layer, rect: [x, y, w, h], margin, shader, params, opacity, time, pointer } => {
                let origin = layer.list.origin.map(|v| v as f32);
                let content_box = [
                    (x * s - origin[0]) / s,
                    (y * s - origin[1]) / s,
                    layer.list.width as f32 / s,
                    layer.list.height as f32 / s,
                ];
                let draw = ShaderDraw {
                    rect: [x * s - ox, y * s - oy, w * s, h * s],
                    radius: 0.0,
                    opacity: *opacity,
                    scale: s,
                    shader: shader.clone(),
                    params: params.clone(),
                    time: *time,
                    pointer: *pointer,
                    margin: *margin,
                };
                steps.push(Step::Effect(EffectDraw { draw, layer: layer.clone(), content_box }));
            }
            Command::Image { rect: [x, y, w, h], radius, picture, fit, slice, unit, opacity } => {
                let pieces: Vec<([f32; 4], [f32; 4])> =
                    image::pieces([*x, *y, *w, *h], picture.full, *fit, *slice, *unit)
                        .into_iter()
                        .map(|piece| {
                            let [px, py, pw, ph] = piece.dst;
                            ([px * s - ox, py * s - oy, pw * s, ph * s], piece.src)
                        })
                        .collect();
                if *opacity > 0.0 && !pieces.is_empty() {
                    let r = radius.clamp(0.0, (w.min(*h) / 2.0).max(0.0));
                    let clip = [x * s - ox, y * s - oy, w * s, h * s];
                    steps.push(Step::Image(ImageDraw {
                        picture: picture.clone(),
                        pieces,
                        clip,
                        radius: r * s,
                        opacity: *opacity,
                    }));
                }
            }
            Command::Text { text, x, y, size, weight, color, faces, width } => {
                let size = size.max(MIN_TEXT_SIZE);
                let run = TextRun {
                    text: text.clone(),
                    left: x * s - ox,
                    top: y * s - oy,
                    size: size * s,
                    line: line_height(size) * s,
                    weight: *weight,
                    color: *color,
                    faces: faces.clone(),
                    width: width.map(|w| w * s),
                };
                texts(&mut steps).push(run);
            }
        }
    }
    steps
}

/// The scissor of a clip `[x, y, w, h]` (logical pixels on the surface) in device pixels of the list's texture: each
/// edge is scaled, moved by the origin and rounded, then cut to the texture. `None` when nothing of it lies in the
/// texture.
fn scissor(list: &DrawList, [x, y, w, h]: [f32; 4]) -> Option<[u32; 4]> {
    let s = list.scale;
    let [ox, oy] = list.origin.map(|v| v as f32);
    let (width, height) = (list.width as f32, list.height as f32);
    let edge = |v: f32, max: f32| v.round().clamp(0.0, max) as u32;
    let left = edge(x * s - ox, width);
    let right = edge((x + w) * s - ox, width);
    let top = edge(y * s - oy, height);
    let bottom = edge((y + h) * s - oy, height);
    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
}

fn unit(c: [u8; 4]) -> [f32; 4] {
    c.map(|v| f32::from(v) / 255.0)
}

/// The unit direction of a gradient (ADR 0070): the sides are the axes (0 up, clockwise, to 7 up-left), and a corner
/// points at the corner: `(sx * h, sy * w)` normalized, so the 50% line runs through the two other corners (CSS).
fn direction_vector(direction: u8, w: f32, h: f32) -> [f32; 2] {
    let (sx, sy): (f32, f32) = match direction % 8 {
        0 => (0.0, -1.0),
        1 => (1.0, -1.0),
        2 => (1.0, 0.0),
        3 => (1.0, 1.0),
        4 => (0.0, 1.0),
        5 => (-1.0, 1.0),
        6 => (-1.0, 0.0),
        _ => (-1.0, -1.0),
    };
    if sx == 0.0 || sy == 0.0 {
        return [sx, sy];
    }
    let (vx, vy) = (sx * h, sy * w);
    let n = (vx * vx + vy * vy).sqrt();
    if n > 0.0 {
        [vx / n, vy / n]
    } else {
        [sx / 2f32.sqrt(), sy / 2f32.sqrt()]
    }
}

/// The sRGB transfer function decoded to linear light (for the OKLab conversion of a stop).
fn srgb_decode(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// A colour (straight RGBA) as the premultiplied OKLab stop of a gradient: `[L, a, b, alpha]` with the Lab components
/// multiplied by the alpha, so a transparent stop mixes as nothing (ADR 0070). The shader inverts it. The conversion runs in
/// `f64` and rounds once to `f32`.
fn premultiplied_oklab(c: [u8; 4]) -> [f32; 4] {
    let alpha = f64::from(c[3]) / 255.0;
    let [r, g, b] = [c[0], c[1], c[2]].map(|v| srgb_decode(f64::from(v) / 255.0));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let lab = [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ];
    [(lab[0] * alpha) as f32, (lab[1] * alpha) as f32, (lab[2] * alpha) as f32, alpha as f32]
}

fn quads(steps: &mut Vec<Step>) -> &mut Vec<Quad> {
    if !matches!(steps.last(), Some(Step::Quads(_))) {
        steps.push(Step::Quads(Vec::new()));
    }
    match steps.last_mut() {
        Some(Step::Quads(quads)) => quads,
        _ => unreachable!("the last step is quads"),
    }
}

fn texts(steps: &mut Vec<Step>) -> &mut Vec<TextRun> {
    if !matches!(steps.last(), Some(Step::Text(_))) {
        steps.push(Step::Text(Vec::new()));
    }
    match steps.last_mut() {
        Some(Step::Text(runs)) => runs,
        _ => unreachable!("the last step is text"),
    }
}

/// The bytes of one quad in the vertex buffer: eight vectors of four native-endian f32 (ADR 0070).
const QUAD_STRIDE: u64 = 128;

/// The vertex bytes of quads: each quad is its eight vectors, one after the other, as native-endian f32.
fn quad_bytes(quads: &[Quad]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(quads.len() * QUAD_STRIDE as usize);
    for quad in quads {
        for vector in
            [quad.rect, quad.inner, quad.params, quad.color, quad.extra[0], quad.extra[1], quad.extra[2], quad.extra[3]]
        {
            for v in vector {
                bytes.extend_from_slice(&v.to_ne_bytes());
            }
        }
    }
    bytes
}

/// The display of a Wayland connection, as the address of its `wl_display`. It is `Send` and `Sync` (the instance keeps it
/// as a display handle); the connection outlives the GPU in the Wayland backend.
#[derive(Debug, Clone, Copy)]
struct WaylandDisplay(usize);

impl rwh::HasDisplayHandle for WaylandDisplay {
    fn display_handle(&self) -> Result<rwh::DisplayHandle<'_>, rwh::HandleError> {
        let display = NonNull::new(self.0 as *mut c_void).ok_or(rwh::HandleError::Unavailable)?;
        // SAFETY: the pointer is the `wl_display` of a live connection (see `WaylandDisplay`).
        Ok(unsafe {
            rwh::DisplayHandle::borrow_raw(rwh::RawDisplayHandle::Wayland(rwh::WaylandDisplayHandle::new(display)))
        })
    }
}

/// The wgpu renderer of one process (ADR 0037, ADR 0063): the instance, the adapter, the device and the queue, the quad
/// shader, and per texture format a pipeline with its glyphon atlas. Created once and reused.
pub struct Gpu {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    shader: wgpu::ShaderModule,
    quad_layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    cache: Cache,
    viewport: Viewport,
    /// What draws into each texture format, created on first use.
    targets: HashMap<wgpu::TextureFormat, Target>,
    swash: SwashCache,
    shaped: ShapedTexts,
    /// The shader and the layout of the layer pass (ADR 0078, M7-05).
    layer_shader: wgpu::ShaderModule,
    layer_layout: wgpu::BindGroupLayout,
    layer_pipeline_layout: wgpu::PipelineLayout,
    /// The textures of the layers drawn, per layer and texture format. Dead entries leave with `free_layers`.
    layers: HashMap<(usize, wgpu::TextureFormat), LayerTexture>,
    /// The number of layer textures drawn so far (tests).
    layer_draws: u64,
    /// The pipeline of each shader file, per texture format (ADR 0079), made at its first use.
    shader_pipelines: HashMap<(u64, wgpu::TextureFormat), ShaderPipeline>,
    /// The frames rendered so far; a shader pipeline unused for `SHADER_IDLE_FRAMES` frames is dropped.
    frame: u64,
    /// The bind group layout, its pipeline layout and the sampler of the effect pass (#174): the box's uniform, the
    /// parameters, the content texture, its sampler and the content's box.
    effect_layout: wgpu::BindGroupLayout,
    effect_pipeline_layout: wgpu::PipelineLayout,
    effect_sampler: wgpu::Sampler,
    /// The pipeline of each effect file, per texture format (#174), made at its first use.
    effect_pipelines: HashMap<(u64, wgpu::TextureFormat), ShaderPipeline>,
    /// The shader, the bind group layout, the pipeline layout and the sampler of `Image` paints (M7-10): the pictures
    /// are sampled linearly between their mip levels, clamped to the edge.
    image_shader: wgpu::ShaderModule,
    image_layout: wgpu::BindGroupLayout,
    image_pipeline_layout: wgpu::PipelineLayout,
    image_sampler: wgpu::Sampler,
    /// The textures of the pictures drawn, per picture (its `Arc`, as the layers). Dead entries leave with
    /// `free_layers`.
    images: HashMap<usize, ImageTexture>,
    /// The number of picture textures uploaded so far (tests).
    image_uploads: u64,
}

/// The texture of one picture with its mip levels, kept while the picture is alive (M7-10). The `Weak` keeps the
/// allocation of the picture, so its address, the key of the entry, is not reused while the entry is here.
struct ImageTexture {
    weak: Weak<Picture>,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// A pipeline of a `Shader` file in one texture format, with the frame it was last used in.
struct ShaderPipeline {
    pipeline: wgpu::RenderPipeline,
    used: u64,
}

/// The frames a shader pipeline is kept after its last use (ADR 0079).
const SHADER_IDLE_FRAMES: u64 = 256;

/// The uniform of a `Shader` draw, as `KachelDraw` in the generated WGSL: the box in device pixels, `style` (the radius
/// in device pixels, the opacity, the scale, the margin of an effect), the surface size in device pixels, and `clock`
/// (the time, then the pointer), as four vectors of four f32.
fn shader_draw_bytes(draw: &ShaderDraw, width: u32, height: u32) -> Vec<u8> {
    let rect = draw.rect;
    let style = [draw.radius, draw.opacity, draw.scale, draw.margin];
    let surface = [width as f32, height as f32, 0.0, 0.0];
    let clock = [draw.time, draw.pointer[0], draw.pointer[1], 0.0];
    [rect, style, surface, clock].iter().flatten().flat_map(|v| v.to_ne_bytes()).collect()
}

/// The blend of a premultiplied colour over what is drawn (the quads' blend).
fn premultiplied_blend() -> wgpu::BlendState {
    let over = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState { color: over, alpha: over }
}

impl ShaderPipeline {
    /// The pipeline of a compiled file: its vertex stage draws the box, its fragment stage paints it (ADR 0079). The
    /// layout is derived from the shader (`None`: a file without parameters has no parameter block), or the given one
    /// (an effect, #174).
    fn new(
        device: &wgpu::Device,
        shader: &kachel_shader::Compiled,
        format: wgpu::TextureFormat,
        used: u64,
        layout: Option<&wgpu::PipelineLayout>,
    ) -> ShaderPipeline {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shader"),
            source: wgpu::ShaderSource::Wgsl(shader.wgsl.as_str().into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shader"),
            layout,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("kachel_vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("kachel_fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(premultiplied_blend()),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        ShaderPipeline { pipeline, used }
    }
}

/// The texture of one layer in one texture format, kept while the layer is alive (ADR 0078, M7-05). The `Weak` keeps
/// the allocation of the layer, so its address, the key of the entry, is not reused while the entry is here.
struct LayerTexture {
    weak: Weak<Layer>,
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// What draws into one texture format: its quad pipeline, its glyphon atlas, and one text renderer per run of text in a
/// list (each is prepared once per frame, its buffer is written at submission).
struct Target {
    pipeline: wgpu::RenderPipeline,
    layer_pipeline: wgpu::RenderPipeline,
    image: wgpu::RenderPipeline,
    atlas: TextAtlas,
    text: Vec<TextRenderer>,
}

impl Target {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shader: &wgpu::ShaderModule,
        layout: &wgpu::PipelineLayout,
        cache: &Cache,
        layer_shader: &wgpu::ShaderModule,
        layer_pipeline_layout: &wgpu::PipelineLayout,
        image_shader: &wgpu::ShaderModule,
        image_pipeline_layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
    ) -> Target {
        let attributes = wgpu::vertex_attr_array![
            0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4,
            4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4,
        ];
        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: QUAD_STRIDE,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &attributes,
        };
        let premultiplied = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("quad"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(vertex_layout)],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState { color: premultiplied, alpha: premultiplied }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        // The targets hold sRGB values (the colours are not linearized), so glyphs must not be linearized.
        let atlas = TextAtlas::with_color_mode(device, queue, cache, format, ColorMode::Web);
        let layer_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("layer"),
            layout: Some(layer_pipeline_layout),
            vertex: wgpu::VertexState {
                module: layer_shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: layer_shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState { color: premultiplied, alpha: premultiplied }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let image = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("image"),
            layout: Some(image_pipeline_layout),
            vertex: wgpu::VertexState {
                module: image_shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: image_shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(premultiplied_blend()),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Target { pipeline, layer_pipeline, image, atlas, text: Vec::new() }
    }
}

/// The texture format of the offscreen target of `render`: the values are sRGB, and no conversion happens.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

impl Gpu {
    /// The Vulkan adapter, its device and the shader. Err with the reason when no adapter or device can be created (E0028),
    /// or when the Vulkan loader cannot be loaded (E0030).
    pub fn new() -> Result<Gpu, RenderError> {
        Gpu::with_instance(None)
    }

    /// A GPU whose instance can present to the Wayland display `display` (a `wl_display`, ADR 0063). The display must
    /// outlive the GPU.
    pub fn for_wayland_display(display: *mut c_void) -> Result<Gpu, RenderError> {
        Gpu::with_instance(Some(WaylandDisplay(display as usize)))
    }

    fn with_instance(display: Option<WaylandDisplay>) -> Result<Gpu, RenderError> {
        // wgpu opens the same loader below, and without it no frame can be drawn: that is a run-time library error (E0030).
        // SAFETY: opening the loader only runs its initializers, the same library wgpu opens next.
        if unsafe { libloading::Library::new("libvulkan.so.1") }.is_err() {
            return Err(RenderError::Library(
                "libvulkan.so.1 cannot be loaded, so no frame can be drawn: run inside `nix develop` or use the `kachel` package \
                 (`nix build .#kachel`)"
                    .to_string(),
            ));
        }
        let mut descriptor = match display {
            Some(display) => wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display)),
            None => wgpu::InstanceDescriptor::new_without_display_handle(),
        };
        descriptor.backends = wgpu::Backends::VULKAN;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
            compatible_surface: None,
        }))
        .map_err(no_adapter)?;
        // Small blocks of memory: the default takes blocks of 64 to 256 MB for games and never gives the last one back, so the
        // buffer that uploaded a wallpaper stayed for good (#231).
        let wanted = wgpu::DeviceDescriptor {
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..wgpu::DeviceDescriptor::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wanted)).map_err(no_adapter)?;

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quad"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu/quad.wgsl").into()),
        });
        let quad_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("quad"),
            bind_group_layouts: &[Some(&quad_layout)],
            immediate_size: 0,
        });
        let layer_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("layer"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu/layer.wgsl").into()),
        });
        let layer_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("layer"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let layer_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("layer"),
            bind_group_layouts: &[Some(&layer_layout)],
            immediate_size: 0,
        });
        let effect_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("effect"),
            entries: &[
                effect_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, uniform_type()),
                effect_entry(1, wgpu::ShaderStages::FRAGMENT, uniform_type()),
                effect_entry(
                    2,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                effect_entry(
                    3,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
                effect_entry(4, wgpu::ShaderStages::FRAGMENT, uniform_type()),
            ],
        });
        let effect_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("effect"),
            bind_group_layouts: &[Some(&effect_layout)],
            immediate_size: 0,
        });
        // Linear and clamped: the content is sampled between its texels, and outside it is transparent (`content`).
        let effect_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("effect"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let image_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("image"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu/image.wgsl").into()),
        });
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image"),
            entries: &[
                effect_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, uniform_type()),
                effect_entry(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                effect_entry(
                    2,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let image_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("image"),
            bind_group_layouts: &[Some(&image_layout)],
            immediate_size: 0,
        });
        let image_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let cache = Cache::new(&device);
        let viewport = Viewport::new(&device, &cache);
        Ok(Gpu {
            instance,
            adapter,
            device,
            queue,
            shader,
            quad_layout,
            pipeline_layout,
            cache,
            viewport,
            targets: HashMap::new(),
            swash: SwashCache::new(),
            shaped: ShapedTexts::default(),
            layer_shader,
            layer_layout,
            layer_pipeline_layout,
            layers: HashMap::new(),
            layer_draws: 0,
            shader_pipelines: HashMap::new(),
            frame: 0,
            effect_layout,
            effect_pipeline_layout,
            effect_sampler,
            effect_pipelines: HashMap::new(),
            image_shader,
            image_layout,
            image_pipeline_layout,
            image_sampler,
            images: HashMap::new(),
            image_uploads: 0,
        })
    }

    /// A surface of the Wayland window `window` (a `wl_surface`) on the display this GPU was made for.
    ///
    /// # Safety
    ///
    /// `display` and `window` must be live Wayland objects of the display of this GPU, and both must outlive the surface.
    pub unsafe fn wayland_surface(
        &self,
        display: *mut c_void,
        window: *mut c_void,
    ) -> Result<wgpu::Surface<'static>, String> {
        let display = NonNull::new(display).ok_or("the Wayland display is a null pointer")?;
        let window = NonNull::new(window).ok_or("the Wayland surface is a null pointer")?;
        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(rwh::RawDisplayHandle::Wayland(rwh::WaylandDisplayHandle::new(display))),
            raw_window_handle: rwh::RawWindowHandle::Wayland(rwh::WaylandWindowHandle::new(window)),
        };
        // SAFETY: the caller keeps the Wayland objects alive for the surface (see the safety comment above).
        unsafe { self.instance.create_surface_unsafe(target) }.map_err(|e| e.to_string())
    }

    /// Configures `surface` for `width` x `height` device pixels (ADR 0063): the first of `Bgra8Unorm` and `Rgba8Unorm` in
    /// its capabilities (never an sRGB format), `Fifo`, premultiplied alpha when offered, one frame in flight. Returns the
    /// format. Err with the capabilities when neither format is offered.
    pub fn configure_surface(
        &self,
        surface: &wgpu::Surface<'static>,
        width: u32,
        height: u32,
    ) -> Result<wgpu::TextureFormat, String> {
        let caps = surface.get_capabilities(&self.adapter);
        let format = [wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm]
            .into_iter()
            .find(|format| caps.formats.contains(format))
            .ok_or_else(|| format!("the surface offers no Bgra8Unorm or Rgba8Unorm: {:?}", caps.formats))?;
        let alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied) {
            wgpu::CompositeAlphaMode::PreMultiplied
        } else {
            wgpu::CompositeAlphaMode::Auto
        };
        surface.configure(
            &self.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format,
                width,
                height,
                present_mode: wgpu::PresentMode::Fifo,
                alpha_mode,
                view_formats: vec![],
                desired_maximum_frame_latency: 1,
                color_space: wgpu::SurfaceColorSpace::Auto,
            },
        );
        Ok(format)
    }

    /// Presents a texture acquired from a surface configured on this GPU.
    pub fn present(&self, texture: wgpu::SurfaceTexture) {
        self.queue.present(texture);
    }

    /// Draws `list` into an offscreen texture and reads it back as premultiplied RGBA8. A frame with a side longer than the
    /// device allows is E0029 (`FrameSize`), checked before any texture is made; so is text the atlas cannot hold.
    pub fn render(&mut self, list: &DrawList, fs: &mut FontSystem) -> Result<Frame, crate::RenderError> {
        let (w, h) = (list.width, list.height);
        let max = self.device.limits().max_texture_dimension_2d;
        if w > max || h > max {
            return Err(crate::RenderError::FrameSize { width: w, height: h, max });
        }
        let target = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("target"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        self.render_into(list, fs, &view, FORMAT)?;

        let row = (w * 4).div_ceil(256) * 256;
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder =
            self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("readback") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit(Some(encoder.finish()));
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| result.expect("the readback maps"));
        self.device.poll(wgpu::PollType::wait_indefinitely()).expect("the device polls");
        let data = slice.get_mapped_range().expect("the readback is mapped");
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            let start = y * row as usize;
            pixels.extend_from_slice(&data[start..start + (w * 4) as usize]);
        }
        drop(data);
        readback.unmap();
        Ok(Frame { width: w, height: h, pixels })
    }

    /// Draws `list` into `view`, a texture of `format` (ADR 0063), and submits the work. The same drawing as `render`
    /// without the readback: a surface shows the pixels `render` reads back.
    pub fn render_into(
        &mut self,
        list: &DrawList,
        fs: &mut FontSystem,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) -> Result<(), crate::RenderError> {
        self.shaped.begin_frame();
        self.free_layers();
        self.frame += 1;
        // The layers of the list are drawn into their textures first, unless their textures are kept (ADR 0078, M7-05).
        let drawn = self.keep_layers(list, fs, format).and_then(|()| self.draw_list(list, fs, view, format));
        // A shader pipeline that no list used for `SHADER_IDLE_FRAMES` frames is dropped (ADR 0079).
        let frame = self.frame;
        self.shader_pipelines.retain(|_, pipeline| frame - pipeline.used < SHADER_IDLE_FRAMES);
        self.effect_pipelines.retain(|_, pipeline| frame - pipeline.used < SHADER_IDLE_FRAMES);
        drawn
    }

    /// Drops the textures of the layers that are gone (no `Arc` of them is alive). `render_into` does this before each
    /// frame; a caller that frees a surface calls it as well.
    pub fn free_layers(&mut self) {
        self.layers.retain(|_, layer| layer.weak.strong_count() > 0);
        self.images.retain(|_, image| image.weak.strong_count() > 0);
    }

    /// The number of picture textures kept (M7-10).
    pub fn image_textures(&self) -> usize {
        self.images.len()
    }

    /// The number of picture textures uploaded so far (tests).
    pub fn image_uploads(&self) -> u64 {
        self.image_uploads
    }

    /// The largest width and height of a texture the device allows: a picture over it draws nothing (M7-10).
    pub fn texture_limit(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    /// The number of layer textures kept, of all formats.
    pub fn layer_textures(&self) -> usize {
        self.layers.len()
    }

    /// The number of layer textures drawn so far.
    pub fn layer_draws(&self) -> u64 {
        self.layer_draws
    }

    /// Draws the layers of `list` that have no kept texture, the layers they hold first (depth first), each into its
    /// own texture (ADR 0078, M7-05, #174).
    fn keep_layers(
        &mut self,
        list: &DrawList,
        fs: &mut FontSystem,
        format: wgpu::TextureFormat,
    ) -> Result<(), crate::RenderError> {
        for command in &list.commands {
            if let Command::Layer { layer, .. } | Command::Effect { layer, .. } = command {
                if !self.layers.contains_key(&(Arc::as_ptr(layer) as usize, format)) {
                    self.draw_layer(layer, fs, format)?;
                }
            }
            if let Command::Image { picture, .. } = command {
                self.keep_image(picture);
            }
        }
        Ok(())
    }

    /// Uploads the picture of an `Image` paint with its mip levels, unless its texture is kept or it is over the
    /// texture limit: such a picture has no texture and draws nothing (M7-10).
    fn keep_image(&mut self, picture: &Arc<Picture>) {
        let key = Arc::as_ptr(picture) as usize;
        let max = self.texture_limit();
        if self.images.contains_key(&key) || picture.width > max || picture.height > max {
            return;
        }
        // A computed picture carries the levels below it, made by the worker that read it (M7-12); the others are made
        // here. The picture itself is level 0.
        let made;
        let below: &[(u32, u32, Vec<u8>)] = if picture.mips.is_empty() {
            made = image::mip_levels_below(picture.width, picture.height, &picture.pixels);
            &made
        } else {
            &picture.mips
        };
        let levels = std::iter::once((picture.width, picture.height, &picture.pixels))
            .chain(below.iter().map(|(width, height, pixels)| (*width, *height, pixels)));
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("image"),
            size: wgpu::Extent3d { width: picture.width, height: picture.height, depth_or_array_layers: 1 },
            mip_level_count: (below.len() + 1) as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, (width, height, pixels)) in levels.enumerate() {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                pixels,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },
                wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            );
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.image_uploads += 1;
        self.images.insert(key, ImageTexture { weak: Arc::downgrade(picture), _texture: texture, view });
    }

    /// Draws `layer` into a new texture of `format`, the size of its list, and keeps the texture for its `Arc`. The
    /// layers of its list are kept first.
    fn draw_layer(
        &mut self,
        layer: &Arc<Layer>,
        fs: &mut FontSystem,
        format: wgpu::TextureFormat,
    ) -> Result<(), crate::RenderError> {
        self.keep_layers(&layer.list, fs, format)?;
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("layer"),
            size: wgpu::Extent3d { width: layer.list.width, height: layer.list.height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.draw_list(&layer.list, fs, &view, format)?;
        self.layer_draws += 1;
        let key = (Arc::as_ptr(layer) as usize, format);
        self.layers.insert(key, LayerTexture { weak: Arc::downgrade(layer), _texture: texture, view });
        Ok(())
    }

    /// Draws `list` into `view` in paint order; the layers of the list must have their textures kept (see
    /// `render_into`).
    fn draw_list(
        &mut self,
        list: &DrawList,
        fs: &mut FontSystem,
        view: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) -> Result<(), crate::RenderError> {
        let (w, h) = (list.width, list.height);
        // A picture without a texture (over the texture limit) draws nothing (M7-10).
        let steps: Vec<Step> = plan(list)
            .into_iter()
            .filter(|step| match step {
                Step::Image(draw) => self.images.contains_key(&(Arc::as_ptr(&draw.picture) as usize)),
                _ => true,
            })
            .collect();
        self.viewport.update(&self.queue, Resolution { width: w, height: h });
        let bounds = TextBounds { left: 0, top: 0, right: w as i32, bottom: h as i32 };
        let target = self.targets.entry(format).or_insert_with(|| {
            Target::new(
                &self.device,
                &self.queue,
                &self.shader,
                &self.pipeline_layout,
                &self.cache,
                &self.layer_shader,
                &self.layer_pipeline_layout,
                &self.image_shader,
                &self.image_pipeline_layout,
                format,
            )
        });

        // The shaped text of every run (kept between frames), then prepare each run with its own text renderer.
        let mut shaped: Vec<Vec<Arc<Buffer>>> = Vec::new();
        for step in &steps {
            if let Step::Text(runs) = step {
                let mut buffers = Vec::with_capacity(runs.len());
                for run in runs {
                    buffers.push(self.shaped.get(fs, run));
                }
                shaped.push(buffers);
            }
        }
        let mut run_index = 0;
        for step in &steps {
            let Step::Text(runs) = step else {
                continue;
            };
            if target.text.len() <= run_index {
                target.text.push(TextRenderer::new(
                    &mut target.atlas,
                    &self.device,
                    wgpu::MultisampleState::default(),
                    None,
                ));
            }
            let areas: Vec<TextArea> = runs
                .iter()
                .zip(&shaped[run_index])
                .map(|(run, buffer)| {
                    let [r, g, b, a] = run.color;
                    TextArea {
                        buffer,
                        left: run.left,
                        top: run.top - baseline_shift(buffer),
                        scale: 1.0,
                        bounds,
                        default_color: Color::rgba(r, g, b, a),
                        custom_glyphs: &[],
                    }
                })
                .collect();
            target.text[run_index]
                .prepare(&self.device, &self.queue, fs, &mut target.atlas, &self.viewport, areas, &mut self.swash)
                .map_err(|e| crate::RenderError::Text(e.to_string()))?;
            run_index += 1;
        }

        // One bind group per layer step, in paint order. Each layer's texture is kept by `keep_layers` before the list
        // is drawn, so a missing texture is a bug, not a layer to skip.
        let mut layer_binds: Vec<wgpu::BindGroup> = Vec::new();
        for step in &steps {
            if let Step::Layer { layer, offset, opacity } = step {
                let kept = self
                    .layers
                    .get(&(Arc::as_ptr(layer) as usize, format))
                    .expect("the layer's texture is kept before its list is drawn");
                let geometry = [offset[0] as f32, offset[1] as f32, layer.list.width as f32, layer.list.height as f32];
                let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("layer"),
                    contents: &layer_bytes(geometry, *opacity),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                layer_binds.push(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("layer"),
                    layout: &self.layer_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&kept.view) },
                    ],
                }));
            }
        }

        // The pipeline of each shader, made at its first use; one bind group per shader step, in paint order (ADR
        // 0079).
        let frame = self.frame;
        for step in &steps {
            if let Step::Shader(draw) = step {
                let pipeline = self
                    .shader_pipelines
                    .entry((draw.shader.hash, format))
                    .or_insert_with(|| ShaderPipeline::new(&self.device, &draw.shader, format, frame, None));
                pipeline.used = frame;
            }
        }
        let mut shader_binds: Vec<wgpu::BindGroup> = Vec::new();
        for step in &steps {
            if let Step::Shader(draw) = step {
                let layout = self.shader_pipelines[&(draw.shader.hash, format)].pipeline.get_bind_group_layout(0);
                let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("shader draw"),
                    contents: &shader_draw_bytes(draw, w, h),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let parameters = (!draw.params.is_empty()).then(|| {
                    self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("shader parameters"),
                        contents: &draw.params,
                        usage: wgpu::BufferUsages::UNIFORM,
                    })
                });
                let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }];
                if let Some(parameters) = &parameters {
                    entries.push(wgpu::BindGroupEntry { binding: 1, resource: parameters.as_entire_binding() });
                }
                shader_binds.push(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("shader"),
                    layout: &layout,
                    entries: &entries,
                }));
            }
        }

        // The pipeline of each effect file, made at its first use, and one bind group per effect step, in paint order
        // (#174). The content texture is kept by `keep_layers`.
        for step in &steps {
            if let Step::Effect(effect) = step {
                let pipeline = self.effect_pipelines.entry((effect.draw.shader.hash, format)).or_insert_with(|| {
                    let layout = Some(&self.effect_pipeline_layout);
                    ShaderPipeline::new(&self.device, &effect.draw.shader, format, frame, layout)
                });
                pipeline.used = frame;
            }
        }
        let mut effect_binds: Vec<wgpu::BindGroup> = Vec::new();
        let no_parameters = [0u8; 16];
        for step in &steps {
            if let Step::Effect(effect) = step {
                let content = self
                    .layers
                    .get(&(Arc::as_ptr(&effect.layer) as usize, format))
                    .expect("the content of an effect is kept before its list is drawn");
                let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("effect draw"),
                    contents: &shader_draw_bytes(&effect.draw, w, h),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let parameters = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("effect parameters"),
                    contents: if effect.draw.params.is_empty() { &no_parameters } else { &effect.draw.params },
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let content_box = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("effect content box"),
                    contents: &quad_bytes_of_vector(effect.content_box),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                effect_binds.push(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("effect"),
                    layout: &self.effect_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: parameters.as_entire_binding() },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&content.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Sampler(&self.effect_sampler),
                        },
                        wgpu::BindGroupEntry { binding: 4, resource: content_box.as_entire_binding() },
                    ],
                }));
            }
        }

        // One bind group per piece of each image, in paint order (M7-10).
        let mut image_binds: Vec<wgpu::BindGroup> = Vec::new();
        for step in &steps {
            if let Step::Image(draw) = step {
                let view = &self.images[&(Arc::as_ptr(&draw.picture) as usize)].view;
                let size = [draw.picture.full.0 as f32, draw.picture.full.1 as f32];
                for (dst, src) in &draw.pieces {
                    let uniform = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("image piece"),
                        contents: &image_piece_bytes(draw, *dst, *src, size, (w, h)),
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                    image_binds.push(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("image"),
                        layout: &self.image_layout,
                        entries: &[
                            wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(view) },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::Sampler(&self.image_sampler),
                            },
                        ],
                    }));
                }
            }
        }

        let globals = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("globals"),
            contents: &quad_bytes_of_vector([w as f32, h as f32, 0.0, 0.0]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &self.quad_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });

        // The quads of all steps are in one buffer, in paint order: a step draws its range.
        let quads: Vec<Quad> = steps
            .iter()
            .filter_map(|step| match step {
                Step::Quads(quads) => Some(quads.as_slice()),
                Step::Text(_) | Step::Layer { .. } | Step::Shader(_) | Step::Effect(_) | Step::Image(_) => None,
                Step::Clip(_) => None,
            })
            .flatten()
            .copied()
            .collect();
        let instances = (!quads.is_empty()).then(|| {
            self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("quads"),
                contents: &quad_bytes(&quads),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });

        let [r, g, b, a] = list.background.map(|v| f64::from(v) / 255.0);
        let clear = wgpu::Color { r: r * a, g: g * a, b: b * a, a };
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut run_index = 0;
            let mut first_quad = 0;
            let mut layer_index = 0;
            let mut shader_index = 0;
            let mut effect_index = 0;
            let mut image_index = 0;
            for step in &steps {
                match step {
                    Step::Quads(quads) => {
                        let Some(instances) = &instances else {
                            continue;
                        };
                        let end = first_quad + quads.len() as u32;
                        pass.set_pipeline(&target.pipeline);
                        pass.set_bind_group(0, &bind, &[]);
                        // glyphon sets its own vertex buffer in the same slot.
                        pass.set_vertex_buffer(0, instances.slice(..));
                        pass.draw(0..6, first_quad..end);
                        first_quad = end;
                    }
                    Step::Layer { .. } => {
                        pass.set_pipeline(&target.layer_pipeline);
                        pass.set_bind_group(0, &layer_binds[layer_index], &[]);
                        pass.draw(0..3, 0..1);
                        layer_index += 1;
                    }
                    Step::Text(_) => {
                        target.text[run_index]
                            .render(&target.atlas, &self.viewport, &mut pass)
                            .map_err(|e| crate::RenderError::Text(e.to_string()))?;
                        run_index += 1;
                    }
                    Step::Shader(draw) => {
                        let pipeline = &self.shader_pipelines[&(draw.shader.hash, format)].pipeline;
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(0, &shader_binds[shader_index], &[]);
                        pass.draw(0..6, 0..1);
                        shader_index += 1;
                    }
                    Step::Effect(effect) => {
                        let pipeline = &self.effect_pipelines[&(effect.draw.shader.hash, format)].pipeline;
                        pass.set_pipeline(pipeline);
                        pass.set_bind_group(0, &effect_binds[effect_index], &[]);
                        pass.draw(0..6, 0..1);
                        effect_index += 1;
                    }
                    Step::Image(draw) => {
                        pass.set_pipeline(&target.image);
                        for _ in &draw.pieces {
                            pass.set_bind_group(0, &image_binds[image_index], &[]);
                            pass.draw(0..6, 0..1);
                            image_index += 1;
                        }
                    }
                    Step::Clip(Some([x, y, cw, ch])) => pass.set_scissor_rect(*x, *y, *cw, *ch),
                    Step::Clip(None) => pass.set_scissor_rect(0, 0, w, h),
                }
            }
        }
        self.queue.submit(Some(encoder.finish()));
        target.atlas.trim();
        Ok(())
    }
}

/// The uniform of one piece of an `Image` paint, as `Piece` in `image.wgsl`: the piece's rectangle, its part of the
/// picture, the box, then the radius, the opacity and the surface size, and the picture's size (five vectors of four
/// f32).
fn image_piece_bytes(draw: &ImageDraw, dst: [f32; 4], src: [f32; 4], size: [f32; 2], surface: (u32, u32)) -> Vec<u8> {
    let style = [draw.radius, draw.opacity, surface.0 as f32, surface.1 as f32];
    let picture = [size[0], size[1], 0.0, 0.0];
    [dst, src, draw.clip, style, picture].iter().flatten().flat_map(|v| v.to_ne_bytes()).collect()
}

/// One entry of the effect's bind group layout, at `binding`, visible to `visibility`.
fn effect_entry(binding: u32, visibility: wgpu::ShaderStages, ty: wgpu::BindingType) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility, ty, count: None }
}

/// The type of a uniform buffer binding of the effect's bind group layout.
fn uniform_type() -> wgpu::BindingType {
    wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Uniform,
        has_dynamic_offset: false,
        min_binding_size: None,
    }
}

/// The uniform of a layer: its geometry (offset and size in device pixels) and its opacity, as two vectors of four f32.
fn layer_bytes(geometry: [f32; 4], opacity: f32) -> Vec<u8> {
    let mut values = geometry.to_vec();
    values.extend_from_slice(&[opacity, 0.0, 0.0, 0.0]);
    values.iter().flat_map(|f| f.to_ne_bytes()).collect()
}

/// The bytes of one four-float vector, native-endian.
fn quad_bytes_of_vector(v: [f32; 4]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_ne_bytes()).collect()
}

/// The shift that places a shaped run at the line position cosmic-text uses. cosmic-text truncates the line position
/// (`truncf`), glyphon rounds it; they differ by one device pixel when the line position has a fraction of 0.5 or more.
/// The run is one line (no wrapping).
fn baseline_shift(buffer: &Buffer) -> f32 {
    buffer.layout_runs().next().map_or(0.0, |line| line.line_y.round() - line.line_y.trunc())
}

/// What the shape of a text depends on: the text, its font size and line height (their bits), its weight and its face.
/// Not its position and not its colour, so a text that moves or fades keeps its shape.
type ShapeKey = (String, u32, u32, i64, Pieces, Option<u32>);

/// The shaped texts of the last frames, of all surfaces (ADR 0078): a slide or a fade draws the same texts in every frame.
/// Like the glyph atlas it relies on every `FontSystem` having the same bundled fonts.
#[derive(Default)]
struct ShapedTexts {
    texts: HashMap<ShapeKey, (Arc<Buffer>, u64)>,
    /// The number of the current frame: a text has the number of the frame that used it last.
    frame: u64,
}

impl ShapedTexts {
    /// Up to this many texts stay for later frames. Above it only the texts of the last frame stay.
    const KEPT: usize = 256;

    fn begin_frame(&mut self) {
        if self.texts.len() > Self::KEPT {
            let last = self.frame;
            self.texts.retain(|_, (_, used)| *used == last);
        }
        self.frame += 1;
    }

    fn get(&mut self, fs: &mut FontSystem, run: &TextRun) -> Arc<Buffer> {
        let key = (
            run.text.clone(),
            run.size.to_bits(),
            run.line.to_bits(),
            run.weight,
            run.faces.clone(),
            run.width.map(f32::to_bits),
        );
        let (buffer, used) = self.texts.entry(key).or_insert_with(|| (Arc::new(shape(fs, run)), 0));
        *used = self.frame;
        buffer.clone()
    }
}

/// Shapes one run of text at its device size (no hinting, no wrapping). A run with a width is one line cut to it, with
/// "…" at its end (M7-15, `Ellipsize`: without wrapping the height limit is one line).
fn shape(fs: &mut FontSystem, run: &TextRun) -> Buffer {
    let mut buffer = Buffer::new(fs, Metrics::new(run.size, run.line));
    {
        let mut shaped = buffer.borrow_with(fs);
        shaped.set_size(run.width, None);
        shaped.set_wrap(Wrap::None);
        let cut = if run.width.is_some() { Ellipsize::End(EllipsizeHeightLimit::Lines(1)) } else { Ellipsize::None };
        shaped.set_ellipsize(cut);
        set_pieces(&mut shaped, &run.text, &run.faces, run.weight);
        shaped.shape_until_scroll(false);
        // A box too narrow for the ellipsis: cosmic-text then keeps one glyph wider than the box, so the run is emptied
        // and nothing is drawn outside the box (M7-15).
        if run.width.is_some_and(|width| shaped.layout_runs().any(|line| line.line_w > width + 0.5)) {
            shaped.set_text("", &attrs_in(None, run.weight), Shaping::Advanced, None);
            shaped.shape_until_scroll(false);
        }
    }
    buffer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::single;

    fn run(text: &str) -> TextRun {
        TextRun {
            text: text.into(),
            left: 0.0,
            top: 0.0,
            size: 12.0,
            line: 15.0,
            weight: 400,
            color: [255; 4],
            faces: single(text, None),
            width: None,
        }
    }

    #[test]
    fn a_text_that_moves_or_changes_its_colour_is_not_shaped_again() {
        let mut fs = crate::font_system();
        let mut texts = ShapedTexts::default();
        texts.begin_frame();
        let first = texts.get(&mut fs, &run("Mo"));
        texts.begin_frame();
        let moved = TextRun { left: 7.5, top: 3.0, color: [1, 2, 3, 4], ..run("Mo") };
        assert!(Arc::ptr_eq(&first, &texts.get(&mut fs, &moved)));
        // A text cut to a width is shaped on its own: the same text at two widths has two shapes (M7-15).
        let narrow = TextRun { width: Some(20.0), ..run("Mo") };
        let cut = texts.get(&mut fs, &narrow);
        assert!(Arc::ptr_eq(&cut, &texts.get(&mut fs, &TextRun { width: Some(20.0), left: 1.0, ..run("Mo") })));
        assert!(!Arc::ptr_eq(&cut, &first), "a cut text is not the uncut one");
        for other in [
            run("Tu"),
            TextRun { size: 13.0, ..run("Mo") },
            TextRun { line: 16.0, ..run("Mo") },
            TextRun { weight: 700, ..run("Mo") },
            TextRun { width: Some(40.0), ..run("Mo") },
        ] {
            assert!(!Arc::ptr_eq(&first, &texts.get(&mut fs, &other)), "{other:?}");
        }
    }

    /// A cut run is one line no wider than its width, at scale 1 and at scale 2 (M7-15): its width is in device pixels,
    /// and the uncut run of the same text is wider.
    #[test]
    fn a_cut_run_is_one_line_within_its_width_at_any_scale() {
        let mut fs = crate::font_system();
        let title = "a window title that is far too long for its box";
        for scale in [1.0_f32, 2.0] {
            let width = 90.0 * scale;
            let cut = TextRun { size: 12.0 * scale, line: 15.0 * scale, width: Some(width), ..run(title) };
            let lines: Vec<f32> = shape(&mut fs, &cut).layout_runs().map(|line| line.line_w).collect();
            assert_eq!(lines.len(), 1, "one line at scale {scale}");
            assert!(lines[0] <= width, "the line is {} wide, the box {width}, at scale {scale}", lines[0]);
            let uncut = TextRun { width: None, ..cut };
            let full: f32 = shape(&mut fs, &uncut).layout_runs().map(|line| line.line_w).sum();
            assert!(full > width, "the uncut line is {full} wide, more than the box {width}, at scale {scale}");
        }
    }

    /// A box too narrow for the ellipsis draws no glyph (M7-15): nothing is drawn outside the box.
    #[test]
    fn a_box_too_narrow_for_the_ellipsis_draws_no_glyph() {
        let mut fs = crate::font_system();
        let buffer = shape(&mut fs, &TextRun { width: Some(1.0), ..run("a window title") });
        assert!(buffer.layout_runs().all(|line| line.glyphs.is_empty()), "no glyph in a box of 1 px");
    }

    #[test]
    fn above_the_limit_only_the_texts_of_the_last_frame_stay() {
        let mut fs = crate::font_system();
        let mut texts = ShapedTexts::default();
        texts.begin_frame();
        for n in 0..=ShapedTexts::KEPT {
            texts.get(&mut fs, &run(&n.to_string()));
        }
        texts.begin_frame();
        let kept = texts.get(&mut fs, &run("0"));
        assert_eq!(texts.texts.len(), ShapedTexts::KEPT + 1, "the texts of the last frame stay");
        texts.begin_frame();
        assert_eq!(texts.texts.len(), 1);
        assert!(Arc::ptr_eq(&kept, &texts.get(&mut fs, &run("0"))));
    }

    fn list(scale: f32, commands: Vec<Command>) -> DrawList {
        DrawList { width: 20, height: 20, scale, background: [0, 0, 0, 0], origin: [0, 0], commands }
    }

    #[test]
    fn a_border_is_its_outer_rectangle_with_a_hole_of_the_radius_less_the_widest_side() {
        // Outer 10x10 with radius 2 and 1 px on each side: the hole is 8x8 at (1, 1), its radius 2 - 1 = 1; scale 2.
        let steps = plan(&list(
            2.0,
            vec![Command::Border {
                rect: [0.0, 0.0, 10.0, 10.0],
                radius: 2.0,
                widths: [1.0; 4],
                color: [255, 0, 0, 255],
            }],
        ));
        assert_eq!(
            steps,
            vec![Step::Quads(vec![Quad {
                rect: [0.0, 0.0, 20.0, 20.0],
                inner: [2.0, 2.0, 16.0, 16.0],
                params: [4.0, 2.0, 1.0, 0.0],
                color: [1.0, 0.0, 0.0, 1.0],
                extra: [[0.0; 4]; 4],
            }])]
        );
    }

    #[test]
    fn a_border_wider_than_its_box_has_no_hole() {
        let steps = plan(&list(
            1.0,
            vec![Command::Border { rect: [0.0, 0.0, 10.0, 10.0], radius: 0.0, widths: [6.0; 4], color: [0; 4] }],
        ));
        let Step::Quads(quads) = &steps[0] else {
            panic!("one step of quads");
        };
        assert_eq!(quads[0].params[2], 0.0, "no hole");
    }

    #[test]
    fn text_between_two_rectangles_splits_the_quads_so_the_paint_order_holds() {
        let rect = Command::Rect { rect: [0.0, 0.0, 5.0, 5.0], radius: 0.0, color: [0, 0, 0, 255] };
        let text = Command::Text {
            text: "a".into(),
            x: 1.0,
            y: 1.0,
            size: 10.0,
            weight: 400,
            color: [0; 4],
            faces: single("a", None),
            width: None,
        };
        let steps = plan(&list(1.0, vec![rect.clone(), text, rect]));
        let kinds: Vec<&str> = steps
            .iter()
            .map(|step| match step {
                Step::Quads(quads) if quads.len() == 1 => "quad",
                Step::Quads(_) => "many quads",
                Step::Text(runs) if runs.len() == 1 => "text",
                Step::Text(_) => "many texts",
                Step::Layer { .. } => "layer",
                Step::Shader(_) => "shader",
                Step::Effect(_) => "effect",
                Step::Image(_) => "image",
                Step::Clip(_) => "clip",
            })
            .collect();
        assert_eq!(kinds, ["quad", "text", "quad"]);
    }

    #[test]
    fn text_is_planned_in_device_pixels_with_the_line_height_of_its_size() {
        let text = Command::Text {
            text: "a".into(),
            x: 1.0,
            y: 2.0,
            size: 10.0,
            weight: 700,
            color: [1, 2, 3, 4],
            faces: single("a", None),
            width: None,
        };
        let steps = plan(&list(2.0, vec![text]));
        assert_eq!(
            steps,
            vec![Step::Text(vec![TextRun {
                text: "a".into(),
                left: 2.0,
                top: 4.0,
                size: 20.0,
                line: 25.0,
                weight: 700,
                color: [1, 2, 3, 4],
                faces: single("a", None),
                width: None,
            }])]
        );
    }

    /// The first row with a pixel that is not the background (`None` for an empty frame).
    fn first_ink_row(frame: &Frame, background: [u8; 4]) -> Option<u32> {
        (0..frame.height).find(|&y| {
            let row = &frame.pixels[(y * frame.width * 4) as usize..((y + 1) * frame.width * 4) as usize];
            row.as_chunks::<4>().0.iter().any(|px| *px != background)
        })
    }

    /// The sizes of the text-row test, and the first row with ink that the text starts on at each size (lavapipe, M4-12).
    /// Glyphon rounds the line position: a change here is a change of the text layout.
    const TEXT_ROWS: [(f32, Option<u32>); 6] =
        [(9.0, Some(5)), (12.0, Some(5)), (14.0, Some(6)), (18.0, Some(7)), (24.0, Some(8)), (30.0, Some(10))];

    /// Text on the GPU starts on its fixed row for each size (see `TEXT_ROWS`).
    #[test]
    fn text_on_the_gpu_starts_on_its_row() {
        crate::use_lavapipe();
        let background = [15, 23, 42, 255];
        let mut fs = crate::font_system();
        let rows: Vec<(f32, Option<u32>)> = TEXT_ROWS
            .iter()
            .map(|&(size, _)| {
                let mut painter = crate::paint::Painter::new(&mut fs, 160, 60, 1.0, background).expect("a surface");
                painter.text("Kachel 12:34", 4.0, 4.0, size, 400, [255, 255, 255, 255]);
                let list = painter.finish();
                let gpu = Gpu::new().expect("lavapipe renders").render(&list, &mut fs).expect("a frame renders");
                (size, first_ink_row(&gpu, background))
            })
            .collect();
        assert_eq!(rows, TEXT_ROWS.to_vec(), "the first ink row of the text at each size");
    }

    /// A list drawn into a `Bgra8Unorm` texture (the format of a Wayland surface) reads back as the pixels of `render`,
    /// with red and blue swapped (ADR 0063): the surface shows what the offscreen path shows.
    #[test]
    fn a_bgra_target_shows_the_pixels_of_render() {
        crate::use_lavapipe();
        let mut fs = crate::font_system();
        let mut painter = crate::paint::Painter::new(&mut fs, 40, 20, 1.0, [15, 23, 42, 255]).expect("a surface");
        painter.rect(2.0, 2.0, 20.0, 10.0, 3.0, [200, 30, 60, 255]);
        painter.text("Kachel", 4.0, 4.0, 12.0, 400, [255, 255, 255, 255]);
        let list = painter.finish();
        let mut gpu = Gpu::new().expect("lavapipe renders");
        let offscreen = gpu.render(&list, &mut fs).expect("a frame renders");

        let (w, h) = (list.width, list.height);
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bgra target"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        gpu.render_into(&list, &mut fs, &view, wgpu::TextureFormat::Bgra8Unorm).expect("a frame renders");

        let row = (w * 4).div_ceil(256) * 256;
        let readback = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bgra readback"),
            size: u64::from(row) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        gpu.queue.submit(Some(encoder.finish()));
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |result| result.expect("the readback maps"));
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).expect("the device polls");
        let data = slice.get_mapped_range().expect("the readback is mapped");
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            let start = y * row as usize;
            bgra.extend_from_slice(&data[start..start + (w * 4) as usize]);
        }
        drop(data);
        readback.unmap();
        bgra.as_chunks_mut::<4>().0.iter_mut().for_each(|px| px.swap(0, 2));
        assert_eq!(bgra, offscreen.pixels, "the surface shows the pixels of the offscreen render");
    }

    /// The pixel at (`x`, `y`) of a frame, as RGBA.
    fn pixel(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * frame.width + x) * 4) as usize;
        frame.pixels[i..i + 4].try_into().expect("four bytes")
    }

    /// A linear gradient to the right from red to blue runs from red on the left to blue on the right, and its middle
    /// pixel is the OKLab midpoint of the two colours (the value of a reference computed once: 140, 83, 162), within 2
    /// LSB (ADR 0070).
    #[test]
    fn a_gradient_to_the_right_runs_from_its_first_stop_to_its_last() {
        crate::use_lavapipe();
        let mut fs = crate::font_system();
        let mut painter = crate::paint::Painter::new(&mut fs, 21, 4, 1.0, [0, 0, 0, 0]).expect("a surface");
        painter.gradient([0.0, 0.0, 21.0, 4.0], 0.0, 2, &[(0.0, [255, 0, 0, 255]), (1.0, [0, 0, 255, 255])]);
        let list = painter.finish();
        let mut gpu = Gpu::new().expect("lavapipe renders");
        let frame = gpu.render(&list, &mut fs).expect("a frame renders");

        let (left, middle, right) = (pixel(&frame, 0, 2), pixel(&frame, 10, 2), pixel(&frame, 20, 2));
        assert!(left[0] > 200 && left[2] < 40, "red on the left: {left:?}");
        assert!(right[2] > 200 && right[0] < 40, "blue on the right: {right:?}");
        for (got, want) in middle[..3].iter().zip([140u8, 83, 162]) {
            assert!(got.abs_diff(want) <= 2, "the midpoint {middle:?} is the OKLab mix of red and blue");
        }
        assert_eq!(middle[3], 255, "opaque stops give an opaque middle");
    }

    /// A gradient through five stops is one quad per segment, each over the whole rectangle, the first segment over
    /// `[0, 0.25]` and the last over `[0.75, 1]` (M6-04).
    #[test]
    fn a_gradient_with_more_than_three_stops_is_one_quad_per_segment_over_the_whole_rectangle() {
        let stops = [
            (0.0, [255, 0, 0, 255]),
            (0.25, [0, 255, 0, 255]),
            (0.5, [0, 0, 255, 255]),
            (0.75, [255, 255, 0, 255]),
            (1.0, [0, 255, 255, 255]),
        ];
        let command =
            Command::Gradient { rect: [0.0, 0.0, 20.0, 10.0], radius: 0.0, direction: 2, stops: stops.to_vec() };
        let steps = plan(&DrawList {
            width: 20,
            height: 10,
            scale: 1.0,
            background: [0, 0, 0, 0],
            origin: [0, 0],
            commands: vec![command],
        });
        let [Step::Quads(quads)] = steps.as_slice() else { panic!("one step of quads, got {steps:?}") };
        assert_eq!(quads.len(), 4, "four segments for five stops");
        for quad in quads {
            assert_eq!(quad.rect, [0.0, 0.0, 20.0, 10.0], "each segment covers the whole rectangle");
            assert_eq!(quad.extra[0][3], 0.0, "no middle stop");
        }
        assert_eq!(quads[0].extra[2], [0.0, 0.25, 1.0, 0.0]);
        assert_eq!(quads[3].extra[2], [0.75, 1.0, 1.0, 0.0]);
    }

    /// A gradient through three stops is still one quad, with its middle stop.
    #[test]
    fn a_gradient_with_three_stops_is_still_one_quad_with_a_middle_stop() {
        let stops = [(0.0, [255, 0, 0, 255]), (0.5, [0, 255, 0, 255]), (1.0, [0, 0, 255, 255])];
        let command =
            Command::Gradient { rect: [0.0, 0.0, 20.0, 10.0], radius: 0.0, direction: 2, stops: stops.to_vec() };
        let steps = plan(&DrawList {
            width: 20,
            height: 10,
            scale: 1.0,
            background: [0, 0, 0, 0],
            origin: [0, 0],
            commands: vec![command],
        });
        let [Step::Quads(quads)] = steps.as_slice() else { panic!("one step of quads, got {steps:?}") };
        assert_eq!(quads.len(), 1, "one quad for three stops");
        assert_eq!(quads[0].extra[0][3], 1.0, "the middle stop is set");
    }

    /// A shadow with no blur is a solid rectangle where the offset puts it, and nothing under its element: the same frame
    /// as a rectangle at the shadow's place, and an empty frame when the shadow is under the element (ADR 0070).
    #[test]
    fn a_shadow_without_blur_is_its_rectangle_outside_the_element_and_nothing_under_it() {
        crate::use_lavapipe();
        let mut fs = crate::font_system();
        let red = [255, 0, 0, 255];
        let mut gpu = Gpu::new().expect("lavapipe renders");

        let mut painter = crate::paint::Painter::new(&mut fs, 40, 20, 1.0, [0, 0, 0, 0]).expect("a surface");
        painter.shadow([0.0, 0.0, 10.0, 10.0], 0.0, [20.0, 0.0], 0.0, 0.0, red);
        let shadow = gpu.render(&painter.finish(), &mut fs).expect("a frame renders");

        let mut painter = crate::paint::Painter::new(&mut fs, 40, 20, 1.0, [0, 0, 0, 0]).expect("a surface");
        painter.rect(20.0, 0.0, 10.0, 10.0, 0.0, red);
        let rect = gpu.render(&painter.finish(), &mut fs).expect("a frame renders");
        assert_eq!(shadow.pixels, rect.pixels, "the shadow is the rectangle at its offset");
        assert_eq!(pixel(&shadow, 25, 5), red, "the shadow is painted outside the element");

        let mut painter = crate::paint::Painter::new(&mut fs, 40, 20, 1.0, [0, 0, 0, 0]).expect("a surface");
        painter.shadow([0.0, 0.0, 10.0, 10.0], 0.0, [0.0, 0.0], 0.0, 0.0, red);
        let under = gpu.render(&painter.finish(), &mut fs).expect("a frame renders");
        assert!(under.pixels.iter().all(|&v| v == 0), "no shadow under its element");
    }

    /// A list with a shadow, a gradient and a border draws the same bytes twice (ADR 0060, ADR 0070).
    #[test]
    fn shadows_and_gradients_render_byte_identically() {
        crate::use_lavapipe();
        let mut fs = crate::font_system();
        let mut gpu = Gpu::new().expect("lavapipe renders");
        let draw = |gpu: &mut Gpu, fs: &mut FontSystem| {
            let mut painter = crate::paint::Painter::new(fs, 64, 48, 1.0, [15, 23, 42, 255]).expect("a surface");
            painter.shadow([8.0, 8.0, 24.0, 24.0], 4.0, [0.0, 4.0], 6.0, -1.0, [0, 0, 0, 26]);
            painter.gradient(
                [36.0, 8.0, 20.0, 24.0],
                4.0,
                4,
                &[(0.0, [14, 165, 233, 255]), (0.5, [255, 255, 255, 255]), (1.0, [124, 58, 237, 255])],
            );
            painter.border([36.0, 8.0, 20.0, 24.0], 4.0, [1.0; 4], [255, 255, 255, 128]);
            gpu.render(&painter.finish(), fs).expect("a frame renders").pixels
        };
        let first = draw(&mut gpu, &mut fs);
        let second = draw(&mut gpu, &mut fs);
        assert_eq!(first, second, "two renders of one list are the same bytes");
    }
}

#[cfg(test)]
mod shader_draw_tests {
    use super::*;
    use crate::paint::Layer;
    use crate::with_gpu;
    use kachel_shader::{compile, Use};

    const SIZE: u32 = 20;

    /// A shader that paints opaque red everywhere in its box.
    fn red() -> Arc<kachel_shader::Compiled> {
        Arc::new(
            compile("fn paint(in: Input) -> vec4f { return vec4f(1.0, 0.0, 0.0, 1.0); }\n", Use::Paint).expect("valid"),
        )
    }

    fn shader_command(opacity: f32) -> Command {
        Command::Shader {
            rect: [2.0, 2.0, 12.0, 12.0],
            radius: 0.0,
            shader: red(),
            params: Vec::new(),
            opacity,
            time: 0.0,
            pointer: [0.0, 0.0],
        }
    }

    fn surface(commands: Vec<Command>) -> DrawList {
        DrawList { width: SIZE, height: SIZE, scale: 1.0, background: [0; 4], origin: [0, 0], commands }
    }

    fn on_lavapipe<R>(f: impl FnOnce(&mut Gpu) -> Result<R, RenderError>) -> Result<R, RenderError> {
        crate::use_lavapipe();
        with_gpu(Gpu::new, f)
    }

    fn pixel_of(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * SIZE + x) * 4) as usize;
        pixels[i..i + 4].try_into().expect("four bytes")
    }

    /// A shader is one step of its own, between the quads around it, in paint order.
    #[test]
    fn a_shader_is_one_step_between_the_quads_around_it() {
        let rect = Command::Rect { rect: [0.0, 0.0, 5.0, 5.0], radius: 0.0, color: [0, 0, 0, 255] };
        let list = surface(vec![rect.clone(), shader_command(1.0), rect]);
        let kinds: Vec<&str> = plan(&list)
            .iter()
            .map(|step| match step {
                Step::Quads(_) => "quads",
                Step::Shader(_) => "shader",
                Step::Effect(_) => "effect",
                Step::Image(_) => "image",
                Step::Clip(_) => "clip",
                Step::Text(_) => "text",
                Step::Layer { .. } => "layer",
            })
            .collect();
        assert_eq!(kinds, ["quads", "shader", "quads"]);
    }

    /// The fragment stage paints the box with the colour of the shader, premultiplied, and the opacity of the command.
    #[test]
    fn a_shader_paints_its_box_premultiplied_by_its_opacity() {
        let mut fs = crate::font_system();
        on_lavapipe(|gpu| {
            let frame = gpu.render(&surface(vec![shader_command(0.5)]), &mut fs)?;
            let inside = pixel_of(&frame.pixels, 8, 8);
            assert!(
                inside[0].abs_diff(128) <= 1 && inside[1] == 0 && inside[2] == 0 && inside[3].abs_diff(128) <= 1,
                "{inside:?}"
            );
            assert_eq!(pixel_of(&frame.pixels, 0, 0), [0; 4], "nothing outside the box");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// A shader inside a layer is drawn as it is drawn directly.
    #[test]
    fn a_shader_inside_a_layer_is_drawn_as_it_is_drawn_directly() {
        let mut fs = crate::font_system();
        let content = surface(vec![shader_command(1.0)]);
        on_lavapipe(|gpu| {
            let direct = gpu.render(&content, &mut fs)?.pixels;
            let layer = Arc::new(Layer { list: content.clone() });
            let layered =
                gpu.render(&surface(vec![Command::Layer { layer, offset: [0, 0], opacity: 1.0 }]), &mut fs)?.pixels;
            let worst = direct.iter().zip(&layered).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
            assert!(worst <= 1, "the layer draws the shader as its list does: {worst}");
            Ok(())
        })
        .expect("the GPU draws");
    }
}

#[cfg(test)]
mod layer_tests {
    use super::*;
    use crate::paint::{Layer, Painter};
    use crate::with_gpu;

    const SIZE: u32 = 20;

    /// A layer of `SIZE` square pixels on a transparent background: a red square at (2, 2) and a half-transparent green
    /// one at (10, 4).
    fn content(fs: &mut FontSystem) -> DrawList {
        let mut painter = Painter::new(fs, SIZE, SIZE, 1.0, [0; 4]).expect("a painter");
        painter.rect(2.0, 2.0, 8.0, 8.0, 0.0, [255, 0, 0, 255]);
        painter.rect(10.0, 4.0, 6.0, 6.0, 0.0, [0, 255, 0, 128]);
        painter.finish()
    }

    /// A list of the size of the layer on a transparent background, with `commands`.
    fn surface(commands: Vec<Command>) -> DrawList {
        DrawList { width: SIZE, height: SIZE, scale: 1.0, background: [0; 4], origin: [0, 0], commands }
    }

    /// Runs `f` on the GPU of this thread, on lavapipe (the software Vulkan driver of the devshell).
    fn on_lavapipe<R>(f: impl FnOnce(&mut Gpu) -> Result<R, RenderError>) -> Result<R, RenderError> {
        crate::use_lavapipe();
        with_gpu(Gpu::new, f)
    }

    fn layer(list: DrawList) -> Arc<Layer> {
        Arc::new(Layer { list })
    }

    /// The largest difference of one channel between two frames of the same size.
    fn largest_difference(a: &[u8], b: &[u8]) -> u8 {
        assert_eq!(a.len(), b.len(), "the frames have the same size");
        a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
    }

    /// The pixels of the layer moved by `offset` (device pixels) with `opacity`, computed from its pixels drawn
    /// directly: every pixel is the layer's pixel at its place before the offset, or transparent outside the layer.
    fn expected(direct: &[u8], offset: [i32; 2], opacity: f32) -> Vec<u8> {
        let size = SIZE as i32;
        let mut out = vec![0u8; direct.len()];
        for y in 0..size {
            for x in 0..size {
                let (sx, sy) = (x - offset[0], y - offset[1]);
                if !(0..size).contains(&sx) || !(0..size).contains(&sy) {
                    continue;
                }
                let from = ((sy * size + sx) * 4) as usize;
                let to = ((y * size + x) * 4) as usize;
                for c in 0..4 {
                    out[to + c] = (f32::from(direct[from + c]) * opacity).round() as u8;
                }
            }
        }
        out
    }

    #[test]
    fn a_layer_at_no_offset_and_full_opacity_is_its_list_drawn_directly() {
        let mut fs = crate::font_system();
        let content = content(&mut fs);
        on_lavapipe(|gpu| {
            let direct = gpu.render(&content, &mut fs)?.pixels;
            let list = surface(vec![Command::Layer { layer: layer(content.clone()), offset: [0, 0], opacity: 1.0 }]);
            let layered = gpu.render(&list, &mut fs)?.pixels;
            assert!(largest_difference(&direct, &layered) <= 1, "the layer is drawn as its list");
            Ok(())
        })
        .expect("the GPU draws");
    }

    #[test]
    fn a_layer_moves_by_whole_device_pixels() {
        let mut fs = crate::font_system();
        let content = content(&mut fs);
        on_lavapipe(|gpu| {
            let direct = gpu.render(&content, &mut fs)?.pixels;
            let list = surface(vec![Command::Layer { layer: layer(content.clone()), offset: [3, 5], opacity: 1.0 }]);
            let moved = gpu.render(&list, &mut fs)?.pixels;
            assert!(largest_difference(&expected(&direct, [3, 5], 1.0), &moved) <= 1, "moved by (3, 5)");
            Ok(())
        })
        .expect("the GPU draws");
    }

    #[test]
    fn a_layer_is_blended_with_its_opacity() {
        let mut fs = crate::font_system();
        let content = content(&mut fs);
        on_lavapipe(|gpu| {
            let direct = gpu.render(&content, &mut fs)?.pixels;
            let list = surface(vec![Command::Layer { layer: layer(content.clone()), offset: [0, 0], opacity: 0.5 }]);
            let half = gpu.render(&list, &mut fs)?.pixels;
            assert!(largest_difference(&expected(&direct, [0, 0], 0.5), &half) <= 1, "half opacity");
            Ok(())
        })
        .expect("the GPU draws");
    }

    #[test]
    fn a_layer_is_drawn_once_while_its_list_is_the_same() {
        let mut fs = crate::font_system();
        let content = content(&mut fs);
        on_lavapipe(|gpu| {
            let shared = layer(content.clone());
            let list = surface(vec![Command::Layer { layer: shared.clone(), offset: [0, 0], opacity: 1.0 }]);
            let draws = gpu.layer_draws();
            gpu.render(&list, &mut fs)?;
            assert_eq!(gpu.layer_draws() - draws, 1, "the first frame draws the layer");
            assert_eq!(gpu.layer_textures(), 1);
            gpu.render(&list, &mut fs)?;
            gpu.render(&list, &mut fs)?;
            assert_eq!(gpu.layer_draws() - draws, 1, "the same Arc is not drawn again");
            Ok(())
        })
        .expect("the GPU draws");
    }

    #[test]
    fn a_layer_texture_is_gone_once_its_layer_is_dropped_and_freed() {
        let mut fs = crate::font_system();
        let content = content(&mut fs);
        on_lavapipe(|gpu| {
            let shared = layer(content.clone());
            let list = surface(vec![Command::Layer { layer: shared.clone(), offset: [0, 0], opacity: 1.0 }]);
            gpu.render(&list, &mut fs)?;
            drop(list);
            drop(shared);
            gpu.free_layers();
            assert_eq!(gpu.layer_textures(), 0, "no texture is left");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// The commands hold positions on the surface: the list's origin is subtracted, so a list at (10, 5) draws its
    /// rectangle at (2, 2) of its own texture.
    #[test]
    fn the_origin_of_a_list_is_subtracted_from_every_position() {
        let mut list = surface(vec![Command::Rect { rect: [12.0, 7.0, 3.0, 2.0], radius: 0.0, color: [0, 0, 0, 255] }]);
        list.origin = [10, 5];
        let steps = plan(&list);
        let Some(Step::Quads(quads)) = steps.first() else {
            panic!("a rectangle is a quad step: {steps:?}");
        };
        assert_eq!(quads[0].rect, [2.0, 2.0, 3.0, 2.0]);
    }

    /// A layer holds a layer: the inner one is drawn into its texture first, then the outer one, which is drawn with
    /// its offset inside (no silent skip of the inner layer).
    #[test]
    fn a_layer_in_a_layer_is_drawn_inside_its_parent() {
        let mut fs = crate::font_system();
        let content = content(&mut fs);
        on_lavapipe(|gpu| {
            let direct = gpu.render(&content, &mut fs)?.pixels;
            let inner = layer(content.clone());
            let outer = layer(surface(vec![Command::Layer { layer: inner, offset: [3, 5], opacity: 1.0 }]));
            let list = surface(vec![Command::Layer { layer: outer, offset: [0, 0], opacity: 1.0 }]);
            let nested = gpu.render(&list, &mut fs)?.pixels;
            assert!(
                largest_difference(&expected(&direct, [3, 5], 1.0), &nested) <= 1,
                "the inner layer moved by (3, 5)"
            );
            assert_eq!(gpu.layer_textures(), 2, "the inner and the outer layer each have a texture");
            Ok(())
        })
        .expect("the GPU draws");
    }

    #[test]
    fn a_layer_splits_the_quads_so_the_paint_order_holds() {
        let rect = Command::Rect { rect: [0.0, 0.0, 5.0, 5.0], radius: 0.0, color: [0, 0, 0, 255] };
        let layer_command = Command::Layer { layer: layer(surface(Vec::new())), offset: [0, 0], opacity: 1.0 };
        let steps = plan(&surface(vec![rect.clone(), layer_command, rect]));
        let kinds: Vec<&str> = steps
            .iter()
            .map(|step| match step {
                Step::Quads(_) => "quads",
                Step::Text(_) => "text",
                Step::Layer { .. } => "layer",
                Step::Shader(_) => "shader",
                Step::Effect(_) => "effect",
                Step::Image(_) => "image",
                Step::Clip(_) => "clip",
            })
            .collect();
        assert_eq!(kinds, ["quads", "layer", "quads"]);
    }
}

/// The effect pass on lavapipe (#174): an effect draws its content, its box and margin, and what it shows over what is
/// drawn before it.
#[cfg(test)]
mod effect_tests {
    use super::*;
    use crate::paint::{shader_params, Layer, Painter, ShaderValue};
    use crate::with_gpu;
    use kachel_shader::{compile, Compiled, Use};

    const SIZE: u32 = 20;

    fn identity() -> Arc<Compiled> {
        Arc::new(
            compile("fn effect(in: Input) -> vec4f {\n    return content(in.pos);\n}\n", Use::Effect).expect("valid"),
        )
    }

    /// Runs `f` on the GPU of this thread, on lavapipe.
    fn on_lavapipe<R>(f: impl FnOnce(&mut Gpu) -> Result<R, RenderError>) -> Result<R, RenderError> {
        crate::use_lavapipe();
        with_gpu(Gpu::new, f)
    }

    fn surface(background: [u8; 4], commands: Vec<Command>) -> DrawList {
        DrawList { width: SIZE, height: SIZE, scale: 1.0, background, origin: [0, 0], commands }
    }

    /// Two rectangles over the area [2, 14) x [2, 14): a red one and a half-transparent green one.
    fn draw_content(painter: &mut Painter) {
        painter.rect(2.0, 2.0, 8.0, 8.0, 0.0, [255, 0, 0, 255]);
        painter.rect(6.0, 6.0, 8.0, 8.0, 0.0, [0, 255, 0, 128]);
    }

    /// The content drawn directly, or inside an identity effect of the box [2, 2, 12, 12] with a margin of 2.
    fn scene(fs: &mut FontSystem, background: [u8; 4], through_effect: bool, opacity: f32) -> DrawList {
        let mut painter = Painter::new(fs, SIZE, SIZE, 1.0, background).expect("a painter");
        if through_effect {
            painter.begin_effect([2.0, 2.0, 12.0, 12.0], 2.0);
            draw_content(&mut painter);
            painter.end_effect(identity(), &[], opacity, 0.0, [0.0, 0.0]);
        } else {
            draw_content(&mut painter);
        }
        painter.finish()
    }

    fn largest_difference(a: &[u8], b: &[u8]) -> u8 {
        assert_eq!(a.len(), b.len(), "the frames have the same size");
        a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
    }

    fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
        let at = ((y * SIZE + x) * 4) as usize;
        pixels[at..at + 4].try_into().expect("four bytes")
    }

    #[test]
    fn an_identity_effect_draws_what_its_content_draws() {
        let mut fs = crate::font_system();
        on_lavapipe(|gpu| {
            let direct = gpu.render(&scene(&mut fs, [40, 80, 120, 255], false, 1.0), &mut fs)?.pixels;
            let effect = gpu.render(&scene(&mut fs, [40, 80, 120, 255], true, 1.0), &mut fs)?.pixels;
            assert!(largest_difference(&direct, &effect) <= 1, "the identity effect is the direct drawing");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// The effect's shader paints blue where `in.pos` is left of the box, so the margin shows it: the box is at x = 6,
    /// the margin 3 (x from 3), and the pixel at x = 4 is in the margin, x = 2 outside the effect.
    #[test]
    fn the_margin_is_drawn_and_in_pos_is_negative_there() {
        let mut fs = crate::font_system();
        let shader = Arc::new(
            compile(
                "fn effect(in: Input) -> vec4f {\n    if (in.pos.x < 0.0) {\n        return vec4f(0.0, 0.0, 1.0, 1.0);\n    }\n    return content(in.pos);\n}\n",
                Use::Effect,
            )
            .expect("valid"),
        );
        let mut painter = Painter::new(&mut fs, SIZE, SIZE, 1.0, [0; 4]).expect("a painter");
        painter.begin_effect([6.0, 6.0, 8.0, 8.0], 3.0);
        painter.end_effect(shader, &[], 1.0, 0.0, [0.0, 0.0]);
        let list = painter.finish();
        on_lavapipe(|gpu| {
            let pixels = gpu.render(&list, &mut fs)?.pixels;
            assert_eq!(pixel(&pixels, 4, 8), [0, 0, 255, 255], "the margin is drawn");
            assert_eq!(pixel(&pixels, 2, 8), [0; 4], "outside the margin nothing is drawn");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// A box that is partly left of the surface: its visible part is drawn as the content draws it.
    #[test]
    fn an_effect_is_clipped_to_the_surface() {
        let mut fs = crate::font_system();
        let content = |painter: &mut Painter| {
            painter.rect(-6.0, 2.0, 10.0, 6.0, 0.0, [255, 0, 0, 255]);
            painter.rect(-3.0, 4.0, 6.0, 2.0, 0.0, [0, 0, 255, 128]);
        };
        let mut direct = Painter::new(&mut fs, SIZE, SIZE, 1.0, [9, 9, 9, 255]).expect("a painter");
        content(&mut direct);
        let direct = direct.finish();
        let mut painter = Painter::new(&mut fs, SIZE, SIZE, 1.0, [9, 9, 9, 255]).expect("a painter");
        painter.begin_effect([-6.0, 2.0, 10.0, 6.0], 1.0);
        content(&mut painter);
        painter.end_effect(identity(), &[], 1.0, 0.0, [0.0, 0.0]);
        let effect = painter.finish();
        on_lavapipe(|gpu| {
            let a = gpu.render(&direct, &mut fs)?.pixels;
            let b = gpu.render(&effect, &mut fs)?.pixels;
            assert!(largest_difference(&a, &b) <= 1, "the visible part is the content's");
            Ok(())
        })
        .expect("the GPU draws");
    }

    #[test]
    fn an_effect_is_blended_with_its_opacity() {
        let mut fs = crate::font_system();
        on_lavapipe(|gpu| {
            let direct = gpu.render(&scene(&mut fs, [0; 4], false, 1.0), &mut fs)?.pixels;
            let half: Vec<u8> = direct.iter().map(|c| (f32::from(*c) * 0.5).round() as u8).collect();
            let effect = gpu.render(&scene(&mut fs, [0; 4], true, 0.5), &mut fs)?.pixels;
            assert!(largest_difference(&half, &effect) <= 1, "half the content");
            Ok(())
        })
        .expect("the GPU draws");
    }

    #[test]
    fn effects_nest_and_the_inner_one_is_drawn_inside_the_outer_one() {
        let mut fs = crate::font_system();
        let mut painter = Painter::new(&mut fs, SIZE, SIZE, 1.0, [0; 4]).expect("a painter");
        painter.begin_effect([2.0, 2.0, 12.0, 12.0], 2.0);
        // The inner box holds the content, as an effect draws only its box and margin.
        painter.begin_effect([2.0, 2.0, 12.0, 12.0], 2.0);
        draw_content(&mut painter);
        painter.end_effect(identity(), &[], 1.0, 0.0, [0.0, 0.0]);
        painter.end_effect(identity(), &[], 1.0, 0.0, [0.0, 0.0]);
        let nested = painter.finish();
        let mut direct = Painter::new(&mut fs, SIZE, SIZE, 1.0, [0; 4]).expect("a painter");
        draw_content(&mut direct);
        let direct = direct.finish();
        on_lavapipe(|gpu| {
            let a = gpu.render(&direct, &mut fs)?.pixels;
            let b = gpu.render(&nested, &mut fs)?.pixels;
            assert!(largest_difference(&a, &b) <= 1, "two identity effects are the direct drawing");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// An effect with a parameter `k` that scales its content: the content is drawn once while only `k` changes.
    fn scaled_effect(content: Arc<Layer>, k: f32) -> Command {
        let shader = Arc::new(
            compile(
                "struct Params {\n    k: f32,\n}\n\nfn effect(in: Input, p: Params) -> vec4f {\n    return content(in.pos) * p.k;\n}\n",
                Use::Effect,
            )
            .expect("valid"),
        );
        let params = shader_params(&shader, &[("k".to_string(), ShaderValue::Float(k))]);
        Command::Effect {
            layer: content,
            rect: [2.0, 2.0, 12.0, 12.0],
            margin: 2.0,
            shader,
            params,
            opacity: 1.0,
            time: 0.0,
            pointer: [0.0, 0.0],
        }
    }

    fn content_layer(fs: &mut FontSystem) -> Arc<Layer> {
        let mut painter = Painter::new(fs, SIZE, SIZE, 1.0, [0; 4]).expect("a painter");
        draw_content(&mut painter);
        Arc::new(Layer { list: painter.finish() })
    }

    #[test]
    fn the_content_is_drawn_once_while_only_a_parameter_changes() {
        let mut fs = crate::font_system();
        let content = content_layer(&mut fs);
        on_lavapipe(|gpu| {
            let draws = gpu.layer_draws();
            let frame = |k| surface([0; 4], vec![scaled_effect(content.clone(), k)]);
            let first = gpu.render(&frame(1.0), &mut fs)?.pixels;
            let second = gpu.render(&frame(0.5), &mut fs)?.pixels;
            assert_eq!(gpu.layer_draws() - draws, 1, "the content texture is drawn once");
            assert_ne!(first, second, "the parameter changes the picture");
            Ok(())
        })
        .expect("the GPU draws");
    }

    #[test]
    fn the_texture_of_an_effect_is_freed_once_its_content_is_dropped() {
        let mut fs = crate::font_system();
        let content = content_layer(&mut fs);
        on_lavapipe(|gpu| {
            let list = surface([0; 4], vec![scaled_effect(content.clone(), 1.0)]);
            gpu.render(&list, &mut fs)?;
            assert_eq!(gpu.layer_textures(), 1, "the content has a texture");
            drop(list);
            drop(content.clone());
            drop(content);
            gpu.free_layers();
            assert_eq!(gpu.layer_textures(), 0, "no texture is left");
            Ok(())
        })
        .expect("the GPU draws");
    }
}

#[cfg(test)]
mod image_tests {
    use super::*;
    use crate::paint::{Layer, Painter};
    use crate::with_gpu;
    use kachel_image::{Fit, Picture};

    const SIZE: u32 = 16;

    /// A picture of `width` x `height` pixels from `pixels` (premultiplied RGBA8), with a hash of its own.
    fn picture(width: u32, height: u32, pixels: Vec<u8>, hash: u64) -> Arc<Picture> {
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        Arc::new(Picture { width, height, full: (width, height), pixels, hash, mips: Vec::new() })
    }

    /// A picture of one straight colour, premultiplied.
    fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Arc<Picture> {
        let alpha = u32::from(rgba[3]);
        let [r, g, b] = [rgba[0], rgba[1], rgba[2]].map(|c| (u32::from(c) * alpha / 255) as u8);
        let pixels = [r, g, b, rgba[3]].repeat((width * height) as usize);
        picture(width, height, pixels, u64::from(u32::from_ne_bytes(rgba)))
    }

    /// A list of `SIZE` square pixels on a transparent background, with `commands`.
    fn surface(commands: Vec<Command>) -> DrawList {
        DrawList { width: SIZE, height: SIZE, scale: 1.0, background: [0; 4], origin: [0, 0], commands }
    }

    fn image(rect: [f32; 4], radius: f32, picture: &Arc<Picture>, fit: Fit, slice: f32) -> Command {
        Command::Image { rect, radius, picture: picture.clone(), fit, slice, unit: 1.0, opacity: 1.0 }
    }

    /// Runs `f` on the GPU of this thread, on lavapipe (the software Vulkan driver of the devshell).
    fn on_lavapipe<R>(f: impl FnOnce(&mut Gpu) -> Result<R, RenderError>) -> Result<R, RenderError> {
        crate::use_lavapipe();
        with_gpu(Gpu::new, f)
    }

    fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * SIZE + x) * 4) as usize;
        pixels[i..i + 4].try_into().expect("four bytes")
    }

    /// Whether two pixels differ by at most `tolerance` in every channel.
    fn close(a: [u8; 4], b: [u8; 4], tolerance: u8) -> bool {
        a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) <= tolerance)
    }

    /// The largest difference of one channel between two frames of the same size.
    fn largest_difference(a: &[u8], b: &[u8]) -> u8 {
        assert_eq!(a.len(), b.len(), "the frames have the same size");
        a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0)
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    /// Stretch covers the box with the picture: a red and a blue half of a 2 x 1 picture are its left and right.
    #[test]
    fn a_stretched_picture_fills_its_box_with_its_halves() {
        let mut fs = crate::font_system();
        let pixels = [RED, BLUE].concat();
        let pic = picture(2, 1, pixels, 1);
        let list = surface(vec![image([0.0, 0.0, 8.0, 8.0], 0.0, &pic, Fit::Stretch, 0.0)]);
        on_lavapipe(|gpu| {
            let frame = gpu.render(&list, &mut fs)?;
            assert!(
                close(pixel(&frame.pixels, 1, 4), RED, 2),
                "the left side is red: {:?}",
                pixel(&frame.pixels, 1, 4)
            );
            assert!(
                close(pixel(&frame.pixels, 6, 4), BLUE, 2),
                "the right side is blue: {:?}",
                pixel(&frame.pixels, 6, 4)
            );
            assert!(close(pixel(&frame.pixels, 7, 7), BLUE, 2), "the corner is inside the box");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// Contain draws the largest centred part with the ratio: a green 2 x 1 picture in a 4 x 4 box is 4 x 2 at its
    /// middle, and the rest of the box is left transparent.
    #[test]
    fn contain_leaves_the_sides_of_the_box_empty() {
        let mut fs = crate::font_system();
        let pic = solid(2, 1, GREEN);
        let list = surface(vec![image([2.0, 2.0, 4.0, 4.0], 0.0, &pic, Fit::Contain, 0.0)]);
        on_lavapipe(|gpu| {
            let frame = gpu.render(&list, &mut fs)?;
            assert_eq!(pixel(&frame.pixels, 3, 2), [0; 4], "above the picture is empty");
            assert!(close(pixel(&frame.pixels, 3, 3), GREEN, 2), "the picture starts at the middle row");
            assert!(close(pixel(&frame.pixels, 5, 4), GREEN, 2), "the picture is in the box");
            assert_eq!(pixel(&frame.pixels, 3, 6), [0; 4], "below the picture is empty");
            assert_eq!(pixel(&frame.pixels, 1, 3), [0; 4], "left of the box is empty");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// Cover cuts the picture to the box: a red, green and blue 3 x 1 picture in a 2 x 2 box shows only its green
    /// middle column.
    #[test]
    fn cover_fills_the_box_and_cuts_the_picture_to_its_middle() {
        let mut fs = crate::font_system();
        let pic = picture(3, 1, [RED, GREEN, BLUE].concat(), 2);
        let list = surface(vec![image([0.0, 0.0, 2.0, 2.0], 0.0, &pic, Fit::Cover, 0.0)]);
        on_lavapipe(|gpu| {
            let frame = gpu.render(&list, &mut fs)?;
            for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                assert!(close(pixel(&frame.pixels, x, y), GREEN, 2), "({x}, {y}) is the green middle");
            }
            assert_eq!(pixel(&frame.pixels, 2, 0), [0; 4], "outside the box is empty");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// Nine slices keep the corners at their size: a 3 x 3 picture with a different colour in each pixel, slice 1 in a
    /// 5 x 5 box. Each corner is one pixel of the picture, the edges and the middle are the pixels between them.
    #[test]
    fn nine_slices_keep_each_corner_and_stretch_the_middle_from_its_own_pixel() {
        let mut fs = crate::font_system();
        let colours: Vec<[u8; 4]> = (0..9).map(|i| [10 * i as u8 + 10, 200, 40, 255]).collect();
        let pic = picture(3, 3, colours.concat(), 3);
        let list = surface(vec![image([1.0, 1.0, 5.0, 5.0], 0.0, &pic, Fit::Stretch, 1.0)]);
        let at = |col: usize, row: usize| colours[row * 3 + col];
        on_lavapipe(|gpu| {
            let frame = gpu.render(&list, &mut fs)?;
            assert!(close(pixel(&frame.pixels, 1, 1), at(0, 0), 2), "the top left corner is the top left pixel");
            assert!(close(pixel(&frame.pixels, 5, 1), at(2, 0), 2), "the top right corner is the top right pixel");
            assert!(close(pixel(&frame.pixels, 1, 5), at(0, 2), 2), "the bottom left corner is the bottom left pixel");
            assert!(
                close(pixel(&frame.pixels, 5, 5), at(2, 2), 2),
                "the bottom right corner is the bottom right pixel"
            );
            assert!(close(pixel(&frame.pixels, 3, 1), at(1, 0), 2), "the top edge is the middle of the top row");
            assert!(close(pixel(&frame.pixels, 3, 3), at(1, 1), 2), "the middle is the centre pixel");
            assert!(
                close(pixel(&frame.pixels, 2, 2), at(1, 1), 2),
                "the first middle pixel is the centre, not a corner"
            );
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// Sampling does not bleed over a slice border: a middle of 1 pixel stretched over 3 device pixels is the centre
    /// colour only, and not the colour of the corners or the edges next to it.
    #[test]
    fn a_slice_border_does_not_bleed_into_the_middle() {
        let mut fs = crate::font_system();
        let mut pixels = solid(3, 3, BLUE).pixels.clone();
        pixels[4 * 4..4 * 5].copy_from_slice(&GREEN);
        let pic = picture(3, 3, pixels, 4);
        let list = surface(vec![image([0.0, 0.0, 5.0, 5.0], 0.0, &pic, Fit::Stretch, 1.0)]);
        on_lavapipe(|gpu| {
            let frame = gpu.render(&list, &mut fs)?;
            for (x, y) in [(1, 1), (2, 1), (3, 3), (1, 3)] {
                assert!(close(pixel(&frame.pixels, x, y), GREEN, 1), "({x}, {y}) is the centre colour only");
            }
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// A picture drawn smaller than it is uses its mip levels: a 64 x 64 picture of black and white texels in no
    /// pattern is drawn in a 4 x 4 box as grey, where sampling its base level would show single black or white texels.
    #[test]
    fn a_shrunk_picture_is_averaged_by_its_mip_levels() {
        let mut fs = crate::font_system();
        let pixels: Vec<u8> = (0..64 * 64)
            .flat_map(|i: u32| {
                let (x, y) = (i % 64, i / 64);
                let bit = ((x.wrapping_mul(0x9E37_79B9) ^ y.wrapping_mul(0x85EB_CA6B)) >> 16) & 1;
                let v = if bit == 0 { 255 } else { 0 };
                [v, v, v, 255]
            })
            .collect();
        let pic = picture(64, 64, pixels, 5);
        let list = surface(vec![image([0.0, 0.0, 4.0, 4.0], 0.0, &pic, Fit::Stretch, 0.0)]);
        on_lavapipe(|gpu| {
            let frame = gpu.render(&list, &mut fs)?;
            for y in 0..4 {
                for x in 0..4 {
                    let v = pixel(&frame.pixels, x, y)[0];
                    assert!((96..=160).contains(&v), "({x}, {y}) is about grey, not a texel: {v}");
                }
            }
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// The radius clips the picture to the box: the corner of an 8 x 8 red picture with radius 4 is transparent, its
    /// middle is red.
    #[test]
    fn the_radius_clips_the_picture_to_the_box() {
        let mut fs = crate::font_system();
        let pic = solid(8, 8, RED);
        let list = surface(vec![image([4.0, 4.0, 8.0, 8.0], 4.0, &pic, Fit::Stretch, 0.0)]);
        on_lavapipe(|gpu| {
            let frame = gpu.render(&list, &mut fs)?;
            assert!(pixel(&frame.pixels, 4, 4)[3] < 16, "the corner is outside the rounded box");
            assert!(close(pixel(&frame.pixels, 8, 8), RED, 2), "the middle is red");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// The opacity multiplies the picture: red at 0.5 is premultiplied half red.
    #[test]
    fn the_opacity_multiplies_the_picture() {
        let mut fs = crate::font_system();
        let pic = solid(8, 8, RED);
        let list = surface(vec![Command::Image {
            rect: [0.0, 0.0, 8.0, 8.0],
            radius: 0.0,
            picture: pic.clone(),
            fit: Fit::Stretch,
            slice: 0.0,
            unit: 1.0,
            opacity: 0.5,
        }]);
        on_lavapipe(|gpu| {
            let frame = gpu.render(&list, &mut fs)?;
            assert!(close(pixel(&frame.pixels, 4, 4), [128, 0, 0, 128], 2), "{:?}", pixel(&frame.pixels, 4, 4));
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// An image inside a layer is drawn as it is drawn directly.
    #[test]
    fn an_image_inside_a_layer_is_drawn_as_it_is_drawn_directly() {
        let mut fs = crate::font_system();
        let pic = picture(3, 3, [RED, GREEN, BLUE, RED, GREEN, BLUE, RED, GREEN, BLUE].concat(), 6);
        let command = image([2.0, 2.0, 10.0, 10.0], 3.0, &pic, Fit::Stretch, 2.0);
        on_lavapipe(|gpu| {
            let direct = gpu.render(&surface(vec![command.clone()]), &mut fs)?.pixels;
            let mut painter = Painter::new(&mut fs, SIZE, SIZE, 1.0, [0; 4]).expect("a painter");
            painter.image([2.0, 2.0, 10.0, 10.0], 3.0, pic.clone(), Fit::Stretch, 2.0, 1.0, 1.0);
            let layer = Arc::new(Layer { list: painter.finish() });
            let layered =
                gpu.render(&surface(vec![Command::Layer { layer, offset: [0, 0], opacity: 1.0 }]), &mut fs)?;
            assert!(largest_difference(&direct, &layered.pixels) <= 2, "the layer draws what the list draws");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// An image inside an identity effect is drawn as it is drawn directly.
    #[test]
    fn an_image_inside_an_effect_is_its_content() {
        let mut fs = crate::font_system();
        let pic = picture(3, 3, [RED, GREEN, BLUE, RED, GREEN, BLUE, RED, GREEN, BLUE].concat(), 7);
        let identity = Arc::new(
            kachel_shader::compile(
                "fn effect(in: Input) -> vec4f {\n    return content(in.pos);\n}\n",
                kachel_shader::Use::Effect,
            )
            .expect("valid"),
        );
        on_lavapipe(|gpu| {
            let direct =
                gpu.render(&surface(vec![image([2.0, 2.0, 10.0, 10.0], 0.0, &pic, Fit::Contain, 0.0)]), &mut fs)?;
            let mut painter = Painter::new(&mut fs, SIZE, SIZE, 1.0, [0; 4]).expect("a painter");
            painter.begin_effect([2.0, 2.0, 10.0, 10.0], 2.0);
            painter.image([2.0, 2.0, 10.0, 10.0], 0.0, pic.clone(), Fit::Contain, 0.0, 1.0, 1.0);
            painter.end_effect(identity.clone(), &[], 1.0, 0.0, [0.0, 0.0]);
            let through = gpu.render(&painter.finish(), &mut fs)?;
            assert!(largest_difference(&direct.pixels, &through.pixels) <= 2, "the effect draws the picture it holds");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// A texture is uploaded once while the picture lives, over several frames, and freed with the picture.
    #[test]
    fn a_texture_is_uploaded_once_over_several_frames_and_freed_with_its_picture() {
        let mut fs = crate::font_system();
        let pic = solid(4, 4, RED);
        let list = surface(vec![image([0.0, 0.0, 8.0, 8.0], 0.0, &pic, Fit::Stretch, 0.0)]);
        on_lavapipe(|gpu| {
            let uploads = gpu.image_uploads();
            for _ in 0..3 {
                gpu.render(&list, &mut fs)?;
            }
            assert_eq!(gpu.image_uploads() - uploads, 1, "one upload for three frames");
            assert_eq!(gpu.image_textures(), 1, "the texture is kept while the picture is");
            drop(list);
            drop(pic);
            gpu.free_layers();
            assert_eq!(gpu.image_textures(), 0, "the texture is freed with its picture");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// A picture over the texture limit draws nothing, has no texture, and does not panic.
    #[test]
    fn a_picture_over_the_texture_limit_draws_nothing() {
        let mut fs = crate::font_system();
        on_lavapipe(|gpu| {
            let wide = gpu.texture_limit() + 1;
            let pic = Arc::new(Picture {
                width: wide,
                height: 1,
                full: (wide, 1),
                pixels: vec![255; wide as usize * 4],
                hash: 8,
                mips: Vec::new(),
            });
            let list = surface(vec![image([0.0, 0.0, 8.0, 8.0], 0.0, &pic, Fit::Stretch, 0.0)]);
            let frame = gpu.render(&list, &mut fs)?;
            assert!(frame.pixels.iter().all(|&c| c == 0), "nothing is drawn");
            assert_eq!(gpu.image_textures(), 0, "no texture is made");
            Ok(())
        })
        .expect("the GPU draws");
    }

    /// An image is equal to another by the hash of its picture, not by its pixels or its `Arc`.
    #[test]
    fn an_image_command_is_equal_by_the_hash_of_its_picture() {
        let a = solid(2, 2, RED);
        let same_hash = Arc::new(Picture {
            width: 2,
            height: 2,
            full: (2, 2),
            pixels: vec![0; 16],
            hash: a.hash,
            mips: Vec::new(),
        });
        let other = solid(2, 2, BLUE);
        assert_eq!(image([0.0; 4], 0.0, &a, Fit::Stretch, 0.0), image([0.0; 4], 0.0, &same_hash, Fit::Stretch, 0.0));
        assert_ne!(image([0.0; 4], 0.0, &a, Fit::Stretch, 0.0), image([0.0; 4], 0.0, &other, Fit::Stretch, 0.0));
    }
}

#[cfg(test)]
mod clip_tests {
    use super::*;
    use crate::paint::Painter;

    fn list(width: u32, height: u32, scale: f32, origin: [i32; 2], commands: Vec<Command>) -> DrawList {
        DrawList { width, height, scale, background: [0; 4], origin, commands }
    }

    fn rect(x: f32) -> Command {
        Command::Rect { rect: [x, 0.0, 2.0, 2.0], radius: 0.0, color: [255, 0, 0, 255] }
    }

    /// A clip is a scissor in device pixels of the texture: the edges are scaled and moved by the origin, and rounded.
    #[test]
    fn a_clip_is_a_scissor_in_device_pixels_moved_by_the_origin() {
        let steps = plan(&list(40, 40, 1.5, [3, 4], vec![Command::Clip { rect: Some([4.0, 4.0, 10.0, 6.0]) }]));
        // Left 4 * 1.5 - 3 = 3, right 14 * 1.5 - 3 = 18, top 4 * 1.5 - 4 = 2, bottom 10 * 1.5 - 4 = 11.
        assert_eq!(steps, vec![Step::Clip(Some([3, 2, 15, 9]))]);
    }

    #[test]
    fn a_clip_is_cut_to_the_texture_and_none_is_the_whole_texture() {
        let steps = plan(&list(
            20,
            20,
            1.0,
            [0, 0],
            vec![Command::Clip { rect: Some([-5.0, -5.0, 100.0, 100.0]) }, Command::Clip { rect: None }],
        ));
        assert_eq!(steps, vec![Step::Clip(Some([0, 0, 20, 20])), Step::Clip(None)]);
    }

    /// An empty clip makes no step: the commands under it are left out, up to the next clip, and what follows is drawn.
    #[test]
    fn an_empty_clip_leaves_out_what_is_under_it_and_what_follows_the_next_clip_is_there() {
        let steps = plan(&list(
            20,
            20,
            1.0,
            [0, 0],
            vec![
                Command::Clip { rect: Some([50.0, 50.0, 5.0, 5.0]) },
                rect(1.0),
                Command::Clip { rect: None },
                rect(3.0),
            ],
        ));
        let [Step::Clip(None), Step::Quads(quads)] = steps.as_slice() else {
            panic!("the clip and the rectangle after it, got {steps:?}");
        };
        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].rect[0], 3.0);
    }

    /// The quads before and after a clip are two steps, so the clip applies to the second one only.
    #[test]
    fn quads_before_and_after_a_clip_are_two_steps() {
        let steps = plan(&list(
            20,
            20,
            1.0,
            [0, 0],
            vec![rect(1.0), Command::Clip { rect: Some([0.0, 0.0, 10.0, 10.0]) }, rect(3.0)],
        ));
        assert!(matches!(steps.as_slice(), [Step::Quads(a), Step::Clip(Some([0, 0, 10, 10])), Step::Quads(b)]
            if a.len() == 1 && b.len() == 1));
    }

    /// The pixels outside a clip keep the background, for a rectangle, a text and an effect under it (#252).
    #[test]
    fn a_clip_leaves_the_pixels_outside_it_at_the_background() {
        crate::use_lavapipe();
        let background = [15, 23, 42, 255];
        let mut fs = crate::font_system();
        let mut gpu = Gpu::new().expect("lavapipe renders");
        let clip = [10.0, 10.0, 20.0, 20.0];
        let red = [255, 0, 0, 255];
        let mut frame_of = |draw: &dyn Fn(&mut Painter)| {
            let mut painter = Painter::new(&mut fs, 40, 40, 1.0, background).expect("a surface");
            draw(&mut painter);
            let list = painter.finish();
            gpu.render(&list, &mut fs).expect("a frame renders")
        };
        let identity = std::sync::Arc::new(
            kachel_shader::compile(
                "fn effect(in: Input) -> vec4f {\n    return content(in.pos);\n}\n",
                kachel_shader::Use::Effect,
            )
            .expect("a valid effect"),
        );
        let rect_frame = frame_of(&|p| {
            p.begin_clip(clip);
            p.rect(0.0, 0.0, 40.0, 40.0, 0.0, red);
            p.end_clip();
        });
        let text_frame = frame_of(&|p| {
            p.begin_clip(clip);
            p.text("Kachel", 0.0, 0.0, 24.0, 400, [255, 255, 255, 255]);
            p.end_clip();
        });
        let effect_frame = frame_of(&|p| {
            p.begin_clip(clip);
            p.begin_effect([0.0, 0.0, 40.0, 40.0], 0.0);
            p.rect(0.0, 0.0, 40.0, 40.0, 0.0, red);
            p.end_effect(identity.clone(), &[], 1.0, 0.0, [0.0, 0.0]);
            p.end_clip();
        });
        for (what, frame) in [("a rectangle", rect_frame), ("a text", text_frame), ("an effect", effect_frame)] {
            let mut drawn_inside = false;
            for y in 0..frame.height {
                for x in 0..frame.width {
                    let at = ((y * frame.width + x) * 4) as usize;
                    let pixel: [u8; 4] = frame.pixels[at..at + 4].try_into().expect("four bytes");
                    let inside = (10..30).contains(&x) && (10..30).contains(&y);
                    if inside {
                        drawn_inside |= pixel != background;
                    } else {
                        assert_eq!(pixel, background, "{what} is drawn outside its clip at ({x}, {y})");
                    }
                }
            }
            assert!(drawn_inside, "{what} is drawn inside its clip");
        }
    }
}
