//! The element tree of a shell (SPEC 10.1, 10.4, ADR 0022). An element description from the interpreter becomes an
//! instance tree (`Builder`): components run their bodies, built-ins become nodes. Taffy lays the tree out in logical
//! pixels (`layout`), the painter draws it (`paint`), and `scene` describes it as JSON.

use std::io::Write;
use std::rc::Rc;

use kachel_ir::{to_json_value, Component, ElementKind, ElementValue, FnId, Panic, Program, Session, Value};
use kachel_render::{font_system, text_size, FontSystem, Painter};
use serde_json::{json, Map, Value as Json};
use taffy::prelude::*;

/// A component instance: its id (unique within one tree, the root is 0) and its name. M2 ticket #21 adds its state.
#[derive(Debug, Clone)]
pub struct Scope {
    pub id: usize,
    pub component: String,
}

/// What a node of the instance tree is.
#[derive(Debug, Clone)]
pub enum Kind {
    /// `Text`: one line of text, its color (RGBA) and its font size in logical pixels.
    Text { text: String, color: [u8; 4], size: f32 },
    /// `Row`: children in a row, with `spacing` between them and `padding` on every side.
    Row { spacing: f32, padding: f32 },
    /// A component instance. Its only child is the element the component returned.
    Component { scope: Scope },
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

/// Builds instance trees from element descriptions. It owns the scope counter of one tree.
pub struct Builder<'s, 'a> {
    session: &'s mut Session<'a>,
    program: &'a Program,
    next_scope: usize,
}

impl<'s, 'a> Builder<'s, 'a> {
    pub fn new(session: &'s mut Session<'a>, program: &'a Program) -> Self {
        Builder {
            session,
            program,
            next_scope: 0,
        }
    }

    /// The instance tree of the component `function` called with `props` (one value per prop, sorted by label).
    pub fn root(&mut self, function: FnId, props: Vec<(Rc<str>, Value)>) -> Result<Node, Panic> {
        let description = Value::Element(Rc::new(ElementValue {
            kind: ElementKind::Component(function),
            props,
            children: Vec::new(),
        }));
        self.element(&description)
    }

    /// The instance tree of one element description. A component runs its body here, once per instance.
    fn element(&mut self, description: &Value) -> Result<Node, Panic> {
        let Value::Element(element) = description else {
            unreachable!("an element description is an element value")
        };
        let kind_and_children = match element.kind {
            ElementKind::Text => {
                let text = match prop(element, "text") {
                    Some(Value::Str(s)) => s.to_string(),
                    _ => unreachable!("sema gives Text a string text"),
                };
                let color = match prop(element, "color") {
                    Some(Value::Color(c)) => *c,
                    _ => unreachable!("sema gives Text a color"),
                };
                let size = length_prop(element, "size");
                (Kind::Text { text, color, size }, Vec::new())
            }
            ElementKind::Row => {
                let kind = Kind::Row {
                    spacing: length_prop(element, "spacing"),
                    padding: length_prop(element, "padding"),
                };
                let mut children = Vec::with_capacity(element.children.len());
                for child in &element.children {
                    children.push(self.element(child)?);
                }
                (kind, children)
            }
            ElementKind::Component(function) => {
                let name = component_name(self.program, function);
                let id = self.next_scope;
                self.next_scope += 1;
                let arg = Value::Record(Rc::new(element.props.clone()));
                let body = self.session.call(function, vec![arg])?;
                let child = self.element(&body)?;
                let kind = Kind::Component {
                    scope: Scope { id, component: name },
                };
                (kind, vec![child])
            }
        };
        Ok(Node {
            kind: kind_and_children.0,
            props: element.props.clone(),
            children: kind_and_children.1,
            bounds: Bounds::default(),
        })
    }
}

fn prop<'v>(element: &'v ElementValue, label: &str) -> Option<&'v Value> {
    element.props.iter().find(|(l, _)| &**l == label).map(|(_, v)| v)
}

/// A `Length` prop in logical pixels (0 if the element does not have it).
fn length_prop(element: &ElementValue, label: &str) -> f32 {
    match prop(element, label) {
        Some(Value::Length(x)) => *x as f32,
        _ => 0.0,
    }
}

fn component_name(program: &Program, function: FnId) -> String {
    program
        .components
        .iter()
        .find(|c| c.function == function)
        .map_or_else(|| "?".to_string(), |c| c.name.clone())
}

/// The props of a root component: the given ones, and the default of each prop that is left out. The result is one
/// value per prop, sorted by label, as the props record of the component is.
pub fn root_props(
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

/// Lays `root` out on a surface of `width` x `height` logical pixels: the top element sits at the origin with its
/// own size (taffy's flexbox, ADR 0018). A `Text` is measured first and has that size as its leaf size.
pub fn layout(root: &mut Node, width: f32, height: f32, fs: &mut FontSystem) {
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let top = add(root, &mut tree, fs);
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


/// The taffy node of `node`: a component has the node of its element, so it has none of its own.
fn add(node: &Node, tree: &mut TaffyTree<()>, fs: &mut FontSystem) -> NodeId {
    match &node.kind {
        Kind::Text { text, size, .. } => {
            let (w, h) = text_size(fs, text, *size);
            tree.new_leaf(Style {
                size: Size {
                    width: length(w),
                    height: length(h),
                },
                ..Default::default()
            })
            .expect("taffy leaf")
        }
        Kind::Row { spacing, padding } => {
            let children: Vec<NodeId> = node.children.iter().map(|c| add(c, tree, fs)).collect();
            tree.new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::CENTER,
                    gap: Size {
                        width: length(*spacing),
                        height: length(0.0),
                    },
                    padding: taffy::Rect {
                        left: length(*padding),
                        right: length(*padding),
                        top: length(*padding),
                        bottom: length(*padding),
                    },
                    ..Default::default()
                },
                &children,
            )
            .expect("taffy row")
        }
        Kind::Component { .. } => add(&node.children[0], tree, fs),
    }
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
        Kind::Text { .. } | Kind::Row { .. } => {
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

/// Paints the tree in order: a text node draws its line at its bounds (SPEC 10.5).
pub fn paint(node: &Node, painter: &mut Painter) {
    if let Kind::Text { text, color, size } = &node.kind {
        painter.text(text, node.bounds.x, node.bounds.y, *size, *color);
    }
    for child in &node.children {
        paint(child, painter);
    }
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
        Kind::Component { scope } => (scope.component.clone(), true),
    };
    let mut props = Map::new();
    for (label, value) in &node.props {
        props.insert(label.to_string(), to_json_value(program, value));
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

/// The result of rendering one component: the PNG bytes and the scene JSON.
pub struct Rendered {
    pub png: Vec<u8>,
    pub scene: Json,
}

/// Renders `component` with the props given (`None` for a prop left out, which takes its default) on a surface of
/// `width` x `height` logical pixels at `scale`, over `background`. Program output goes to `out`. Panics of the program
/// are returned as they are.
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
    let props = root_props(&mut session, component, given)?;
    let mut root = Builder::new(&mut session, program).root(component.function, props)?;
    let mut fs = font_system();
    layout(&mut root, width as f32, height as f32, &mut fs);
    let mut painter = Painter::new(&mut fs, width, height, scale, background).expect("a non-empty surface");
    paint(&root, &mut painter);
    let png = painter.into_pixmap().encode_png().expect("a PNG of the surface");
    Ok(Rendered {
        png,
        scene: scene(&root, program, width, height, scale),
    })
}
