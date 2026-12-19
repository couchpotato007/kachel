//! The element tree of a shell (SPEC 10.1, 10.4, ADR 0022, ADR 0023). An element description from the interpreter becomes an
//! instance tree (`Builder`): components run their bodies, built-ins become nodes. A component that panics while it is
//! built is replaced by an error node. Taffy lays the tree out in logical pixels (`layout`), the painter draws it
//! (`paint`), and `scene` describes it as JSON.

use std::io::Write;
use std::rc::Rc;

use kachel_ir::{to_json_value, Component, ElementKind, ElementValue, Panic, Program, Session, Value};
use kachel_render::{font_system, text_size, FontSystem, Painter};
use serde_json::{json, Map, Value as Json};
use taffy::prelude::*;

/// A component instance: its id (unique within one tree, the root is 0) and its name. M2 ticket #21 adds its state.
#[derive(Debug, Clone)]
pub struct Scope {
    pub id: usize,
    pub component: String,
}

/// How the children of a flex container line up across its cross axis (`align`, SPEC 10.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

/// What a node of the instance tree is. The colors are RGBA and the lengths are logical pixels.
#[derive(Debug, Clone)]
pub enum Kind {
    /// `Text`: one line of text.
    Text { text: String, color: [u8; 4], size: f32 },
    /// `Row`: children in a row, with `spacing` between them and `padding` on every side.
    Row { spacing: f32, padding: f32, align: Align },
    /// `Column`: children in a column, with `spacing` between them and `padding` on every side.
    Column { spacing: f32, padding: f32, align: Align },
    /// `Box`: children in a column with no spacing, on a background with rounded corners.
    Box { padding: f32, background: [u8; 4], radius: f32, align: Align },
    /// `Button`: a label on a background, `active_background` when `active`. It has no children.
    Button {
        text: String,
        active: bool,
        color: [u8; 4],
        background: [u8; 4],
        active_background: [u8; 4],
        padding: f32,
        radius: f32,
        size: f32,
    },
    /// A component instance. Its only child is the element the component returned.
    Component { scope: Scope },
    /// A component that panicked while it was built: its subtree is replaced by this node (ADR 0009 point 5, ADR 0023).
    Error {
        component: String,
        code: &'static str,
        message: String,
        at: String,
    },
}

/// A rectangle in logical pixels, relative to the surface.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A node of the instance tree. `props` are the props of the element as the description has them, by label, and
/// `bounds` is set by `layout`.
#[derive(Debug, Clone)]
pub struct Node {
    pub kind: Kind,
    pub props: Vec<(Rc<str>, Value)>,
    pub children: Vec<Node>,
    pub bounds: Bounds,
}

/// The text and size of an error node (ADR 0023): the component and the code, in white on a red background.
const ERROR_TEXT_SIZE: f32 = 12.0;
const ERROR_BACKGROUND: [u8; 4] = [0xbf, 0x61, 0x6a, 0xff];
const WHITE: [u8; 4] = [0xff, 0xff, 0xff, 0xff];

/// Builds instance trees from element descriptions. It owns the scope counter of one tree and the panics it caught.
pub struct Builder<'s, 'a> {
    session: &'s mut Session<'a>,
    program: &'a Program,
    next_scope: usize,
    /// The panics of the components that were replaced by an error node, in build order.
    pub panics: Vec<Panic>,
}

impl<'s, 'a> Builder<'s, 'a> {
    pub fn new(session: &'s mut Session<'a>, program: &'a Program) -> Self {
        Builder {
            session,
            program,
            next_scope: 0,
            panics: Vec::new(),
        }
    }

    /// The instance tree of the root component, called with `given` (one entry per prop of `component`: `None` for a prop
    /// left out, which takes its default).
    pub fn root(&mut self, component: &Component, given: Vec<(Rc<str>, Option<Value>)>) -> Node {
        self.instance(component, given)
    }

