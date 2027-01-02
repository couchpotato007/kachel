//! Painting for the shell (SPEC 10.5, ADR 0022): a `Painter` records the commands that elements paint, in logical pixels,
//! into a `DrawList`; the GPU draws the list (`gpu::Gpu::render`) into premultiplied RGBA8 pixels. Text is drawn in the
//! bundled font. Positions and sizes are logical pixels; the list's scale multiplies them when a backend draws.

use std::collections::HashMap;
use std::sync::Arc;

use cosmic_text::{
    Attrs, BorrowedWithFontSystem, Buffer, CacheKeyFlags, Family, FontSystem, Metrics, Shaping, Weight, Wrap,
};

use kachel_image::{Fit, Picture};
use kachel_shader::{Compiled, ParamTy};
use unicode_segmentation::UnicodeSegmentation;

use crate::{bundled_coverage, typeface, FONT_FAMILY};

/// The smallest font size that is laid out and painted, in logical pixels: a text of size 0 has no line (ADR 0023).
pub const MIN_TEXT_SIZE: f32 = 1.0;

/// The height of a line of text, for a font size, in logical pixels (ADR 0022).
pub fn line_height(size: f32) -> f32 {
    size * 1.25
}

/// The face of a font weight (ADR 0033): the bold face from 600 (`s.font_semibold`), the regular face below it. The
/// database holds exactly these two faces (`font_system`).
pub fn face_weight(weight: i64) -> Weight {
    if weight >= 600 {
        Weight::BOLD
    } else {
        Weight::NORMAL
    }
}

/// The face of a text that is not the bundled font (M7-13, ADR 0079): the family name it has in the database, which is
/// its own (`typeface`), the weight of the face itself, and its id in the database, which changes when the file is read
/// again.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextFace {
    pub family: String,
    pub weight: u16,
    pub id: fontdb::ID,
}

/// The attributes of one line of text in `face`, or in the bundled font at a font weight when there is no face.
pub(crate) fn attrs_in(face: Option<&TextFace>, weight: i64) -> Attrs<'_> {
    let attrs = Attrs::new().cache_key_flags(CacheKeyFlags::DISABLE_HINTING);
    match face {
        Some(face) => attrs.family(Family::Name(&face.family)).weight(Weight(face.weight)),
        None => attrs.family(Family::Name(FONT_FAMILY)).weight(face_weight(weight)),
    }
}

/// The faces of one text (M7-14, ADR 0079): runs `(end, face)` in order, where `end` is the byte after a run and `face`
/// is the face that draws it (`None`: the bundled font). A text in one face is one run.
pub type Pieces = Vec<(usize, Option<TextFace>)>;

/// The pieces of a text drawn in one face.
pub(crate) fn single(text: &str, face: Option<TextFace>) -> Pieces {
    vec![(text.len(), face)]
}

/// The pieces of `text` in its primary face `face` and the system fonts `system` for the characters the face lacks
/// (M7-14): `kachel_font::plan` decides the runs, and each run that a system face draws is loaded with `typeface`. A
/// text that the primary face covers, or a catalogue without faces, is one run in the primary face, as before.
pub fn text_faces(
    fs: &mut FontSystem,
    text: &str,
    face: Option<&kachel_font::Face>,
    weight: i64,
    system: &kachel_font::System,
) -> Pieces {
    let wanted = u16::try_from(weight.clamp(1, 1000)).unwrap_or(400);
    if text.is_empty() {
        return single(text, typeface(fs, face, wanted));
    }
    // The coverage of the primary face: the face's file, or the bundled face of the weight that draws the text.
    let named = face.and_then(kachel_font::coverage::of_face);
    let bundled = named.is_none();
    let primary = named.unwrap_or_else(|| bundled_coverage(face_weight(weight) == Weight::BOLD));
    let mut pieces: Pieces = Vec::new();
    for (end, pick) in kachel_font::plan::text_plan(text, &primary, bundled, system, wanted) {
        let drawn = match pick {
            None => typeface(fs, face, wanted),
            Some(system_face) => typeface(fs, Some(system_face), wanted),
        };
        pieces.push((end, drawn));
    }
    pieces
}

/// Shapes `text` into `buffer` in its pieces: one run is the attributes of its face; several runs are spans of their
/// own.
pub(crate) fn set_pieces(buffer: &mut BorrowedWithFontSystem<'_, Buffer>, text: &str, pieces: &Pieces, weight: i64) {
    match pieces.as_slice() {
        [(_, face)] => buffer.set_text(text, &attrs_in(face.as_ref(), weight), Shaping::Advanced, None),
        _ => {
            let mut start = 0;
            let mut spans = Vec::with_capacity(pieces.len());
            for (end, face) in pieces {
                spans.push((&text[start..*end], attrs_in(face.as_ref(), weight)));
                start = *end;
            }
            let default = attrs_in(pieces.first().and_then(|(_, face)| face.as_ref()), weight);
            buffer.set_rich_text(spans, &default, Shaping::Advanced, None);
        }
    }
}

/// The width and height of one line of `text` at `size` and a font weight, in logical pixels. Text is never wrapped.
pub fn text_size(fs: &mut FontSystem, text: &str, size: f32, weight: i64) -> (f32, f32) {
    text_size_in(fs, None, text, size, weight)
}

/// `text_size` in `face` (its file loaded with `typeface`), or in the bundled font when there is no face.
pub fn text_size_in(fs: &mut FontSystem, face: Option<&TextFace>, text: &str, size: f32, weight: i64) -> (f32, f32) {
    text_size_pieces(fs, &single(text, face.cloned()), text, size, weight)
}

/// `text_size_in` for the pieces of a text (`text_faces`).
pub fn text_size_pieces(fs: &mut FontSystem, faces: &Pieces, text: &str, size: f32, weight: i64) -> (f32, f32) {
    let size = size.max(MIN_TEXT_SIZE);
    let mut buffer = Buffer::new(fs, Metrics::new(size, line_height(size)));
    let mut buffer = buffer.borrow_with(fs);
    buffer.set_size(None, None);
    buffer.set_wrap(Wrap::None);
    set_pieces(&mut buffer, text, faces, weight);
    buffer.shape_until_scroll(false);
    let width = buffer.layout_runs().map(|run| run.line_w).fold(0.0_f32, f32::max);
    (width, line_height(size))
}

/// The caret stops of `text` in the face and system given (ADR 0101, #254): the pieces are those of `text_faces`, and
/// the stops are those of `caret_stops`. The layout and the painter of a text field both use it.
pub fn caret_stops_in(
    fs: &mut FontSystem,
    face: Option<&kachel_font::Face>,
    system: &kachel_font::System,
    text: &str,
    size: f32,
    weight: i64,
) -> Vec<(usize, f32)> {
    let faces = text_faces(fs, text, face, weight, system);
    caret_stops(fs, &faces, text, size, weight)
}

/// The caret stops of `text` in its pieces (ADR 0101, #254): for every boundary of a grapheme cluster, from byte 0 to
/// the end, the x in logical pixels from the start of the line. It is shaped as `text_size_pieces` shapes it. A glyph
/// that covers several clusters (a ligature) is divided evenly among them. The last stop is the width of the line.
pub fn caret_stops(fs: &mut FontSystem, faces: &Pieces, text: &str, size: f32, weight: i64) -> Vec<(usize, f32)> {
    let size = size.max(MIN_TEXT_SIZE);
    let mut boundaries: Vec<usize> = text.grapheme_indices(true).map(|(at, _)| at).collect();
    boundaries.push(text.len());
    let mut buffer = Buffer::new(fs, Metrics::new(size, line_height(size)));
    let mut buffer = buffer.borrow_with(fs);
    buffer.set_size(None, None);
    buffer.set_wrap(Wrap::None);
    set_pieces(&mut buffer, text, faces, weight);
    buffer.shape_until_scroll(false);
    let mut xs: Vec<Option<f32>> = vec![None; boundaries.len()];
    let mut width = 0.0_f32;
    for run in buffer.layout_runs() {
        width = width.max(run.line_w);
        for glyph in run.glyphs {
            // Its start and end are at its edges, the boundaries between them evenly inside. The glyphs of one cluster may
            // each cover a part of it: the end belongs to the last one, and it may cover no boundary at all.
            let first = boundaries.partition_point(|&at| at <= glyph.start);
            let end = boundaries.partition_point(|&at| at < glyph.end);
            if first > 0 && boundaries[first - 1] == glyph.start {
                xs[first - 1].get_or_insert(glyph.x);
            }
            let parts = (end - first + 1) as f32;
            for i in first..end {
                xs[i].get_or_insert(glyph.x + glyph.w * ((i - first + 1) as f32 / parts));
            }
            if boundaries.get(end) == Some(&glyph.end) {
                xs[end] = Some(glyph.x + glyph.w);
            }
        }
    }
    let mut last = 0.0_f32;
    let mut stops: Vec<(usize, f32)> = boundaries
        .iter()
        .zip(xs)
        .map(|(&at, x)| {
            last = x.unwrap_or(last);
            (at, last)
        })
        .collect();
    if let Some(end) = stops.last_mut() {
        end.1 = width;
    }
    stops
}

/// The most entries a `Measure` keeps; when it is full, the cache is cleared (ADR 0064).
pub const MEASURE_LIMIT: usize = 4096;

/// The text measurement cache of a surface session (ADR 0064): the size of one line of text, by text, font size (its bits)
/// and weight. A layout asks for the sizes of its texts through it, so a frame that lays out the same texts again measures
/// nothing. It is owned by one shell generation: a hot reload starts an empty one.
#[derive(Debug, Default)]
pub struct Measure {
    sizes: HashMap<(String, u32, i64, Pieces), (f32, f32)>,
    hits: u64,
    misses: u64,
}

impl Measure {
    /// `text_size` of the text, from the cache when it has the same text, size and weight, else measured and kept.
    pub fn text_size(&mut self, fs: &mut FontSystem, text: &str, size: f32, weight: i64) -> (f32, f32) {
        self.text_size_in(fs, None, text, size, weight)
    }

    /// `text_size` in `face`: a text has its own size for each face, so the cache keeps one per face too.
    pub fn text_size_in(
        &mut self,
        fs: &mut FontSystem,
        face: Option<&TextFace>,
        text: &str,
        size: f32,
        weight: i64,
    ) -> (f32, f32) {
        self.text_size_pieces(fs, &single(text, face.cloned()), text, size, weight)
    }

