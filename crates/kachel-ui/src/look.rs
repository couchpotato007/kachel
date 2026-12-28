//! The look of an element as plain data (ADR 0078): the values of its look properties, its blocks and its motions, read
//! once from the program's values. Style, motion and paint read it; nothing in it is a program value.

use std::sync::Arc;

use kachel_ir::{text_of, Owned, Ty};

use crate::fonts::{self, Fonts};
use crate::motion::Driver;
use crate::paint::{self, Assets, EffectItem, PaintItem};
use crate::style::{Easing, ModifierKind};

/// The value of a look property.
#[derive(Debug, Clone, PartialEq)]
pub enum Plain {
    /// The name of a `font` prop, interned (M7-13, ADR 0079): `""` is the bundled font.
    Font(&'static str),
    Length(f32),
    Color([u8; 4]),
    Int(i64),
    Float(f32),
    Bool(bool),
    /// The tag of an enum value (`Align`, `Position`, ...).
    Tag(u64),
    /// The paint stack of a `paint` prop.
    Paint(Vec<PaintItem>),
    /// The `effect` of an element (#174); `None` when the file is not compiled as an effect.
    Effect(Option<EffectItem>),
}

/// Look properties by name, in the order they are written.
pub type Props = Vec<(&'static str, Plain)>;

/// The look of an element. A component and an error node have the default: no look.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub props: Props,
    /// The fonts of the program: a text's `font` is looked up in them (M7-13, ADR 0079).
    pub fonts: Fonts,
    /// The `hover`, `pressed`, `starting` and `exiting` blocks that are written, each with its properties.
    pub blocks: Vec<(ModifierKind, Props)>,
    /// The motions of the element (`$motion:` props, ADR 0077), with their sites.
    pub motions: Vec<(Site, Driver)>,
}

/// Where an animation runs: the property named by a `$motion:` prop, a modifier block's property or a paint argument
/// (ADR 0068).
#[derive(Debug, Clone, PartialEq)]
pub enum Site {
    /// A property named by a `$motion:` prop (M6): its name may stand for several fields (`prop_fields`).
    Named(&'static str),
    /// The property of a modifier block (M6-07, #139): `$motion:hover:NAME`, `$motion:pressed:NAME`,
    /// `$motion:starting:NAME` or `$motion:exiting:NAME`. It drives its fields while the block holds (`field_drivers`).
    Modifier(ModifierKind, &'static str),
    /// An argument of a paint layer (M6-07c, ADR 0077): `$motion:paint[K].ARG`, or with `hover:` or `pressed:` before
    /// it. `arg` is `color` or `width`. It drives the argument of layer `layer` while the stack runs
    /// (`paint_arg_drivers`).
    PaintArg { layer: usize, arg: String, modifier: Option<ModifierKind> },
    /// A gliding argument of the `effect` (#174): `$motion:effect.ARG`, or with a block before it. It drives the
    /// argument of
    /// the effect's one layer while it holds (`arg_drivers`).
    EffectArg { arg: String, modifier: Option<ModifierKind> },
}

/// The look properties: the labels of the props that the style, the motion and the paint read. A prop of another name
/// is not in the look.
const LABELS: &[&str] = &[
    "padding",
    "padding_x",
    "padding_y",
    "padding_top",
    "padding_right",
    "padding_bottom",
    "padding_left",
    "margin",
    "margin_x",
    "margin_y",
    "margin_top",
    "margin_right",
    "margin_bottom",
    "margin_left",
    "gap",
    "color",
    "justify",
    "align",
    "align_self",
    "wrap",
    "grow",
    "shrink",
    "width",
    "height",
    "min_width",
    "min_height",
    "max_width",
    "max_height",
    "radius",
    "bar_width",
    "bar_color",
    "placeholder_color",
    "cursor_color",
    "selection_color",
    "size",
    "weight",
    "font",
    "opacity",
    "translate_x",
    "translate_y",
    "scale",
    "place",
    "x",
    "y",
    "paint",
    "effect",
];

/// The block props of an element: a `hover`, `focused`, `pressed`, `starting` or `exiting` block (ADR 0076, #251).
const BLOCKS: [(&str, ModifierKind); 5] = [
    ("hover", ModifierKind::Hover),
    ("focused", ModifierKind::Focused),
    ("pressed", ModifierKind::Pressed),
    ("starting", ModifierKind::Starting),
    ("exiting", ModifierKind::Exiting),
];

/// The label of a look property named `name`, if the look holds that name.
pub fn label_of(name: &str) -> Option<&'static str> {
    LABELS.iter().find(|label| **label == name).copied()
}

/// The look value of a prop `label` of the program value `value`, by its type. A type the look does not hold is `None`.
pub fn plain(label: &str, value: &Owned, assets: &Assets, shown: &[paint::Shown]) -> Option<Plain> {
    if label == "effect" {
        return Some(Plain::Effect(paint::effect_one(value, assets)));
    }
    match value.info().ty() {
        Ty::Length => Some(Plain::Length(f64::from_bits(value.words()[0]) as f32)),
        Ty::Color => Some(Plain::Color((value.words()[0] as u32).to_le_bytes())),
        Ty::Int => Some(Plain::Int(value.words()[0] as i64)),
        Ty::Float => Some(Plain::Float(f64::from_bits(value.words()[0]) as f32)),
        Ty::Bool => Some(Plain::Bool(value.words()[0] != 0)),
        Ty::Enum { .. } => Some(Plain::Tag(value.tag())),
        Ty::Array(_) if label == "paint" => Some(Plain::Paint(paint::paints(value, assets, shown))),
        Ty::Str if label == "font" => text_of(value).map(|name| Plain::Font(fonts::intern(name))),
        _ => None,
    }
}

impl Look {
    /// The length of the look property `label` (`width` or `height`, say), if the look holds one (the base properties
    /// only).
    pub fn length(&self, label: &str) -> Option<f32> {
        self.props.iter().find(|(name, _)| *name == label).and_then(|(_, value)| match value {
            Plain::Length(px) => Some(*px),
            _ => None,
        })
    }