    /// The instance tree of one element description. A component runs its body here, once per instance.
    fn element(&mut self, description: &Value) -> Node {
        let Value::Element(element) = description else {
            unreachable!("an element description is an element value")
        };
        let kind = match element.kind {
            ElementKind::Component(function) => {
                let program = self.program;
                let def = program
                    .components
                    .iter()
                    .find(|c| c.function == function)
                    .expect("a component element names a component of the program");
                let given = def
                    .props
                    .iter()
                    .map(|p| {
                        let value = element.props.iter().find(|(l, _)| *l == p.name).map(|(_, v)| v.clone());
                        (p.name.clone(), value)
                    })
                    .collect();
                return self.instance(def, given);
            }
            _ => builtin_kind(element),
        };
        let children = element.children.iter().map(|child| self.element(child)).collect();
        Node {
            kind,
            props: element.props.clone(),
            children,
            bounds: Bounds::default(),
        }
    }

    /// The instance of `component` with the props given. A panic while its props or its body are computed replaces the
    /// instance with an error node (ADR 0023); the panic is kept in `panics`.
    fn instance(&mut self, component: &Component, given: Vec<(Rc<str>, Option<Value>)>) -> Node {
        let id = self.next_scope;
        self.next_scope += 1;
        let name = component.name.clone();
        let props = match root_props(self.session, component, given) {
            Ok(props) => props,
            Err(panic) => return self.failed(&name, panic),
        };
        let arg = Value::Record(Rc::new(props.clone()));
        let body = match self.session.call(component.function, vec![arg]) {
            Ok(body) => body,
            Err(panic) => return self.failed(&name, panic),
        };
        let child = self.element(&body);
        Node {
            kind: Kind::Component {
                scope: Scope { id, component: name },
            },
            props,
            children: vec![child],
            bounds: Bounds::default(),
        }
    }

    /// The error node of a component that panicked (ADR 0023). The panic is kept for the caller to report.
    fn failed(&mut self, component: &str, panic: Panic) -> Node {
        let at = format!("{}:{}:{}", panic.file, panic.span.start.line, panic.span.start.col);
        let kind = Kind::Error {
            component: component.to_string(),
            code: panic.code,
            message: panic.message.clone(),
            at,
        };
        self.panics.push(panic);
        Node {
            kind,
            props: Vec::new(),
            children: Vec::new(),
            bounds: Bounds::default(),
        }
    }
}

/// The kind of a built-in element with its props (SPEC 10.1). Sema gives every prop a value: the defaults are in the
/// lowered element. A component is not built-in.
fn builtin_kind(element: &ElementValue) -> Kind {
    let props = &element.props;
    match element.kind {
        ElementKind::Text => Kind::Text {
            text: text_prop(props, "text"),
            color: color_prop(props, "color"),
            size: length_prop(props, "size"),
        },
        ElementKind::Row => Kind::Row {
            spacing: length_prop(props, "spacing"),
            padding: length_prop(props, "padding"),
            align: align_prop(props, "align"),
        },
        ElementKind::Column => Kind::Column {
            spacing: length_prop(props, "spacing"),
            padding: length_prop(props, "padding"),
            align: align_prop(props, "align"),
        },
        ElementKind::Box => Kind::Box {
            padding: length_prop(props, "padding"),
            background: color_prop(props, "background"),
            radius: length_prop(props, "radius"),
            align: align_prop(props, "align"),
        },
        ElementKind::Button => Kind::Button {
            text: text_prop(props, "text"),
            active: bool_prop(props, "active"),
            color: color_prop(props, "color"),
            background: color_prop(props, "background"),
            active_background: color_prop(props, "active_background"),
            padding: length_prop(props, "padding"),
            radius: length_prop(props, "radius"),
            size: length_prop(props, "size"),
        },
        ElementKind::Component(_) => unreachable!("a component is built by its instance"),
    }
}

fn prop<'v>(props: &'v [(Rc<str>, Value)], label: &str) -> Option<&'v Value> {
    props.iter().find(|(l, _)| &**l == label).map(|(_, v)| v)
}

/// A `Length` prop in logical pixels, if the element has it.
fn opt_length(props: &[(Rc<str>, Value)], label: &str) -> Option<f32> {
    match prop(props, label) {
        Some(Value::Length(x)) => Some(*x as f32),
        _ => None,
    }
}

/// A `Length` prop in logical pixels (0 if the element does not have it).
fn length_prop(props: &[(Rc<str>, Value)], label: &str) -> f32 {
    opt_length(props, label).unwrap_or(0.0)
}