    /// `text_size` for the pieces of a text (`text_faces`): the same text in other pieces has another size.
    pub fn text_size_pieces(
        &mut self,
        fs: &mut FontSystem,
        faces: &Pieces,
        text: &str,
        size: f32,
        weight: i64,
    ) -> (f32, f32) {
        let key = (text.to_owned(), size.to_bits(), weight, faces.clone());
        if let Some(&measured) = self.sizes.get(&key) {
            self.hits += 1;
            return measured;
        }
        self.misses += 1;
        let measured = text_size_pieces(fs, faces, text, size, weight);
        if self.sizes.len() >= MEASURE_LIMIT {
            self.sizes.clear();
        }
        self.sizes.insert(key, measured);
        measured
    }

    /// The number of measurements answered from the cache.
    pub fn hits(&self) -> u64 {
        self.hits
    }

    /// The number of measurements that ran the shaper.
    pub fn misses(&self) -> u64 {
        self.misses
    }
}

/// A list drawn into a texture of its own, of the size and scale of the surface that draws it (ADR 0078, M7-05). The
/// same `Arc` is drawn once while it is alive: the GPU keeps its texture until the last `Arc` is dropped.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub list: DrawList,
}

/// One recorded drawing command, in logical pixels.
#[derive(Debug, Clone)]
pub enum Command {
    /// A filled rectangle `[x, y, w, h]` with corners of `radius`.
    Rect { rect: [f32; 4], radius: f32, color: [u8; 4] },
    /// The border of the rectangle `[x, y, w, h]`: widths `[top, right, bottom, left]`, corners of `radius`.
    Border { rect: [f32; 4], radius: f32, widths: [f32; 4], color: [u8; 4] },
    /// One line of text with its top left corner at (`x`, `y`), in `size` and a font `weight`, in the bundled font or
    /// in `face` (M7-13). With a `width` (logical pixels, M7-15) the line is cut to it and ends in "…" (`Ellipsize`).
    Text { text: String, x: f32, y: f32, size: f32, weight: i64, color: [u8; 4], faces: Pieces, width: Option<f32> },
    /// A box shadow of the rectangle `rect` (`[x, y, w, h]`) with corners of `radius`: the shadow rectangle is moved by
    /// `x` and `y`, grown by `spread` on every side, and blurred with `blur` (ADR 0070). It is not painted under `rect`.
    Shadow { rect: [f32; 4], radius: f32, x: f32, y: f32, blur: f32, spread: f32, color: [u8; 4] },
    /// A linear gradient of the rectangle `rect` with corners of `radius`, in `direction` (0 up, clockwise, 0 to 7, see
    /// `gpu`), through the colour `stops` (position from 0 to 1, straight RGBA), mixed in OKLab (ADR 0070).
    Gradient { rect: [f32; 4], radius: f32, direction: u8, stops: Vec<(f32, [u8; 4])> },
    /// The layer `layer` drawn at `offset` (device pixels, whole pixels) with `opacity` (0 to 1), blended over what is
    /// drawn before it. Two layers are equal when they are the same `Arc`, or when their lists are equal.
    Layer { layer: Arc<Layer>, offset: [i32; 2], opacity: f32 },
    /// An `Image` paint of the rectangle `rect` (`[x, y, w, h]`, logical pixels) with corners of `radius`: the decoded
    /// `picture` is placed by `fit` (`slice` = 0) or drawn as nine slices of `slice` logical pixels (M7-10, ADR 0079),
    /// its colour multiplied by `opacity` (0 to 1). `unit` is the picture's pixels per logical pixel of the slice's
    /// source: 1 for a PNG, the device scale for an SVG rastered at the device size (M7-11). Two commands are equal
    /// when their pictures have the same hash.
    Image { rect: [f32; 4], radius: f32, picture: Arc<Picture>, fit: Fit, slice: f32, unit: f32, opacity: f32 },
    /// A `Shader` paint of the rectangle `rect` (`[x, y, w, h]`) with corners of `radius`: the compiled file `shader`
    /// is drawn with the parameter block `params` (the bytes of `shader_params`, empty without parameters), and its
    /// colour is multiplied by `opacity` (0 to 1). Two commands are equal when their files have the same hash (ADR
    /// 0079).
    /// `time` (seconds) and `pointer` (logical pixels, relative to the box) are the shader's inputs `in.time` and
    /// `in.pointer` (M7-07, ADR 0079); the UI gives them only to a shader that reads them, and 0 otherwise.
    Shader {
        rect: [f32; 4],
        radius: f32,
        shader: Arc<Compiled>,
        params: Vec<u8>,
        opacity: f32,
        time: f32,
        pointer: [f32; 2],
    },
    /// The clip of the commands after it (`Painter::begin_clip`): only what lies in `rect` (`[x, y, w, h]`, logical
    /// pixels on the surface) is drawn. `None` ends the clip (#252).
    Clip { rect: Option<[f32; 4]> },
    /// An effect of the box `rect` (`[x, y, w, h]`, logical pixels) with a `margin` (logical pixels) around it: the
    /// compiled file `shader` (kind `Effect`) is drawn over the box and its margin, with the parameter block `params`,
    /// times `opacity`. Its `content` is the picture `layer` of the box, its children and the margin (#174, ADR 0079).
    /// `time` and `pointer` are the inputs of the shader, as for `Shader`. Two effects are equal when their files have
    /// the same hash and their contents are equal.
    Effect {
        layer: Arc<Layer>,
        rect: [f32; 4],
        margin: f32,
        shader: Arc<Compiled>,
        params: Vec<u8>,
        opacity: f32,
        time: f32,
        pointer: [f32; 2],
    },
}

impl PartialEq for Command {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Command::Rect { rect: a, radius: ra, color: ca }, Command::Rect { rect: b, radius: rb, color: cb }) => {
                a == b && ra == rb && ca == cb
            }
            (Command::Clip { rect: a }, Command::Clip { rect: b }) => a == b,
            (
                Command::Border { rect: a, radius: ra, widths: wa, color: ca },
                Command::Border { rect: b, radius: rb, widths: wb, color: cb },
            ) => a == b && ra == rb && wa == wb && ca == cb,
            (
                Command::Text { text: ta, x: xa, y: ya, size: sa, weight: wa, color: ca, faces: fa, width: ka },
                Command::Text { text: tb, x: xb, y: yb, size: sb, weight: wb, color: cb, faces: fb, width: kb },
            ) => ta == tb && xa == xb && ya == yb && sa == sb && wa == wb && ca == cb && fa == fb && ka == kb,
            (
                Command::Shadow { rect: a, radius: ra, x: xa, y: ya, blur: ba, spread: pa, color: ca },
                Command::Shadow { rect: b, radius: rb, x: xb, y: yb, blur: bb, spread: pb, color: cb },
            ) => a == b && ra == rb && xa == xb && ya == yb && ba == bb && pa == pb && ca == cb,
            (
                Command::Gradient { rect: a, radius: ra, direction: da, stops: sa },
                Command::Gradient { rect: b, radius: rb, direction: db, stops: sb },
            ) => a == b && ra == rb && da == db && sa == sb,
            (
                Command::Layer { layer: a, offset: oa, opacity: pa },
                Command::Layer { layer: b, offset: ob, opacity: pb },
            ) => oa == ob && pa == pb && (Arc::ptr_eq(a, b) || **a == **b),
            (
                Command::Image { rect: a, radius: ra, picture: pa, fit: fa, slice: sa, unit: ua, opacity: oa },
                Command::Image { rect: b, radius: rb, picture: pb, fit: fb, slice: sb, unit: ub, opacity: ob },
            ) => a == b && ra == rb && pa.hash == pb.hash && fa == fb && sa == sb && ua == ub && oa == ob,
            (
                Command::Shader { rect: a, radius: ra, shader: sa, params: pa, opacity: oa, time: ta, pointer: pa2 },
                Command::Shader { rect: b, radius: rb, shader: sb, params: pb, opacity: ob, time: tb, pointer: pb2 },
            ) => a == b && ra == rb && sa.hash == sb.hash && pa == pb && oa == ob && ta == tb && pa2 == pb2,
            (
                Command::Effect {
                    layer: la,
                    rect: ra,
                    margin: ma,
                    shader: sa,
                    params: pa,
                    opacity: oa,
                    time: ta,
                    pointer: pla,
                },
                Command::Effect {
                    layer: lb,
                    rect: rb,
                    margin: mb,
                    shader: sb,
                    params: pb,
                    opacity: ob,
                    time: tb,
                    pointer: plb,
                },
            ) => {
                ra == rb
                    && ma == mb
                    && sa.hash == sb.hash
                    && pa == pb
                    && oa == ob
                    && ta == tb
                    && pla == plb
                    && (Arc::ptr_eq(la, lb) || **la == **lb)
            }
            _ => false,
        }
    }
}

/// The value of one parameter of a shader, as a `ShaderArg` gives it: a `float` or a `Length` (logical pixels) for an
/// `f32`, an `int` for an `i32`, a `bool` for a `u32` (0 or 1), a `Color` (straight RGBA) for a `vec4f`.
#[derive(Debug, Clone, PartialEq)]
pub enum ShaderValue {
    Float(f32),
    Length(f32),
    Int(i64),
    Bool(bool),
    Color([u8; 4]),
    /// A `Vec2`, `Vec3` or `Vec4` argument (ADR 0083): its components, as they are.
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
}

/// The parameter block of a shader: each argument at its offset in the compiled `Params` struct (native-endian, as the
/// GPU reads it), a colour premultiplied in sRGB. The block is padded to a multiple of 16 bytes; a shader without
/// parameters has none. An argument the file does not have is left out; a missing one is zero.
pub fn shader_params(shader: &Compiled, args: &[(String, ShaderValue)]) -> Vec<u8> {
    if shader.params.is_empty() {
        return Vec::new();
    }
    let mut bytes = vec![0u8; (shader.params_size as usize).next_multiple_of(16)];
    for param in &shader.params {
        let Some((_, value)) = args.iter().find(|(name, _)| *name == param.name) else {
            continue;
        };
        let at = param.offset as usize;
        let mut put = |offset: usize, v: &[u8]| bytes[offset..offset + v.len()].copy_from_slice(v);
        match (param.ty, value) {
            (ParamTy::F32, ShaderValue::Float(v) | ShaderValue::Length(v)) => put(at, &v.to_ne_bytes()),
            (ParamTy::I32, ShaderValue::Int(v)) => put(at, &(*v as i32).to_ne_bytes()),
            (ParamTy::U32, ShaderValue::Bool(v)) => put(at, &u32::from(*v).to_ne_bytes()),
            (ParamTy::Color, ShaderValue::Color(c)) => {
                let alpha = f32::from(c[3]) / 255.0;
                for (k, channel) in c.iter().enumerate() {
                    let v = if k == 3 { alpha } else { f32::from(*channel) / 255.0 * alpha };
                    put(at + 4 * k, &v.to_ne_bytes());
                }
            }
            // A vector is its components as they are; a `Color` passed to a `vec4f` is premultiplied, as above.
            (ParamTy::Vec2, ShaderValue::Vec2(v)) => {
                for (k, x) in v.iter().enumerate() {
                    put(at + 4 * k, &x.to_ne_bytes());
                }
            }
            (ParamTy::Vec3, ShaderValue::Vec3(v)) => {
                for (k, x) in v.iter().enumerate() {
                    put(at + 4 * k, &x.to_ne_bytes());
                }
            }
            (ParamTy::Color, ShaderValue::Vec4(v)) => {
                for (k, x) in v.iter().enumerate() {
                    put(at + 4 * k, &x.to_ne_bytes());
                }
            }
            // The compiled file and the value are checked together: another pair is not a parameter of the file.
            _ => {}
        }
    }
    bytes
}

