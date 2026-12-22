//! The props of the built-in elements (SPEC 10.1): the one table that sema, lowering and the UI read. The look of an element
//! (padding, spacing, background, radius, colors, text size, alignment) is not a prop: it is the `style` list (ADR 0033).

use crate::types::Ty;
use crate::ElementRef;

/// The type of a prop (SPEC 10.1). `Handler` is `fn() -> ()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropTy {
    Str,
    Bool,
    Length,
    Handler,
    /// `fn({key, text, ctrl, alt, shift, super}) -> bool`: a key handler, `true` when it handled the key (#115).
    KeyHandler,
    /// `fn(bool) -> ()`: a hover handler, called with `true` when the pointer enters the node and `false` when it leaves (#117).
    HoverHandler,
    /// `[Style]`: the utilities of the `style` property, a list of the type `Style` of `kachel/style` (ADR 0033).
    Styles,
    /// A prelude enum by name (`Placement`, `Align`), a value of it (#118).
    Enum(&'static str),
}

/// How a prop is filled in when it is left out (SPEC 10.1). A value is the default of the prop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PropFill {
    /// Sema reports a missing one (E0305).
    Required,
    /// Left out of the element.
    Optional,
    Bool(bool),
    /// The empty list (`style`).
    EmptyArray,
    /// A variant of a prelude enum without payload, by name (`Below`, `Center`) (#118).
    Variant(&'static str),
    /// A `Length` literal in logical pixels (`0px`) (#118).
    Pixels(f64),
}

/// One prop of a built-in element: its name, its type and how it is filled in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PropSpec {
    pub name: &'static str,
    pub ty: PropTy,
    pub fill: PropFill,
}

/// The props of `Text`, in declaration order. Every built-in element takes `id` last: an optional string that names the node for
/// the inspector (#121); it changes neither layout nor paint.
static TEXT_PROPS: [PropSpec; 7] = [
    PropSpec { name: "text", ty: PropTy::Str, fill: PropFill::Required },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The props of `Button`, in declaration order.
static BUTTON_PROPS: [PropSpec; 9] = [
    PropSpec { name: "text", ty: PropTy::Str, fill: PropFill::Required },
    PropSpec { name: "active", ty: PropTy::Bool, fill: PropFill::Bool(false) },
    PropSpec { name: "on_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The props of `Row`, `Column` and `Box`, in declaration order.
static CONTAINER_PROPS: [PropSpec; 6] = [
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The props of `Popup`, in declaration order (#118). Its children are its content, not a prop.
static POPUP_PROPS: [PropSpec; 10] = [
    PropSpec { name: "placement", ty: PropTy::Enum("Placement"), fill: PropFill::Variant("Below") },
    PropSpec { name: "align", ty: PropTy::Enum("Align"), fill: PropFill::Variant("Center") },
    PropSpec { name: "offset", ty: PropTy::Length, fill: PropFill::Pixels(0.0) },
    PropSpec { name: "on_dismiss", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The props of `Panel`, in declaration order (#120, `on_dismiss` in #125). Its children are its content, not a prop. A panel is open while it is
/// rendered, on the output of the surface that holds it.
static PANEL_PROPS: [PropSpec; 11] = [
    PropSpec { name: "position", ty: PropTy::Enum("Position"), fill: PropFill::Variant("TopCenter") },
    PropSpec { name: "margin", ty: PropTy::Length, fill: PropFill::Pixels(0.0) },
    PropSpec { name: "keyboard", ty: PropTy::Enum("Keyboard"), fill: PropFill::Variant("OnDemand") },
    PropSpec { name: "exclusive_zone", ty: PropTy::Length, fill: PropFill::Pixels(0.0) },
    PropSpec { name: "on_dismiss", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "on_hover", ty: PropTy::HoverHandler, fill: PropFill::Optional },
    PropSpec { name: "on_key", ty: PropTy::KeyHandler, fill: PropFill::Optional },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "id", ty: PropTy::Str, fill: PropFill::Optional },
];

/// The props of a built-in element (SPEC 10.1) in declaration order, `width` and `height` (optional) included. A
/// component has no built-in props here, so it gets none.
pub fn element_props(element: ElementRef) -> &'static [PropSpec] {
    match element {
        ElementRef::Text => &TEXT_PROPS,
        ElementRef::Button => &BUTTON_PROPS,
        ElementRef::Row | ElementRef::Column | ElementRef::Box => &CONTAINER_PROPS,
        ElementRef::Popup => &POPUP_PROPS,
        ElementRef::Panel => &PANEL_PROPS,
        ElementRef::Component(_) => &[],
    }
}

/// The record a key handler takes (#115): the xkb key name, the text it produces and the modifier flags. The labels are
/// sorted, as every record type is.
pub fn key_record_ty() -> Ty {
    let fields = ["alt", "ctrl", "name", "shift", "super", "text"]
        .iter()
        .map(|label| {
            let ty = if *label == "name" || *label == "text" { Ty::Str } else { Ty::Bool };
            (label.to_string(), ty)
        })
        .collect();
    Ty::Record(fields, None)
}
