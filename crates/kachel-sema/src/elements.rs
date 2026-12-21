//! The props of the built-in elements (SPEC 10.1): the one table that sema, lowering and the UI read. The look of an element
//! (padding, spacing, background, radius, colors, text size, alignment) is not a prop: it is the `style` list (ADR 0033).

use crate::ElementRef;

/// The type of a prop (SPEC 10.1). `Handler` is `fn() -> ()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropTy {
    Str,
    Bool,
    Length,
    Handler,
    /// `[Style]`: the utilities of the `style` property, a list of the type `Style` of `kachel/style` (ADR 0033).
    Styles,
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
}

/// One prop of a built-in element: its name, its type and how it is filled in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PropSpec {
    pub name: &'static str,
    pub ty: PropTy,
    pub fill: PropFill,
}

/// The props of `Text`, in declaration order.
static TEXT_PROPS: [PropSpec; 4] = [
    PropSpec { name: "text", ty: PropTy::Str, fill: PropFill::Required },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
];

/// The props of `Button`, in declaration order.
static BUTTON_PROPS: [PropSpec; 6] = [
    PropSpec { name: "text", ty: PropTy::Str, fill: PropFill::Required },
    PropSpec { name: "active", ty: PropTy::Bool, fill: PropFill::Bool(false) },
    PropSpec { name: "on_click", ty: PropTy::Handler, fill: PropFill::Optional },
    PropSpec { name: "style", ty: PropTy::Styles, fill: PropFill::EmptyArray },
    PropSpec { name: "width", ty: PropTy::Length, fill: PropFill::Optional },
    PropSpec { name: "height", ty: PropTy::Length, fill: PropFill::Optional },
];

/// The props of `Row`, `Column` and `Box`, in declaration order.
static CONTAINER_PROPS: [PropSpec; 3] = [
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
        ElementRef::Row | ElementRef::Column | ElementRef::Box => &CONTAINER_PROPS,
        ElementRef::Component(_) => &[],
    }
}