    /// The look of an element with the props `props`, read from their program values. The motions are the `$motion:`
    /// props.
    #[cfg(test)]
    pub fn of(props: &[(Arc<str>, Owned)], assets: &Assets) -> Look {
        Look::of_shown(props, assets, &paint::image_states(props, assets))
    }

    /// `of` with the pictures of the props read already (`paint::image_states`), so that a hash is not made twice.
    pub fn of_shown(props: &[(Arc<str>, Owned)], assets: &Assets, shown: &[paint::Shown]) -> Look {
        let mut look = Look { motions: drivers(props), fonts: assets.fonts.clone(), ..Look::default() };
        for (name, value) in props {
            if let Some((_, kind)) = BLOCKS.iter().find(|(block, _)| **block == **name) {
                let mut block: Props = Vec::new();
                if let Ty::Record(fields, _) = value.info().ty() {
                    for (field, _) in fields {
                        let Some(label) = label_of(field) else { continue };
                        if let Some(look_value) = plain(label, &value.field(field), assets, shown) {
                            block.push((label, look_value));
                        }
                    }
                }
                look.blocks.push((*kind, block));
            } else if let Some(label) = label_of(name) {
                if let Some(look_value) = plain(label, value, assets, shown) {
                    look.props.push((label, look_value));
                }
            }
        }
        look
    }
}

/// The animations of an element: each `$motion:` prop that the lowering made (ADR 0068, ADR 0077), with its site and
/// the driver of its motion. A prop of another name is not an animation, and a motion of a name the look does not hold
/// is left out: it drives no field.
fn drivers(props: &[(Arc<str>, Owned)]) -> Vec<(Site, Driver)> {
    props
        .iter()
        .filter_map(|(label, value)| {
            let rest = label.strip_prefix("$motion:")?;
            Some((motion_site(rest)?, motion_driver(value)))
        })
        .collect()
}

/// The site of a `$motion:` prop, without its prefix: `hover:`, `pressed:`, `starting:` or `exiting:` for a modifier
/// block, then a paint argument (`paint[K].ARG`, M6-07c) or the name of a prop.
fn motion_site(rest: &str) -> Option<Site> {
    let (modifier, name) = if let Some(name) = rest.strip_prefix("hover:") {
        (Some(ModifierKind::Hover), name)
    } else if let Some(name) = rest.strip_prefix("focused:") {
        (Some(ModifierKind::Focused), name)
    } else if let Some(name) = rest.strip_prefix("pressed:") {
        (Some(ModifierKind::Pressed), name)
    } else if let Some(name) = rest.strip_prefix("starting:") {
        (Some(ModifierKind::Starting), name)
    } else if let Some(name) = rest.strip_prefix("exiting:") {
        (Some(ModifierKind::Exiting), name)
    } else {
        (None, rest)
    };
    if let Some((layer, arg)) = paint_arg_name(name) {
        return Some(Site::PaintArg { layer, arg: arg.to_string(), modifier });
    }
    if let Some(arg) = name.strip_prefix("effect.") {
        return Some(Site::EffectArg { arg: arg.to_string(), modifier });
    }
    let label = label_of(name)?;
    Some(match modifier {
        Some(kind) => Site::Modifier(kind, label),
        None => Site::Named(label),
    })
}

/// The layer and the argument of a paint argument's name, `paint[K].ARG` (M6-07c).
fn paint_arg_name(name: &str) -> Option<(usize, &str)> {
    let (layer, arg) = name.strip_prefix("paint[")?.split_once("].")?;
    Some((layer.parse().ok()?, arg))
}

/// The driver of a prelude `Motion` (M6, ADR 0077): the presets of ADR 0068, a spring of its own, a curve, or a motion
/// after a delay (the delays add up).
fn motion_driver(value: &Owned) -> Driver {
    let spring_preset = |bounce: f64| Driver::Spring { duration_ms: 500, bounce, delay_ms: 0 };
    match value.tag() {
        0 => spring_preset(0.0),
        1 => spring_preset(0.15),
        2 => spring_preset(0.3),
        3 => spring(&value.payload()[0]),
        tag => {
            let parts = value.payload();
            let curve = |easing: Easing| Driver::Tween { duration_ms: payload_ms(&parts[0]), easing, delay_ms: 0 };
            match tag {
                4 => curve(Easing::Default),
                5 => curve(Easing::In),
                6 => curve(Easing::Out),
                7 => curve(Easing::InOut),
                8 => curve(Easing::Linear),
                _ => {
                    // `Delay(d, m)`: the motion of `m`, after `d` more.
                    let delay = payload_ms(&parts[0]);
                    let inner = motion_driver(&parts[1]);
                    match inner {
                        Driver::Spring { duration_ms, bounce, delay_ms } => {
                            Driver::Spring { duration_ms, bounce, delay_ms: delay_ms + delay }
                        }
                        Driver::Tween { duration_ms, easing, delay_ms } => {
                            Driver::Tween { duration_ms, easing, delay_ms: delay_ms + delay }
                        }
                    }
                }
            }
        }
    }
}

/// A `Duration` value in ms; a negative one is 0.
fn payload_ms(duration: &Owned) -> i64 {
    (duration.words()[0] as i64).max(0)
}

/// The driver of a `Spring` record. A bounce outside `0.0..=0.99` is clamped.
fn spring(record: &Owned) -> Driver {
    Driver::Spring {
        duration_ms: duration_ms(record),
        bounce: float(&record.field("bounce")).clamp(0.0, 0.99),
        delay_ms: 0,
    }
}

/// The `duration` field of a `Spring` or `Tween` record, in ms; a negative one is 0.
fn duration_ms(record: &Owned) -> i64 {
    (record.field("duration").words()[0] as i64).max(0)
}

/// A `float` (or `Length`) value: its bits.
fn float(value: &Owned) -> f64 {
    f64::from_bits(value.words()[0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::test_values::{curve, delay, label, preset, spring_motion, spring_record};
    use kachel_sema::elements::element_props;
    use kachel_sema::ElementRef;

    /// The look is plain data, so it can move to the thread that paints (ADR 0078).
    #[test]
    fn a_look_is_send() {
        fn send<T: Send>() {}
        send::<Look>();
    }

    /// Each look label is a prop of some built-in element: a label the element table lacks is a look nothing sets.
    #[test]
    fn every_label_of_the_look_is_an_element_prop() {
        let names: Vec<&str> = [
            ElementRef::Row,
            ElementRef::Column,
            ElementRef::Box,
            ElementRef::Popup,
            ElementRef::Panel,
            ElementRef::Window,
            ElementRef::Text,
            ElementRef::Scroll,
            ElementRef::TextField,
        ]
        .into_iter()
        .flat_map(|element| element_props(element).iter().map(|spec| spec.name))
        .collect();
        for label in LABELS {
            assert!(names.contains(label), "the look reads `{label}`, which no built-in element has as a prop");
        }
    }

    /// A `Length` value of `px` pixels.
    fn length(px: f32) -> Owned {
        Owned::new(vec![f64::from(px).to_bits()], kachel_rt::typeinfo::type_info(&Ty::Length))
    }

    /// A block record whose fields are lengths, as the lowering writes a `hover` block.
    fn block(fields: &[(&str, f32)]) -> Owned {
        let ty = Ty::Record(fields.iter().map(|(label, _)| (label.to_string(), Ty::Length)).collect(), None);
        Owned::new(fields.iter().map(|(_, px)| f64::from(*px).to_bits()).collect(), kachel_rt::typeinfo::type_info(&ty))
    }

    /// A block keeps its own properties: the fields it writes, by their look labels. A block of another type is still
    /// listed, with no properties; a field that is no look label is left out.
    #[test]
    fn a_block_keeps_its_own_properties() {
        let props: Vec<(Arc<str>, Owned)> =
            vec![("hover".into(), block(&[("padding", 6.0), ("nope", 1.0)])), ("pressed".into(), length(3.0))];
        let look = Look::of(&props, &Default::default());
        assert_eq!(look.blocks.len(), 2);
        assert_eq!(look.blocks[0], (ModifierKind::Hover, vec![("padding", Plain::Length(6.0))]));
        assert_eq!(look.blocks[1], (ModifierKind::Pressed, Vec::new()));
        assert!(look.props.is_empty(), "a block is not a look property");
    }

    #[test]
    fn a_negative_duration_is_zero_and_the_bounce_is_clamped() {
        let props = vec![
            (label("$motion:width"), spring_motion(-40, 2.0)),
            (label("$motion:height"), spring_motion(300, -1.0)),
        ];
        assert_eq!(
            drivers(&props),
            vec![
                (Site::Named("width"), Driver::Spring { duration_ms: 0, bounce: 0.99, delay_ms: 0 }),
                (Site::Named("height"), Driver::Spring { duration_ms: 300, bounce: 0.0, delay_ms: 0 }),
            ]
        );
    }

    #[test]
    fn other_props_are_no_animation() {
        let props = vec![(label("width"), spring_record(500, 0.0)), (label("$unknown:width"), spring_record(500, 0.0))];
        assert_eq!(drivers(&props), Vec::new());
    }

    #[test]
    fn the_presets_are_springs_of_adr_0068() {
        let props = vec![
            (label("$motion:width"), preset(0)),
            (label("$motion:height"), preset(1)),
            (label("$motion:opacity"), preset(2)),
        ];
        assert_eq!(
            drivers(&props),
            vec![
                (Site::Named("width"), Driver::Spring { duration_ms: 500, bounce: 0.0, delay_ms: 0 }),
                (Site::Named("height"), Driver::Spring { duration_ms: 500, bounce: 0.15, delay_ms: 0 }),
                (Site::Named("opacity"), Driver::Spring { duration_ms: 500, bounce: 0.3, delay_ms: 0 }),
            ]
        );
    }

    #[test]
    fn a_motion_spring_record_is_a_spring_of_its_duration_and_bounce() {
        let props = vec![(label("$motion:width"), spring_motion(300, 2.0))];
        assert_eq!(
            drivers(&props),
            vec![(Site::Named("width"), Driver::Spring { duration_ms: 300, bounce: 0.99, delay_ms: 0 })]
        );
    }

    #[test]
    fn a_linear_curve_is_a_tween_with_its_duration() {
        let props = vec![(label("$motion:padding"), curve(8, 200))];
        assert_eq!(
            drivers(&props),
            vec![(Site::Named("padding"), Driver::Tween { duration_ms: 200, easing: Easing::Linear, delay_ms: 0 })]
        );
    }

    #[test]
    fn delays_add_up_and_hold_the_motion_they_wrap() {
        let props = vec![
            (label("$motion:width"), delay(100, curve(4, 50))),
            (label("$motion:height"), delay(100, delay(50, curve(8, 200)))),
        ];
        assert_eq!(
            drivers(&props),
            vec![
                (Site::Named("width"), Driver::Tween { duration_ms: 50, easing: Easing::Default, delay_ms: 100 }),
                (Site::Named("height"), Driver::Tween { duration_ms: 200, easing: Easing::Linear, delay_ms: 150 }),
            ]
        );
    }

    #[test]
    fn a_delayed_spring_motion_keeps_its_delay() {
        let props = vec![(label("$motion:width"), delay(100, spring_motion(500, 0.0)))];
        assert_eq!(
            drivers(&props),
            vec![(Site::Named("width"), Driver::Spring { duration_ms: 500, bounce: 0.0, delay_ms: 100 })]
        );
    }
}
