//! `kachel dbus` (ADR 0102, point 2, #264): the description of a D-Bus interface, as XML, becomes an ordinary Kachel package
//! with typed methods, properties and signals. The generator is a pure function of the description: the same input gives
//! the same bytes, and nothing of the time, the path or the machine goes into the file.
//!
//! The file has a header, the imports it needs, the `Object` type, the methods, the properties (their sources and their
//! setters), the signals, and then the private helpers. The text goes through `kachel_syntax::format` last.

use std::collections::{BTreeMap, HashMap, HashSet};

/// A parsed description: every interface of the XML, in its order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    pub interfaces: Vec<Interface>,
}

/// One interface: its name, its doc text (the XML's, collapsed), and its members in the order of the XML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interface {
    pub name: String,
    pub doc: String,
    pub methods: Vec<Method>,
    pub properties: Vec<Property>,
    pub signals: Vec<Signal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Method {
    pub name: String,
    pub doc: String,
    pub deprecated: bool,
    pub args: Vec<Arg>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub name: String,
    pub sig: String,
    pub read: bool,
    pub write: bool,
    pub doc: String,
    pub deprecated: bool,
    /// False when the service does not announce the changes of the property (`EmitsChangedSignal` `false` or `const`).
    pub announced: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signal {
    pub name: String,
    pub doc: String,
    pub deprecated: bool,
    pub args: Vec<Arg>,
}

/// An argument: its name in the XML if it has one, its D-Bus type, and whether it is an output (`out`; always false for
/// the arguments of a signal, which are all outputs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arg {
    pub name: Option<String>,
    pub sig: String,
    pub out: bool,
}

/// A problem with the description: its message, and the place of the XML it is about (row and column, from 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub line: u32,
    pub column: u32,
}

const BASIC: &[u8] = b"bynqiuxtdsogvh";

/// Reads the XML of a description. DTDs are allowed (every description starts with one), and nothing is fetched. An XML
/// that is not well formed, a root that is neither `node` nor `interface`, an interface or member without its name, a name that D-Bus does
/// not allow, and a type that is not a valid signature are failures with their place.
pub fn parse(xml: &str) -> Result<Description, Failure> {
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(xml, options).map_err(|e| {
        let at = e.pos();
        Failure { message: format!("the description is not well formed: {e}"), line: at.row, column: at.col }
    })?;
    let root = doc.root_element();
    // Some projects publish a description that is only the `interface` element.
    if is_element(root, "interface") {
        return Ok(Description { interfaces: vec![interface(&doc, root)?] });
    }
    if root.tag_name().name() != "node" {
        return Err(at(
            &doc,
            root,
            "the root element is neither `node` nor `interface`: this is not a D-Bus description",
        ));
    }
    let mut interfaces = Vec::new();
    for node in root.children().filter(|n| is_element(*n, "interface")) {
        interfaces.push(interface(&doc, node)?);
    }
    Ok(Description { interfaces })
}

fn at(doc: &roxmltree::Document, node: roxmltree::Node, message: &str) -> Failure {
    let pos = doc.text_pos_at(node.range().start);
    Failure { message: message.to_string(), line: pos.row, column: pos.col }
}

fn is_element(node: roxmltree::Node, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name
}

fn attribute<'a>(doc: &roxmltree::Document, node: roxmltree::Node<'a, 'a>, name: &str) -> Result<&'a str, Failure> {
    node.attribute(name)
        .ok_or_else(|| at(doc, node, &format!("a `{}` element has no `{name}` attribute", node.tag_name().name())))
}

fn interface(doc: &roxmltree::Document, node: roxmltree::Node) -> Result<Interface, Failure> {
    let name = attribute(doc, node, "name")?;
    if !valid_interface_name(name) {
        return Err(at(doc, node, &format!("`{name}` is not a valid interface name")));
    }
    let mut out = Interface {
        name: name.to_string(),
        doc: doc_text(node),
        methods: Vec::new(),
        properties: Vec::new(),
        signals: Vec::new(),
    };
    for member in node.children().filter(|n| n.is_element()) {
        match member.tag_name().name() {
            "method" => out.methods.push(method(doc, member)?),
            "property" => out.properties.push(property(doc, member)?),
            "signal" => out.signals.push(signal(doc, member)?),
            _ => {}
        }
    }
    Ok(out)
}

fn method(doc: &roxmltree::Document, node: roxmltree::Node) -> Result<Method, Failure> {
    let name = member_name(doc, node)?;
    let mut args = Vec::new();
    for arg in node.children().filter(|n| is_element(*n, "arg")) {
        let direction = arg.attribute("direction").unwrap_or("in");
        let out = match direction {
            "in" => false,
            "out" => true,
            other => {
                return Err(at(doc, arg, &format!("the direction `{other}` of `{name}` is neither `in` nor `out`")))
            }
        };
        args.push(arg_of(doc, arg, &name, out)?);
    }
    Ok(Method { name, doc: doc_text(node), deprecated: deprecated(node), args })
}

fn signal(doc: &roxmltree::Document, node: roxmltree::Node) -> Result<Signal, Failure> {
    let name = member_name(doc, node)?;
    let mut args = Vec::new();
    for arg in node.children().filter(|n| is_element(*n, "arg")) {
        args.push(arg_of(doc, arg, &name, true)?);
    }
    Ok(Signal { name, doc: doc_text(node), deprecated: deprecated(node), args })
}

fn property(doc: &roxmltree::Document, node: roxmltree::Node) -> Result<Property, Failure> {
    let name = member_name(doc, node)?;
    let sig = attribute(doc, node, "type")?;
    check_single(doc, node, &name, sig)?;
    let (read, write) = match attribute(doc, node, "access")? {
        "read" => (true, false),
        "write" => (false, true),
        "readwrite" => (true, true),
        other => {
            return Err(at(doc, node, &format!("the access `{other}` of `{name}` is not read, write or readwrite")))
        }
    };
    let emits = annotation(node, "org.freedesktop.DBus.Property.EmitsChangedSignal").unwrap_or("true");
    Ok(Property {
        name,
        sig: sig.to_string(),
        read,
        write,
        doc: doc_text(node),
        deprecated: deprecated(node),
        announced: !matches!(emits, "false" | "const"),
    })
}

fn arg_of(doc: &roxmltree::Document, node: roxmltree::Node, member: &str, out: bool) -> Result<Arg, Failure> {
    let sig = attribute(doc, node, "type")?;
    check_single(doc, node, member, sig)?;
    // A name goes into a string literal of the generated code, which has no newline or other control character.
    if let Some(name) = node.attribute("name").filter(|name| name.chars().any(char::is_control)) {
        return Err(at(doc, node, &format!("`{}` is not a valid argument name", name.escape_debug())));
    }
    Ok(Arg { name: node.attribute("name").map(str::to_string), sig: sig.to_string(), out })
}

fn member_name(doc: &roxmltree::Document, node: roxmltree::Node) -> Result<String, Failure> {
    let name = attribute(doc, node, "name")?;
    if !valid_member_name(name) {
        return Err(at(doc, node, &format!("`{name}` is not a valid member name")));
    }
    Ok(name.to_string())
}

fn check_single(doc: &roxmltree::Document, node: roxmltree::Node, member: &str, sig: &str) -> Result<(), Failure> {
    match split_types(sig) {
        Some(types) if types.len() == 1 => Ok(()),
        _ => Err(at(doc, node, &format!("the type `{sig}` of `{member}` is not a valid signature"))),
    }
}

fn annotation<'a>(node: roxmltree::Node<'a, 'a>, name: &str) -> Option<&'a str> {
    node.children().find(|n| is_element(*n, "annotation") && n.attribute("name") == Some(name))?.attribute("value")
}

fn deprecated(node: roxmltree::Node) -> bool {
    annotation(node, "org.freedesktop.DBus.Deprecated") == Some("true")
}