fn color_prop(props: &[(Rc<str>, Value)], label: &str) -> [u8; 4] {
    match prop(props, label) {
        Some(Value::Color(c)) => *c,
        _ => [0, 0, 0, 0],
    }
}

fn text_prop(props: &[(Rc<str>, Value)], label: &str) -> String {
    match prop(props, label) {
        Some(Value::Str(s)) => s.to_string(),
        _ => String::new(),
    }
}

fn bool_prop(props: &[(Rc<str>, Value)], label: &str) -> bool {
    matches!(prop(props, label), Some(Value::Bool(true)))
}

/// An `Align` prop: the variant of the prelude enum by its tag (Start, Center, End in declaration order).
fn align_prop(props: &[(Rc<str>, Value)], label: &str) -> Align {
    match prop(props, label) {
        Some(Value::Variant { tag: 0, .. }) => Align::Start,
        Some(Value::Variant { tag: 2, .. }) => Align::End,
        _ => Align::Center,
    }
}

/// The props of a component instance: one value per prop, sorted by label, as the props record of the component is. A
/// prop left out takes its default, which is a call of the default function in the instance (ADR 0023).
fn root_props(
    session: &mut Session,
    component: &Component,
    given: Vec<(Rc<str>, Option<Value>)>,
) -> Result<Vec<(Rc<str>, Value)>, Panic> {
    let mut props = Vec::with_capacity(component.props.len());
    for (name, value) in given {
        let value = match value {
            Some(v) => v,
            None => {
                let prop = component.props.iter().find(|p| p.name == name).expect("a prop of the component");
                session.call(prop.default.expect("an omitted prop has a default"), Vec::new())?
            }
        };
        props.push((name, value));
    }
    props.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(props)
}

/// Lays `root` out on a surface of `width` x `height` logical pixels (taffy's flexbox, ADR 0018). The root fills the
/// surface in each dimension where it does not set its own size. A `Text` is measured first and has that size as its
/// leaf size, unless it sets one.
pub fn layout(root: &mut Node, width: f32, height: f32, fs: &mut FontSystem) {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let top = add(root, &mut tree, fs, (width, height), true);
    let surface = tree
        .new_with_children(
            Style {
                size: Size {
                    width: length(width),
                    height: length(height),
                },
                align_items: AlignItems::START,
                ..Default::default()
            },
            &[top],
        )
        .expect("taffy root");
    tree.compute_layout(
        surface,
        Size {
            width: AvailableSpace::Definite(width),
            height: AvailableSpace::Definite(height),
        },
    )
    .expect("taffy layout");
    place(root, &tree, top, (0.0, 0.0));
}

/// The size of a node: the prop `name` if the element sets it, else the root's surface size (`fill`) for a root, else
/// the size of its content (`content`), else automatic.
fn dimension(props: &[(Rc<str>, Value)], name: &str, fill: Option<f32>, content: Option<f32>) -> Dimension {
    match opt_length(props, name).or(fill).or(content) {
        Some(x) => length(x),
        None => auto(),
    }
}

/// The style of a leaf: its size is its content (`content`), or the surface for a root.
fn leaf_style(node: &Node, root: bool, surface: (f32, f32), content: (f32, f32)) -> Style {
    Style {
        size: Size {
            width: dimension(&node.props, "width", root.then_some(surface.0), Some(content.0)),
            height: dimension(&node.props, "height", root.then_some(surface.1), Some(content.1)),
        },
        ..Default::default()
    }
}

/// The taffy node of `node`: a component has the node of its element, so it has none of its own. `root` is true for the
/// top node of the tree, which takes the surface size where it sets none.
fn add(node: &Node, tree: &mut TaffyTree<()>, fs: &mut FontSystem, surface: (f32, f32), root: bool) -> NodeId {
    match &node.kind {
        Kind::Component { .. } => add(&node.children[0], tree, fs, surface, root),
        Kind::Text { text, size, .. } => {
            let content = text_size(fs, text, *size);
            tree.new_leaf(leaf_style(node, root, surface, content)).expect("taffy leaf")
        }
        Kind::Button { text, size, padding, .. } => {
            let (w, h) = text_size(fs, text, *size);
            let content = (w + 2.0 * padding, h + 2.0 * padding);
            tree.new_leaf(leaf_style(node, root, surface, content)).expect("taffy leaf")
        }
        Kind::Error { component, code, .. } => {
            let content = text_size(fs, &error_text(component, code), ERROR_TEXT_SIZE);
            tree.new_leaf(leaf_style(node, root, surface, content)).expect("taffy leaf")
        }
        Kind::Row { spacing, padding, align } => {
            let style = container(node, FlexDirection::Row, *spacing, *padding, *align, root, surface);
            add_children(node, style, tree, fs, surface)
        }
        Kind::Column { spacing, padding, align } => {
            let style = container(node, FlexDirection::Column, *spacing, *padding, *align, root, surface);
            add_children(node, style, tree, fs, surface)
        }
        Kind::Box { padding, align, .. } => {
            let style = container(node, FlexDirection::Column, 0.0, *padding, *align, root, surface);
            add_children(node, style, tree, fs, surface)
        }
    }
}

