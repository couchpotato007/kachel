//! Paints a render tree on a surface (SPEC 10.5, ADR 0033): every node draws its paint stack, its box and its text.

use super::*;

/// Paints the tree in order (SPEC 10.5): every built-in element paints its paint stack (`paint`), with corners of its
/// radius. A text draws its line at its bounds in its font size and weight, a button centres its label, and an error
/// node shows its line on the red background. The opacity of an element multiplies the alpha of everything it paints
/// and of its children (ADR 0033).
pub fn paint(node: &Node, painter: &mut Painter) {
    // The root of a popup or panel surface is painted itself; the popups and panels below it are on their own surfaces
    // (#118, #120).
    if node.data.kind.is_own_surface() {
        let c = computed(node);
        paint_box(node, painter, &c, c.opacity);
        for child in &node.children {
            paint_at(child, painter, c.opacity);
        }
    } else {
        paint_at(node, painter, 1.0);
    }
}

/// `paint` with the product of the opacities of the ancestors (`opacity`), the node's own included once it is applied.
fn paint_at(node: &Node, painter: &mut Painter, opacity: f32) {
    // A popup or a panel below a surface root is painted on its own surface, not in its parent (#118, #120).
    if node.data.kind.is_own_surface() {
        return;
    }
    let c = computed(node);
    let opacity = opacity * c.opacity;
    let b = node.painted;
    let s = node.paint_scale;
    match &node.data.kind {
        Kind::Text { text, .. } => {
            paint_box(node, painter, &c, opacity);
            // The line starts in the content box: inside the padding (left and top).
            let (x, y) = (b.x + c.padding[3] * s, b.y + c.padding[0] * s);
            painter.text(text, x, y, c.text_size * s, c.font_weight, scaled(c.color, opacity));
        }
        Kind::Box | Kind::Row | Kind::Column => paint_box(node, painter, &c, opacity),
        Kind::Error { component, code, .. } => {
            painter.rect(b.x, b.y, b.w, b.h, 0.0, scaled(ERROR_BACKGROUND, opacity));
            centred_text(painter, b, &error_text(component, code), ERROR_TEXT_SIZE * s, 400, scaled(WHITE, opacity));
        }
        // A popup returned above: it is painted on its own surface.
        Kind::Component { .. } | Kind::Popup { .. } | Kind::Panel { .. } => {}
    }
    for child in &node.children {
        paint_at(child, painter, opacity);
    }
}

/// The paint stack of `node` in its state (M6, ADR 0076): with a `hover` or `pressed` block, the paint of the props its
/// active blocks lay over its own, else the stack it was built with.
pub(crate) fn paint_of(node: &Node) -> Cow<'_, [PaintItem]> {
    if !node
        .data
        .look
        .blocks
        .iter()
        .any(|(kind, _)| matches!(kind, style::ModifierKind::Hover | style::ModifierKind::Pressed))
    {
        return Cow::Borrowed(paint::paint_slice(&node.data.look.props));
    }
    let state = State { hovered: node.hovered, pressed: node.pressed, ..State::default() };
    Cow::Owned(paint::of_props(&style::effective_props(&node.data.look, state)))
}

/// Paints the box of `node`: its paint stack (M6, ADR 0076), drawn in order from the first paint to the last. A stack that
/// runs (M6-07) is drawn as its motion shows it.
fn paint_box(node: &Node, painter: &mut Painter, c: &Computed, opacity: f32) {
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