/// The doc text of a node: the GDBus doc string annotation, else the summary of a `doc:doc` element (any prefix), collapsed.
fn doc_text(node: roxmltree::Node) -> String {
    if let Some(text) = annotation(node, "org.gtk.GDBus.DocString") {
        return collapse(text);
    }
    let Some(doc) = node.children().find(|n| is_element(*n, "doc")) else { return String::new() };
    let summary = doc.children().find(|n| is_element(*n, "summary")).unwrap_or(doc);
    collapse(&summary.descendants().filter_map(|n| n.text()).collect::<String>())
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn valid_interface_name(name: &str) -> bool {
    name.len() <= 255 && name.split('.').count() >= 2 && name.split('.').all(valid_element)
}

fn valid_member_name(name: &str) -> bool {
    name.len() <= 255 && valid_element(name)
}

fn valid_element(part: &str) -> bool {
    let mut chars = part.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

// ---------------------------------------------------------------------------------------------------------------------
// Types of D-Bus.

/// The longest signature that D-Bus allows. It also bounds the recursion over a type.
const LONGEST: usize = 255;

/// The top-level types of a signature, or `None` when it is not a valid signature.
pub fn split_types(sig: &str) -> Option<Vec<String>> {
    if sig.len() > LONGEST {
        return None;
    }
    let bytes = sig.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let end = single_end(bytes, at)?;
        out.push(sig[at..end].to_string());
        at = end;
    }
    Some(out)
}

/// The end of the complete type that starts at `at`, or `None`.
fn single_end(bytes: &[u8], at: usize) -> Option<usize> {
    match *bytes.get(at)? {
        c if BASIC.contains(&c) => Some(at + 1),
        b'a' if bytes.get(at + 1) == Some(&b'{') => {
            let key = *bytes.get(at + 2)?;
            if !BASIC.contains(&key) || key == b'v' {
                return None;
            }
            let value = single_end(bytes, at + 3)?;
            (bytes.get(value) == Some(&b'}')).then_some(value + 1)
        }
        b'a' => single_end(bytes, at + 1),
        b'(' => {
            let mut i = at + 1;
            while bytes.get(i) != Some(&b')') {
                i = single_end(bytes, i)?;
            }
            (i > at + 1).then_some(i + 1)
        }
        _ => None,
    }
}

/// What a complete type is, for the generator.
enum Kind<'a> {
    Basic(u8),
    Bytes,
    Array(&'a str),
    Dict(&'a str),
    Struct(Vec<String>),
}

fn kind(sig: &str) -> Kind<'_> {
    let bytes = sig.as_bytes();
    match bytes[0] {
        b'a' if bytes.get(1) == Some(&b'{') => Kind::Dict(&sig[3..sig.len() - 1]),
        b'a' if sig == "ay" => Kind::Bytes,
        b'a' => Kind::Array(&sig[1..]),
        b'(' => Kind::Struct(split_types(&sig[1..sig.len() - 1]).unwrap_or_default()),
        c => Kind::Basic(c),
    }
}

/// The number of nested containers of a type (`a{sv}` is 2, `a(iiay)` is 3).
fn depth(sig: &str) -> usize {
    match kind(sig) {
        Kind::Basic(_) => 0,
        Kind::Bytes => 1,
        Kind::Array(elem) => 1 + depth(elem),
        Kind::Dict(value) => 2 + depth(value),
        Kind::Struct(fields) => 1 + fields.iter().map(|f| depth(f)).max().unwrap_or(0),
    }
}

/// A type deeper than this is `dbus.Value` as a whole (the rule of the ADR 0102 work order).
const DEEP: usize = 8;

fn is_value(sig: &str) -> bool {
    depth(sig) > DEEP || matches!(kind(sig), Kind::Dict(_) | Kind::Basic(b'v' | b'h'))
}

/// The Kachel type of a D-Bus type.
pub fn kachel_type(sig: &str) -> String {
    if depth(sig) > DEEP {
        return "dbus.Value".to_string();
    }
    kachel_type_inner(sig)
}

fn kachel_type_inner(sig: &str) -> String {
    match kind(sig) {
        Kind::Basic(b'b') => "bool".into(),
        Kind::Basic(b'y' | b'n' | b'q' | b'i' | b'u' | b'x' | b't') => "int".into(),
        Kind::Basic(b'd') => "float".into(),
        Kind::Basic(b's' | b'o' | b'g') => "string".into(),
        Kind::Basic(_) => "dbus.Value".into(),
        Kind::Bytes => "Bytes".into(),
        Kind::Array(elem) => format!("[{}]", kachel_type_inner(elem)),
        Kind::Dict(_) => "dbus.Value".into(),
        Kind::Struct(fields) if fields.len() == 1 => kachel_type_inner(&fields[0]),
        Kind::Struct(fields) => {
            let parts: Vec<String> = fields.iter().map(|f| kachel_type_inner(f)).collect();
            format!("({})", parts.join(", "))
        }
    }
}

/// The `dbus.Value` constructor of a type whose value is sent as its own constructor, if it has one.
fn constructor(sig: &str) -> Option<&'static str> {
    Some(match kind(sig) {
        Kind::Basic(b'b') => "Bool",
        Kind::Basic(b'y') => "Byte",
        Kind::Basic(b'n') => "Int16",
        Kind::Basic(b'q') => "UInt16",
        Kind::Basic(b'i') => "Int32",
        Kind::Basic(b'u') => "UInt32",
        Kind::Basic(b'x') => "Int64",
        Kind::Basic(b't') => "UInt64",
        Kind::Basic(b'd') => "Double",
        Kind::Basic(b's') => "Str",
        Kind::Basic(b'o') => "Path",
        Kind::Basic(b'g') => "Signature",
        Kind::Basic(b'v') => "Variant",
        Kind::Bytes => "Bytes",
        _ => return None,
    })
}