/// The taffy node of a flex container with the children of `node`.
fn add_children(node: &Node, style: Style, tree: &mut TaffyTree<()>, fs: &mut FontSystem, surface: (f32, f32)) -> NodeId {
    let children: Vec<NodeId> = node.children.iter().map(|c| add(c, tree, fs, surface, false)).collect();
    tree.new_with_children(style, &children).expect("taffy container")
}

/// The style of a flex container: its direction, `spacing` along the main axis, `padding` on every side, and `align`
/// across it.
fn container(
    node: &Node,
    direction: FlexDirection,
    spacing: f32,
    padding: f32,
    align: Align,
    root: bool,
    surface: (f32, f32),
) -> Style {
    let cross = match align {
        Align::Start => AlignItems::START,
        Align::Center => AlignItems::CENTER,
        Align::End => AlignItems::END,
    };
    let gap = match direction {
        FlexDirection::Row => Size {
            width: length(spacing),
            height: length(0.0),
        },
        _ => Size {
            width: length(0.0),
            height: length(spacing),
        },
    };
    let pad = length(padding);
    Style {
        flex_direction: direction,
        align_items: cross,
        gap,
        padding: taffy::Rect {
            left: pad,
            right: pad,
            top: pad,
            bottom: pad,
        },
        size: Size {
            width: dimension(&node.props, "width", root.then_some(surface.0), None),
            height: dimension(&node.props, "height", root.then_some(surface.1), None),
        },
        ..Default::default()
    }
}

/// The line an error node shows: the component and the code of its panic.
fn error_text(component: &str, code: &str) -> String {
    format!("{component}: {code}")
}

/// Sets the bounds of `node`, whose taffy node is `id`, given the absolute origin of its parent's box.
fn place(node: &mut Node, tree: &TaffyTree<()>, id: NodeId, parent: (f32, f32)) {
    let layout = tree.layout(id).expect("taffy layout of a node");
    let x = parent.0 + layout.location.x;
    let y = parent.1 + layout.location.y;
    match node.kind {
        Kind::Component { .. } => {
            place(&mut node.children[0], tree, id, parent);
            node.bounds = node.children[0].bounds;
        }
        _ => {
            node.bounds = Bounds {
                x,
                y,
                w: layout.size.width,
                h: layout.size.height,
            };
            let child_ids = tree.children(id).expect("taffy children");
            for (child, child_id) in node.children.iter_mut().zip(child_ids) {
                place(child, tree, child_id, (x, y));
            }
        }
    }
}

/// Paints the tree in order (SPEC 10.5): a box and a button fill their bounds, a text draws its line at its bounds, a
/// button centres its label, and an error node shows its line on the red background.
pub fn paint(node: &Node, painter: &mut Painter) {
    let b = node.bounds;
    match &node.kind {
        Kind::Text { text, color, size } => painter.text(text, b.x, b.y, *size, *color),
        Kind::Box {
            background, radius, ..
        } => {
            if background[3] > 0 {
                painter.rect(b.x, b.y, b.w, b.h, *radius, *background);
            }
        }
        Kind::Button {
            text,
            active,
            color,
            background,
            active_background,
            radius,
            size,
            ..
        } => {
            let fill = if *active { *active_background } else { *background };
            painter.rect(b.x, b.y, b.w, b.h, *radius, fill);
            centred_text(painter, b, text, *size, *color);
        }
        Kind::Error { component, code, .. } => {
            painter.rect(b.x, b.y, b.w, b.h, 0.0, ERROR_BACKGROUND);
            centred_text(painter, b, &error_text(component, code), ERROR_TEXT_SIZE, WHITE);
        }
        Kind::Row { .. } | Kind::Column { .. } | Kind::Component { .. } => {}
    }
    for child in &node.children {
        paint(child, painter);
    }
}