/// What a surface paints: its size in device pixels, its scale, its background (straight RGBA) and the commands in paint
/// order. The GPU (`gpu::Gpu::render`) draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawList {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub background: [u8; 4],
    /// The device pixel of the list's top left corner on the surface (0 for a surface). The commands hold positions on
    /// the surface; the drawing subtracts `origin`, so a layer's texture covers only its own part (#174).
    pub origin: [i32; 2],
    pub commands: Vec<Command>,
}

impl DrawList {
    /// Whether the list draws a shader that reads the time (M7-07, ADR 0079), in a layer too.
    pub fn draws_time(&self) -> bool {
        self.draws_shader(|shader| shader.reads_time)
    }

    /// Whether the list draws a shader that reads the pointer (M7-07, ADR 0079), in a layer too.
    pub fn draws_pointer(&self) -> bool {
        self.draws_shader(|shader| shader.reads_pointer)
    }

    /// The layers of the effects of the list, in the order the effects end (inner before outer), layers of layers
    /// included. A painter given these (`Painter::keep_effects`) reuses their `Arc` where the content is equal (#174).
    pub fn effect_layers(&self) -> Vec<Arc<Layer>> {
        fn collect(list: &DrawList, out: &mut Vec<Arc<Layer>>) {
            for command in &list.commands {
                match command {
                    Command::Layer { layer, .. } => collect(&layer.list, out),
                    Command::Effect { layer, .. } => {
                        collect(&layer.list, out);
                        out.push(layer.clone());
                    }
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        collect(self, &mut out);
        out
    }

    /// Whether a shader that `reads` holds is drawn: a shader in an empty box or at an opacity of 0 draws nothing.
    fn draws_shader(&self, reads: fn(&Compiled) -> bool) -> bool {
        self.commands.iter().any(|command| match command {
            Command::Shader { rect, shader, opacity, .. } => {
                reads(shader) && rect[2] > 0.0 && rect[3] > 0.0 && *opacity > 0.0
            }
            Command::Layer { layer, opacity, .. } => *opacity > 0.0 && layer.list.draws_shader(reads),
            Command::Effect { layer, rect, shader, opacity, .. } => {
                *opacity > 0.0 && ((reads(shader) && rect[2] > 0.0 && rect[3] > 0.0) || layer.list.draws_shader(reads))
            }
            _ => false,
        })
    }
}

/// Records the commands of one surface: `width` x `height` logical pixels at `scale`, on the `background`.
pub struct Painter<'a> {
    fs: &'a mut FontSystem,
    list: DrawList,
    /// The time and the pointer of the frame, as the shaders of the list get them (`set_clock`).
    time: f32,
    pointer: Option<(f32, f32)>,
    /// The effects begun and not ended, the outermost first: each holds the list it was recorded into (`begin_effect`).
    effects: Vec<PendingEffect>,
    /// The layers of the effects of the last frame, in the order they end (`keep_effects`).
    kept: Vec<Arc<Layer>>,
    /// The number of effects this painter has recorded: the position of the next one in `kept`.
    recorded: usize,
    /// The logical offset of everything recorded from now on (`shift`): a popup's content is painted inside its margin.
    shift: [f32; 2],
    /// The clips begun and not ended, the outermost first, each cut to the one around it (`begin_clip`).
    clips: Vec<[f32; 4]>,
}

/// An effect begun by `Painter::begin_effect` and not ended yet: the list the effect's commands are recorded over, the
/// box and its margin, and the device pixels of the texture its content has (`None` for an empty box).
struct PendingEffect {
    outer: DrawList,
    /// The clips of the list around the effect, put back when the effect ends (`begin_effect`).
    clips: Vec<[f32; 4]>,
    rect: [f32; 4],
    margin: f32,
    region: Option<[i32; 4]>,
}

/// The rectangle `a` cut to `b`: its width and height are never below 0, so disjoint rectangles give an empty one.
fn intersect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x = a[0].max(b[0]);
    let y = a[1].max(b[1]);
    let right = (a[0] + a[2]).min(b[0] + b[2]);
    let bottom = (a[1] + a[3]).min(b[1] + b[3]);
    [x, y, (right - x).max(0.0), (bottom - y).max(0.0)]
}

impl<'a> Painter<'a> {
    /// A list of `width * scale` by `height * scale` pixels, with `background` (straight RGBA).
    /// Returns `None` if the size is empty or too large for a pixmap.
    pub fn new(fs: &'a mut FontSystem, width: u32, height: u32, scale: f32, background: [u8; 4]) -> Option<Self> {
        let w = (width as f32 * scale).round() as u32;
        let h = (height as f32 * scale).round() as u32;
        if w == 0 || h == 0 || w > i32::MAX as u32 || h > i32::MAX as u32 {
            return None;
        }
        let len = (w as usize).checked_mul(4)?.checked_mul(h as usize)?;
        if len > isize::MAX as usize {
            return None;
        }
        let list = DrawList { width: w, height: h, scale, background, origin: [0, 0], commands: Vec::new() };
        Some(Painter {
            fs,
            list,
            time: 0.0,
            pointer: None,
            effects: Vec::new(),
            kept: Vec::new(),
            recorded: 0,
            shift: [0.0, 0.0],
            clips: Vec::new(),
        })
    }

    /// Moves what is recorded from now on by (`x`, `y`) logical pixels (ADR 0083, point 3): a popup with an effect
    /// paints its content at its margin, on a surface that is larger by the margin on each side. The positions the
    /// methods take are those of the content; the list holds them on the surface. The pointer of `set_clock` stays in
    /// the content's frame.
    pub fn shift(&mut self, x: f32, y: f32) {
        self.shift = [x, y];
    }

    /// The rectangle `rect` moved by `shift`.
    fn moved(&self, rect: [f32; 4]) -> [f32; 4] {
        [rect[0] + self.shift[0], rect[1] + self.shift[1], rect[2], rect[3]]
    }

    /// Whether a command whose drawn area is `area` (`[x, y, w, h]`, logical pixels on the surface) can show under the
    /// clip that holds: always without a clip, and never under an empty one. An area that touches the clip from outside
    /// does not show (#252).
    fn shows(&self, area: [f32; 4]) -> bool {
        let Some(&[cx, cy, cw, ch]) = self.clips.last() else {
            return true;
        };
        if cw <= 0.0 || ch <= 0.0 {
            return false;
        }
        let [x, y, w, h] = area;
        x < cx + cw && x + w > cx && y < cy + ch && y + h > cy
    }

    /// Records a clip command: one that is the last command is replaced, as no command lies between the two (#252).
    fn record_clip(&mut self, rect: Option<[f32; 4]>) {
        match self.list.commands.last_mut() {
            Some(Command::Clip { rect: last }) => *last = rect,
            _ => self.list.commands.push(Command::Clip { rect }),
        }
    }

    /// Starts a clip to the rectangle `rect` (`[x, y, w, h]`, logical pixels, moved by `shift`): what is recorded until
    /// `end_clip` is drawn only inside it, cut to the clip that holds around it. What lies outside it is not recorded.
    pub fn begin_clip(&mut self, rect: [f32; 4]) {
        let [x, y, w, h] = self.moved(rect);
        let rect = [x, y, w.max(0.0), h.max(0.0)];
        let rect = match self.clips.last() {
            Some(&outer) => intersect(rect, outer),
            None => rect,
        };
        self.clips.push(rect);
        self.record_clip(Some(rect));
    }

    /// Ends the clip begun last (`begin_clip`): what is recorded after it is cut to the clip that holds then.
    ///
    /// # Panics
    /// When no clip is begun.
    pub fn end_clip(&mut self) {
        self.clips.pop().expect("end_clip without begin_clip");
        self.record_clip(self.clips.last().copied());
    }

    /// Records one line of `text` with its top left corner at (`x`, `y`), in logical pixels, at `size` and a font `weight`,
    /// in `color` (straight RGBA).
    pub fn text(&mut self, text: &str, x: f32, y: f32, size: f32, weight: i64, color: [u8; 4]) {
        self.text_in(None, &kachel_font::System::none(), text, x, y, size, weight, color, None);
    }

    /// `text` in the face of the project's fonts that `face` is, loaded into the font system on first use (`typeface`);
    /// the bundled font when there is none, or its file cannot be read. A `width` (logical pixels) cuts the line to it,
    /// with "…" at its end (M7-15).
    #[allow(clippy::too_many_arguments)]
    pub fn text_in(
        &mut self,
        face: Option<&kachel_font::Face>,
        system: &kachel_font::System,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        weight: i64,
        color: [u8; 4],
        width: Option<f32>,
    ) {
        let size = size.max(MIN_TEXT_SIZE);
        let (x, y) = (x + self.shift[0], y + self.shift[1]);
        // A line that cannot show is dropped before it is shaped: its box is the line height with a font size of slack
        // above and below, and it reaches right of its start (#252).
        if !self.shows([x, y - size, f32::INFINITY, line_height(size) + 2.0 * size]) {
            return;
        }
        let faces = text_faces(self.fs, text, face, weight, system);
        self.list.commands.push(Command::Text { text: text.to_string(), x, y, size, weight, color, faces, width });
    }

    /// The caret stops of `text` in the face and system given, as `caret_stops_in` gives them (ADR 0101, #254).
    pub fn caret_stops(
        &mut self,
        face: Option<&kachel_font::Face>,
        system: &kachel_font::System,
        text: &str,
        size: f32,
        weight: i64,
    ) -> Vec<(usize, f32)> {
        caret_stops_in(self.fs, face, system, text, size, weight)
    }

    /// The width and height of one line of `text` at `size` and a font weight, in logical pixels (as `text_size`).
    pub fn measure(&mut self, text: &str, size: f32, weight: i64) -> (f32, f32) {
        text_size(self.fs, text, size, weight)
    }