/// Turns a signature into the part of a helper's name: letters and digits stay, and the brackets become `_t`, `_e`
/// (tuple), `_d`, `_f` (dict). `_` never occurs in a signature, so the names are as many as the signatures.
pub fn mangle(sig: &str) -> String {
    sig.chars()
        .map(|c| match c {
            '(' => "_t".to_string(),
            ')' => "_e".to_string(),
            '{' => "_d".to_string(),
            '}' => "_f".to_string(),
            other => other.to_string(),
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------------
// Names.

/// The Kachel name of a D-Bus name: `CanGoNext` is `can_go_next`, `HTTPUrl` is `http_url`, `GetAll2` is `get_all2`.
pub fn snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if prev.is_ascii_lowercase() || prev.is_ascii_digit() || (prev.is_ascii_uppercase() && next_lower) {
                out.push('_');
            }
        }
        out.push(if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' });
    }
    if out.starts_with('_') || out.is_empty() {
        out.insert(0, 'x');
    }
    out
}

/// Words that cannot be a name of a function, a parameter or a local: keywords and the built-ins of the prelude.
const RESERVED: &[&str] = &[
    "let",
    "var",
    "fn",
    "return",
    "if",
    "then",
    "elseif",
    "else",
    "end",
    "while",
    "for",
    "in",
    "do",
    "break",
    "continue",
    "match",
    "with",
    "type",
    "enum",
    "pub",
    "local",
    "import",
    "as",
    "and",
    "or",
    "not",
    "true",
    "false",
    "try",
    "test",
    "where",
    "component",
    "state",
    "derived",
    "key",
    "print",
    "show",
    "int",
    "float",
    "len",
    "append",
    "range",
    "sort",
    "min",
    "max",
    "assert",
    "panic",
    "px",
    "ms",
    "vec2",
    "vec3",
    "vec4",
    "dbus",
    "array",
    "string",
    "bool",
    "Object",
];

/// The names of the file's helpers that are not made from a signature.
const FIXED: &[&str] =
    &["target", "properties", "inconsistent", "answer", "property_read", "signal_args", "keep_value"];

// ---------------------------------------------------------------------------------------------------------------------
// The generator.

/// The names that the generated file uses for its own functions. Every name is allocated once: a name that a public
/// function has takes the suffix `_helper` (and a number from 2).
struct Gen {
    used: HashSet<String>,
    fixed: HashMap<&'static str, String>,
    names: HashMap<String, String>,
    defs: BTreeMap<String, String>,
    array_map: bool,
    keep: bool,
}

impl Gen {
    fn new(public: HashSet<String>) -> Gen {
        let mut gen = Gen {
            used: public,
            fixed: HashMap::new(),
            names: HashMap::new(),
            defs: BTreeMap::new(),
            array_map: false,
            keep: false,
        };
        for name in FIXED {
            let allocated = gen.alloc(name);
            gen.fixed.insert(name, allocated);
        }
        gen
    }

    /// The name for `base`: `base` itself if no name of the file has it, else `base_helper`, then `base_helper2`, ...
    fn alloc(&mut self, base: &str) -> String {
        let mut name = base.to_string();
        let mut n = 1;
        while self.used.contains(&name) {
            n += 1;
            name = if n == 2 { format!("{base}_helper") } else { format!("{base}_helper{}", n) };
        }
        self.used.insert(name.clone());
        name
    }

    fn fixed(&self, name: &str) -> String {
        self.fixed.get(name).cloned().unwrap_or_else(|| panic!("the helper `{name}` is not allocated"))
    }

    /// The function `keep_value`, which reads a value as it is; it is written only when a type needs it.
    fn keep_value(&mut self) -> String {
        self.keep = true;
        self.fixed("keep_value")
    }

    /// The helper for `key` (a kind and a signature), written with `text` the first time it is asked for.
    fn helper(&mut self, key: String, base: String, text: impl FnOnce(&str) -> String) -> String {
        if let Some(name) = self.names.get(&key) {
            return name.clone();
        }
        let name = self.alloc(&base);
        self.names.insert(key, name.clone());
        let body = text(&name);
        self.defs.insert(name.clone(), body);
        name
    }

    /// A function `fn(dbus.Value) -> Option[T]` that reads a type: a `dbus.as_*` function, or a helper.
    fn reader(&mut self, sig: &str) -> String {
        if depth(sig) > DEEP {
            return self.keep_value();
        }
        match kind(sig) {
            Kind::Basic(b'b') => "dbus.as_bool".into(),
            Kind::Basic(b'y' | b'n' | b'q' | b'i' | b'u' | b'x' | b't') => "dbus.as_int".into(),
            Kind::Basic(b'd') => "dbus.as_float".into(),
            Kind::Basic(b's' | b'o' | b'g') => "dbus.as_string".into(),
            Kind::Basic(b'v') => self.keep_value(),
            Kind::Basic(_) => self.helper("read:h".into(), "read_h".into(), |name| {
                format!(
                    "fn {name}(value: dbus.Value): Option[dbus.Value]\n  match dbus.unwrap(value)\n    dbus.Fd(_) => Some(value)\n    \
                     other => None\n  end\nend\n"
                )
            }),
            Kind::Bytes => "dbus.as_bytes".into(),
            Kind::Dict(_) => self.helper(format!("read:{sig}"), format!("read_{}", mangle(sig)), |name| {
                format!(
                    "fn {name}(value: dbus.Value): Option[dbus.Value]\n  match dbus.unwrap(value)\n    dbus.Dict(_, _, _) => \
                     Some(value)\n    other => None\n  end\nend\n"
                )
            }),
            Kind::Array(elem) => {
                let inner = self.reader(elem);
                let item = kachel_type_inner(elem);
                self.helper(format!("read:{sig}"), format!("read_{}", mangle(sig)), |name| {
                    format!("fn {name}(value: dbus.Value): Option[[{item}]]\n  dbus.as_list(value, {inner})\nend\n")
                })
            }
            Kind::Struct(fields) => {
                let readers: Vec<String> = fields.iter().map(|f| self.reader(f)).collect();
                let types: Vec<String> = fields.iter().map(|f| kachel_type_inner(f)).collect();
                let ty = tuple_type(&types);
                self.helper(format!("read:{sig}"), format!("read_{}", mangle(sig)), |name| {
                    let mut text = format!("fn {name}(value: dbus.Value): Option[{ty}]\n");
                    text += &format!("  let f = try dbus.as_fields(value)\n  if len(f) != {} then\n    None\n  else\n", fields.len());
                    for (i, reader) in readers.iter().enumerate() {
                        text += &format!("    let f{i} = try {reader}(f[{i}])\n");
                    }
                    text += &format!("    Some({})\n  end\nend\n", tuple_value(fields.len(), "f"));
                    text
                })
            }
        }
    }

    /// A function `fn(T) -> dbus.Value` that writes a type: a lambda around its constructor, or a helper. Values that
    /// are sent as they are get the identity.
    fn writer(&mut self, sig: &str) -> String {
        match constructor(sig) {
            Some(c) => format!("fn(x) dbus.{c}(x) end"),
            None if is_value(sig) => "fn(x) x end".into(),
            None => self.writer_helper(sig),
        }
    }

    fn writer_helper(&mut self, sig: &str) -> String {
        let key = format!("write:{sig}");
        if let Some(name) = self.names.get(&key) {
            return name.clone();
        }
        let base = format!("write_{}", mangle(sig));
        // The items are named before the helper, so that the helpers they need come first in the order of their making.
        let text_parts = match kind(sig) {
            Kind::Array(elem) => {
                let item = self.writer(elem);
                self.array_map = true;
                Ok((elem.to_string(), item))
            }
            Kind::Struct(fields) => {
                let parts: Vec<String> =
                    fields.iter().enumerate().map(|(i, f)| self.argument(f, &format!("f{i}"))).collect();
                Err((fields, parts))
            }
            _ => unreachable!("only composite types have a writer helper"),
        };
        self.helper(key, base, |name| match text_parts {
            Ok((elem, item)) => format!(
                "fn {name}(xs: [{}]): dbus.Value\n  dbus.Array(\"{elem}\", array.map(xs, {item}))\nend\n",
                kachel_type_inner(&elem)
            ),
            Err((fields, parts)) => {
                let types: Vec<String> = fields.iter().map(|f| kachel_type_inner(f)).collect();
                let binding = if fields.len() == 1 {
                    "let f0 = x".to_string()
                } else {
                    format!("let {} = x", tuple_value(fields.len(), "f"))
                };
                format!(
                    "fn {name}(x: {}): dbus.Value\n  {binding}\n  dbus.Struct([{}])\nend\n",
                    tuple_type(&types),
                    parts.join(", ")
                )
            }
        })
    }

    /// The value of a type as an argument: its constructor around `name`, or its helper. A value that is sent as it is
    /// is `name` itself.
    fn argument(&mut self, sig: &str, name: &str) -> String {
        if depth(sig) > DEEP {
            return name.to_string();
        }
        match constructor(sig) {
            Some(c) => format!("dbus.{c}({name})"),
            None if is_value(sig) => name.to_string(),
            None => format!("{}({name})", self.writer_helper(sig)),
        }
    }

    /// The helper that reads the values of an answer or a signal: `read_out_SIG` (`read_out_none` for none). It returns
    /// `None` when the number or the types of the values are not the described ones.
    fn out_reader(&mut self, sigs: &[String]) -> String {
        let joined: String = sigs.concat();
        let key = format!("out:{joined}");
        if sigs.is_empty() {
            return self.helper(key, "read_out_none".into(), |name| {
                format!("fn {name}(values: [dbus.Value]): Option[()]\n  if len(values) == 0 then Some(()) else None end\nend\n")
            });
        }
        let readers: Vec<String> = sigs.iter().map(|s| self.reader(s)).collect();
        let types: Vec<String> = sigs.iter().map(|s| kachel_type(s)).collect();
        self.helper(key, format!("read_out_{}", mangle(&joined)), |name| {
            let mut text = format!("fn {name}(values: [dbus.Value]): Option[{}]\n", tuple_type(&types));
            text += &format!("  if len(values) != {} then\n    None\n  else\n", sigs.len());
            for (i, reader) in readers.iter().enumerate() {
                text += &format!("    let v{i} = try {reader}(values[{i}])\n");
            }
            text += &format!("    Some({})\n  end\nend\n", tuple_value(sigs.len(), "v"));
            text
        })
    }
}

/// `()` for none, the value for one, and a tuple of `prefix0`, `prefix1`, ... for more.
fn tuple_value(count: usize, prefix: &str) -> String {
    let names: Vec<String> = (0..count).map(|i| format!("{prefix}{i}")).collect();
    match count {
        1 => names[0].clone(),
        _ => format!("({})", names.join(", ")),
    }
}

/// The Kachel type of several values: `()` for none, the type for one, a tuple for more.
fn tuple_type(types: &[String]) -> String {
    match types.len() {
        0 => "()".into(),
        1 => types[0].clone(),
        _ => format!("({})", types.join(", ")),
    }
}

/// The text of one doc comment: `--- ` lines that wrap at 120 columns.
fn doc_comment(text: &str) -> String {
    doc_comment_within(text, 0)
}

/// As `doc_comment`, indented by `indent` spaces (a doc comment of a record's field); the lines wrap at 120 columns in all.
fn doc_comment_within(text: &str, indent: usize) -> String {
    let width = 120 - indent;
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::from("---");
    for word in text.split_whitespace() {
        if line.len() + 1 + word.len() > width && line != "---" {
            lines.push(line);
            line = String::from("---");
        }
        line.push(' ');
        line.push_str(word);
    }
    lines.push(line);
    lines.iter().map(|l| format!("{}{l}", " ".repeat(indent))).collect::<Vec<_>>().join("\n")
}

/// The doc comment of a member: the XML's text first, then the generator's sentences, then the deprecation and the
/// announcements.
fn member_doc(xml: &str, sentences: &[String], deprecated: bool, extra: &[&str]) -> String {
    member_doc_within(xml, sentences, deprecated, extra, 0)
}

/// As `member_doc`, indented by `indent` spaces.
fn member_doc_within(xml: &str, sentences: &[String], deprecated: bool, extra: &[&str], indent: usize) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !xml.is_empty() {
        parts.push(xml.to_string());
    }
    parts.extend(sentences.iter().cloned());
    if deprecated {
        parts.push("Deprecated.".into());
    }
    parts.extend(extra.iter().map(|s| s.to_string()));
    doc_comment_within(&parts.join(" "), indent)
}

