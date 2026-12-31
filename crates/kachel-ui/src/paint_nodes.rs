//! Paints a render tree on a surface (SPEC 10.5, ADR 0033): every node draws its paint stack, its box and its text.

use super::*;
use crate::field::{shown, shown_at};
use crate::raster::Rasters;

/// Paints the tree in order (SPEC 10.5): every built-in element paints its paint stack (`paint`), with corners of its
/// radius. A text draws its line at its bounds in its font size and weight, a button centres its label, and an error
/// node shows its line on the red background. The opacity of an element multiplies the alpha of everything it paints
/// and of its children (ADR 0033).
pub fn paint(node: &Node, painter: &mut Painter) {
    paint_with(node, painter, &mut Rasters::default());
}

/// `paint` with the rasters of the SVG pictures of the surface, which a frame keeps from the one before (M7-11).
pub(crate) fn paint_with(node: &Node, painter: &mut Painter, rasters: &mut Rasters) {
    // The root of a popup or panel surface is painted itself; the popups and panels below it are on their own surfaces
    // (#118, #120).
    if node.data.kind.is_own_surface() {
        let c = computed(node);
        want_pictures(node, painter.scale(), rasters);
        with_effect(node, painter, c.opacity, |painter, opacity| {
            paint_box(node, painter, &c, opacity, rasters);
            for child in &node.children {
                paint_at(child, painter, opacity, rasters);
            }
        });
    } else {
        paint_at(node, painter, 1.0, rasters);
    }
}

/// `paint` with the product of the opacities of the ancestors (`opacity`), the node's own included once it is applied.
fn paint_at(node: &Node, painter: &mut Painter, opacity: f32, rasters: &mut Rasters) {
    // A popup or a panel below a surface root is painted on its own surface, not in its parent (#118, #120).
    if node.data.kind.is_own_surface() {
        return;
    }
    let c = computed(node);
    let opacity = opacity * c.opacity;
    let b = node.painted;
    let s = node.paint_scale;
    want_pictures(node, painter.scale(), rasters);
    with_effect(node, painter, opacity, |painter, opacity| {
        match &node.data.kind {
            Kind::Text { text, .. } => {
                paint_box(node, painter, &c, opacity, rasters);
                // The line starts in the content box: inside the padding (left and top).
                let (x, y) = (b.x + c.padding[3] * s, b.y + c.padding[0] * s);
                let face = node.data.look.fonts.face(c.font, c.font_weight);
                let system = node.data.look.fonts.system();
                let cut = node.cut.map(|width| width * s);
                painter.text_in(
                    face,
                    system,
                    text,
                    x,
                    y,
                    c.text_size * s,
                    c.font_weight,
                    scaled(c.color, opacity),
                    cut,
                );
            }
            Kind::Box | Kind::Row | Kind::Column | Kind::Scroll { .. } => {
                paint_box(node, painter, &c, opacity, rasters)
            }
            Kind::TextField { placeholder, .. } => {
                paint_box(node, painter, &c, opacity, rasters);
                paint_field(node, painter, &c, opacity, placeholder);
            }
            Kind::Error { component, code, .. } => {
                painter.rect(b.x, b.y, b.w, b.h, 0.0, scaled(ERROR_BACKGROUND, opacity));
                centred_text(
                    painter,
                    b,
                    &error_text(component, code),
                    ERROR_TEXT_SIZE * s,
                    400,
                    scaled(WHITE, opacity),
                );
            }
            // A popup, a panel or a window returned above: it is painted on its own surface.
            Kind::Component { .. } | Kind::Popup { .. } | Kind::Panel { .. } | Kind::Window { .. } => {}
        }
        // A `Scroll` cuts its children to its box (ADR 0100, point 4): what lies outside it is not recorded.
        let clip = matches!(node.data.kind, Kind::Scroll { .. });
        if clip {
            painter.begin_clip([b.x, b.y, b.w, b.h]);
        }
        for child in &node.children {
            paint_at(child, painter, opacity, rasters);
        }
        if clip {
            painter.end_clip();
        }
        // The bar of a `Scroll` is painted over its children, outside their clip (ADR 0100, #253).
        if let Kind::Scroll { .. } = node.data.kind {
            paint_bar(node, painter, &c, opacity);
        }
    });
}

/// The width of the bar of a `Scroll` when its style sets none, in logical pixels (#253).
const BAR_WIDTH: f32 = 4.0;
/// The share of the text colour's alpha that the bar of a `Scroll` has when its style sets no colour (#253).
const BAR_ALPHA: f32 = 0.4;

/// The share of the text colour's alpha that the selection of a `TextField` has when its style sets no colour (#255).
const SELECTION_ALPHA: f32 = 0.3;