    /// Records a rectangle at (`x`, `y`) of `w` by `h` logical pixels, filled with `color` (straight RGBA). Its corners are
    /// rounded with `radius`, at most half the smaller side.
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: [u8; 4]) {
        let rect = self.moved([x, y, w, h]);
        if self.shows(rect) {
            self.list.commands.push(Command::Rect { rect, radius, color });
        }
    }

    /// Records the border of the rectangle `[x, y, w, h]` in logical pixels, with the widths `[top, right, bottom, left]`
    /// and corners of `radius`, in `color` (straight RGBA). The border is the outer rounded rectangle without the inner
    /// one: the inner corners have the radius less the widest side, at least 0 (ADR 0033).
    pub fn border(&mut self, rect: [f32; 4], radius: f32, widths: [f32; 4], color: [u8; 4]) {
        let rect = self.moved(rect);
        if self.shows(rect) {
            self.list.commands.push(Command::Border { rect, radius, widths, color });
        }
    }

    /// Records a box shadow of the rectangle `rect` (`[x, y, w, h]`, logical pixels) with corners of `radius`, moved by
    /// `offset` (`[x, y]`), grown by `spread` on every side, blurred with `blur` (CSS blur radius), in `color` (straight
    /// RGBA). It is not painted under `rect` (ADR 0070).
    pub fn shadow(&mut self, rect: [f32; 4], radius: f32, offset: [f32; 2], blur: f32, spread: f32, color: [u8; 4]) {
        let [x, y] = offset;
        let rect = self.moved(rect);
        // The shadow is drawn over its box grown by the spread and by 1.5 times the blur (3 sigma) on each side (ADR 0070).
        let reach = 1.5 * blur.max(0.0);
        let area = [
            rect[0] + x - spread - reach,
            rect[1] + y - spread - reach,
            rect[2] + 2.0 * spread + 2.0 * reach,
            rect[3] + 2.0 * spread + 2.0 * reach,
        ];
        if self.shows(area) {
            self.list.commands.push(Command::Shadow { rect, radius, x, y, blur, spread, color });
        }
    }

    /// Records a linear gradient of the rectangle `rect` with corners of `radius`, in `direction` (0 to 7), through the
    /// colour `stops` (position from 0 to 1, straight RGBA) (ADR 0070).
    pub fn gradient(&mut self, rect: [f32; 4], radius: f32, direction: u8, stops: &[(f32, [u8; 4])]) {
        let rect = self.moved(rect);
        if self.shows(rect) {
            self.list.commands.push(Command::Gradient { rect, radius, direction, stops: stops.to_vec() });
        }
    }

    /// Records `layer` drawn at `offset` (device pixels) with `opacity` (0 to 1) (ADR 0078, M7-05). The layer's list
    /// has the size and scale of this surface.
    pub fn layer(&mut self, layer: Arc<Layer>, offset: [i32; 2], opacity: f32) {
        let scale = self.list.scale;
        let offset =
            [offset[0] + (self.shift[0] * scale).round() as i32, offset[1] + (self.shift[1] * scale).round() as i32];
        let area = [
            offset[0] as f32 / scale,
            offset[1] as f32 / scale,
            layer.list.width as f32 / scale,
            layer.list.height as f32 / scale,
        ];
        if self.shows(area) {
            self.list.commands.push(Command::Layer { layer, offset, opacity });
        }
    }

    /// Records a `Shader` paint of the rectangle `rect` (`[x, y, w, h]`, logical pixels) with corners of `radius`,
    /// drawn with the compiled file `shader` and the arguments `args` (by name, as the file's `Params` has them) (ADR
    /// 0079). The colour is multiplied by `opacity` (0 to 1).
    pub fn shader(
        &mut self,
        rect: [f32; 4],
        radius: f32,
        shader: Arc<Compiled>,
        args: &[(String, ShaderValue)],
        opacity: f32,
        time: f32,
        pointer: [f32; 2],
    ) {
        let params = shader_params(&shader, args);
        let rect = self.moved(rect);
        if self.shows(rect) {
            self.list.commands.push(Command::Shader { rect, radius, shader, params, opacity, time, pointer });
        }
    }

    /// Records an `Image` paint of the rectangle `rect` (`[x, y, w, h]`, logical pixels) with corners of `radius`: the
    /// `picture` placed by `fit`, or as nine slices of `slice` logical pixels when `slice` is over 0 (M7-10, ADR 0079).
    /// The colour is multiplied by `opacity` (0 to 1).
    pub fn image(
        &mut self,
        rect: [f32; 4],
        radius: f32,
        picture: Arc<Picture>,
        fit: Fit,
        slice: f32,
        unit: f32,
        opacity: f32,
    ) {
        let rect = self.moved(rect);
        if self.shows(rect) {
            self.list.commands.push(Command::Image { rect, radius, picture, fit, slice, unit, opacity });
        }
    }

    /// The scale of the surface: device pixels per logical pixel.
    pub fn scale(&self) -> f32 {
        self.list.scale
    }

    /// The time (seconds) and the pointer (logical pixels, None off the surface) that the shader paints of the list
    /// get; the shaders that read them take them (M7-07, ADR 0079).
    pub fn set_clock(&mut self, time: f32, pointer: Option<(f32, f32)>) {
        self.time = time;
        self.pointer = pointer;
    }

    /// The time the frame is drawn at (`set_clock`).
    pub fn time(&self) -> f32 {
        self.time
    }

    /// The pointer the frame is drawn with (`set_clock`).
    pub fn pointer(&self) -> Option<(f32, f32)> {
        self.pointer
    }

    /// Starts an effect of the box `rect` (`[x, y, w, h]`, logical pixels) with a `margin` (logical pixels). What is
    /// recorded until `end_effect` is the effect's content: a list of its own, with a transparent background, whose
    /// texture covers the box and its margin, cut to the part of the enclosing list that can be seen there plus the
    /// margin (#174). Effects nest.
    pub fn begin_effect(&mut self, rect: [f32; 4], margin: f32) {
        let s = self.list.scale;
        let margin = margin.max(0.0);
        let rect = self.moved(rect);
        let [x, y, w, h] = rect;
        // The box and its margin in device pixels, rounded outwards.
        let (left, top) = (((x - margin) * s).floor() as i32, ((y - margin) * s).floor() as i32);
        let (right, bottom) = (((x + w + margin) * s).ceil() as i32, ((y + h + margin) * s).ceil() as i32);
        // The enclosing list, grown by the margin: what the content can reach from the visible part of the list.
        // The margin is capped at the size of the list: a larger one cannot reach more of the surface, and the sums stay
        // in 32 bits (a huge margin overflowed here).
        let (width, height) = (self.list.width as i32, self.list.height as i32);
        let grow = ((margin * s).ceil().min(width.max(height) as f32)) as i32;
        let [ox, oy] = self.list.origin;
        let reach = [
            ox.saturating_sub(grow),
            oy.saturating_sub(grow),
            ox.saturating_add(width).saturating_add(grow),
            oy.saturating_add(height).saturating_add(grow),
        ];
        let region = [left.max(reach[0]), top.max(reach[1]), right.min(reach[2]), bottom.min(reach[3])];
        let region = (region[2] > region[0] && region[3] > region[1]).then_some(region);
        let (size, origin) = match region {
            Some([x0, y0, x1, y1]) => ([(x1 - x0) as u32, (y1 - y0) as u32], [x0, y0]),
            None => ([0, 0], [0, 0]),
        };
        let content = DrawList {
            width: size[0],
            height: size[1],
            scale: self.list.scale,
            background: [0; 4],
            origin,
            commands: Vec::new(),
        };
        let outer = std::mem::replace(&mut self.list, content);
        // The content starts without clips: the region above is what it can reach, and the clips of the list around it
        // hold for the effect itself, when it ends.
        let clips = std::mem::take(&mut self.clips);
        self.effects.push(PendingEffect { outer, clips, rect, margin, region });
    }

    /// Ends the effect begun last (`begin_effect`): its content is recorded as a layer, and the effect is drawn with
    /// the compiled file `shader` (kind `Effect`), its arguments `args` (by name, as `shader` takes them), `opacity`
    /// (0 to 1), `time` and `pointer` (as for `shader`). An effect of an empty box records nothing (#174).
    ///
    /// # Panics
    /// When no effect is begun.
    pub fn end_effect(
        &mut self,
        shader: Arc<Compiled>,
        args: &[(String, ShaderValue)],
        opacity: f32,
        time: f32,
        pointer: [f32; 2],
    ) {
        let pending = self.effects.pop().expect("end_effect without begin_effect");
        debug_assert!(self.clips.is_empty(), "end_effect with a clip that is not ended");
        let content = std::mem::replace(&mut self.list, pending.outer);
        self.clips = pending.clips;
        if pending.region.is_none() {
            return;
        }
        let params = shader_params(&shader, args);
        // The layer of the effect at this position of the last frame is kept when its content is the same (#174): the GPU
        // draws a layer once while its `Arc` lives.
        let kept = self.kept.get(self.recorded).filter(|kept| kept.list == content).cloned();
        self.recorded += 1;
        let layer = kept.unwrap_or_else(|| Arc::new(Layer { list: content }));
        let (rect, margin) = (pending.rect, pending.margin);
        let [x, y, w, h] = rect;
        if self.shows([x - margin, y - margin, w + 2.0 * margin, h + 2.0 * margin]) {
            self.list.commands.push(Command::Effect { layer, rect, margin, shader, params, opacity, time, pointer });
        }
    }

    /// The layers of the effects of the last frame (`DrawList::effect_layers`): an effect whose content is equal to the
    /// one at its position reuses its layer, so a parameter that changes draws the content once (#174).
    pub fn keep_effects(&mut self, kept: Vec<Arc<Layer>>) {
        self.kept = kept;
    }

    /// The recorded list of commands.
    ///
    /// # Panics
    /// In a debug build, when an effect is begun and not ended: that is a bug of the caller.
    pub fn finish(self) -> DrawList {
        debug_assert!(self.effects.is_empty(), "finish with an effect that is not ended");
        debug_assert!(self.clips.is_empty(), "finish with a clip that is not ended");
        self.list
    }
}

#[cfg(test)]
mod measure_tests {
    use super::*;
    use crate::font_system;

    #[test]
    fn a_second_measurement_of_the_same_text_size_and_weight_is_a_hit() {
        let mut fs = font_system();
        let mut measure = Measure::default();
        let first = measure.text_size(&mut fs, "presses 0", 14.0, 400);
        assert_eq!((measure.hits(), measure.misses()), (0, 1));
        let second = measure.text_size(&mut fs, "presses 0", 14.0, 400);
        assert_eq!((measure.hits(), measure.misses()), (1, 1));
        assert_eq!(first, second);
        assert_eq!(first, text_size(&mut fs, "presses 0", 14.0, 400), "the cache answers what the shaper measures");
    }