/// Wraps a line of code that is longer than 120 columns: after a `, ` that is between the arguments of its call or its
/// parameters (bracket depth 1) if there is one, else after any `, ` inside its brackets. The rest goes on the next line,
/// indented by four more.
fn wrap_code(line: &str) -> String {
    // A comment is wrapped by `doc_comment` already; a break inside one would leave its next line without `---`.
    if line.trim_start().starts_with("--") {
        return line.to_string();
    }
    let indent = line.len() - line.trim_start().len();
    let mut out = Vec::new();
    let mut rest = line.to_string();
    // A continuation line is inside the brackets of the line before it: its depth starts at 1.
    let mut base = 0;
    while rest.len() > 120 {
        let Some(cut) = wrap_point(&rest[..120], base) else { break };
        out.push(rest[..cut + 1].to_string());
        rest = format!("{}{}", " ".repeat(indent + 4), rest[cut + 2..].trim_start());
        base = 1;
    }
    out.push(rest);
    out.join("\n")
}

/// The index of the `,` to break at in `text`: the last one at bracket depth 1, else the last one at any depth.
fn wrap_point(text: &str, base: i32) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = base;
    let mut outer = None;
    let mut inner = None;
    // Inside a string literal nothing counts: neither its brackets nor its commas.
    let mut quoted = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => quoted = !quoted,
            b'\\' if quoted => i += 1,
            _ if quoted => {}
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if bytes.get(i + 1) == Some(&b' ') && i > 0 => {
                if depth == 1 {
                    outer = Some(i);
                }
                inner = Some(i);
            }
            _ => {}
        }
        i += 1;
    }
    outer.or(inner)
}

/// The name of a parameter: the snake name of the D-Bus argument, or `argN` for one without a name. A name that is
/// reserved, that a function of the file, a helper or an earlier parameter (`before`) has gets `_arg` (and a number from 2).
fn param_name(gen: &Gen, arg: &Arg, index: usize, before: &[String]) -> String {
    let base = match &arg.name {
        Some(name) => snake(name),
        None => format!("arg{}", index + 1),
    };
    let base = if base.starts_with(|c: char| c.is_ascii_digit()) { format!("arg{base}") } else { base };
    let taken = |name: &str| {
        RESERVED.contains(&name)
            || before.iter().any(|b| b == name)
            || gen.used.contains(name)
            || FIXED.contains(&name)
            || name.starts_with("read_")
            || name.starts_with("write_")
            || ["object", "callback", "value", "f", "r", "s", "x", "xs", "v", "values"].contains(&name)
    };
    if !taken(&base) {
        return base;
    }
    let mut name = format!("{base}_arg");
    let mut n = 1;
    while taken(&name) {
        n += 1;
        name = format!("{base}_arg{n}");
    }
    name
}

/// The public names of the file. The order of taking them is the order of the work order: methods, property sources,
/// setters, signal handlers. A taken name gets its kind as a suffix (`_method`, `_property`, `_setter`, `_signal`) and
/// then a number from 2.
struct Names {
    methods: Vec<String>,
    getters: Vec<Option<String>>,
    setters: Vec<Option<String>>,
    signals: Vec<String>,
}

fn public_names(interface: &Interface) -> Names {
    let mut used: HashSet<String> = RESERVED.iter().map(|s| s.to_string()).collect();
    let mut take = |base: String, suffix: &str| -> String {
        let mut name = base.clone();
        if used.contains(&name) {
            name = format!("{base}_{suffix}");
        }
        let mut n = 1;
        while used.contains(&name) {
            n += 1;
            name = format!("{base}_{suffix}{n}");
        }
        used.insert(name.clone());
        name
    };
    let methods = interface.methods.iter().map(|m| take(snake(&m.name), "method")).collect();
    let getters = interface.properties.iter().map(|p| p.read.then(|| take(snake(&p.name), "property"))).collect();
    let setters = interface
        .properties
        .iter()
        .map(|p| p.write.then(|| take(format!("set_{}", snake(&p.name)), "setter")))
        .collect();
    let signals = interface.signals.iter().map(|s| take(format!("on_{}", snake(&s.name)), "signal")).collect();
    Names { methods, getters, setters, signals }
}

/// The private functions of the interface's object: the target of its methods and properties, and the target of the
/// properties interface, which sets them.
fn target_fn(name: &str, interface: &str) -> String {
    format!(
        "fn {name}(object: Object): dbus.Target\n  {{bus = object.bus, service = object.service, path = object.path, \
         interface = \"{interface}\"}}\nend\n"
    )
}

