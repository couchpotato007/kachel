//! The paint stack of an element's box (M6, ADR 0076): the `paint` prop, a list of the prelude enum `Paint`. It is read
//! by
//! tag, as the other prelude enums are. The paints are drawn in the box from the first to the last; they take no room
//! in the
//! layout.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use kachel_image::{Fit, Images, Key, State};
use kachel_ir::{bytes_of, text_of, Owned, Program, Ty};
use kachel_render::paint::ShaderValue;
use kachel_shader::Compiled;
use serde_json::{json, Value as Json};

use crate::fonts::Fonts;
use crate::look::Plain;
use crate::motion::mix;

/// One paint of a box, as the UI draws it. The order of the variants is the order of the prelude's `Paint`.
#[derive(Debug, Clone, PartialEq)]
pub enum PaintItem {
    /// `Fill(c)`: the box filled with the color `c`, as RGBA bytes.
    Fill([u8; 4]),
    /// `Gradient(direction, stops)`: the renderer's direction (0 up, 1 up-right, ... 7 up-left, as
    /// `kachel_render::Painter::gradient`) and the colors, evenly spaced.
    Gradient { direction: u8, stops: Vec<[u8; 4]> },
    /// `Border(w, c)` and its one-sided forms: the widths `[top, right, bottom, left]` and the color.
    Border { widths: [f32; 4], color: [u8; 4] },
    /// `Shadow({x, y, blur, spread, color})`, outside the box.
    Shadow { x: f32, y: f32, blur: f32, spread: f32, color: [u8; 4] },
    /// `Shader(PATH, PARAMS)` (M7, ADR 0079): the compiled file `shader` of the path `file`, drawn with `args`, the
    /// values of its parameters by name.
    Shader { file: String, shader: Arc<Compiled>, args: Vec<(String, ShaderValue)> },
    /// `Image(PATH, {slice, fit})` (M7, ADR 0079, #175) and `Image(BYTES, {slice, fit})` (`Pixels`, M13, ADR 0106): the
    /// picture held by `key` in its `state`, drawn in the box with `fit` and with `slice` as the size of its corners, in
    /// logical pixels.
    Image { key: Key, state: State, fit: Fit, slice: f32 },
}

/// A picture that the paints of a node show, as the loader holds it (read once per node pass, see `image_states`). `word`
/// is the heap word of the `Bytes` of a picture of pixels, which identifies the paint in the props (0 for a file).
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub word: u64,
    pub key: Key,
    pub state: State,
}

/// The compiled shader files of a program, by the path as written in `Shader(PATH)` and the use (ADR 0079, #174).
pub type Shaders = BTreeMap<(String, kachel_shader::Use), Arc<Compiled>>;

/// What the paints of a program read from: its compiled shader files, and the pictures of its `Image` paints (#175). The
/// loader of the pictures is one for the paints of a tree, so that a picture is read once.
pub struct Assets {
    pub shaders: Shaders,
    pub images: RefCell<Images>,
    /// The fonts of the project's `fonts/` directory (M7-13, ADR 0079), shared by the looks of its nodes.
    pub fonts: Fonts,
}

impl Assets {
    /// The assets of a program: its compiled shaders, and the loader of its pictures with the ones the checker read.
    pub fn of(program: &Program) -> Assets {
        let images = Images::new(program.root_dir.clone(), &program.images);
        Assets {
            shaders: program.shaders.clone(),
            images: RefCell::new(images),
            fonts: Fonts::of(program.fonts.as_ref(), &program.system_fonts, &program.unknown_fonts),
        }
    }
}

impl Default for Assets {
    fn default() -> Assets {
        Assets {
            shaders: Shaders::new(),
            images: RefCell::new(Images::new(PathBuf::new(), &BTreeMap::new())),
            fonts: Fonts::default(),
        }
    }
}

/// The `effect` of an element (M7, #174): the compiled effect file `shader` of the path `file`, drawn with `args`, and
/// the
/// `margin` it adds on every side, in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectItem {
    pub file: String,
    pub shader: Arc<Compiled>,
    pub args: Vec<(String, ShaderValue)>,
    pub margin: f32,
}

/// The scene form of an effect with its file, parameters and margin (#174), as a shown effect and the node's effective
/// effect use it.
pub(crate) fn effect_json(file: &str, args: &[(String, ShaderValue)], margin: f32) -> Json {
    let params: serde_json::Map<String, Json> =
        args.iter().map(|(name, value)| (name.clone(), value_json(value))).collect();
    let (key, source) = source_entry(file);
    json!({key: source, "params": params, "margin": margin, "state": "ready"})
}