    #[test]
    fn a_different_weight_or_size_or_text_is_a_miss() {
        let mut fs = font_system();
        let mut measure = Measure::default();
        measure.text_size(&mut fs, "bar", 14.0, 400);
        measure.text_size(&mut fs, "bar", 14.0, 700);
        measure.text_size(&mut fs, "bar", 15.0, 400);
        measure.text_size(&mut fs, "baz", 14.0, 400);
        assert_eq!((measure.hits(), measure.misses()), (0, 4));
    }

    #[test]
    fn a_full_cache_is_cleared_and_stays_bounded() {
        let mut fs = font_system();
        let mut measure = Measure::default();
        for i in 0..=MEASURE_LIMIT {
            measure.text_size(&mut fs, "x", 1.0 + i as f32, 400);
        }
        assert!(measure.sizes.len() < MEASURE_LIMIT, "the cache holds at most the limit: {}", measure.sizes.len());
        assert_eq!(measure.misses(), MEASURE_LIMIT as u64 + 1);
    }
}

#[cfg(test)]
mod shader_tests {
    use super::*;
    use kachel_shader::{compile, Use};

    const PARAMS: &str = "struct Params {\n    strength: f32,\n    tint: vec4f,\n}\n\n\
                          fn paint(in: Input, p: Params) -> vec4f {\n    return p.tint * p.strength;\n}\n";

    fn shader(text: &str) -> Arc<kachel_shader::Compiled> {
        Arc::new(compile(text, Use::Paint).expect("a valid shader"))
    }

    fn f32_at(bytes: &[u8], at: usize) -> f32 {
        f32::from_ne_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
    }

    /// The parameter block holds each value at its offset in the compiled struct; a colour is premultiplied in sRGB.
    #[test]
    fn parameters_are_written_at_the_offsets_of_the_compiled_struct() {
        let bytes = shader_params(
            &shader(PARAMS),
            &[("strength".into(), ShaderValue::Float(0.5)), ("tint".into(), ShaderValue::Color([255, 0, 0, 128]))],
        );
        assert_eq!(bytes.len(), 32);
        assert_eq!(f32_at(&bytes, 0), 0.5);
        let alpha = 128.0 / 255.0;
        let tint: Vec<f32> = (16..32).step_by(4).map(|at| f32_at(&bytes, at)).collect();
        assert_eq!(tint, [alpha, 0.0, 0.0, alpha]);
    }

    /// An `i32` takes an int, a `u32` a bool (0 or 1), an `f32` a length in logical pixels.
    #[test]
    fn an_int_a_bool_and_a_length_are_written_as_their_types() {
        let text = "struct Params {\n    n: i32,\n    flag: u32,\n    width: f32,\n}\n\
                    fn paint(in: Input, p: Params) -> vec4f { return vec4f(p.width); }\n";
        let bytes = shader_params(
            &shader(text),
            &[
                ("n".into(), ShaderValue::Int(-3)),
                ("flag".into(), ShaderValue::Bool(true)),
                ("width".into(), ShaderValue::Length(12.5)),
            ],
        );
        assert_eq!(bytes.len(), 16, "the block is padded to a multiple of 16 bytes");
        assert_eq!(i32::from_ne_bytes(bytes[0..4].try_into().expect("four bytes")), -3);
        assert_eq!(u32::from_ne_bytes(bytes[4..8].try_into().expect("four bytes")), 1);
        assert_eq!(f32_at(&bytes, 8), 12.5);
    }

    /// A shader without parameters has no parameter block.
    #[test]
    fn a_shader_without_parameters_has_no_block() {
        assert!(shader_params(&shader("fn paint(in: Input) -> vec4f { return vec4f(1.0); }\n"), &[]).is_empty());
    }
}

#[cfg(test)]
mod effect_tests {
    use super::*;
    use crate::font_system;
    use kachel_shader::{compile, Use};

    fn effect_file(text: &str) -> Arc<kachel_shader::Compiled> {
        Arc::new(compile(text, Use::Effect).expect("a valid effect"))
    }

    fn paint_file(text: &str) -> Arc<kachel_shader::Compiled> {
        Arc::new(compile(text, Use::Paint).expect("a valid paint"))
    }

    const IDENTITY: &str = "fn effect(in: Input) -> vec4f {\n    return content(in.pos);\n}\n";

    /// A 20 x 20 surface with one effect of the box [5, 5, 4, 4] and margin 2; its content is a red rectangle.
    fn one_effect(fs: &mut FontSystem, opacity: f32) -> DrawList {
        let mut painter = Painter::new(fs, 20, 20, 1.0, [0; 4]).expect("a painter");
        painter.begin_effect([5.0, 5.0, 4.0, 4.0], 2.0);
        painter.rect(5.0, 5.0, 4.0, 4.0, 0.0, [255, 0, 0, 255]);
        painter.end_effect(effect_file(IDENTITY), &[], opacity, 0.0, [0.0, 0.0]);
        painter.finish()
    }

    fn layer_of(list: &DrawList) -> &Arc<Layer> {
        match &list.commands[0] {
            Command::Effect { layer, .. } => layer,
            other => panic!("an effect is recorded: {other:?}"),
        }
    }

    #[test]
    fn an_effect_records_its_content_as_a_layer_over_the_box_and_its_margin() {
        let mut fs = font_system();
        let list = one_effect(&mut fs, 0.5);
        assert_eq!(list.commands.len(), 1);
        let Command::Effect { rect, margin, opacity, .. } = &list.commands[0] else { panic!("an effect") };
        assert_eq!((*rect, *margin, *opacity), ([5.0, 5.0, 4.0, 4.0], 2.0, 0.5));
        let content = &layer_of(&list).list;
        assert_eq!((content.origin, content.width, content.height), ([3, 3], 8, 8), "the box and its margin");
        assert_eq!(content.background, [0; 4]);
        assert_eq!(
            content.commands[0],
            Command::Rect { rect: [5.0, 5.0, 4.0, 4.0], radius: 0.0, color: [255, 0, 0, 255] }
        );
    }

    #[test]
    fn the_content_of_an_effect_is_cut_to_the_surface_plus_the_margin() {
        let mut fs = font_system();
        let mut painter = Painter::new(&mut fs, 20, 20, 1.0, [0; 4]).expect("a painter");
        painter.begin_effect([-10.0, -10.0, 40.0, 40.0], 2.0);
        painter.end_effect(effect_file(IDENTITY), &[], 1.0, 0.0, [0.0, 0.0]);
        let list = painter.finish();
        let content = &layer_of(&list).list;
        assert_eq!((content.origin, content.width, content.height), ([-2, -2], 24, 24));
    }

    /// A margin of 3e9 px would overflow the grown list in 32 bits (a debug panic). The grown box is clipped to the
    /// surface and its margin, which is at most the size of the list, so the layer is 60 x 60 from [-20, -20].
    #[test]
    fn a_huge_margin_does_not_overflow_and_the_layer_is_clipped_to_the_surface_and_its_margin() {
        let mut fs = font_system();
        let mut painter = Painter::new(&mut fs, 20, 20, 1.0, [0; 4]).expect("a painter");
        painter.begin_effect([5.0, 5.0, 4.0, 4.0], 3.0e9);
        painter.rect(5.0, 5.0, 4.0, 4.0, 0.0, [255, 0, 0, 255]);
        painter.end_effect(effect_file(IDENTITY), &[], 1.0, 0.0, [0.0, 0.0]);
        let list = painter.finish();
        let content = &layer_of(&list).list;
        assert_eq!((content.origin, content.width, content.height), ([-20, -20], 60, 60));
    }

    #[test]
    fn an_effect_of_an_empty_box_records_nothing() {
        let mut fs = font_system();
        let mut painter = Painter::new(&mut fs, 20, 20, 1.0, [0; 4]).expect("a painter");
        painter.begin_effect([5.0, 5.0, 0.0, 4.0], 0.0);
        painter.rect(5.0, 5.0, 1.0, 1.0, 0.0, [255, 0, 0, 255]);
        painter.end_effect(effect_file(IDENTITY), &[], 1.0, 0.0, [0.0, 0.0]);
        assert!(painter.finish().commands.is_empty());
    }

    #[test]
    fn effects_nest_and_the_inner_content_is_recorded_in_the_outer_content() {
        let mut fs = font_system();
        let mut painter = Painter::new(&mut fs, 20, 20, 1.0, [0; 4]).expect("a painter");
        painter.begin_effect([3.0, 3.0, 8.0, 8.0], 0.0);
        painter.begin_effect([5.0, 5.0, 4.0, 4.0], 0.0);
        painter.rect(5.0, 5.0, 4.0, 4.0, 0.0, [255, 0, 0, 255]);
        painter.end_effect(effect_file(IDENTITY), &[], 1.0, 0.0, [0.0, 0.0]);
        painter.end_effect(effect_file(IDENTITY), &[], 1.0, 0.0, [0.0, 0.0]);
        let list = painter.finish();
        let outer = &layer_of(&list).list;
        assert_eq!((outer.origin, outer.width), ([3, 3], 8));
        let Command::Effect { layer: inner, .. } = &outer.commands[0] else { panic!("the inner effect") };
        assert_eq!((inner.list.origin, inner.list.width), ([5, 5], 4));
    }

    #[test]
    fn effects_are_equal_by_their_file_their_parameters_and_their_content() {
        let mut fs = font_system();
        let a = one_effect(&mut fs, 0.5);
        let b = one_effect(&mut fs, 0.5);
        assert!(!Arc::ptr_eq(layer_of(&a), layer_of(&b)));
        assert_eq!(a.commands, b.commands, "equal content, other Arc");
        assert_ne!(a.commands, one_effect(&mut fs, 0.25).commands, "another opacity");
    }

    /// The effect of a frame: a red box in the effect, at `opacity`, and `colour` in the content.
    fn frame(fs: &mut FontSystem, colour: [u8; 4], opacity: f32, kept: Vec<Arc<Layer>>) -> DrawList {
        let mut painter = Painter::new(fs, 20, 20, 1.0, [0; 4]).expect("a painter");
        painter.keep_effects(kept);
        painter.begin_effect([5.0, 5.0, 4.0, 4.0], 2.0);
        painter.rect(5.0, 5.0, 4.0, 4.0, 0.0, colour);
        painter.end_effect(effect_file(IDENTITY), &[], opacity, 0.0, [0.0, 0.0]);
        painter.finish()
    }