/// Draws `text` centred in the box `b`.
fn centred_text(painter: &mut Painter, b: Bounds, text: &str, size: f32, color: [u8; 4]) {
    let (w, h) = painter.measure(text, size);
    painter.text(text, b.x + (b.w - w) / 2.0, b.y + (b.h - h) / 2.0, size, color);
}

/// The scene JSON of a laid-out tree (ADR 0022): the surface size and scale, and the nodes with their type, bounds and
/// props (as the std/json mapping writes them).
pub fn scene(root: &Node, program: &Program, width: u32, height: u32, scale: f32) -> Json {
    json!({
        "size": {"w": width, "h": height},
        "scale": scale,
        "root": node_json(root, program),
    })
}

fn node_json(node: &Node, program: &Program) -> Json {
    let (kind, component) = match &node.kind {
        Kind::Text { .. } => ("Text".to_string(), false),
        Kind::Row { .. } => ("Row".to_string(), false),
        Kind::Column { .. } => ("Column".to_string(), false),
        Kind::Box { .. } => ("Box".to_string(), false),
        Kind::Button { .. } => ("Button".to_string(), false),
        Kind::Component { scope } => (scope.component.clone(), true),
        Kind::Error { .. } => ("Error".to_string(), false),
    };
    let mut props = Map::new();
    match &node.kind {
        Kind::Error {
            component,
            code,
            message,
            at,
        } => {
            props.insert("component".into(), json!(component));
            props.insert("code".into(), json!(code));
            props.insert("message".into(), json!(message));
            props.insert("at".into(), json!(at));
        }
        _ => {
            for (label, value) in &node.props {
                props.insert(label.to_string(), scene_value(program, value));
            }
        }
    }
    let bounds = node.bounds;
    let children: Vec<Json> = node.children.iter().map(|c| node_json(c, program)).collect();
    json!({
        "type": kind,
        "component": component,
        "bounds": {"x": bounds.x, "y": bounds.y, "w": bounds.w, "h": bounds.h},
        "props": Json::Object(props),
        "children": children,
    })
}

/// A prop as the scene shows it: its std/json value, or `true` for a function (an `on_click` that is set, ADR 0023).
fn scene_value(program: &Program, value: &Value) -> Json {
    match value {
        Value::Function(_) | Value::Closure(_) | Value::Builtin(_) => Json::Bool(true),
        other => to_json_value(program, other),
    }
}

/// The result of rendering one component: the PNG bytes, the scene JSON, and the panics that replaced a component by an
/// error node (the program still rendered, ADR 0023).
pub struct Rendered {
    pub png: Vec<u8>,
    pub scene: Json,
    pub panics: Vec<Panic>,
}

/// Renders `component` with the props given (`None` for a prop left out, which takes its default) on a surface of
/// `width` x `height` logical pixels at `scale`, over `background`. Program output goes to `out`. A panic of the
/// program's own initialisation is returned as it is; a panic inside a component is reported in `Rendered::panics`.
pub fn render(
    program: &Program,
    component: &Component,
    given: Vec<(Rc<str>, Option<Value>)>,
    (width, height): (u32, u32),
    scale: f32,
    background: [u8; 4],
    out: &mut dyn Write,
) -> Result<Rendered, Panic> {
    let mut session = Session::new(program, out)?;
    let mut builder = Builder::new(&mut session, program);
    let mut root = builder.root(component, given);
    let panics = std::mem::take(&mut builder.panics);
    let mut fs = font_system();
    layout(&mut root, width as f32, height as f32, &mut fs);
    let mut painter = Painter::new(&mut fs, width, height, scale, background).expect("a non-empty surface");
    paint(&root, &mut painter);
    let png = painter.into_pixmap().encode_png().expect("a PNG of the surface");
    Ok(Rendered {
        png,
        scene: scene(&root, program, width, height, scale),
        panics,
    })
}