/// The key and the value that name a shader in the scene: `"file"` with its path, or `"function"` with the name of a
/// Kachel function (ADR 0083, #194). The number of a second shader of the same function (`fn NAME #2`) is not part of
/// its name in the scene.
fn source_entry(file: &str) -> (&'static str, &str) {
    match file.strip_prefix("fn ") {
        Some(function) => ("function", function.split(" #").next().unwrap_or(function)),
        None => ("file", file),
    }
}

/// The effect of a node's effective props (#174), if it has one that is compiled as an effect.
pub(crate) fn effect_item<'a>(props: &'a [(&'static str, Plain)]) -> Option<&'a EffectItem> {
    match props.iter().find(|(label, _)| *label == "effect") {
        Some((_, Plain::Effect(Some(item)))) => Some(item),
        _ => None,
    }
}

/// The effect of a node's effective props as a stack (#174): none, or one shader layer, so that the effect moves with
/// the
/// paint stack's machinery. The margin is `effect_margin`.
pub(crate) fn effect_stack(props: &[(&'static str, Plain)]) -> Vec<PaintItem> {
    effect_item(props)
        .map(|item| PaintItem::Shader { file: item.file.clone(), shader: item.shader.clone(), args: item.args.clone() })
        .into_iter()
        .collect()
}

/// The margin of the effect of a node's effective props (#174), 0 when it has none.
pub(crate) fn effect_margin(props: &[(&'static str, Plain)]) -> f32 {
    effect_item(props).map_or(0.0, |item| item.margin)
}

/// The `effect` of an element, read from its program value (the prelude's `Effect`: path, arguments and margin), or
/// `None`
/// when the file is not compiled for an effect (E0340 reported it).
pub(crate) fn effect_one(value: &Owned, assets: &Assets) -> Option<EffectItem> {
    if value.tag() != 0 {
        return None;
    }
    let payload = value.payload();
    let file = text_of(payload.first()?)?.to_string();
    let shader = assets.shaders.get(&(file.clone(), kachel_shader::Use::Effect))?.clone();
    let list = payload.get(1)?;
    let args = (0..list.array_len()).filter_map(|i| shader_arg(&list.element(i))).collect();
    let margin = length(payload.get(2)?).max(0.0);
    Some(EffectItem { file, shader, args, margin })
}

/// The renderer's direction of each variant of the prelude's `Direction`, in order: `Up` 0 -> 0, `Down` 1 -> 4,
/// `ToLeft` 2 -> 6,
/// `ToRight` 3 -> 2, `ToTopLeft` 4 -> 7, `ToTopRight` 5 -> 1, `ToBottomLeft` 6 -> 5, `ToBottomRight` 7 -> 3.
const DIRECTIONS: [u8; 8] = [0, 4, 6, 2, 7, 1, 5, 3];

/// The paint stack of a node: the paints of its `paint` prop, in order, or none when the prop is absent.
pub fn of_props(props: &[(&'static str, Plain)]) -> Vec<PaintItem> {
    paint_slice(props).to_vec()
}

/// The paint stack of a look's props, borrowed: the `Paint` value of `paint`, or none when the look has none.
pub(crate) fn paint_slice<'a>(props: &'a [(&'static str, Plain)]) -> &'a [PaintItem] {
    match props.iter().find(|(label, _)| *label == "paint") {
        Some((_, Plain::Paint(stack))) => stack,
        _ => &[],
    }
}

/// Whether two stacks have the same shape (M6-07): the same number of layers, the same kind at each index, and
/// gradients
/// with the same number of stops. Only such stacks glide into each other; another change cross-fades.
pub fn same_shape(a: &[PaintItem], b: &[PaintItem]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| match (x, y) {
            (PaintItem::Fill(_), PaintItem::Fill(_))
            | (PaintItem::Border { .. }, PaintItem::Border { .. })
            | (PaintItem::Shadow { .. }, PaintItem::Shadow { .. }) => true,
            (PaintItem::Gradient { stops: s, .. }, PaintItem::Gradient { stops: t, .. }) => s.len() == t.len(),
            // Two pictures of one path glide (#175); another path is another picture.
            (PaintItem::Image { key: p, .. }, PaintItem::Image { key: q, .. }) => p == q,
            // Two shader paints of one version of a file (the same hash) have the same parameters in the same kinds
            // (M7-07, ADR 0079).
            (PaintItem::Shader { file: f, shader: s, args: a }, PaintItem::Shader { file: g, shader: t, args: b }) => {
                f == g
                    && s.hash == t.hash
                    && a.len() == b.len()
                    && a.iter()
                        .zip(b)
                        .all(|((n, p), (m, q))| n == m && std::mem::discriminant(p) == std::mem::discriminant(q))
            }
            _ => false,
        })
}

/// The stack between `a` and `b` at `t` (M6-07), layer by layer: colors are mixed (`motion::mix`), lengths go linearly,
/// and a
/// gradient takes the direction of `b`. The stacks must have the same shape (`same_shape`); a pair of other kinds is
/// `b`.
pub fn glide(a: &[PaintItem], b: &[PaintItem], t: f64) -> Vec<PaintItem> {
    let lerp = |x: f32, y: f32| (f64::from(x) + (f64::from(y) - f64::from(x)) * t) as f32;
    a.iter()
        .zip(b)
        .map(|pair| match pair {
            (PaintItem::Fill(c), PaintItem::Fill(d)) => PaintItem::Fill(mix(*c, *d, t)),
            (PaintItem::Gradient { stops: s, .. }, PaintItem::Gradient { direction, stops: u }) => {
                PaintItem::Gradient {
                    direction: *direction,
                    stops: s.iter().zip(u).map(|(p, q)| mix(*p, *q, t)).collect(),
                }
            }
            (PaintItem::Border { widths: w, color: c }, PaintItem::Border { widths: v, color: d }) => {
                PaintItem::Border { widths: std::array::from_fn(|i| lerp(w[i], v[i])), color: mix(*c, *d, t) }
            }
            (
                PaintItem::Shadow { x, y, blur, spread, color },
                PaintItem::Shadow { x: x2, y: y2, blur: b2, spread: s2, color: c2 },
            ) => PaintItem::Shadow {
                x: lerp(*x, *x2),
                y: lerp(*y, *y2),
                blur: lerp(*blur, *b2),
                spread: lerp(*spread, *s2),
                color: mix(*color, *c2, t),
            },
            (PaintItem::Shader { args: s, .. }, PaintItem::Shader { file, shader, args: u }) => PaintItem::Shader {
                file: file.clone(),
                shader: shader.clone(),
                args: s.iter().zip(u).map(|((name, p), (_, q))| (name.clone(), glide_value(p, q, t))).collect(),
            },
            // The same path: the slice glides, the fit is the one of `b` (#175).
            (PaintItem::Image { slice: s, .. }, PaintItem::Image { key, state, fit, slice: u }) => {
                PaintItem::Image { key: key.clone(), state: state.clone(), fit: *fit, slice: lerp(*s, *u) }
            }
            (_, b) => b.clone(),
        })
        .collect()
}

/// The value of a shader parameter at `t` of a glide (M7-07, ADR 0079): a float and a length go linearly, a color is
/// mixed as the other colors are. An int and a bool jump to `b`.
pub(crate) fn glide_value(a: &ShaderValue, b: &ShaderValue, t: f64) -> ShaderValue {
    let lerp = |x: f32, y: f32| (f64::from(x) + (f64::from(y) - f64::from(x)) * t) as f32;
    match (a, b) {
        (ShaderValue::Float(x), ShaderValue::Float(y)) => ShaderValue::Float(lerp(*x, *y)),
        (ShaderValue::Length(x), ShaderValue::Length(y)) => ShaderValue::Length(lerp(*x, *y)),
        (ShaderValue::Color(c), ShaderValue::Color(d)) => ShaderValue::Color(mix(*c, *d, t)),
        (_, b) => b.clone(),
    }
}

/// A colour as the scene shows it: `#rrggbbaa`.
fn hex(c: [u8; 4]) -> String {
    format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])
}

/// One layer as the scene shows it (M6-07): `{"Fill": "#.."}`, `{"Gradient": {"direction", "stops"}}`,
/// `{"Border": {"widths", "color"}}` or `{"Shadow": {"x", "y", "blur", "spread", "color"}}`.
pub fn layer_json(item: &PaintItem) -> Json {
    match item {
        PaintItem::Fill(c) => json!({"Fill": hex(*c)}),
        PaintItem::Gradient { direction, stops } => {
            json!({"Gradient": {"direction": direction, "stops": stops.iter().map(|c| hex(*c)).collect::<Vec<_>>()}})
        }
        PaintItem::Border { widths, color } => json!({"Border": {"widths": widths, "color": hex(*color)}}),
        PaintItem::Shadow { x, y, blur, spread, color } => {
            json!({"Shadow": {"x": x, "y": y, "blur": blur, "spread": spread, "color": hex(*color)}})
        }
        PaintItem::Shader { file, args, .. } => shader_json(file, args),
        PaintItem::Image { key, state, fit, slice } => image_json(key, state, *fit, *slice),
    }
}

/// The scene form of an image paint (#175): `{"Image": {"file", "fit", "slice", "size", "state"}}` for a file, and
/// `{"Image": {"pixels", ...}}` for a picture of pixels (M13), the key as 16 hex digits. `size` is the picture's own size in
/// pixels once it is known (a ready picture), and `state` `ready`, `loading` or `failed`. A picture that is kept smaller than
/// its file also has `decoded`, the size in pixels it is kept in (ADR 0091).
pub fn image_json(key: &Key, state: &State, fit: Fit, slice: f32) -> Json {
    let decoded = match state {
        State::Ready(kachel_image::Source::Raster(p)) if p.full != (p.width, p.height) => Some((p.width, p.height)),
        _ => None,
    };
    let (size, state) = match state {
        State::Ready(kachel_image::Source::Raster(picture)) => (Some(json!([picture.full.0, picture.full.1])), "ready"),
        State::Ready(kachel_image::Source::Vector(vector)) => (Some(json!([vector.width, vector.height])), "ready"),
        State::Loading => (None, "loading"),
        State::Failed(_) => (None, "failed"),
    };
    let mut image = json!({"fit": fit.name(), "slice": slice, "state": state});
    match key {
        Key::Path(path) => image["file"] = json!(path),
        Key::Pixels(number) => image["pixels"] = json!(format!("{number:016x}")),
    }
    if let Some(size) = size {
        image["size"] = size;
    }
    if let Some((width, height)) = decoded {
        image["decoded"] = json!([width, height]);
    }
    json!({"Image": image})
}

/// The scene form of a shader paint (ADR 0079): `{"Shader": {"file", "params", "state"}}` (`"function"` for a Kachel
/// function), the parameters by name. The scene of a layer and the props of the scene use this one function.
pub fn shader_json(file: &str, args: &[(String, ShaderValue)]) -> Json {
    let params: serde_json::Map<String, Json> =
        args.iter().map(|(name, value)| (name.clone(), value_json(value))).collect();
    let (key, source) = source_entry(file);
    json!({"Shader": {key: source, "params": params, "state": "ready"}})
}

/// The scene form of a `Paint` value that is an `Image` (tag 9, a path, or tag 10, pixels, as `paint_one` reads it): its
/// state is the one the loader gave it, in `shown` (the facts of the tree hold them); `None` for another paint.
pub(crate) fn image_scene(value: &Owned, shown: &[Shown]) -> Option<Json> {
    if value.tag() != 9 && value.tag() != 10 {
        return None;
    }
    let payload = value.payload();
    let options = payload.get(1)?;
    let slice = length(&options.field("slice")).max(0.0);
    let fit = Fit::from_tag(options.field("fit").tag());
    let found = shown_of(value, shown)?;
    Some(image_json(&found.key, &found.state, fit, slice))
}

/// The picture of an `Image` paint among those read for the node: by path for tag 9, by the word of its `Bytes` for tag 10.
fn shown_of<'a>(value: &Owned, shown: &'a [Shown]) -> Option<&'a Shown> {
    let payload = value.payload();
    match value.tag() {
        9 => {
            let path = text_of(payload.first()?)?;
            shown.iter().find(|s| s.key == Key::Path(path.to_string()))
        }
        10 => {
            let word = payload.first()?.words()[0];
            shown.iter().find(|s| s.word == word)
        }
        _ => None,
    }
}

/// The pictures of the `Image` paints in the values of a node's props, as the loader gives them (#175, M13). A picture that
/// several paints show is read once, and the pixels of a `Bytes` are hashed and decoded here, once per node pass: the paints
/// keep the result (`paint_one`). Nothing is read for a value that is not an `Image`.
pub(crate) fn image_states(props: &[(Rc<str>, Owned)], assets: &Assets) -> Vec<Shown> {
    let mut out = Vec::new();
    for (_, value) in props {
        image_paints(value, assets, &mut out);
    }
    out
}

/// The pictures of the `Image` paints in a value: the paint itself, or those in an array or a record (see `image_states`).
fn image_paints(value: &Owned, assets: &Assets, out: &mut Vec<Shown>) {
    match value.info().ty() {
        Ty::Enum { name, .. } if name == "Paint" => match value.tag() {
            9 => {
                let payload = value.payload();
                let Some(path) = payload.first().and_then(text_of) else { return };
                let key = Key::Path(path.to_string());
                if !out.iter().any(|s| s.key == key) {
                    let state = assets.images.borrow_mut().get(path);
                    out.push(Shown { word: 0, key, state });
                }
            }
            10 => {
                let payload = value.payload();
                let Some(bytes) = payload.first().and_then(bytes_of) else { return };
                let word = payload[0].words()[0];
                if !out.iter().any(|s| s.word == word) {
                    let hash = kachel_image::content_key(bytes);
                    let state = assets.images.borrow_mut().pixels(hash, bytes);
                    out.push(Shown { word, key: Key::Pixels(hash), state });
                }
            }
            _ => {}
        },
        Ty::Array(_) => (0..value.array_len()).for_each(|i| image_paints(&value.element(i), assets, out)),
        Ty::Record(fields, _) => fields.iter().for_each(|(label, _)| image_paints(&value.field(label), assets, out)),
        _ => {}
    }
}

/// The keys of the pictures that props show, as `image_states` finds them, but with no read and no decode: a value of
/// pixels is hashed, and nothing else is done with it (the release of pictures reads them, M13).
pub(crate) fn shown_keys(props: &[(Rc<str>, Owned)]) -> Vec<Key> {
    let mut out = Vec::new();
    for (_, value) in props {
        key_paints(value, &mut out);
    }
    out
}

fn key_paints(value: &Owned, out: &mut Vec<Key>) {
    match value.info().ty() {
        Ty::Enum { name, .. } if name == "Paint" => {
            let payload = value.payload();
            match value.tag() {
                9 => out.extend(payload.first().and_then(text_of).map(|path| Key::Path(path.to_string()))),
                10 => out.extend(
                    payload.first().and_then(bytes_of).map(|bytes| Key::Pixels(kachel_image::content_key(bytes))),
                ),
                _ => {}
            }
        }
        Ty::Array(_) => (0..value.array_len()).for_each(|i| key_paints(&value.element(i), out)),
        Ty::Record(fields, _) => fields.iter().for_each(|(label, _)| key_paints(&value.field(label), out)),
        _ => {}
    }
}

/// The scene form of a `Paint` value that is a `Shader` (tag 8, as `paint_one` reads it), or `None` for another paint.
pub(crate) fn shader_scene(value: &Owned) -> Option<Json> {
    if value.tag() != 8 {
        return None;
    }
    let payload = value.payload();
    let file = text_of(payload.first()?)?.to_string();
    let list = payload.get(1)?;
    let args: Vec<(String, ShaderValue)> = (0..list.array_len()).filter_map(|i| shader_arg(&list.element(i))).collect();
    Some(shader_json(&file, &args))
}

/// A shader parameter as the scene shows it: a number, a bool, or a colour as the other paints show it.
fn value_json(value: &ShaderValue) -> Json {
    match value {
        ShaderValue::Float(v) | ShaderValue::Length(v) => json!(v),
        ShaderValue::Int(v) => json!(v),
        ShaderValue::Bool(v) => json!(v),
        ShaderValue::Color(c) => json!(hex(*c)),
        ShaderValue::Vec2(v) => json!(v),
        ShaderValue::Vec3(v) => json!(v),
        ShaderValue::Vec4(v) => json!(v),
    }
}

/// The paints of a `[Paint]` value, in order. A value that is not a `Paint` is left out.
pub(crate) fn paints(list: &Owned, assets: &Assets, shown: &[Shown]) -> Vec<PaintItem> {
    (0..list.array_len()).filter_map(|i| paint_one(&list.element(i), assets, shown)).collect()
}

/// One `ShaderArg` value (M7, ADR 0079): its name and its value, read by its tag (the order of `ShaderArg`).
fn shader_arg(value: &Owned) -> Option<(String, ShaderValue)> {
    let payload = value.payload();
    let name = text_of(payload.first()?)?.to_string();
    let field = payload.get(1)?;
    let scalar = field.words().first().copied().unwrap_or(0);
    let arg = match value.tag() {
        0 => ShaderValue::Float(f64::from_bits(scalar) as f32),
        1 => ShaderValue::Length(f64::from_bits(scalar) as f32),
        2 => ShaderValue::Int(scalar as i64),
        3 => ShaderValue::Bool(scalar != 0),
        4 => ShaderValue::Color((scalar as u32).to_le_bytes()),
        // The vectors are one word per component, as `Vec` values are (ADR 0084).
        5 => ShaderValue::Vec2(vector(field.words())),
        6 => ShaderValue::Vec3(vector(field.words())),
        _ => ShaderValue::Vec4(vector(field.words())),
    };
    Some((name, arg))
}

/// The components of a vector argument, from its words (one `f64` per component).
fn vector<const N: usize>(words: &[u64]) -> [f32; N] {
    std::array::from_fn(|i| f64::from_bits(words.get(i).copied().unwrap_or(0)) as f32)
}

/// A `Length` payload as pixels.
fn length(value: &Owned) -> f32 {
    f64::from_bits(value.words()[0]) as f32
}

/// A `Color` payload as RGBA bytes.
fn color(value: &Owned) -> [u8; 4] {
    (value.words()[0] as u32).to_le_bytes()
}

/// One `Paint` value, read by its tag. The payloads are read as the other prelude values are: a `Length` is its float
/// bits, a
/// `Color` its word, a `Direction` its tag, a list its elements, a record its fields.
fn paint_one(value: &Owned, assets: &Assets, shown: &[Shown]) -> Option<PaintItem> {
    let payload = value.payload();
    match value.tag() {
        0 => Some(PaintItem::Fill(color(payload.first()?))),
        1 => {
            let direction = DIRECTIONS[payload.first()?.tag() as usize];
            let list = payload.get(1)?;
            let stops = (0..list.array_len()).map(|i| color(&list.element(i))).collect();
            Some(PaintItem::Gradient { direction, stops })
        }
        tag @ 2..=6 => {
            let width = length(payload.first()?).max(0.0);
            let color = color(payload.get(1)?);
            let widths = match tag {
                2 => [width; 4],
                3 => [width, 0.0, 0.0, 0.0],
                4 => [0.0, width, 0.0, 0.0],
                5 => [0.0, 0.0, width, 0.0],
                _ => [0.0, 0.0, 0.0, width],
            };
            Some(PaintItem::Border { widths, color })
        }
        7 => {
            let record = payload.first()?;
            Some(PaintItem::Shadow {
                x: length(&record.field("x")),
                y: length(&record.field("y")),
                blur: length(&record.field("blur")).max(0.0),
                spread: length(&record.field("spread")),
                color: color(&record.field("color")),
            })
        }
        8 => {
            let file = text_of(payload.first()?)?.to_string();
            let shader = assets.shaders.get(&(file.clone(), kachel_shader::Use::Paint))?.clone();
            let list = payload.get(1)?;
            let args = (0..list.array_len()).filter_map(|i| shader_arg(&list.element(i))).collect();
            Some(PaintItem::Shader { file, shader, args })
        }
        9 | 10 => {
            let found = shown_of(value, shown)?;
            let options = payload.get(1)?;
            let slice = length(&options.field("slice")).max(0.0);
            let fit = Fit::from_tag(options.field("fit").tag());
            Some(PaintItem::Image { key: found.key.clone(), state: found.state.clone(), fit, slice })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    /// The source text of the prelude (the file the standard library embeds).
    fn prelude_source() -> &'static str {
        include_str!("../../kachel-std/std/prelude/prelude.kl")
    }

    /// The table of `PaintItem` follows the variants of `pub enum Paint` in the prelude, in order: a tag is an index
    /// into
    /// the variants, so a new variant needs a new arm here.
    #[test]
    fn table_matches_the_paint_enum_of_the_prelude() {
        let body = prelude_source()
            .split("pub enum Paint")
            .nth(1)
            .and_then(|rest| rest.split("\nend").next())
            .expect("the prelude declares `pub enum Paint`");
        let variants: Vec<&str> = body
            .lines()
            .skip(1)
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| l.split('(').next().unwrap_or(l))
            .collect();
        assert_eq!(
            variants,
            [
                "Fill",
                "Gradient",
                "Border",
                "BorderTop",
                "BorderRight",
                "BorderBottom",
                "BorderLeft",
                "Shadow",
                "Shader",
                "Image",
                "Pixels"
            ],
            "the paint arms of `paint_one` must match the variants of `Paint`"
        );
    }

    /// `same_shape` compares the kinds in order, and the stops of gradients.
    #[test]
    fn same_shape_compares_kinds_and_stops() {
        use super::{same_shape, PaintItem};
        let fill = PaintItem::Fill([1, 2, 3, 4]);
        let border = PaintItem::Border { widths: [2.0; 4], color: [0; 4] };
        let gradient = |n: usize| PaintItem::Gradient { direction: 0, stops: vec![[0; 4]; n] };
        assert!(same_shape(&[fill.clone(), border.clone()], &[fill.clone(), border.clone()]));
        assert!(!same_shape(&[fill.clone(), border.clone()], &[border.clone(), fill.clone()]), "different kinds");
        assert!(!same_shape(&[fill.clone()], &[fill.clone(), border.clone()]), "different lengths");
        assert!(same_shape(&[gradient(2)], &[gradient(2)]));
        assert!(!same_shape(&[gradient(2)], &[gradient(3)]), "gradients of 2 and 3 stops");
    }

    /// `glide` goes value by value: a border's widths linearly, a fill's colour mixed.
    #[test]
    fn glide_goes_value_by_value() {
        use super::{glide, PaintItem};
        let a = [PaintItem::Border { widths: [2.0, 0.0, 2.0, 0.0], color: [0, 0, 0, 255] }, PaintItem::Fill([0; 4])];
        let b =
            [PaintItem::Border { widths: [6.0, 0.0, 6.0, 0.0], color: [255, 255, 255, 255] }, PaintItem::Fill([0; 4])];
        assert_eq!(glide(&a, &b, 0.0), a.to_vec());
        assert_eq!(glide(&a, &b, 1.0), b.to_vec());
        match &glide(&a, &b, 0.5)[0] {
            PaintItem::Border { widths, .. } => assert_eq!(widths, &[4.0, 0.0, 4.0, 0.0]),
            other => panic!("a border, got {other:?}"),
        }
        let fills = [PaintItem::Fill([0, 0, 0, 255])];
        let mid = glide(&fills, &[PaintItem::Fill([255, 255, 255, 255])], 0.5);
        assert_eq!(mid, vec![PaintItem::Fill(crate::motion::mix([0, 0, 0, 255], [255, 255, 255, 255], 0.5))]);
    }

    /// Two pictures of one path have the same shape and glide their slice; another path is another shape (#175). The fit
    /// of the target is the one the glide ends with.
    #[test]
    fn images_of_one_path_glide_their_slice() {
        use super::{glide, same_shape, PaintItem};
        use kachel_image::{Fit, State};
        let image = |path: &str, fit, slice| PaintItem::Image {
            key: kachel_image::Key::Path(path.into()),
            state: State::Failed("test".into()),
            fit,
            slice,
        };
        let a = [image("a.png", Fit::Stretch, 0.0)];
        let b = [image("a.png", Fit::Cover, 6.0)];
        assert!(same_shape(&a, &b));
        assert!(!same_shape(&a, &[image("b.png", Fit::Stretch, 0.0)]), "another path cross-fades");
        match &glide(&a, &b, 0.5)[0] {
            PaintItem::Image { slice, fit, .. } => {
                assert_eq!(*slice, 3.0);
                assert_eq!(*fit, Fit::Cover, "the fit is the target's from the start");
            }
            other => panic!("an image, got {other:?}"),
        }
    }

    /// Two pictures of pixels with one content key glide their slice; another key cross-fades, as another path does (M13).
    #[test]
    fn pictures_of_pixels_glide_by_their_key() {
        use super::{glide, same_shape, PaintItem};
        use kachel_image::{Fit, Key, State};
        let pixels = |number: u64, slice| PaintItem::Image {
            key: Key::Pixels(number),
            state: State::Failed("test".into()),
            fit: Fit::Cover,
            slice,
        };
        let a = [pixels(7, 0.0)];
        assert!(same_shape(&a, &[pixels(7, 6.0)]), "the same pixels glide");
        assert!(!same_shape(&a, &[pixels(8, 0.0)]), "other pixels cross-fade");
        let path = [PaintItem::Image {
            key: Key::Path("7".into()),
            state: State::Failed("test".into()),
            fit: Fit::Cover,
            slice: 0.0,
        }];
        assert!(!same_shape(&a, &path), "a path that looks like a key is another picture");
        match &glide(&a, &[pixels(7, 6.0)], 0.5)[0] {
            PaintItem::Image { key, slice, .. } => {
                assert_eq!(*key, Key::Pixels(7));
                assert_eq!(*slice, 3.0);
            }
            other => panic!("an image, got {other:?}"),
        }
    }

    /// The scene form of a picture: its size once it is ready, and `failed` without one (#175).
    #[test]
    fn image_json_shows_the_size_only_of_a_ready_picture() {
        use super::image_json;
        use kachel_image::{Fit, Key, State};
        let ready = State::Ready(kachel_image::decode(&tiny_png()).expect("a picture"));
        let shown = image_json(&Key::Path("ok.png".into()), &ready, Fit::Contain, 2.0);
        assert_eq!(shown["Image"]["size"], serde_json::json!([1, 1]));
        assert_eq!(shown["Image"]["fit"], "Contain");
        assert_eq!(shown["Image"]["state"], "ready");
        let failed =
            image_json(&Key::Path("gone.png".into()), &State::Failed("the file is missing".into()), Fit::Stretch, 0.0);
        assert!(failed["Image"].get("size").is_none());
        assert_eq!(failed["Image"]["state"], "failed");
    }

    /// A one-pixel PNG for the tests of this module.
    fn tiny_png() -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().expect("header").write_image_data(&[1, 2, 3]).expect("data");
        out
    }

    /// `DIRECTIONS` maps each variant of the prelude's `Direction`, in order, to the renderer's direction.
    #[test]
    fn directions_match_the_direction_enum_of_the_prelude() {
        let body = prelude_source()
            .split("pub enum Direction")
            .nth(1)
            .and_then(|rest| rest.split("\nend").next())
            .expect("the prelude declares `pub enum Direction`");
        let variants: Vec<&str> = body.lines().skip(1).map(str::trim).filter(|l| !l.is_empty()).collect();
        assert_eq!(
            variants,
            ["Up", "Down", "ToLeft", "ToRight", "ToTopLeft", "ToTopRight", "ToBottomLeft", "ToBottomRight"],
            "`DIRECTIONS` must follow the variants of `Direction`"
        );
        assert_eq!(super::DIRECTIONS, [0, 4, 6, 2, 7, 1, 5, 3]);
    }
}

#[cfg(test)]
mod shader_tests {
    use super::*;
    use kachel_render::paint::ShaderValue;
    use kachel_shader::{compile, Use};

    fn gloss() -> PaintItem {
        let text = "struct Params {\n    strength: f32,\n    tint: vec4f,\n}\n\
                    fn paint(in: Input, p: Params) -> vec4f { return p.tint * p.strength; }\n";
        PaintItem::Shader {
            file: "gloss.wgsl".into(),
            shader: Arc::new(compile(text, Use::Paint).expect("a valid shader")),
            args: vec![
                ("strength".into(), ShaderValue::Float(0.5)),
                ("tint".into(), ShaderValue::Color([255, 0, 0, 128])),
            ],
        }
    }

    /// A shader is shown with its file, its parameters by name (colours as the other paints show them) and its state.
    #[test]
    fn a_shader_is_shown_with_its_file_parameters_and_state() {
        assert_eq!(
            layer_json(&gloss()),
            json!({"Shader": {"file": "gloss.wgsl", "params": {"strength": 0.5, "tint": "#ff000080"},
                "state": "ready"}})
        );
    }

    /// Gliding between shader paints of the same file is not done yet (M7-06, #172): the new paint is shown at once.
    #[test]
    fn two_shader_paints_jump_to_the_new_one() {
        let (a, b) = (gloss(), gloss());
        assert!(same_shape(std::slice::from_ref(&a), std::slice::from_ref(&b)));
        assert_eq!(glide(std::slice::from_ref(&a), std::slice::from_ref(&b), 0.5), vec![b]);
    }

    /// Two shader paints of one file glide only when they are the same version of it: another version (another hash)
    /// jumps (M7-07, ADR 0079).
    #[test]
    fn two_versions_of_one_file_jump() {
        let other = PaintItem::Shader {
            file: "gloss.wgsl".into(),
            shader: Arc::new(
                compile(
                    "struct Params {\n    strength: f32,\n    tint: vec4f,\n}\n\
                     fn paint(in: Input, p: Params) -> vec4f { return p.tint; }\n",
                    Use::Paint,
                )
                .expect("a valid shader"),
            ),
            args: vec![
                ("strength".into(), ShaderValue::Float(0.5)),
                ("tint".into(), ShaderValue::Color([255, 0, 0, 128])),
            ],
        };
        assert!(!same_shape(std::slice::from_ref(&gloss()), std::slice::from_ref(&other)), "another version jumps");
        assert!(same_shape(std::slice::from_ref(&gloss()), std::slice::from_ref(&gloss())), "the same version glides");
    }

    /// The painter keeps the pointer it is given in logical pixels, at scale 2 too; the shader gets it as it is, and
    /// the far-away value of a pointer off the surface comes from the paint of the box (M7-07, ADR 0079).
    #[test]
    fn the_pointer_is_kept_in_logical_pixels_at_scale_2() {
        let mut fs = kachel_render::FontSystem::new();
        let mut painter = kachel_render::paint::Painter::new(&mut fs, 100, 50, 2.0, [0; 4]).expect("a surface");
        assert_eq!(painter.pointer(), None, "no pointer before a move");
        painter.set_clock(0.0, Some((12.5, 7.0)));
        assert_eq!(painter.pointer(), Some((12.5, 7.0)), "logical pixels at scale 2");
    }
}