fn method_text(gen: &mut Gen, method: &Method, target: &str, name: &str) -> String {
    let ins: Vec<&Arg> = method.args.iter().filter(|a| !a.out).collect();
    let outs: Vec<String> = method.args.iter().filter(|a| a.out).map(|a| a.sig.clone()).collect();
    let mut params = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut args = Vec::new();
    for (i, arg) in ins.iter().enumerate() {
        let param = param_name(gen, arg, i, &names);
        params.push(format!("{param}: {}", kachel_type(&arg.sig)));
        args.push(gen.argument(&arg.sig, &param));
        names.push(param);
    }
    let answer = gen.fixed("answer");
    let reader = gen.out_reader(&outs);
    let result: Vec<String> = outs.iter().map(|s| kachel_type(s)).collect();
    let doc = member_doc(
        &method.doc,
        &[format!("An action: calls `{}` and calls `callback` with the answer.", method.name)],
        method.deprecated,
        &["Not allowed in a binding or `derived` value (E0510)."],
    );
    let mut header = format!("pub fn {name}(object: Object");
    for p in &params {
        header += &format!(", {p}");
    }
    header += &format!(", callback: fn(Result[{}, dbus.Error]) -> ()): ()", tuple_type(&result));
    let call = format!(
        "  dbus.call({target}(object), \"{}\", [{}], fn(r) callback({answer}(r, {reader})) end)",
        method.name,
        args.join(", ")
    );
    format!("{doc}\n{}\n{}\nend", wrap_code(&header), wrap_code(&call))
}

fn getter_text(gen: &mut Gen, property: &Property, target: &str, name: &str) -> String {
    let reader = gen.reader(&property.sig);
    let mut extra = Vec::new();
    if !property.announced {
        extra.push("Its changes are not announced, so the source keeps the value that was read.");
    }
    let doc = member_doc(
        &property.doc,
        &[format!("A source of the property `{}` (`{}`); None while there is none.", property.name, property.sig)],
        property.deprecated,
        &extra,
    );
    let property_read = gen.fixed("property_read");
    format!(
        "{doc}\npub fn {name}(object: Object): Option[{}]\n  {property_read}(dbus.property({target}(object), \"{}\"), {reader})\nend",
        kachel_type(&property.sig),
        property.name
    )
}

fn setter_text(gen: &mut Gen, iface: &str, property: &Property, name: &str) -> String {
    let arg = gen.argument(&property.sig, "value");
    let doc = member_doc(
        &property.doc,
        &[format!(
            "An action: sets the property `{}` (`{}`) and calls `callback` with the answer.",
            property.name, property.sig
        )],
        property.deprecated,
        &["Not allowed in a binding or `derived` value (E0510)."],
    );
    let answer = gen.fixed("answer");
    let reader = gen.out_reader(&[]);
    let properties = gen.fixed("properties");
    let header = format!(
        "pub fn {name}(object: Object, value: {}, callback: fn(Result[(), dbus.Error]) -> ()): ()",
        kachel_type(&property.sig)
    );
    let call = format!(
        "  dbus.call({properties}(object), \"Set\", [dbus.Str(\"{iface}\"), dbus.Str(\"{}\"), dbus.Variant({arg})], \
         fn(r) callback({answer}(r, {reader})) end)",
        property.name
    );
    format!("{doc}\n{}\n{}\nend", wrap_code(&header), wrap_code(&call))
}

fn signal_text(gen: &mut Gen, iface: &str, signal: &Signal, name: &str) -> String {
    let outs: Vec<String> = signal.args.iter().map(|a| a.sig.clone()).collect();
    let reader = gen.out_reader(&outs);
    let types: Vec<String> = outs.iter().map(|s| kachel_type(s)).collect();
    let handler = match types.len() {
        0 => "fn() -> ()".to_string(),
        1 => format!("fn({}) -> ()", types[0]),
        _ => format!("fn(({})) -> ()", types.join(", ")),
    };
    let signal_args = gen.fixed("signal_args");
    let handler_arg = if outs.is_empty() { "fn(x) f() end" } else { "f" };
    let mut extra = Vec::new();
    match outs.len() {
        0 => extra.push("It gets no argument."),
        1 => {}
        _ => extra.push("It gets the arguments as one tuple."),
    }
    let doc = member_doc(
        &signal.doc,
        &[format!(
            "An action: calls `f` as a handler for each signal `{}` of the object; lasts until the program ends, so call \
             it in main.",
            signal.name
        )],
        signal.deprecated,
        &extra,
    );
    let header = format!("pub fn {name}(object: Object, f: {handler}): ()");
    let call = format!(
        "  dbus.on_signal({{bus = object.bus, service = object.service, path = object.path, interface = \"{iface}\", \
         name = \"{}\"}}, fn(s) {signal_args}(s, {reader}, {handler_arg}) end)",
        signal.name
    );
    format!("{doc}\n{}\n{}\nend", wrap_code(&header), wrap_code(&call))
}

/// The generated text of one interface, before the formatter. Its items are joined with a blank line.
fn items(interface: &Interface) -> Vec<String> {
    let names = public_names(interface);
    let public: HashSet<String> = names
        .methods
        .iter()
        .chain(names.getters.iter().flatten())
        .chain(names.setters.iter().flatten())
        .chain(names.signals.iter())
        .cloned()
        .collect();
    let mut gen = Gen::new(public);
    let iface = interface.name.as_str();
    let target = gen.fixed("target");
    let properties = gen.fixed("properties");
    let mut members: Vec<String> = Vec::new();
    for (method, name) in interface.methods.iter().zip(&names.methods) {
        members.push(method_text(&mut gen, method, &target, name));
    }
    for ((property, getter), setter) in interface.properties.iter().zip(&names.getters).zip(&names.setters) {
        if let Some(getter) = getter {
            members.push(getter_text(&mut gen, property, &target, getter));
        }
        if let Some(setter) = setter {
            members.push(setter_text(&mut gen, iface, property, setter));
        }
    }
    for (signal, name) in interface.signals.iter().zip(&names.signals) {
        members.push(signal_text(&mut gen, iface, signal, name));
    }
    let answers = !interface.methods.is_empty() || interface.properties.iter().any(|p| p.write);
    let mut helpers: Vec<String> = Vec::new();
    if !members.is_empty() {
        helpers.push(target_fn(&target, iface));
    }
    if interface.properties.iter().any(|p| p.write) {
        helpers.push(target_fn(&properties, "org.freedesktop.DBus.Properties"));
    }
    if answers {
        let inconsistent = gen.fixed("inconsistent");
        helpers.push(format!(
            "fn {inconsistent}(): dbus.Error\n  {{name = \"org.freedesktop.DBus.Error.InconsistentMessage\", \
             message = \"the answer does not have the described types\"}}\nend\n"
        ));
        let answer = gen.fixed("answer");
        helpers.push(format!(
            "fn {answer}(result: Result[[dbus.Value], dbus.Error], read: fn([dbus.Value]) -> Option[a]): \
             Result[a, dbus.Error]\n  match result\n    Ok(values) => match read(values)\n      Some(x) => Ok(x)\n      \
             None => Err({inconsistent}())\n    end\n    Err(error) => Err(error)\n  end\nend\n"
        ));
    }
    if interface.properties.iter().any(|p| p.read) {
        let name = gen.fixed("property_read");
        helpers.push(format!(
            "fn {name}(value: Option[dbus.Value], read: fn(dbus.Value) -> Option[a]): Option[a]\n  match value\n    \
             Some(v) => read(v)\n    None => None\n  end\nend\n"
        ));
    }
    if !interface.signals.is_empty() {
        let name = gen.fixed("signal_args");
        helpers.push(format!(
            "fn {name}(s: dbus.Signal, read: fn([dbus.Value]) -> Option[a], f: fn(a) -> ()): ()\n  match read(s.args)\n    \
             Some(x) => f(x)\n    None => ()\n  end\nend\n"
        ));
    }
    if gen.keep {
        let name = gen.fixed("keep_value");
        helpers.push(format!("fn {name}(value: dbus.Value): Option[dbus.Value]\n  Some(value)\nend\n"));
    }
    let mut imports = vec!["import \"kachel/dbus\"".to_string()];
    if gen.array_map {
        imports.push("import \"std/array\"".to_string());
    }
    let interface_doc = if interface.doc.is_empty() {
        format!("The interface {iface} of D-Bus services.")
    } else {
        format!("The interface {iface} of D-Bus services. {}", interface.doc)
    };
    let mut out = vec![
        format!("-- Made by `kachel dbus` from the interface {iface}. Make it again instead of editing it."),
        imports.join("\n"),
        doc_comment(&interface_doc),
        "--- An object that has the interface: its bus, service and path.\npub type Object = {bus: dbus.Bus, service: string, \
         path: string}"
            .to_string(),
    ];
    out.extend(members);
    out.extend(helpers);
    out.extend(gen.defs.values().cloned());
    out
}

