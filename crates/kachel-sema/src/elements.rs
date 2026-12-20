//! The props of the built-in elements (SPEC 10.1): the one table that sema, lowering and the UI read.

use crate::ElementRef;

/// The defaults of the built-in props that are left out (SPEC 10.1, ADR 0022).
/// The color of `Text`.
pub const TEXT_COLOR: [u8; 4] = [0xff, 0xff, 0xff, 0xff];
/// The size of `Text`, and of `Button`'s text.
pub const TEXT_SIZE: f64 = 14.0;
/// The color of `Button`'s text.
pub const BUTTON_COLOR: [u8; 4] = [0xff, 0xff, 0xff, 0xff];
/// The background of `Button` when it is not active.
pub const BUTTON_BACKGROUND: [u8; 4] = [0x33, 0x33, 0x33, 0xff];
/// The background of `Button` when it is active.
pub const BUTTON_ACTIVE: [u8; 4] = [0x5e, 0x81, 0xac, 0xff];
/// The padding of `Button`.
pub const BUTTON_PADDING: f64 = 4.0;
/// The corner radius of `Button`.
pub const BUTTON_RADIUS: f64 = 4.0;

/// The type of a prop (SPEC 10.1). `Handler` is `fn() -> ()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropTy {
    Str,
    Bool,
    Color,
    Length,
    Align,
    Handler,
    /// `[Style]`: the utilities of the `style` property, a list of the type `Style` of `kachel/style` (ADR 0033).
    Styles,
}

/// How a prop is filled in when it is left out (SPEC 10.1). A value is the default of the prop; `Align` names a variant
/// of the prelude's `Align`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PropFill {
    /// Sema reports a missing one (E0305).
    Required,
    /// Left out of the element.
    Optional,
    Color([u8; 4]),
    Length(f64),
    Bool(bool),
    Align(&'static str),
    /// The empty list (`style`).
    EmptyArray,
}

/// One prop of a built-in element: its name, its type and how it is filled in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PropSpec {
    pub name: &'static str,
    pub ty: PropTy,
    pub fill: PropFill,
}

/// The props of `Text`, in declaration order.
static TEXT_PROPS: [PropSpec; 6] = [
    PropSpec { name: "text", ty: PropTy::Str, fill: PropFill::Required },
    PropSpec { name: "color", ty: PropTy::Color, fill: PropFill::Color(TEXT_COLOR) },
    PropSpec { name: "size", ty: PropTy::Length, fill: PropFill::Length(TEXT_SIZE) },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
];

/// The props of `Button`, in declaration order.
static BUTTON_PROPS: [PropSpec; 12] = [
    PropSpec { name: "text", ty: PropTy::Str, fill: PropFill::Required },
    PropSpec { name: "active", ty: PropTy::Bool, fill: PropFill::Bool(false) },
    PropSpec { name: "on_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "color", ty: PropTy::Color, fill: PropFill::Color(BUTTON_COLOR) },
    PropSpec { name: "background", ty: PropTy::Color, fill: PropFill::Color(BUTTON_BACKGROUND) },
    PropSpec { name: "active_background", ty: PropTy::Color, fill: PropFill::Color(BUTTON_ACTIVE) },
    PropSpec { name: "padding", ty: PropTy::Length, fill: PropFill::Length(BUTTON_PADDING) },
    PropSpec { name: "radius", ty: PropTy::Length, fill: PropFill::Length(BUTTON_RADIUS) },
    PropSpec { name: "size", ty: PropTy::Length, fill: PropFill::Length(TEXT_SIZE) },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
];

/// The props of `Row`, in declaration order.
static ROW_PROPS: [PropSpec; 6] = [
    PropSpec { name: "spacing", ty: PropTy::Length, fill: PropFill::Length(0.0) },
    PropSpec { name: "padding", ty: PropTy::Length, fill: PropFill::Length(0.0) },
    PropSpec { name: "align", ty: PropTy::Align, fill: PropFill::Align("Center") },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
];

/// The props of `Column`, in declaration order.
static COLUMN_PROPS: [PropSpec; 6] = [
    PropSpec { name: "spacing", ty: PropTy::Length, fill: PropFill::Length(0.0) },
    PropSpec { name: "padding", ty: PropTy::Length, fill: PropFill::Length(0.0) },
    PropSpec { name: "align", ty: PropTy::Align, fill: PropFill::Align("Start") },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
];

/// The props of `Box`, in declaration order.
static BOX_PROPS: [PropSpec; 7] = [
    PropSpec { name: "padding", ty: PropTy::Length, fill: PropFill::Length(0.0) },
    PropSpec { name: "background", ty: PropTy::Color, fill: PropFill::Color([0, 0, 0, 0]) },
    PropSpec { name: "radius", ty: PropTy::Length, fill: PropFill::Length(0.0) },
    PropSpec { name: "align", ty: PropTy::Align, fill: PropFill::Align("Start") },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
];

/// The props of a built-in element (SPEC 10.1) in declaration order, `width` and `height` (optional) included. A
/// component has no built-in props here, so it gets none.
pub fn element_props(element: ElementRef) -> &'static [PropSpec] {
    match element {
        ElementRef::Text => &TEXT_PROPS,
        ElementRef::Button => &BUTTON_PROPS,
        ElementRef::Row => &ROW_PROPS,
        ElementRef::Column => &COLUMN_PROPS,
        ElementRef::Box => &BOX_PROPS,
        ElementRef::Component(_) => &[],
    }
}