/// The text of a `TextField` (ADR 0101, #254), painted after its box: the text its state shows (`Field::text`), inside
/// its content box and clipped to it, moved left by its offset, or the placeholder at the start while the text is
/// empty. Behind the text, while the field has the focus, its selection (#255); after it the cursor. The cursor's last
/// place is the content box's end less its width, so that the clip does not cut it.
fn paint_field(node: &Node, painter: &mut Painter, c: &Computed, opacity: f32, placeholder: &str) {
    let b = node.painted;
    let s = node.paint_scale;
    let field = node.field.clone().unwrap_or_default();
    // A secret field shows a dot for each cluster (ADR 0119): the caret and the selection are placed among the dots.
    let shown = shown(&field.text, field.secret);
    let text: &str = &shown;
    let (x, y) = (b.x + c.padding[3] * s, b.y + c.padding[0] * s);
    let w = (b.w - (c.padding[1] + c.padding[3]) * s).max(0.0);
    let h = (b.h - (c.padding[0] + c.padding[2]) * s).max(0.0);
    let face = node.data.look.fonts.face(c.font, c.font_weight);
    let system = node.data.look.fonts.system();
    let size = c.text_size * s;
    painter.begin_clip([x, y, w, h]);
    // The caret stops are shaped once, for the selection and the cursor (#255); they are needed only with the focus.
    let stops = node.focused.then(|| painter.caret_stops(face, system, text, size, c.font_weight));
    let place = |byte: usize| {
        let stops = stops.as_deref().unwrap_or(&[]);
        stops.iter().find(|(at, _)| *at == byte).or(stops.last()).map_or(0.0, |&(_, at)| at)
    };
    if let (true, Some(range)) = (node.focused, field.selection()) {
        let from = x + place(shown_at(&field.text, field.secret, range.start)) - field.offset * s;
        let to = x + place(shown_at(&field.text, field.secret, range.end)) - field.offset * s;
        let color = c.selection_color.unwrap_or_else(|| {
            let [r, g, bl, a] = c.color;
            [r, g, bl, (f32::from(a) * SELECTION_ALPHA).round() as u8]
        });
        painter.rect(from, y, to - from, kachel_render::line_height(size), 0.0, scaled(color, opacity));
    }
    if text.is_empty() {
        // The placeholder defaults to the text colour at half its alpha.
        let [r, g, bl, a] = c.color;
        let default = [r, g, bl, (f32::from(a) * 0.5).round() as u8];
        let color = c.placeholder_color.unwrap_or(default);
        painter.text_in(face, system, placeholder, x, y, size, c.font_weight, scaled(color, opacity), None);
    } else {
        let shift = field.offset * s;
        painter.text_in(face, system, text, x - shift, y, size, c.font_weight, scaled(c.color, opacity), None);
    }
    if node.focused {
        let at = place(shown_at(&field.text, field.secret, field.cursor));
        let cursor_x = (x + at - field.offset * s).min(x + w - s);
        let color = c.cursor_color.unwrap_or(c.color);
        painter.rect(cursor_x, y, s, kachel_render::line_height(size), 0.0, scaled(color, opacity));
    }
    painter.end_clip();
}

/// The bar of a `Scroll` (ADR 0100, #253): its thumb, drawn with its colour and the opacity of the node, at the place
/// `bar_rect` gives. Nothing when there is no bar (`bar_width` 0 or nothing to scroll).
fn paint_bar(node: &Node, painter: &mut Painter, c: &Computed, opacity: f32) {
    let Some(bar) = bar_of(node, c) else { return };
    let [r, g, b, a] = c.color;
    let default = [r, g, b, (f32::from(a) * BAR_ALPHA).round() as u8];
    let color = c.bar_color.unwrap_or(default);
    painter.rect(bar.x, bar.y, bar.w, bar.h, bar.w.min(bar.h) / 2.0, scaled(color, opacity));
}

/// The bar of a `Scroll` in the coordinates of the surface (`painted`), or `None` when there is none (ADR 0100, #253).
/// Painting and the scene both take the bar from here.
pub(crate) fn bar_of(node: &Node, c: &Computed) -> Option<Bounds> {
    let (Kind::Scroll { horizontal }, Some(scroll)) = (&node.data.kind, node.scroll) else { return None };
    let width = c.bar_width.unwrap_or(BAR_WIDTH);
    bar_rect(node.bounds, scroll, *horizontal, width).map(|bar| on_painted(node, bar))
}

/// The area that a press on the thumb of a `Scroll` grabs (ADR 0100, point 5, #253), in the coordinates of the surface:
/// the thumb, widened across its axis to 12 px at least, towards the inside of the box (its right or bottom edge stays
/// where the thumb is). None when there is no bar.
pub(crate) fn grab_of(node: &Node, c: &Computed) -> Option<Bounds> {
    const MIN_GRAB: f32 = 12.0;
    let bar = bar_of(node, c)?;
    let Kind::Scroll { horizontal } = &node.data.kind else { return None };
    Some(if *horizontal {
        let h = bar.h.max(MIN_GRAB);
        Bounds { y: bar.y + bar.h - h, h, ..bar }
    } else {
        let w = bar.w.max(MIN_GRAB);
        Bounds { x: bar.x + bar.w - w, w, ..bar }
    })
}