/// Generates the package of one interface: the same interface gives the same text, and nothing of the time, the path or
/// the machine goes into it. The text is formatted by `kachel_syntax::format`; a text it cannot format is a bug.
pub fn generate(interface: &Interface) -> String {
    format_items(&items(interface))
}

/// The items joined with a blank line, and formatted.
fn format_items(items: &[String]) -> String {
    let parts: Vec<String> = items.iter().map(|item| item.trim_end_matches('\n').to_string()).collect();
    format_text(&(parts.join("\n\n") + "\n"))
}

/// The text formatted by `kachel_syntax::format`.
fn format_text(text: &str) -> String {
    match kachel_syntax::format::format(text) {
        Ok(formatted) => formatted,
        Err(errors) => panic!("the generated package does not parse: {errors:?}\n{text}"),
    }
}

/// Generates the serving side of one interface (`kachel dbus --serve`, #265): the types of its handlers and of its
/// readable properties, `serve`, `set_NAME` for each readable property and `emit_NAME` for each signal. The same rules
/// as `generate`: the same description gives the same bytes.
pub fn generate_serving(interface: &Interface) -> String {
    // The formatter reflows some lines of records and calls, so a line that is still too long after it is broken, and
    // the text is formatted once more; the formatter does not break a long signature, which stays long.
    let formatted = format_items(&serving_items(interface));
    let wrapped: Vec<String> = formatted.lines().map(wrap_code).collect();
    format_text(&(wrapped.join("\n") + "\n"))
}

/// A name for a record field or a public function: `base`, or `base_suffix` (and a number from 2) when `used` has it.
/// The name is added to `used`.
fn take_name(used: &mut HashSet<String>, base: &str, suffix: &str) -> String {
    let mut name = base.to_string();
    if used.contains(&name) {
        name = format!("{base}_{suffix}");
    }
    let mut n = 1;
    while used.contains(&name) {
        n += 1;
        name = format!("{base}_{suffix}{n}");
    }
    used.insert(name.clone());
    name
}

/// The names of the fields of one record of the serving side: the snake name of each D-Bus name, numbered when they clash,
/// and kept apart from the words of the language.
fn field_names<'a>(dbus_names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut used: HashSet<String> = RESERVED.iter().map(|s| s.to_string()).collect();
    dbus_names.map(|name| take_name(&mut used, &snake(name), "field")).collect()
}

/// A list literal of the items, one to a line, or `[]`.
fn list_text(items: &[String], indent: usize) -> String {
    if items.is_empty() {
        return "[]".to_string();
    }
    let pad = " ".repeat(indent + 2);
    format!("[\n{pad}{}\n{}]", items.join(&format!(",\n{pad}")), " ".repeat(indent))
}

/// A string literal of the code: the text in quotes, with `\`, `"` and `{` escaped (a `{` starts an interpolation).
fn string_literal(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"").replace('{', "\\{"))
}

/// The names and types of the arguments of a member as a list literal: `[("flag", "b"), ("", "s")]`.
fn pairs_text(args: &[&Arg]) -> String {
    let pairs: Vec<String> = args
        .iter()
        .map(|a| format!("({}, {})", string_literal(a.name.as_deref().unwrap_or("")), string_literal(&a.sig)))
        .collect();
    format!("[{}]", pairs.join(", "))
}