    /// An effect whose content is the same as at its position in the last frame keeps that frame's layer; another
    /// content makes a new one, and so does a frame without kept layers (#174).
    #[test]
    fn a_layer_is_kept_where_the_content_of_the_effect_is_equal() {
        let mut fs = font_system();
        let first = frame(&mut fs, [255, 0, 0, 255], 1.0, Vec::new());
        let kept = first.effect_layers();
        assert_eq!(kept.len(), 1);
        let glide = frame(&mut fs, [255, 0, 0, 255], 0.5, kept.clone());
        assert!(Arc::ptr_eq(layer_of(&glide), &kept[0]), "the same content keeps the layer");
        let other = frame(&mut fs, [0, 0, 255, 255], 1.0, kept.clone());
        assert!(!Arc::ptr_eq(layer_of(&other), &kept[0]), "other content makes a layer");
        let unkept = frame(&mut fs, [255, 0, 0, 255], 1.0, Vec::new());
        assert!(!Arc::ptr_eq(layer_of(&unkept), &kept[0]), "without kept layers a layer is made");
    }

    #[test]
    fn draws_time_and_draws_pointer_look_into_effects_and_their_content() {
        let mut fs = font_system();
        let time_file = effect_file("fn effect(in: Input) -> vec4f {\n    return content(in.pos) * in.time;\n}\n");
        let pointer_paint = paint_file("fn paint(in: Input) -> vec4f {\n    return vec4f(in.pointer.x);\n}\n");
        let mut painter = Painter::new(&mut fs, 20, 20, 1.0, [0; 4]).expect("a painter");
        painter.begin_effect([5.0, 5.0, 4.0, 4.0], 2.0);
        painter.shader([5.0, 5.0, 4.0, 4.0], 0.0, pointer_paint, &[], 1.0, 0.0, [0.0, 0.0]);
        painter.end_effect(time_file, &[], 1.0, 0.0, [0.0, 0.0]);
        let list = painter.finish();
        assert!(list.draws_time(), "the effect reads the time");
        assert!(list.draws_pointer(), "its content reads the pointer");
        let mut painter = Painter::new(&mut fs, 20, 20, 1.0, [0; 4]).expect("a painter");
        painter.begin_effect([5.0, 5.0, 4.0, 4.0], 2.0);
        painter.end_effect(effect_file(IDENTITY), &[], 1.0, 0.0, [0.0, 0.0]);
        let plain = painter.finish();
        assert!(!plain.draws_time() && !plain.draws_pointer(), "an identity effect reads neither");
        let mut painter = Painter::new(&mut fs, 20, 20, 1.0, [0; 4]).expect("a painter");
        painter.begin_effect([5.0, 5.0, 4.0, 4.0], 2.0);
        painter.end_effect(
            effect_file("fn effect(in: Input) -> vec4f {\n    return vec4f(in.time);\n}\n"),
            &[],
            0.0,
            0.0,
            [0.0, 0.0],
        );
        assert!(!painter.finish().draws_time(), "an effect at opacity 0 draws nothing");
    }
}

#[cfg(test)]
mod face_tests {
    use super::*;
    use crate::{font_system, forget_typefaces, typeface};
    use kachel_font::Face;
    use std::path::PathBuf;

    /// The test font "Kachel Mono" (`scripts/make-test-font.sh`): a monospaced face, so its letters differ in width
    /// from the bundled DejaVu Sans.
    fn mono(weight: u16) -> Face {
        let file = if weight >= 600 { "KachelMono-Bold.ttf" } else { "KachelMono-Regular.ttf" };
        let path =
            PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/render/fonts/fonts")).join(file);
        Face {
            family: "Kachel Mono".into(),
            weight,
            weights: (weight, weight),
            italic: false,
            path,
            index: 0,
            mapped: false,
            color: false,
        }
    }

    /// The same text is two widths in two faces, and the measure keeps one entry for each: a text measured in the
    /// bundled font is not answered from the cache of the project's face (M7-13, ADR 0079).
    #[test]
    fn the_same_text_has_one_width_per_face() {
        let mut fs = font_system();
        let mut measure = Measure::default();
        let face = typeface(&mut fs, Some(&mono(400)), 400);
        let text = "iiiiWWWW";
        let bundled = measure.text_size(&mut fs, text, 14.0, 400);
        let in_mono = measure.text_size_in(&mut fs, face.as_ref(), text, 14.0, 400);
        assert_ne!(bundled.0, in_mono.0, "the mono face and the bundled face set the text at different widths");
        assert_eq!(measure.text_size_in(&mut fs, face.as_ref(), text, 14.0, 400), in_mono);
        assert_eq!(measure.text_size(&mut fs, text, 14.0, 400), bundled);
        assert_eq!(
            (measure.hits(), measure.misses()),
            (2, 2),
            "each face is measured once and then answered from the cache"
        );
    }

    /// A face's file is read once, when a text first uses it: the database gains the file's face, and a second use adds
    /// none. The bundled font adds nothing (M7-13, "only the used face's file is loaded").
    #[test]
    fn a_face_file_is_loaded_once_when_a_text_uses_it() {
        let mut fs = font_system();
        let bundled_faces = fs.db().faces().count();
        assert!(typeface(&mut fs, None, 400).is_none());
        assert_eq!(fs.db().faces().count(), bundled_faces, "no face means no file");
        assert!(typeface(&mut fs, Some(&mono(400)), 400).is_some());
        assert_eq!(fs.db().faces().count(), bundled_faces + 1, "the regular face is loaded");
        assert!(typeface(&mut fs, Some(&mono(400)), 400).is_some());
        assert_eq!(fs.db().faces().count(), bundled_faces + 1, "a second use reads nothing");
        for _ in 0..2 {
            width(&mut fs, &mono(400));
        }
        assert_eq!(fs.db().faces().count(), bundled_faces + 1, "nor does a use after a text was shaped in it");
        assert!(typeface(&mut fs, Some(&mono(700)), 700).is_some());
        assert_eq!(fs.db().faces().count(), bundled_faces + 2, "only the face that was chosen (the bold one) is read");
    }

    /// A new generation reads a project's face again when its file changed: the face has a new id, so the texts shaped in
    /// the old one are not used again, and the bundled faces stay (M7-13).
    #[test]
    fn a_new_generation_reads_a_changed_project_face_again() {
        let mut fs = font_system();
        let bundled_faces = fs.db().faces().count();
        let face = copy("changed", |_| {});
        let first = typeface(&mut fs, Some(&face), 400).expect("the face is read");
        copy("changed", |bytes| bytes.push(0));
        forget_typefaces(&mut fs);
        assert_eq!(fs.db().faces().count(), bundled_faces, "the changed face is gone, the bundled ones stay");
        let second = typeface(&mut fs, Some(&face), 400).expect("the face is read again");
        assert_ne!(first.id, second.id, "a face read again has a new id");
        assert_eq!(first.family, second.family);
        std::fs::remove_file(&face.path).expect("the copy is removed");
        forget_typefaces(&mut fs);
        assert_eq!(fs.db().faces().count(), bundled_faces, "a face whose file is gone is forgotten");
    }

    /// A project's face whose file did not change keeps its id over generations: the font system never drops the font of an
    /// id, so a new id per reload would keep the file once more in memory each time (ADR 0110, "Reloads (#282)").
    #[test]
    fn an_unchanged_project_face_is_the_same_over_generations() {
        let mut fs = font_system();
        let first = typeface(&mut fs, Some(&mono(400)), 400).expect("the face is read");
        for _ in 0..3 {
            forget_typefaces(&mut fs);
            assert_eq!(typeface(&mut fs, Some(&mono(400)), 400).expect("the face is there").id, first.id);
        }
    }

    /// A face whose file cannot be read is not used: the text is drawn in the bundled font.
    #[test]
    fn a_face_whose_file_is_gone_is_the_bundled_font() {
        let mut fs = font_system();
        let mut gone = mono(400);
        gone.path = PathBuf::from("/nonexistent/kachel/font.ttf");
        assert_eq!(typeface(&mut fs, Some(&gone), 400), None);
    }

    /// A copy of the regular test font in a directory of its own, its bytes changed by `edit`.
    fn copy(name: &str, edit: impl Fn(&mut Vec<u8>)) -> Face {
        let mut bytes = std::fs::read(mono(400).path).expect("the test font is read");
        edit(&mut bytes);
        let path = std::env::temp_dir().join(format!("kachel-face-{}-{name}.ttf", std::process::id()));
        std::fs::write(&path, bytes).expect("the copy is written");
        Face { path, ..mono(400) }
    }

    fn width(fs: &mut FontSystem, face: &Face) -> f32 {
        let face = typeface(fs, Some(face), 400).expect("the face is read");
        text_size_in(fs, Some(&face), "iiiiWWWW", 14.0, 400).0
    }

    /// A family of the project with the name of the bundled font, and one with only an italic face, are drawn in their
    /// own files: the face is chosen by its file, not by its name and style.
    #[test]
    fn a_face_is_drawn_in_its_own_file_whatever_its_name_and_style() {
        let mut fs = font_system();
        let expected = width(&mut fs, &mono(400));
        let utf16 = |text: &str| text.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
        let same_name = copy("same-name", |bytes| {
            let (from, to) = (utf16("Kachel Mono"), utf16(crate::FONT_FAMILY));
            assert_eq!(from.len(), to.len(), "the names are equally long");
            let places: Vec<usize> = (0..bytes.len() - from.len()).filter(|&i| bytes[i..].starts_with(&from)).collect();
            assert!(!places.is_empty(), "the name is in the file");
            for at in places {
                bytes[at..at + to.len()].copy_from_slice(&to);
            }
        });
        let same_name = Face { family: crate::FONT_FAMILY.into(), ..same_name };
        assert_eq!(width(&mut font_system(), &same_name), expected, "a family named like the bundled font");

        let italic = copy("italic", |bytes| {
            let record =
                (12..bytes.len()).step_by(16).find(|&i| bytes[i..].starts_with(b"OS/2")).expect("an OS/2 table");
            let table = u32::from_be_bytes(bytes[record + 8..record + 12].try_into().expect("four bytes")) as usize;
            // fsSelection: italic instead of regular.
            bytes[table + 63] = (bytes[table + 63] & !0x40) | 1;
        });
        assert!(kachel_font_is_italic(&italic), "the copy is an italic face");
        assert_eq!(width(&mut font_system(), &italic), expected, "a family with only an italic face");
        for face in [same_name, italic] {
            std::fs::remove_file(face.path).expect("the copy is removed");
        }
    }

    fn kachel_font_is_italic(face: &Face) -> bool {
        let mut db = fontdb::Database::new();
        db.load_font_file(&face.path).expect("the copy is a font");
        let italic = db.faces().next().expect("a face").style == fontdb::Style::Italic;
        italic
    }