/// A box of the node in logical pixels before its transforms (`bounds`) moved to where the node paints it (`painted`):
/// the transforms of the node are a scale and a move, so the box keeps its place in the scale of the painted box.
pub(crate) fn on_painted(node: &Node, r: Bounds) -> Bounds {
    let (b, p) = (node.bounds, node.painted);
    let kx = if b.w > 0.0 { p.w / b.w } else { 1.0 };
    let ky = if b.h > 0.0 { p.h / b.h } else { 1.0 };
    Bounds { x: p.x + (r.x - b.x) * kx, y: p.y + (r.y - b.y) * ky, w: r.w * kx, h: r.h * ky }
}

/// The effect of `node` as it is shown now (#174): the one the motion shows while its stack runs, else the effect of
/// its effective props in its state.
fn effect_of(node: &Node) -> Option<paint::EffectItem> {
    if let Some(shown) = &node.effect_shown {
        return Some(shown.clone());
    }
    let state = State::of(node);
    paint::effect_item(&style::effective_props(&node.data.look, state)).cloned()
}

/// Paints `body` of `node` (its box, its text and its children) inside the effect of the node, if it has one (#174).
/// The body is recorded at opacity 1: the effect is drawn with `opacity`, the product of the opacities of the node and
/// its ancestors. An element with an effect and an empty box records nothing. Without an effect `body` gets `opacity`.
fn with_effect(node: &Node, painter: &mut Painter, opacity: f32, body: impl FnOnce(&mut Painter, f32)) {
    let Some(item) = effect_of(node) else {
        return body(painter, opacity);
    };
    let b = node.painted;
    if b.w <= 0.0 || b.h <= 0.0 {
        return;
    }
    painter.begin_effect([b.x, b.y, b.w, b.h], item.margin);
    body(painter, 1.0);
    // The inputs of the effect's shader, as a box's shader paint gets them (M7-07, ADR 0079).
    let time = if item.shader.reads_time { painter.time() } else { 0.0 };
    let pointer = match painter.pointer() {
        Some((x, y)) if item.shader.reads_pointer => [x - b.x, y - b.y],
        _ if item.shader.reads_pointer => [-10000.0, -10000.0],
        _ => [0.0, 0.0],
    };
    painter.end_effect(item.shader.clone(), &item.args, opacity, time, pointer);
}

/// The paint stack of `node` in its state (M6, ADR 0076): with a `hover` or `pressed` block, the paint of the props its
/// active blocks lay over its own, else the stack it was built with.
pub(crate) fn paint_of(node: &Node) -> Cow<'_, [PaintItem]> {
    if !node.data.look.blocks.iter().any(|(kind, _)| {
        matches!(kind, style::ModifierKind::Hover | style::ModifierKind::Focused | style::ModifierKind::Pressed)
    }) {
        return Cow::Borrowed(paint::paint_slice(&node.data.look.props));
    }
    let state = State::of(node);
    Cow::Owned(paint::of_props(&style::effective_props(&node.data.look, state)))
}

/// Notes how large the pictures of `node` are shown (ADR 0091), in every state of the node: the picture of a `hover` block is
/// read before the pointer comes. It is called for every node of the frame, also for one that draws nothing: it may wait for its
/// picture to begin its `starting` glide.
fn want_pictures(node: &Node, device: f32, rasters: &mut Rasters) {
    let (w, h) = (node.painted.w, node.painted.h);
    let look = &node.data.look;
    let stacks = std::iter::once(&look.props).chain(look.blocks.iter().map(|(_, props)| props));
    for item in stacks.flat_map(|props| paint::paint_slice(props)) {
        if let PaintItem::Image { key: kachel_image::Key::Path(path), state, slice, .. } = item {
            let shown = kachel_image::Need { width: w * device, height: h * device };
            rasters.want(path, state, if *slice > 0.0 { kachel_image::Need::WHOLE } else { shown });
        }
    }
}