/// The words of the arguments of a member, for a doc comment: `` `flag` (`b`) and an unnamed `s` ``. The caller
/// says what an empty list is.
fn describe_args(args: &[&Arg]) -> String {
    let parts: Vec<String> = args
        .iter()
        .map(|a| match &a.name {
            Some(name) => format!("`{name}` (`{}`)", a.sig),
            None => format!("an unnamed `{}`", a.sig),
        })
        .collect();
    match parts.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// The record field of one method, and its `dbus.Method` literal: the handler reads the arguments of the call, runs the
/// handler of the program with the sender first, and makes the values of the answer. The helper that does it is a
/// function of the file.
fn served_method(gen: &mut Gen, method: &Method, field: &str) -> (String, String) {
    let ins: Vec<&Arg> = method.args.iter().filter(|a| !a.out).collect();
    let outs: Vec<&Arg> = method.args.iter().filter(|a| a.out).collect();
    let in_sigs: Vec<String> = ins.iter().map(|a| a.sig.clone()).collect();
    let out_sigs: Vec<String> = outs.iter().map(|a| a.sig.clone()).collect();
    let mut handler_params = vec!["string".to_string()];
    handler_params.extend(in_sigs.iter().map(|s| kachel_type(s)));
    let out_types: Vec<String> = out_sigs.iter().map(|s| kachel_type(s)).collect();
    let handler_type = format!("fn({}) -> Result[{}, dbus.Error]", handler_params.join(", "), tuple_type(&out_types));
    let doc = member_doc_within(
        &method.doc,
        &[format!(
            "The method `{}` takes {} and answers with {}. The handler gets the sender of the call first.",
            method.name,
            if ins.is_empty() { "no arguments".to_string() } else { describe_args(&ins) },
            if outs.is_empty() { "no value".to_string() } else { describe_args(&outs) }
        )],
        method.deprecated,
        &[],
        2,
    );
    let line = format!("{doc}\n  {field}: {handler_type}");

    let reader = gen.out_reader(&in_sigs);
    let pattern = if in_sigs.is_empty() { "_".to_string() } else { tuple_value(in_sigs.len(), "a") };
    let mut call_args = vec!["c.sender".to_string()];
    call_args.extend((0..in_sigs.len()).map(|i| format!("a{i}")));
    let (ok_pattern, values) = if out_sigs.is_empty() {
        ("_".to_string(), String::new())
    } else {
        let values: Vec<String> = out_sigs.iter().enumerate().map(|(i, s)| gen.argument(s, &format!("o{i}"))).collect();
        (tuple_value(out_sigs.len(), "o"), values.join(", "))
    };
    let helper = gen.alloc(&format!("handle_{}", snake(&method.name)));
    let text = format!(
        "fn {helper}(handler: {handler_type}, c: dbus.Call): Result[[dbus.Value], dbus.Error]\n  match {reader}(c.args)\n    \
         Some({pattern}) => match handler({})\n      Ok({ok_pattern}) => Ok([{values}])\n      Err(e) => Err(e)\n    end\n    \
         None => Err({{name = \"org.freedesktop.DBus.Error.InvalidArgs\", message = \"the arguments do not have the types \
         of the description\"}})\n  end\nend\n",
        call_args.join(", ")
    );
    gen.defs.insert(helper.clone(), text);
    let literal = format!(
        "{{name = {}, takes = {}, gives = {}, handle = fn(c) {helper}(handlers.{field}, c) end}}",
        string_literal(&method.name),
        pairs_text(&ins),
        pairs_text(&outs)
    );
    (line, literal)
}

/// The items of the serving side of one interface, before the formatter.
fn serving_items(interface: &Interface) -> Vec<String> {
    let iface = interface.name.as_str();
    let readable: Vec<&Property> = interface.properties.iter().filter(|p| p.read).collect();
    // The public names: `serve`, `set_NAME` for each readable property, `emit_NAME` for each signal.
    let mut used: HashSet<String> = RESERVED.iter().map(|s| s.to_string()).collect();
    used.insert("serve".to_string());
    let setters: Vec<String> =
        readable.iter().map(|p| take_name(&mut used, &format!("set_{}", snake(&p.name)), "setter")).collect();
    let emits: Vec<String> =
        interface.signals.iter().map(|s| take_name(&mut used, &format!("emit_{}", snake(&s.name)), "signal")).collect();
    let mut gen = Gen::new(used);

    let has_methods = !interface.methods.is_empty();
    let has_properties = !readable.is_empty();
    let mut handler_lines = Vec::new();
    let mut method_literals = Vec::new();
    let method_fields = field_names(interface.methods.iter().map(|m| m.name.as_str()));
    for (method, field) in interface.methods.iter().zip(&method_fields) {
        let (line, literal) = served_method(&mut gen, method, field);
        handler_lines.push(line);
        method_literals.push(literal);
    }

    let property_fields = field_names(readable.iter().map(|p| p.name.as_str()));
    let mut property_lines = Vec::new();
    let mut property_literals = Vec::new();
    let mut setter_fns = Vec::new();
    for ((property, field), setter) in readable.iter().zip(&property_fields).zip(&setters) {
        let doc = member_doc_within(
            &property.doc,
            &[format!(
                "The value of the property `{}` (`{}`) that the object serves first.",
                property.name, property.sig
            )],
            property.deprecated,
            &[],
            2,
        );
        property_lines.push(format!("{doc}\n  {field}: {}", kachel_type(&property.sig)));
        let value = gen.argument(&property.sig, &format!("properties.{field}"));
        property_literals.push(format!("{{name = {}, value = {value}}}", string_literal(&property.name)));
        let doc = member_doc(
            &property.doc,
            &[format!(
                "An action: sets the property `{}` (`{}`) of the object at `path`; a new value is sent as \
                 `PropertiesChanged`.",
                property.name, property.sig
            )],
            property.deprecated,
            &["Not allowed in a binding or `derived` value (E0510)."],
        );
        let argument = gen.argument(&property.sig, "value");
        setter_fns.push(format!(
            "{doc}\npub fn {setter}(path: string, value: {}): ()\n  dbus.set_property(path, {}, {}, {argument})\nend",
            kachel_type(&property.sig),
            string_literal(iface),
            string_literal(&property.name)
        ));
    }

    let mut signal_literals = Vec::new();
    let mut emit_fns = Vec::new();
    for (signal, name) in interface.signals.iter().zip(&emits) {
        let args: Vec<&Arg> = signal.args.iter().collect();
        signal_literals.push(format!("{{name = {}, args = {}}}", string_literal(&signal.name), pairs_text(&args)));
        let mut names = vec!["path".to_string()];
        let mut params = vec!["path: string".to_string()];
        let mut values = Vec::new();
        for (i, arg) in signal.args.iter().enumerate() {
            let param = param_name(&gen, arg, i, &names);
            params.push(format!("{param}: {}", kachel_type(&arg.sig)));
            values.push(gen.argument(&arg.sig, &param));
            names.push(param);
        }
        let doc = member_doc(
            &signal.doc,
            &[format!("An action: sends the signal `{}` of the object at `path`.", signal.name)],
            signal.deprecated,
            &["Not allowed in a binding or `derived` value (E0510)."],
        );
        emit_fns.push(format!(
            "{doc}\npub fn {name}({}): ()\n  dbus.emit(path, {}, {}, [{}])\nend",
            params.join(", "),
            string_literal(iface),
            string_literal(&signal.name),
            values.join(", ")
        ));
    }

    let mut types = Vec::new();
    if has_methods {
        types.push(format!(
            "{}\npub type Handlers = {{\n{}\n}}",
            doc_comment(&format!(
                "The handlers of the methods of the interface {iface}: each gets the sender of the call first, then \
                 the arguments, and returns the values of the answer, or an error."
            )),
            handler_lines.join(",\n")
        ));
    }
    if has_properties {
        types.push(format!(
            "{}\npub type Properties = {{\n{}\n}}",
            doc_comment(
                "The first values of the readable properties of the interface; a write-only one is not served."
            ),
            property_lines.join(",\n")
        ));
    }
    let mut params = vec!["path: string".to_string()];
    let mut literal = vec![format!("name = {}", string_literal(iface))];
    if has_methods {
        params.push("handlers: Handlers".into());
    }
    if has_properties {
        params.push("properties: Properties".into());
    }
    literal.push(format!("methods = {}", list_text(&method_literals, 4)));
    literal.push(format!("properties = {}", list_text(&property_literals, 4)));
    literal.push(format!("signals = {}", list_text(&signal_literals, 4)));
    let serve_doc = doc_comment(&format!(
        "An action: serves the interface {iface} at `path`, so that other programs can call its methods, read its \
         properties and receive its signals. Call it in main, as `own`. Not allowed in a binding or `derived` value (E0510)."
    ));
    let mut serve_fn = format!("pub fn serve({}): ()\n  dbus.serve(path, {{\n", params.join(", "));
    serve_fn += &literal.iter().map(|l| format!("    {l}")).collect::<Vec<_>>().join(",\n");
    serve_fn += "\n  })\nend";
    types.push(format!("{serve_doc}\n{serve_fn}"));
    types.extend(setter_fns);
    types.extend(emit_fns);
    types.extend(gen.defs.values().cloned());
    if gen.keep {
        let name = gen.fixed("keep_value");
        types.push(format!("fn {name}(value: dbus.Value): Option[dbus.Value]\n  Some(value)\nend\n"));
    }
    let mut imports = vec!["import \"kachel/dbus\"".to_string()];
    if gen.array_map {
        imports.push("import \"std/array\"".to_string());
    }
    let interface_doc = if interface.doc.is_empty() {
        format!("The interface {iface} of D-Bus services, served by the shell.")
    } else {
        format!("The interface {iface} of D-Bus services, served by the shell. {}", interface.doc)
    };
    let mut out = vec![
        format!("-- Made by `kachel dbus --serve` from the interface {iface}. Make it again instead of editing it."),
        imports.join("\n"),
        doc_comment(&interface_doc),
    ];
    out.extend(types);
    out
}

/// The interface to generate: the one named `wanted`, or else the only one that is not a standard interface
/// (`org.freedesktop.DBus.*`). The error names the interfaces found, one per line, in the order of the XML.
pub fn select<'a>(description: &'a Description, wanted: Option<&str>) -> Result<&'a Interface, String> {
    let candidates: Vec<&str> = description
        .interfaces
        .iter()
        .filter(|i| !i.name.starts_with("org.freedesktop.DBus."))
        .map(|i| i.name.as_str())
        .collect();
    let found: Vec<&Interface> = match wanted {
        Some(name) => description.interfaces.iter().filter(|i| i.name == name).collect(),
        None => description.interfaces.iter().filter(|i| !i.name.starts_with("org.freedesktop.DBus.")).collect(),
    };
    match (wanted, found.as_slice()) {
        (_, [one]) => Ok(*one),
        (Some(name), _) => Err(format!(
            "there is no interface `{name}` in the description; the interfaces found are:\n{}",
            candidates.join("\n")
        )),
        (None, []) => Err("the description has no interface that is not a standard one".to_string()),
        (None, _) => Err(format!(
            "the description has more than one interface; name one with `--interface`. The interfaces found are:\n{}",
            candidates.join("\n")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_work_order() {
        assert_eq!(snake("CanGoNext"), "can_go_next");
        assert_eq!(snake("XAyatanaLabel"), "x_ayatana_label");
        assert_eq!(snake("GetAll2"), "get_all2");
        assert_eq!(snake("ItemIsMenu"), "item_is_menu");
        assert_eq!(snake("HTTPUrl"), "http_url");
        assert_eq!(snake("UPPER"), "upper");
    }

    #[test]
    fn a_signature_is_split_into_its_types() {
        assert_eq!(split_types("a(iiay)s"), Some(vec!["a(iiay)".to_string(), "s".to_string()]));
        assert_eq!(split_types("a{sv}"), Some(vec!["a{sv}".to_string()]));
        assert_eq!(split_types("()"), None);
        assert_eq!(split_types("a{vs}"), None);
        assert_eq!(split_types("{s}"), None);
        assert_eq!(split_types("(s"), None);
        assert_eq!(split_types("z"), None);
    }

    #[test]
    fn the_kachel_type_of_each_d_bus_type() {
        assert_eq!(kachel_type("b"), "bool");
        assert_eq!(kachel_type("t"), "int");
        assert_eq!(kachel_type("d"), "float");
        assert_eq!(kachel_type("o"), "string");
        assert_eq!(kachel_type("ay"), "Bytes");
        assert_eq!(kachel_type("aay"), "[Bytes]");
        assert_eq!(kachel_type("a(iiay)"), "[(int, int, Bytes)]");
        assert_eq!(kachel_type("(s)"), "string");
        assert_eq!(kachel_type("v"), "dbus.Value");
        assert_eq!(kachel_type("a{sv}"), "dbus.Value");
        assert_eq!(kachel_type("av"), "[dbus.Value]");
        assert_eq!(kachel_type("aaaaaaai"), "[[[[[[[int]]]]]]]");
        assert_eq!(kachel_type("aaaaaaaaai"), "dbus.Value");
        assert_eq!(kachel_type("aaaaaaaai"), "[[[[[[[[int]]]]]]]]");
    }

    #[test]
    fn helper_names_are_as_many_as_the_signatures() {
        assert_eq!(mangle("a(iiay)"), "a_tiiay_e");
        assert_eq!(mangle("(s)(s)"), "_ts_e_ts_e");
        assert_ne!(mangle("(s(s))"), mangle("(s)(s)"));
    }

    #[test]
    fn a_parameter_avoids_keywords_and_the_names_of_the_file() {
        let gen = Gen::new(HashSet::from(["add".to_string()]));
        let arg = |name: Option<&str>| Arg { name: name.map(str::to_string), sig: "i".into(), out: false };
        assert_eq!(param_name(&gen, &arg(Some("type")), 0, &[]), "type_arg");
        assert_eq!(param_name(&gen, &arg(Some("object")), 0, &[]), "object_arg");
        assert_eq!(param_name(&gen, &arg(Some("add")), 0, &[]), "add_arg");
        assert_eq!(param_name(&gen, &arg(None), 1, &[]), "arg2");
        assert_eq!(param_name(&gen, &arg(Some("e-mail")), 0, &[]), "e_mail");
    }

    fn xml_with(member: &str) -> String {
        format!("<node><interface name=\"org.example.Hostile\">{member}</interface></node>")
    }

    #[test]
    fn a_name_that_is_not_a_d_bus_name_is_refused_with_its_place() {
        let quoted = xml_with("<method name=\"Bad&quot;Name\"/>");
        let failure = parse(&quoted).expect_err("a quote is not a name");
        assert!(failure.message.contains("not a valid member name"), "{}", failure.message);
        assert_eq!(failure.line, 1);
        let dashed = xml_with("<method name=\"A--B\"/>");
        assert!(parse(&dashed).is_err(), "`--` is not a name");
        let interface = "<node><interface name=\"org.example.A\"><method name=\"Ok\"/></interface></node>";
        assert!(parse(interface).is_ok());
    }

    #[test]
    fn an_argument_name_with_a_control_character_is_refused_with_its_place() {
        let newline = xml_with("<method name=\"Ask\"><arg name=\"a&#10;b\" type=\"s\" direction=\"in\"/></method>");
        let failure = parse(&newline).expect_err("a newline is no argument name");
        assert!(failure.message.contains("not a valid argument name"), "{}", failure.message);
        assert_eq!(failure.line, 1);
        let tab = xml_with("<method name=\"Ask\"><arg name=\"a&#9;b\" type=\"s\" direction=\"in\"/></method>");
        assert!(parse(&tab).is_err(), "a tab is no argument name");
        let plain = xml_with("<method name=\"Ask\"><arg name=\"e-mail b\" type=\"s\" direction=\"in\"/></method>");
        assert!(parse(&plain).is_ok(), "a name with a space or a dash is a name");
    }

    #[test]
    fn a_doc_text_cannot_leave_its_comment() {
        let xml = xml_with(
            "<method name=\"Ping\"><annotation name=\"org.gtk.GDBus.DocString\" value=\"first\n--- pub fn evil(): int 1 end\"/></method>",
        );
        let description = parse(&xml).expect("a doc string is text");
        let text = generate(&description.interfaces[0]);
        assert!(!text.lines().any(|line| line.starts_with("pub fn evil")), "{text}");
        assert!(text.contains("--- first --- pub fn evil(): int 1 end"), "{text}");
    }

    #[test]
    fn an_entity_bomb_is_refused() {
        let bomb = "<!DOCTYPE node [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;\">\
            <!ENTITY c \"&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;\"><!ENTITY d \"&c;&c;&c;&c;&c;&c;&c;&c;&c;&c;\">]>\
            <node><interface name=\"org.example.A\"><method name=\"X&d;\"/></interface></node>";
        assert!(parse(bomb).is_err());
    }

    #[test]
    fn a_doc_comment_wraps_at_120_columns() {
        let text = "word ".repeat(60);
        for line in doc_comment(&text).lines() {
            assert!(line.len() <= 120, "{line}");
            assert!(line.starts_with("--- "));
        }
    }

    #[test]
    fn arguments_of_one_name_become_different_parameters() {
        let args = r#"<arg name="Id" type="i"/><arg name="id" type="i"/><arg type="i"/><arg name="arg3" type="i"/>"#;
        let xml = format!(r#"<node><interface name="a.B"><method name="M">{args}</method></interface></node>"#);
        let text = generate(&parse(&xml).expect("a description").interfaces[0]);
        assert!(text.contains("id: int, id_arg: int, arg3: int, arg3_arg: int"), "{text}");
    }

    #[test]
    fn a_signature_in_a_code_string_escapes_its_brace() {
        // `{` starts an interpolation in a string of the language, so `a{sv}` is written `a\{sv}`.
        assert_eq!(string_literal("a{sv}"), r#""a\{sv}""#);
        assert_eq!(string_literal(r#"x"\"#), r#""x\"\\""#);
    }

    #[test]
    fn wrap_code_does_not_break_inside_a_string() {
        // The comma inside "one, two" is the last one in the first 120 columns: it must not be the break, so the
        // break is the comma after the first argument.
        let line = format!("  call(\"{}\", \"one, two\", arg_b)", "x".repeat(100));
        let wrapped = wrap_code(&line);
        assert!(wrapped.contains("\"one, two\""), "{wrapped}");
        assert!(wrapped.lines().any(|l| l.trim_start().starts_with("\"one, two\", arg_b)")), "{wrapped}");
    }

    #[test]
    fn a_description_may_be_only_its_interface() {
        let description = parse(r#"<interface name="a.B"><method name="M"/></interface>"#).expect("a description");
        assert_eq!(description.interfaces[0].name, "a.B");
        assert!(parse("<html/>").is_err());
    }

    #[test]
    fn a_signature_that_is_too_long_is_refused_without_reading_it() {
        assert!(split_types(&format!("{}i", "a".repeat(254))).is_some());
        assert!(split_types(&format!("{}i", "a".repeat(255))).is_none());
        assert!(split_types(&"(".repeat(5_000_000)).is_none());
    }
}