    /// A font file that is cut short while its face is in use does no harm: the face keeps the bytes it was read with. A
    /// mapped file would end the process (SIGBUS).
    #[test]
    fn a_font_file_that_is_cut_short_keeps_the_face_that_was_read() {
        let mut fs = font_system();
        let face = copy("cut", |_| {});
        let before = width(&mut fs, &face);
        std::fs::File::create(&face.path).expect("the file is emptied");
        let loaded = typeface(&mut fs, Some(&face), 400).expect("the face stays");
        assert!(text_size_in(&mut fs, Some(&loaded), "other letters", 14.0, 400).0 > 0.0);
        assert_eq!(width(&mut fs, &face), before);
        std::fs::remove_file(face.path).expect("the copy is removed");
    }
}

/// The system faces of a text (M7-14): the pieces that `text_faces` makes, and how a system face is loaded.
#[cfg(test)]
mod system_face_tests {
    use super::*;
    use crate::{font_system, typeface};
    use kachel_font::{Face, System};
    use std::path::PathBuf;

    /// The system test fonts of `tests/golden/system-fonts`: "Kachel Sans", "Kachel CJK" (two faces), "Kachel Emoji".
    fn system() -> System {
        System::new(vec![PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/system-fonts"))])
    }

    /// A directory of its own with the three test fonts of `tests/golden/system-fonts`, so that no other test reads it.
    fn private_fonts(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kachel-render-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/system-fonts"));
        for name in ["KachelSans-Regular.ttf", "KachelCJK.ttc", "KachelCJK-Bold.ttf", "KachelEmoji.ttf"] {
            std::fs::copy(source.join(name), dir.join(name)).unwrap();
        }
        dir
    }

    /// A family whose bold file sorts before its regular file draws the face of the text's weight (M7-14).
    #[test]
    fn a_family_draws_the_face_of_the_weight_of_its_text() {
        let dir = private_fonts("weight");
        let system = System::new(vec![dir.clone()]);
        let mut fs = font_system();
        let regular = text_faces(&mut fs, "日本", None, 400, &system);
        let drawn = regular[0].1.as_ref().expect("the text is drawn in a system face");
        assert_eq!(drawn.weight, 400, "the regular face, not the bold file that sorts first");
        assert!(drawn.family.ends_with("KachelCJK.ttc#0"), "{}", drawn.family);
        let bold = text_faces(&mut fs, "日本", None, 700, &system);
        assert_eq!(bold[0].1.as_ref().expect("a system face").weight, 700, "a bold text takes a bold face");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_covered_text_leaves_the_system_unread_and_a_missing_character_reads_it() {
        let dir = private_fonts("unread");
        let system = System::new(vec![dir.clone()]);
        let mut fs = font_system();
        text_faces(&mut fs, "abc", None, 400, &system);
        assert!(!system.is_read(), "a text the bundled font covers reads no system font");
        text_faces(&mut fs, "日", None, 400, &system);
        assert!(system.is_read(), "a missing character reads the system fonts");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The width of `text` in the bundled font at 16 logical pixels, after its pieces are made with `catalogue`.
    fn width_with(fs: &mut FontSystem, system: &System, text: &str) -> f32 {
        let faces = text_faces(fs, text, None, 400, system);
        text_size_pieces(fs, &faces, text, 16.0, 400).0
    }

    #[test]
    fn the_characters_a_face_lacks_are_drawn_in_the_first_system_face_that_has_them_all() {
        let mut fs = font_system();
        let pieces = text_faces(&mut fs, "ab日本", None, 400, &system());
        assert_eq!(pieces.len(), 2, "the bundled letters, then one run of the Japanese: {pieces:?}");
        assert_eq!((pieces[0].0, pieces[0].1.is_none()), (2, true), "\"ab\" is drawn in the bundled font");
        let face = pieces[1].1.as_ref().expect("the run is drawn in a system face");
        assert_eq!(pieces[1].0, 8, "the run ends at the end of the text");
        assert_eq!(face.weight, 400, "the first face of the collection, the regular one");
        assert!(face.family.starts_with("kachel-file:") && face.family.ends_with("KachelCJK.ttc#0"), "{}", face.family);
    }

    #[test]
    fn a_text_the_face_covers_is_one_piece_as_before_system_fonts() {
        let mut fs = font_system();
        let pieces = text_faces(&mut fs, "abc", None, 400, &system());
        assert_eq!(pieces, vec![(3, None)], "no system face is loaded for a text the bundled font covers");
        assert_eq!(fs.db().faces().count(), 2, "the bundled faces only");
    }

    #[test]
    fn without_system_faces_a_text_is_one_piece_in_its_face() {
        let mut fs = font_system();
        let pieces = text_faces(&mut fs, "日本", None, 400, &System::none());
        assert_eq!(pieces, vec![(6, None)]);
    }

    #[test]
    fn a_character_no_face_has_stays_in_the_primary_face() {
        let mut fs = font_system();
        let pieces = text_faces(&mut fs, "a\u{10FFFD}b", None, 400, &system());
        assert_eq!(pieces, vec![(6, None)], "no face has U+10FFFD: the bundled font draws its box");
    }

    /// A system face is mapped, not read: the database keeps the file as its source (a package that replaces the file
    /// by a rename leaves the mapping valid), and a project face is kept in memory.
    #[test]
    fn a_system_face_is_mapped_from_its_file_and_a_project_face_is_read() {
        let mut fs = font_system();
        let catalogue = system();
        let emoji =
            catalogue.catalogue().faces().iter().find(|face| face.family == "Kachel Emoji").expect("the emoji face");
        let id = typeface(&mut fs, Some(emoji), 400).expect("the emoji face loads").id;
        let (source, index) = fs.db().face_source(id).expect("the loaded face has a source");
        assert!(matches!(source, fontdb::Source::File(ref path) if *path == emoji.path), "a mapped file: {source:?}");
        assert_eq!(index, 0);
        // The same bytes as a project face, at a path of their own (a project face is named by its path).
        let dir = std::env::temp_dir().join(format!("kachel-render-mapped-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let copy = dir.join("Emoji.ttf");
        std::fs::copy(&emoji.path, &copy).unwrap();
        let project = Face { mapped: false, path: copy, ..emoji.clone() };
        let id = typeface(&mut fs, Some(&project), 400).expect("the copy loads as a project face").id;
        let (source, _) = fs.db().face_source(id).expect("the loaded face has a source");
        assert!(matches!(source, fontdb::Source::Binary(_)), "a project face is read into memory: {source:?}");
    }

    /// The result of a text depends on the text, its face and the catalogue, not on the faces loaded before it: the
    /// same text is measured the same in a fresh font system and in one where a system face was loaded by another text.
    #[test]
    fn a_text_is_drawn_the_same_whether_or_not_another_system_face_was_loaded_before() {
        let systems = system();
        let text = "x\u{10FFFD}y 日";
        let mut fresh = font_system();
        let alone = width_with(&mut fresh, &systems, text);
        let mut used = font_system();
        width_with(&mut used, &systems, "日本語 emoji 😀");
        assert!(used.db().faces().count() > 2, "a system face is loaded before the measure");
        assert_eq!(width_with(&mut used, &systems, text), alone, "the width does not depend on the loaded faces");
    }
}

#[cfg(test)]
mod shader_colour_tests {
    use super::*;
    use kachel_shader::{Compiled, Param, ParamTy, Use};

    /// A compiled shader with one `Color` parameter at offset 0: the block it packs is the colour alone.
    fn colour_shader() -> Compiled {
        Compiled {
            wgsl: String::new(),
            hash: 0,
            params: vec![Param { name: "tint".into(), ty: ParamTy::Color, offset: 0 }],
            params_size: 16,
            reads_time: false,
            reads_pointer: false,
            use_: Use::Paint,
        }
    }

    #[test]
    fn a_half_transparent_colour_parameter_is_packed_as_the_cpu_premultiplies_it() {
        // `vec4(color)` on the CPU and a `Color` parameter on the GPU are the same premultiplied colour.
        let colour = [0x38, 0xbd, 0xf8, 0x80];
        let block = shader_params(&colour_shader(), &[("tint".into(), ShaderValue::Color(colour))]);
        let expected = kachel_rt::value_ops::premultiplied(colour);
        for (k, want) in expected.iter().enumerate() {
            let got = f32::from_ne_bytes(block[4 * k..4 * k + 4].try_into().expect("four bytes"));
            assert!((f64::from(got) - want).abs() < 1e-6, "component {k}: the block has {got}, the CPU {want}");
        }
    }
}

#[cfg(test)]
mod clip_tests {
    use super::*;
    use crate::font_system;
    use kachel_shader::{compile, Use};

    const RED: [u8; 4] = [255, 0, 0, 255];

    fn new_painter(fs: &mut FontSystem) -> Painter<'_> {
        Painter::new(fs, 100, 100, 1.0, [0; 4]).expect("a painter")
    }

    fn clip_commands(list: &DrawList) -> Vec<Option<[f32; 4]>> {
        list.commands
            .iter()
            .filter_map(|command| match command {
                Command::Clip { rect } => Some(*rect),
                _ => None,
            })
            .collect()
    }

    fn rect_at(list: &DrawList, at: [f32; 4]) -> bool {
        list.commands.iter().any(|command| matches!(command, Command::Rect { rect, .. } if *rect == at))
    }

    /// Nested clips are cut to each other; ending the inner one gives the outer one back, and ending the last one gives
    /// no clip.
    #[test]
    fn nested_clips_are_intersected_and_ending_one_gives_the_outer_back() {
        let mut fs = font_system();
        let mut painter = new_painter(&mut fs);
        painter.begin_clip([0.0, 0.0, 10.0, 10.0]);
        painter.begin_clip([5.0, 5.0, 10.0, 10.0]);
        painter.rect(0.0, 0.0, 30.0, 30.0, 0.0, RED);
        painter.end_clip();
        painter.rect(0.0, 0.0, 30.0, 30.0, 0.0, RED);
        painter.end_clip();
        let list = painter.finish();
        assert_eq!(
            clip_commands(&list),
            vec![Some([5.0, 5.0, 5.0, 5.0]), Some([0.0, 0.0, 10.0, 10.0]), None],
            "the inner clip is the intersection, then the outer one, then none"
        );
        assert!(matches!(list.commands[1], Command::Rect { .. }), "the rectangle under the inner clip is recorded");
        assert!(matches!(list.commands[2], Command::Clip { rect: Some(_) }));
        assert!(matches!(list.commands[3], Command::Rect { .. }), "the rectangle under the outer clip is recorded");
        assert!(matches!(list.commands[4], Command::Clip { rect: None }));
    }

    /// Two clips with no command between them are one command: the last one holds.
    #[test]
    fn two_clip_commands_in_a_row_become_one() {
        let mut fs = font_system();
        let mut painter = new_painter(&mut fs);
        painter.begin_clip([0.0, 0.0, 10.0, 10.0]);
        painter.begin_clip([2.0, 2.0, 4.0, 4.0]);
        painter.end_clip();
        painter.end_clip();
        let list = painter.finish();
        assert_eq!(clip_commands(&list), vec![None], "one clip command, the last one that holds");
    }

    /// Disjoint clips give an empty clip: nothing under it is recorded.
    #[test]
    fn disjoint_clips_give_an_empty_rectangle() {
        let mut fs = font_system();
        let mut painter = new_painter(&mut fs);
        painter.begin_clip([0.0, 0.0, 10.0, 10.0]);
        painter.begin_clip([20.0, 20.0, 5.0, 5.0]);
        painter.rect(21.0, 21.0, 2.0, 2.0, 0.0, RED);
        painter.end_clip();
        painter.end_clip();
        let list = painter.finish();
        assert!(!rect_at(&list, [21.0, 21.0, 2.0, 2.0]), "nothing under an empty clip is recorded");
        let [_, _, w, h] = intersect([0.0, 0.0, 10.0, 10.0], [20.0, 20.0, 5.0, 5.0]);
        assert_eq!((w, h), (0.0, 0.0), "the intersection of disjoint rectangles is empty");
    }

    /// A clip is moved by `shift` as a rectangle is.
    #[test]
    fn shift_moves_a_clip() {
        let mut fs = font_system();
        let mut painter = new_painter(&mut fs);
        painter.shift(10.0, 5.0);
        painter.begin_clip([0.0, 0.0, 4.0, 4.0]);
        painter.rect(0.0, 0.0, 1.0, 1.0, 0.0, RED);
        painter.end_clip();
        let list = painter.finish();
        assert_eq!(clip_commands(&list), vec![Some([10.0, 5.0, 4.0, 4.0]), None]);
        assert!(rect_at(&list, [10.0, 5.0, 1.0, 1.0]), "the rectangle is moved with the clip, so it is inside it");
    }

    /// The content of an effect has no clip of the list around the effect; the clip holds again after the effect.
    #[test]
    fn a_clip_is_not_in_the_content_of_an_effect_and_holds_again_after_it() {
        let mut fs = font_system();
        let identity = Arc::new(
            compile("fn effect(in: Input) -> vec4f { return content(in.pos); }\n", Use::Effect).expect("valid"),
        );
        let mut painter = new_painter(&mut fs);
        painter.begin_clip([0.0, 0.0, 10.0, 10.0]);
        painter.begin_effect([0.0, 0.0, 20.0, 20.0], 0.0);
        painter.rect(15.0, 15.0, 2.0, 2.0, 0.0, RED);
        painter.end_effect(identity, &[], 1.0, 0.0, [0.0, 0.0]);
        painter.rect(15.0, 15.0, 2.0, 2.0, 0.0, RED);
        painter.rect(1.0, 1.0, 2.0, 2.0, 0.0, RED);
        painter.end_clip();
        let list = painter.finish();
        let Some(Command::Effect { layer, .. }) = list.commands.iter().find(|c| matches!(c, Command::Effect { .. }))
        else {
            panic!("the effect is recorded");
        };
        assert!(rect_at(&layer.list, [15.0, 15.0, 2.0, 2.0]), "the content is not cut to the clip");
        assert_eq!(list.commands.iter().filter(|c| matches!(c, Command::Rect { .. })).count(), 1, "after: cut");
        assert!(rect_at(&list, [1.0, 1.0, 2.0, 2.0]), "the clip holds after the effect: what is inside is recorded");
    }

    /// Lists with other clips are other lists.
    #[test]
    fn lists_with_different_clips_are_not_equal() {
        let record = |clip: [f32; 4]| {
            let mut fs = font_system();
            let mut painter = new_painter(&mut fs);
            painter.begin_clip(clip);
            painter.rect(0.0, 0.0, 5.0, 5.0, 0.0, RED);
            painter.end_clip();
            painter.finish()
        };
        assert_eq!(record([0.0, 0.0, 10.0, 10.0]), record([0.0, 0.0, 10.0, 10.0]));
        assert_ne!(record([0.0, 0.0, 10.0, 10.0]), record([0.0, 0.0, 11.0, 10.0]));
    }

    /// A rectangle wholly outside the clip is not recorded; one partly inside is.
    #[test]
    fn a_rectangle_outside_the_clip_is_not_recorded_and_one_partly_inside_is() {
        let mut fs = font_system();
        let mut painter = new_painter(&mut fs);
        painter.begin_clip([10.0, 10.0, 10.0, 10.0]);
        painter.rect(0.0, 0.0, 10.0, 10.0, 0.0, RED);
        painter.rect(5.0, 5.0, 10.0, 10.0, 0.0, RED);
        painter.rect(20.0, 12.0, 3.0, 3.0, 0.0, RED);
        painter.end_clip();
        let list = painter.finish();
        assert!(!rect_at(&list, [0.0, 0.0, 10.0, 10.0]), "touching the clip from outside is outside");
        assert!(rect_at(&list, [5.0, 5.0, 10.0, 10.0]), "partly inside");
        assert!(!rect_at(&list, [20.0, 12.0, 3.0, 3.0]), "right of the clip");
    }

    /// A shadow whose box is outside the clip is kept when its blur reaches in, and dropped when it does not.
    #[test]
    fn a_shadow_whose_blur_reaches_into_the_clip_is_kept() {
        let mut fs = font_system();
        let mut painter = new_painter(&mut fs);
        painter.begin_clip([0.0, 0.0, 10.0, 10.0]);
        painter.shadow([14.0, 0.0, 4.0, 4.0], 0.0, [0.0, 0.0], 4.0, 0.0, RED);
        painter.shadow([14.0, 0.0, 4.0, 4.0], 0.0, [0.0, 0.0], 0.0, 0.0, RED);
        painter.end_clip();
        let list = painter.finish();
        let shadows = list.commands.iter().filter(|c| matches!(c, Command::Shadow { .. })).count();
        assert_eq!(shadows, 1, "the blurred one reaches in (3 sigma of blur 4 is 6 px), the sharp one does not");
    }

    /// A text line above the clip is dropped before it is shaped; one cut by the clip's top edge is kept.
    #[test]
    fn a_text_line_above_the_clip_is_dropped_and_one_cut_by_its_edge_is_kept() {
        let mut fs = font_system();
        let mut painter = new_painter(&mut fs);
        painter.begin_clip([0.0, 40.0, 100.0, 10.0]);
        painter.text("above", 0.0, 0.0, 12.0, 400, RED);
        painter.text("cut", 0.0, 35.0, 12.0, 400, RED);
        painter.end_clip();
        let list = painter.finish();
        let texts: Vec<&str> = list
            .commands
            .iter()
            .filter_map(|c| match c {
                Command::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["cut"]);
    }

    /// A time shader outside the clip does not draw the time: the list is not drawn again for it.
    #[test]
    fn a_time_shader_outside_the_clip_does_not_draw_time() {
        let time =
            Arc::new(compile("fn paint(in: Input) -> vec4f { return vec4f(in.time); }\n", Use::Paint).expect("valid"));
        let mut fs = font_system();
        let mut painter = new_painter(&mut fs);
        painter.begin_clip([0.0, 0.0, 10.0, 10.0]);
        painter.shader([50.0, 50.0, 5.0, 5.0], 0.0, time.clone(), &[], 1.0, 0.0, [0.0, 0.0]);
        painter.end_clip();
        assert!(!painter.finish().draws_time(), "a shader out of sight draws nothing");
        let mut painter = Painter::new(&mut fs, 100, 100, 1.0, [0; 4]).expect("a painter");
        painter.begin_clip([0.0, 0.0, 10.0, 10.0]);
        painter.shader([5.0, 5.0, 5.0, 5.0], 0.0, time, &[], 1.0, 0.0, [0.0, 0.0]);
        painter.end_clip();
        assert!(painter.finish().draws_time(), "a shader in sight does");
    }
}

#[cfg(test)]
mod caret_tests {
    use super::*;
    use crate::font_system;

    /// The stops of `text` in the bundled font at size 16, weight 400.
    fn stops(text: &str) -> Vec<(usize, f32)> {
        let mut fs = font_system();
        caret_stops(&mut fs, &single(text, None), text, 16.0, 400)
    }

    /// The stops rise from byte 0 to the end, one per grapheme boundary; the last is the width of the text (ADR 0101).
    #[test]
    fn letters_have_a_stop_at_each_boundary_and_the_last_is_the_width() {
        let mut fs = font_system();
        let width = text_size_pieces(&mut fs, &single("abc", None), "abc", 16.0, 400).0;
        let got = stops("abc");
        assert_eq!(got.iter().map(|(at, _)| *at).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert_eq!(got[0].1, 0.0);
        assert!(got[1].1 > 0.0 && got[1].1 < got[2].1 && got[2].1 < width, "rising: {got:?}");
        assert_eq!(got[3].1, width);
    }

    /// A letter and a combining accent are one cluster: two stops, at byte 0 and at the end.
    #[test]
    fn a_combining_mark_is_part_of_its_letter() {
        let text = "e\u{301}";
        let got = stops(text);
        assert_eq!(got.iter().map(|(at, _)| *at).collect::<Vec<_>>(), vec![0, text.len()]);
        assert_eq!(got[0].1, 0.0);
        assert!(got[1].1 > 0.0);
    }

    /// A family emoji joined by zero-width joiners is one cluster, however many people it shows.
    #[test]
    fn a_zwj_sequence_is_one_cluster() {
        let text = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let got = stops(text);
        assert_eq!(got.iter().map(|(at, _)| *at).collect::<Vec<_>>(), vec![0, text.len()]);
    }

    /// The stop after a cluster drawn with several glyphs is behind the last of them, also when more text follows.
    #[test]
    fn the_stop_after_a_cluster_of_several_glyphs_is_behind_all_of_them() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let width = text_size_pieces(&mut font_system(), &single(family, None), family, 16.0, 400).0;
        let got = stops(&format!("{family}a"));
        assert_eq!(got[1].0, family.len());
        assert!((got[1].1 - width).abs() < 0.01, "the stop is at {}, the cluster is {width} px wide", got[1].1);
    }

    /// The empty text has the one stop at 0.
    #[test]
    fn the_empty_text_has_one_stop_at_zero() {
        assert_eq!(stops(""), vec![(0, 0.0)]);
    }
}