/// Paints the box of `node`: its paint stack (M6, ADR 0076), drawn in order from the first paint to the last. A stack that
/// runs (M6-07) is drawn as its motion shows it.
fn paint_box(node: &Node, painter: &mut Painter, c: &Computed, opacity: f32, rasters: &mut Rasters) {
    let b = node.painted;
    let s = node.paint_scale;
    let rect = [b.x, b.y, b.w, b.h];
    // A stack that runs (M6-07) is drawn as the motion shows it, each layer with its alpha; else the stack of the node.
    let own = paint_of(node);
    let layers: Vec<(&PaintItem, f32)> = match &node.paint_shown {
        Some(shown) => shown.iter().map(|(item, alpha)| (item, *alpha)).collect(),
        None => own.iter().map(|item| (item, 1.0)).collect(),
    };
    for (item, alpha) in layers {
        let opacity = opacity * alpha;
        match item {
            PaintItem::Fill(color) => painter.rect(b.x, b.y, b.w, b.h, c.radius * s, scaled(*color, opacity)),
            PaintItem::Gradient { direction, stops } => match stops.as_slice() {
                [] => {}
                [only] => painter.rect(b.x, b.y, b.w, b.h, c.radius * s, scaled(*only, opacity)),
                _ => {
                    let last = (stops.len() - 1) as f32;
                    let stops: Vec<(f32, [u8; 4])> =
                        stops.iter().enumerate().map(|(i, color)| (i as f32 / last, scaled(*color, opacity))).collect();
                    painter.gradient(rect, c.radius * s, *direction, &stops);
                }
            },
            PaintItem::Border { widths, color } => {
                if widths.iter().any(|width| *width > 0.0) {
                    painter.border(rect, c.radius * s, widths.map(|width| width * s), scaled(*color, opacity));
                }
            }
            PaintItem::Shadow { x, y, blur, spread, color } => {
                painter.shadow(rect, c.radius * s, [x * s, y * s], blur * s, spread * s, scaled(*color, opacity));
            }
            PaintItem::Shader { shader, args, .. } => {
                // Only a shader that reads `in.time` or `in.pointer` gets them; the others get 0 (M7-07, ADR 0079).
                let time = if shader.reads_time { painter.time() } else { 0.0 };
                let pointer = match painter.pointer() {
                    Some((x, y)) if shader.reads_pointer => [x - b.x, y - b.y],
                    _ if shader.reads_pointer => [-10000.0, -10000.0],
                    _ => [0.0, 0.0],
                };
                painter.shader(rect, c.radius * s, shader.clone(), args, opacity, time, pointer);
            }
            // A picture that is ready is drawn in the box, its slice and radius scaled as the box is (#175); a picture
            // that failed draws nothing.
            PaintItem::Image { state, fit, slice, .. } => {
                if let kachel_image::State::Ready(source) = state {
                    // `unit` is the picture pixels per pixel of the scaled slice: a slice is the same pixels of a PNG
                    // at every scale of the element. An SVG is rastered at the device scale (M7-11), and its `unit`
                    // comes from the raster, so one kept from before a glide of the scale still cuts its slices right.
                    let device = painter.scale();
                    let drawn = match source {
                        kachel_image::Source::Raster(picture) => {
                            Some((picture.clone(), if s > 0.0 { 1.0 / s } else { 1.0 }))
                        }
                        kachel_image::Source::Vector(vector) => {
                            rasters.of(&node.ident, vector, rect, *fit, *slice, device, s).map(|p| {
                                // Without a slice `unit` is not read, and it stays the device scale.
                                let unit = if *slice > 0.0 { p.width as f32 / (vector.width * s) } else { device };
                                (p, unit)
                            })
                        }
                    };
                    if let Some((picture, unit)) = drawn {
                        painter.image(rect, c.radius * s, picture, *fit, slice * s, unit, opacity);
                    }
                }
            }
        }
    }
}

/// A color with its alpha multiplied by `opacity`.
fn scaled(color: [u8; 4], opacity: f32) -> [u8; 4] {
    let [r, g, b, a] = color;
    [r, g, b, (f32::from(a) * opacity).round() as u8]
}

/// Draws `text` centred in the box `b`, at a font size and weight.
fn centred_text(painter: &mut Painter, b: Bounds, text: &str, size: f32, weight: i64, color: [u8; 4]) {
    let (w, h) = painter.measure(text, size, weight);
    painter.text(text, b.x + (b.w - w) / 2.0, b.y + (b.h - h) / 2.0, size, weight, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::resolve;
    use crate::look::{Look, Plain, Props};
    use crate::paint::EffectItem;
    use crate::{Bounds, Handlers, NodeData, Scrolled};
    use kachel_image::{Fit, State};
    use kachel_render::paint::{Command, DrawList};
    use kachel_shader::{compile, Use};

    /// A box at `[x, y, w, h]` with the props `props`, and the children `children`, laid out as the tree lays them out
    /// (its style is folded) and painted there.
    fn boxed(ident: &str, [x, y, w, h]: [f32; 4], props: Props, children: Vec<Node>) -> Node {
        let look = Look { props, ..Look::default() };
        let data = Arc::new(NodeData { kind: Kind::Box, look, id: None, handlers: Handlers::default() });
        let mut node = Node::new(Arc::from(ident), data, children);
        resolve(&mut node, style::Inherit::default());
        node.painted = Bounds { x, y, w, h };
        node.bounds = node.painted;
        node
    }

    fn fill(color: [u8; 4]) -> Props {
        vec![("paint", Plain::Paint(vec![PaintItem::Fill(color)]))]
    }

    /// The identity effect file, compiled as an effect, with a margin of 2 logical pixels.
    fn identity_effect() -> EffectItem {
        let shader = compile("fn effect(in: Input) -> vec4f {\n    return content(in.pos);\n}\n", Use::Effect)
            .expect("a valid effect");
        EffectItem { file: "fx.wgsl".into(), shader: Arc::new(shader), args: Vec::new(), margin: 2.0 }
    }

    /// The list the tree `node` paints on a 100 x 100 surface.
    fn painted(node: &Node) -> DrawList {
        let mut fs = kachel_render::font_system();
        let mut painter = Painter::new(&mut fs, 100, 100, 1.0, [0; 4]).expect("a surface");
        paint(node, &mut painter);
        painter.finish()
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];

    /// A tree without effects records the commands its paints give, in paint order: the parent's box, then the child's.
    #[test]
    fn a_tree_without_effects_records_its_paints_in_order() {
        let child = boxed("0/0", [12.0, 22.0, 10.0, 10.0], fill(GREEN), vec![]);
        let root = boxed("0", [10.0, 20.0, 30.0, 40.0], fill(RED), vec![child]);
        assert_eq!(
            painted(&root).commands,
            vec![
                Command::Rect { rect: [10.0, 20.0, 30.0, 40.0], radius: 0.0, color: RED },
                Command::Rect { rect: [12.0, 22.0, 10.0, 10.0], radius: 0.0, color: GREEN },
            ]
        );
    }

    /// An element with an effect records its box and children as the content of an effect over its box and margin.
    #[test]
    fn an_effect_records_the_box_and_the_children_as_its_content() {
        let child = boxed("0/0", [12.0, 22.0, 10.0, 10.0], fill(GREEN), vec![]);
        let mut root = boxed("0", [10.0, 20.0, 30.0, 40.0], fill(RED), vec![child]);
        root.effect_shown = Some(identity_effect());
        let list = painted(&root);
        let [Command::Effect { layer, rect, margin, opacity, .. }] = list.commands.as_slice() else {
            panic!("one effect is recorded: {:?}", list.commands);
        };
        assert_eq!((rect, margin, opacity), (&[10.0, 20.0, 30.0, 40.0], &2.0, &1.0));
        assert_eq!(
            (layer.list.origin, layer.list.width, layer.list.height),
            ([8, 18], 34, 44),
            "the box and its margin"
        );
        assert_eq!(
            layer.list.commands,
            vec![
                Command::Rect { rect: [10.0, 20.0, 30.0, 40.0], radius: 0.0, color: RED },
                Command::Rect { rect: [12.0, 22.0, 10.0, 10.0], radius: 0.0, color: GREEN },
            ],
            "the children are at opacity 1 inside the effect"
        );
    }

    /// The effect is drawn with the opacity of its ancestors: the product goes to the effect, not to its content.
    #[test]
    fn the_effect_takes_the_opacity_of_its_ancestors() {
        let mut root = boxed("0", [0.0, 0.0, 50.0, 50.0], fill(RED), vec![]);
        root.effect_shown = Some(identity_effect());
        let parent = boxed("0", [0.0, 0.0, 60.0, 60.0], vec![("opacity", Plain::Float(0.5))], vec![root]);
        let list = painted(&parent);
        let [Command::Effect { layer, opacity, .. }] = list.commands.as_slice() else {
            panic!("one effect is recorded: {:?}", list.commands);
        };
        assert_eq!(opacity, &0.5, "the opacity of the ancestor, the element's own being 1");
        assert_eq!(layer.list.commands, vec![Command::Rect { rect: [0.0, 0.0, 50.0, 50.0], radius: 0.0, color: RED }]);
    }

    /// An element with an effect and an empty box records nothing, its children included.
    #[test]
    fn an_effect_of_an_empty_box_records_nothing() {
        let child = boxed("0/0", [0.0, 0.0, 10.0, 10.0], fill(GREEN), vec![]);
        let mut root = boxed("0", [10.0, 20.0, 0.0, 40.0], fill(RED), vec![child]);
        root.effect_shown = Some(identity_effect());
        assert!(painted(&root).commands.is_empty());
    }

    /// A picture of 2 x 2 pixels, ready for an `Image` paint.
    fn raster() -> Arc<kachel_image::Picture> {
        Arc::new(kachel_image::Picture {
            width: 2,
            height: 2,
            full: (2, 2),
            pixels: vec![255; 16],
            hash: 42,
            mips: Vec::new(),
        })
    }

    fn picture() -> kachel_image::Source {
        kachel_image::Source::Raster(raster())
    }

    fn image(state: State, fit: Fit, slice: f32) -> Props {
        vec![(
            "paint",
            Plain::Paint(vec![PaintItem::Image { key: kachel_image::Key::Path("a.png".into()), state, fit, slice }]),
        )]
    }

    /// An `Image` paint of a ready picture is drawn in the box with its fit, its slice and its radius.
    #[test]
    fn an_image_is_drawn_as_its_picture_in_its_box() {
        let root = boxed("0", [10.0, 20.0, 30.0, 40.0], image(State::Ready(picture()), Fit::Contain, 2.0), vec![]);
        assert_eq!(
            painted(&root).commands,
            vec![Command::Image {
                rect: [10.0, 20.0, 30.0, 40.0],
                radius: 0.0,
                picture: raster(),
                fit: Fit::Contain,
                slice: 2.0,
                unit: 1.0,
                opacity: 1.0,
            }]
        );
    }

    /// An SVG of a red square of 10 x 10 units, the whole picture.
    const SQUARE_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;

    /// An SVG picture is rastered at the device size: on a surface of scale 2, a box of 30 x 40 logical pixels is a
    /// raster of 60 x 80 pixels, drawn with `unit` 2 (M7-11). A PNG is drawn at its own pixels, with `unit` 1.
    #[test]
    fn an_svg_picture_is_rastered_at_the_device_size() {
        let svg = kachel_image::decode(SQUARE_SVG).expect("an SVG");
        let root = boxed("0", [10.0, 20.0, 30.0, 40.0], image(State::Ready(svg), Fit::Stretch, 0.0), vec![]);
        let mut fs = kachel_render::font_system();
        let mut painter = Painter::new(&mut fs, 100, 100, 2.0, [0; 4]).expect("a surface");
        paint(&root, &mut painter);
        let list = painter.finish();
        let [Command::Image { picture, unit, .. }] = list.commands.as_slice() else {
            panic!("one picture is drawn: {:?}", list.commands);
        };
        assert_eq!((picture.width, picture.height), (60, 80));
        assert_eq!(*unit, 2.0);
    }

    /// A slice drawn from a raster kept from the frame before, at the element's old scale: the picture pixels per slice
    /// pixel come from the raster itself, its width over the natural width times the element's scale (M7-11). Here the
    /// element glides from scale 1 to scale 2 and keeps its raster of 10 px; the corners of 2 natural units are then 2 px
    /// of the raster, drawn as 4 logical pixels.
    #[test]
    fn a_slice_of_a_kept_raster_takes_its_units_from_the_raster() {
        let svg = kachel_image::decode(SQUARE_SVG).expect("an SVG");
        let mut rasters = Rasters::default();
        let mut fs = kachel_render::font_system();
        let mut root = boxed("0", [10.0, 20.0, 10.0, 10.0], image(State::Ready(svg), Fit::Stretch, 2.0), vec![]);
        let mut painter = Painter::new(&mut fs, 100, 100, 1.0, [0; 4]).expect("a surface");
        paint_with(&root, &mut painter, &mut rasters);
        rasters.finish_frame();
        root.paint_scale = 2.0;
        root.painted = Bounds { x: 10.0, y: 20.0, w: 10.5, h: 10.5 };
        root.bounds = root.painted;
        let mut painter = Painter::new(&mut fs, 100, 100, 1.0, [0; 4]).expect("a surface");
        paint_with(&root, &mut painter, &mut rasters);
        let list = painter.finish();
        let [Command::Image { picture, slice, unit, .. }] = list.commands.as_slice() else {
            panic!("one picture is drawn: {:?}", list.commands);
        };
        assert_eq!(picture.width, 10, "the raster of the old scale is kept while the box glides");
        assert_eq!(*slice, 4.0, "the corners are the slice times the element's scale");
        assert_eq!(*unit, 0.5, "10 px of raster over 10 natural units at scale 2");
    }

    /// A picture that failed draws nothing: the box is painted without it.
    #[test]
    fn a_failed_picture_draws_nothing() {
        let root =
            boxed("0", [10.0, 20.0, 30.0, 40.0], image(State::Failed("broken".into()), Fit::Stretch, 0.0), vec![]);
        assert!(painted(&root).commands.is_empty());
    }

    /// The slice of an image is scaled on the surface by the element's scale, as the other lengths of its box are. In the
    /// picture it stays the same pixels: `slice * unit` is the 2 pixels of the property.
    #[test]
    fn the_slice_of_an_image_is_scaled_by_the_element() {
        let mut root = boxed("0", [0.0, 0.0, 30.0, 40.0], image(State::Ready(picture()), Fit::Stretch, 2.0), vec![]);
        root.paint_scale = 2.0;
        let commands = painted(&root).commands;
        let [Command::Image { slice, unit, .. }] = commands.as_slice() else {
            panic!("one image is recorded: {commands:?}");
        };
        assert_eq!((*slice, *slice * *unit), (4.0, 2.0));
    }

    /// A focused `TextField` draws its caret: a 1 px line of the line's height, at the place of its cursor in the text and
    /// in its colour (ADR 0101, #254). Without the focus there is none.
    #[test]
    fn a_focused_text_field_draws_its_caret_at_the_cursor() {
        let field = |focused: bool| {
            let data = Arc::new(NodeData {
                kind: Kind::TextField {
                    text: "ab".into(),
                    placeholder: String::new(),
                    autofocus: false,
                    secret: false,
                },
                look: Look::default(),
                id: None,
                handlers: Handlers::default(),
            });
            let mut node = Node::new(Arc::from("0"), data, Vec::new());
            node.bounds = Bounds { x: 10.0, y: 20.0, w: 200.0, h: 30.0 };
            node.painted = node.bounds;
            let computed = Computed { text_size: 16.0, padding: [5.0; 4], color: RED, ..style::NONE };
            node.folded = Some(style::Folded { computed, inherited: Vec::new(), inherit: style::Inherit::default() });
            node.field =
                Some(Field { text: "ab".into(), cursor: 2, anchor: 2, offset: 0.0, pending: false, secret: false });
            node.focused = focused;
            node
        };
        let carets = |commands: &[Command]| -> Vec<[f32; 4]> {
            commands
                .iter()
                .filter_map(|c| match c {
                    Command::Rect { rect, color, .. } if rect[2] == 1.0 && *color == RED => Some(*rect),
                    _ => None,
                })
                .collect()
        };
        assert!(carets(&painted(&field(false)).commands).is_empty(), "no focus, no caret");
        let width = kachel_render::text_size(&mut kachel_render::font_system(), "ab", 16.0, 400).0;
        assert_eq!(carets(&painted(&field(true)).commands), vec![[15.0 + width, 25.0, 1.0, 20.0]]);
    }

    /// A `TextField` paints the text its state shows, not the program's text: the caret is at the place of the cursor
    /// in the shown text (ADR 0101, points 4 and 5, #254).
    #[test]
    fn a_text_field_paints_the_text_its_state_shows() {
        let data = Arc::new(NodeData {
            kind: Kind::TextField { text: "ab".into(), placeholder: String::new(), autofocus: false, secret: false },
            look: Look::default(),
            id: None,
            handlers: Handlers::default(),
        });
        let mut node = Node::new(Arc::from("0"), data, Vec::new());
        node.bounds = Bounds { x: 10.0, y: 20.0, w: 200.0, h: 30.0 };
        node.painted = node.bounds;
        let computed = Computed { text_size: 16.0, padding: [5.0; 4], color: RED, ..style::NONE };
        node.folded = Some(style::Folded { computed, inherited: Vec::new(), inherit: style::Inherit::default() });
        node.field =
            Some(Field { text: "abc".into(), cursor: 3, anchor: 3, offset: 0.0, pending: true, secret: false });
        node.focused = true;
        let carets: Vec<[f32; 4]> = painted(&node)
            .commands
            .iter()
            .filter_map(|c| match c {
                Command::Rect { rect, color, .. } if rect[2] == 1.0 && *color == RED => Some(*rect),
                _ => None,
            })
            .collect();
        let width = kachel_render::text_size(&mut kachel_render::font_system(), "abc", 16.0, 400).0;
        assert_eq!(carets, vec![[15.0 + width, 25.0, 1.0, 20.0]], "the caret is at the end of the shown text");
    }

    /// A secret `TextField` paints one dot for each character of its text and not the text; its caret is at the place of
    /// the cursor among the dots (ADR 0119, point 2).
    #[test]
    fn a_secret_text_field_paints_dots_and_its_caret_among_them() {
        let data = Arc::new(NodeData {
            kind: Kind::TextField { text: "abc".into(), placeholder: String::new(), autofocus: false, secret: true },
            look: Look::default(),
            id: None,
            handlers: Handlers::default(),
        });
        let mut node = Node::new(Arc::from("0"), data, Vec::new());
        node.bounds = Bounds { x: 10.0, y: 20.0, w: 200.0, h: 30.0 };
        node.painted = node.bounds;
        let computed = Computed { text_size: 16.0, padding: [5.0; 4], color: RED, ..style::NONE };
        node.folded = Some(style::Folded { computed, inherited: Vec::new(), inherit: style::Inherit::default() });
        node.field =
            Some(Field { text: "abc".into(), cursor: 2, anchor: 2, offset: 0.0, pending: false, secret: true });
        node.focused = true;
        let commands = painted(&node).commands;
        let texts: Vec<String> = commands
            .iter()
            .filter_map(|c| match c {
                Command::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec![crate::field::DOT.repeat(3)], "three dots, not the text");
        let carets: Vec<[f32; 4]> = commands
            .iter()
            .filter_map(|c| match c {
                Command::Rect { rect, color, .. } if rect[2] == 1.0 && *color == RED => Some(*rect),
                _ => None,
            })
            .collect();
        let width =
            kachel_render::text_size(&mut kachel_render::font_system(), &crate::field::DOT.repeat(2), 16.0, 400).0;
        assert_eq!(carets, vec![[15.0 + width, 25.0, 1.0, 20.0]], "behind two of the dots");
    }

    /// A selection of a focused `TextField` is a rectangle behind the text, from the place of its start to the place of
    /// its end, in the text colour at 30 % of its alpha; `selection_color` replaces that colour, and without the focus
    /// there is none (ADR 0101, #255, point 7).
    #[test]
    fn a_selection_paints_a_rectangle_behind_the_text() {
        let field = |focused: bool, selection_color: Option<[u8; 4]>| {
            let data = Arc::new(NodeData {
                kind: Kind::TextField {
                    text: "abc".into(),
                    placeholder: String::new(),
                    autofocus: false,
                    secret: false,
                },
                look: Look::default(),
                id: None,
                handlers: Handlers::default(),
            });
            let mut node = Node::new(Arc::from("0"), data, Vec::new());
            node.bounds = Bounds { x: 10.0, y: 20.0, w: 200.0, h: 30.0 };
            node.painted = node.bounds;
            let computed = Computed { text_size: 16.0, padding: [5.0; 4], color: RED, selection_color, ..style::NONE };
            node.folded = Some(style::Folded { computed, inherited: Vec::new(), inherit: style::Inherit::default() });
            node.field =
                Some(Field { text: "abc".into(), cursor: 2, anchor: 0, offset: 0.0, pending: false, secret: false });
            node.focused = focused;
            node
        };
        let selections = |node: &Node| -> Vec<(usize, [f32; 4], [u8; 4])> {
            let commands = painted(node).commands;
            let text = commands.iter().position(|c| matches!(c, Command::Text { .. })).expect("the text is painted");
            commands
                .iter()
                .enumerate()
                .filter_map(|(i, c)| match c {
                    Command::Rect { rect, color, .. } if rect[2] != 1.0 && i < text => Some((i, *rect, *color)),
                    _ => None,
                })
                .collect()
        };
        let width = kachel_render::text_size(&mut kachel_render::font_system(), "ab", 16.0, 400).0;
        let shown = selections(&field(true, None));
        assert_eq!(shown.len(), 1, "one selection, before the text: {shown:?}");
        let (_, rect, color) = shown[0];
        assert_eq!(color, [255, 0, 0, 77], "the text colour at 30 % of its alpha");
        assert!((rect[0] - 15.0).abs() < 0.01 && (rect[2] - width).abs() < 0.01, "from the start to the end: {rect:?}");
        assert_eq!(selections(&field(true, Some([0, 255, 0, 128])))[0].2, [0, 255, 0, 128], "selection_color");
        assert!(selections(&field(false, None)).is_empty(), "no focus, no selection");
    }

    /// An image takes the opacity of its ancestors, as the other paints do.
    #[test]
    fn an_image_takes_the_opacity_of_its_ancestors() {
        let root = boxed("0", [0.0, 0.0, 30.0, 40.0], image(State::Ready(picture()), Fit::Stretch, 0.0), vec![]);
        let parent = boxed("0", [0.0, 0.0, 60.0, 60.0], vec![("opacity", Plain::Float(0.5))], vec![root]);
        let commands = painted(&parent).commands;
        let [Command::Image { opacity, .. }] = commands.as_slice() else {
            panic!("one image is recorded: {commands:?}");
        };
        assert_eq!(*opacity, 0.5);
    }

    /// A `Scroll` at `[x, y, w, h]` that scrolls by `scroll` (visible and content), with the children `children`.
    fn scrolled(ident: &str, [x, y, w, h]: [f32; 4], scroll: Scrolled, children: Vec<Node>) -> Node {
        let data = Arc::new(NodeData {
            kind: Kind::Scroll { horizontal: false },
            look: Look::default(),
            id: None,
            handlers: Handlers::default(),
        });
        let mut node = Node::new(Arc::from(ident), data, children);
        resolve(&mut node, style::Inherit::default());
        node.painted = Bounds { x, y, w, h };
        node.bounds = node.painted;
        node.scroll = Some(scroll);
        node
    }

    /// The bar of a `Scroll` is painted after its children, in the default colour (the text colour at 40 % alpha), and
    /// inside the clip of its box (ADR 0100, #253): the child's box comes first, then the bar.
    #[test]
    fn a_scroll_paints_its_bar_after_its_children() {
        let child = boxed("0/0", [10.0, 20.0, 100.0, 50.0], fill(GREEN), vec![]);
        let scroll = Scrolled { offset: 0.0, visible: 200.0, content: 400.0 };
        let root = scrolled("0", [10.0, 20.0, 100.0, 200.0], scroll, vec![child]);
        let bar = [104.0, 22.0, 4.0, 98.0];
        let faint_white = [255, 255, 255, 102];
        assert_eq!(
            painted(&root).commands,
            vec![
                Command::Clip { rect: Some([10.0, 20.0, 100.0, 200.0]) },
                Command::Rect { rect: [10.0, 20.0, 100.0, 50.0], radius: 0.0, color: GREEN },
                Command::Clip { rect: None },
                Command::Rect { rect: bar, radius: 2.0, color: faint_white },
            ]
        );
    }

    /// A bar of width 0 is not painted, and nothing is painted for a `Scroll` with nothing to scroll.
    #[test]
    fn a_bar_of_width_0_or_nothing_to_scroll_is_not_painted() {
        let mut root =
            scrolled("0", [10.0, 20.0, 100.0, 200.0], Scrolled { offset: 0.0, visible: 200.0, content: 400.0 }, vec![]);
        root.folded.as_mut().expect("a folded style").computed.bar_width = Some(0.0);
        assert!(!has_rect(&painted(&root)), "a bar of width 0 is not painted");
        let still =
            scrolled("0", [10.0, 20.0, 100.0, 200.0], Scrolled { offset: 0.0, visible: 200.0, content: 200.0 }, vec![]);
        assert!(!has_rect(&painted(&still)), "a Scroll with nothing to scroll has no bar");
    }

    /// A bar that lies wholly outside the clip of an outer `Scroll` is not recorded (ADR 0100, point 4): the inner
    /// `Scroll` sits beside the outer box, and its bar with it.
    #[test]
    fn a_bar_wholly_outside_an_outer_scroll_is_not_recorded() {
        let inner_scroll = Scrolled { offset: 0.0, visible: 200.0, content: 400.0 };
        let inner = scrolled("0/0", [100.0, 0.0, 100.0, 200.0], inner_scroll, vec![]);
        let outer_scroll = Scrolled { offset: 0.0, visible: 50.0, content: 50.0 };
        let outer = scrolled("0", [0.0, 0.0, 50.0, 50.0], outer_scroll, vec![inner]);
        assert!(!has_rect(&painted(&outer)), "the bar outside the outer clip is not recorded");
    }

    /// Whether the list records a filled rectangle (a box or a bar).
    fn has_rect(list: &DrawList) -> bool {
        list.commands.iter().any(|command| matches!(command, Command::Rect { .. }))
    }
}
