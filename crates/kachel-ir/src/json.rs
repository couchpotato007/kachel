//! `std/json` at run time (M2 ticket #22, ADR 0020). `encode` works from the value alone. `decode` follows the
//! schema the checker recorded for the call, and reports the JSON path of the first mismatch.

use crate::interp::{Key, Value};
use crate::{Component, JsonSchema, JsonShape, Program};
use indexmap::IndexMap;
use serde_json::{Map, Number, Value as Json};
use std::rc::Rc;

/// The compact JSON text of a value of a `serde` type (no whitespace).
pub fn encode(program: &Program, v: &Value) -> String {
    serde_json::to_string(&to_json(program, v)).expect("a JSON value always prints")
}

/// Whether a value is `None`: an absent record field when it is encoded.
fn is_none(program: &Program, v: &Value) -> bool {
    matches!(v, Value::Variant { enum_id, payload, .. } if is_prelude(program, *enum_id, "Option") && payload.is_empty())
}

fn is_prelude(program: &Program, enum_id: usize, name: &str) -> bool {
    let def = &program.enums[enum_id];
    def.prelude && def.name == name
}

fn to_json(program: &Program, v: &Value) -> Json {
    match v {
        Value::Signal(_) | Value::Region(_) => Json::Null,
        Value::Int(n) | Value::Duration(n) | Value::Time(n) => Json::Number((*n).into()),
        Value::Float(x) | Value::Length(x) => Number::from_f64(*x).map_or(Json::Null, Json::Number),
        Value::Color([r, g, b, a]) => Json::String(format!("#{r:02x}{g:02x}{b:02x}{a:02x}")),
        Value::Str(s) => Json::String(s.to_string()),
        Value::Bool(b) => Json::Bool(*b),
        Value::Unit => Json::Null,
        Value::Tuple(items) => Json::Array(items.iter().map(|i| to_json(program, i)).collect()),
        Value::Array(items) => Json::Array(items.iter().map(|i| to_json(program, i)).collect()),
        Value::Record(fields) => {
            let mut map = Map::new();
            for (label, field) in fields.iter() {
                if !is_none(program, field) {
                    map.insert(label.to_string(), to_json(program, field));
                }
            }
            Json::Object(map)
        }
        Value::Map(entries) => {
            let mut map = Map::new();
            for (key, value) in entries.iter() {
                let Value::Str(k) = &key.0 else {
                    unreachable!("sema allows only string keys in a serde map")
                };
                map.insert(k.to_string(), to_json(program, value));
            }
            Json::Object(map)
        }
        Value::Variant { enum_id, tag, payload } => {
            // `Option`: `None` is null and `Some(x)` is `x` (ADR 0020). Other enums are externally tagged.
            if is_prelude(program, *enum_id, "Option") {
                return match payload.first() {
                    Some(x) => to_json(program, x),
                    None => Json::Null,
                };
            }
            let name = program.enums[*enum_id].variants[*tag].0.clone();
            match payload.len() {
                0 => Json::String(name),
                1 => tagged(name, to_json(program, &payload[0])),
                _ => tagged(name, Json::Array(payload.iter().map(|p| to_json(program, p)).collect())),
            }
        }
        Value::Function(_) | Value::Closure(_) | Value::Builtin(_) | Value::Range(..) | Value::Regex(_) => {
            unreachable!("sema rejects functions, ranges and regexes for serde")
        }
        Value::Element(_) => unreachable!("sema rejects elements for serde"),
    }
}

/// The JSON value of a value of a `serde` type, as `encode` prints it (used by the scene JSON of `kachel render`).
pub fn to_json_value(program: &Program, v: &Value) -> Json {
    to_json(program, v)
}

fn tagged(name: String, payload: Json) -> Json {
    let mut map = Map::new();
    map.insert(name, payload);
    Json::Object(map)
}

/// `json.decode`: `Ok(value)`, or `Err(message)` with the JSON path of the first mismatch (`$.workspaces[2].id:
/// expected int, got string`), or the position of invalid JSON text.
pub fn decode(program: &Program, schema: &JsonSchema, text: &str) -> Value {
    let result = match serde_json::from_str::<Json>(text) {
        Ok(json) => Decoder::new(program, schema).value(&schema.root, &json, "$"),
        Err(e) => {
            // serde_json ends its message with the position; the position is written here in the same way.
            let full = e.to_string();
            let reason = full.rsplit_once(" at line").map_or(full.as_str(), |(reason, _)| reason);
            Err(format!("$: invalid JSON at line {} column {}: {reason}", e.line(), e.column()))
        }
    };
    let (enum_id, tag, payload) = match result {
        Ok(v) => {
            let (id, tag) = prelude_variant(program, "Result", "Ok");
            (id, tag, v)
        }
        Err(message) => {
            let (id, tag) = prelude_variant(program, "Result", "Err");
            (id, tag, Value::Str(message.into()))
        }
    };
    Value::Variant {
        enum_id,
        tag,
        payload: Rc::from(vec![payload]),
    }
}

/// The props of a component decoded from the JSON text of `kachel render --props` (SPEC 10.1, ADR 0020): one entry
/// per prop, in declaration order. A prop that is left out has `None` if it has a default (the caller computes it);
/// any other missing prop, invalid JSON, or a value of the wrong shape is an error, with the JSON path (E0006).
pub fn decode_props(program: &Program, component: &Component, text: &str) -> Result<PropValues, String> {
    let Some(schema) = &component.schema else {
        return Err(format!("the props of `{}` cannot be decoded from JSON", component.name));
    };
    let json: Json = serde_json::from_str(text).map_err(|e| {
        let full = e.to_string();
        let reason = full.rsplit_once(" at line").map_or(full.as_str(), |(reason, _)| reason);
        format!("$: invalid JSON at line {} column {}: {reason}", e.line(), e.column())
    })?;
    let Json::Object(object) = &json else {
        return Err(mismatch("$", "object", &json));
    };
    let JsonShape::Record(fields) = &schema.root else {
        unreachable!("the schema of a component's props is a record");
    };
    let decoder = Decoder::new(program, schema);
    let mut out = Vec::with_capacity(component.props.len());
    for prop in &component.props {
        let shape = fields
            .iter()
            .find(|(label, _)| label.as_str() == &*prop.name)
            .map(|(_, shape)| shape)
            .expect("the schema has every prop of the component");
        let value = match object.get(&*prop.name) {
            Some(x) => Some(decoder.value(shape, x, &format!("$.{}", prop.name))?),
            None if prop.default.is_some() => None,
            None => return Err(format!("$: missing field {}", prop.name)),
        };
        out.push((prop.name.clone(), value));
    }
    Ok(out)
}

/// The value of a JSON text decoded into the type `schema` describes (the std/json mapping, ADR 0020). `--state` uses it
/// for the value of a `state`. The error says where the text does not fit.
pub fn decode_value(program: &Program, schema: &JsonSchema, text: &str) -> Result<Value, String> {
    let json: Json = serde_json::from_str(text).map_err(|e| {
        let full = e.to_string();
        let reason = full.rsplit_once(" at line").map_or(full.as_str(), |(reason, _)| reason);
        format!("$: invalid JSON at line {} column {}: {reason}", e.line(), e.column())
    })?;
    Decoder::new(program, schema).value(&schema.root, &json, "$")
}

/// The enum index and the tag of a variant of a prelude enum.
pub(crate) fn prelude_variant(program: &Program, enum_name: &str, variant: &str) -> (usize, usize) {
    let id = program
        .enums
        .iter()
        .position(|d| d.prelude && d.name == enum_name)
        .expect("the prelude declares Option and Result");
    let tag = program.enums[id]
        .variants
        .iter()
        .position(|(name, _)| name == variant)
        .expect("the prelude variant exists");
    (id, tag)
}

struct Decoder<'a> {
    program: &'a Program,
    schema: &'a JsonSchema,
    /// The enum index and the tags of `Some` and `None`.
    option: (usize, usize, usize),
}

/// A decoded value, or the message of the first mismatch.
type Decoded = Result<Value, String>;

/// The props decoded by `decode_props`: each name with its value, or `None` for a default the caller computes.
type PropValues = Vec<(Rc<str>, Option<Value>)>;

impl<'a> Decoder<'a> {
    fn new(program: &'a Program, schema: &'a JsonSchema) -> Self {
        let (id, some) = prelude_variant(program, "Option", "Some");
        let (_, none) = prelude_variant(program, "Option", "None");
        Decoder {
            program,
            schema,
            option: (id, some, none),
        }
    }

    fn value(&self, shape: &JsonShape, json: &Json, path: &str) -> Decoded {
        match shape {
            JsonShape::Int => as_int(json).map(Value::Int).ok_or_else(|| mismatch(path, "int", json)),
            JsonShape::Float => as_float(json).map(Value::Float).ok_or_else(|| mismatch(path, "float", json)),
            JsonShape::Length => as_float(json).map(Value::Length).ok_or_else(|| mismatch(path, "Length", json)),
            JsonShape::Time => as_int(json).map(Value::Time).ok_or_else(|| mismatch(path, "int (milliseconds)", json)),
            JsonShape::Duration => {
                as_int(json).map(Value::Duration).ok_or_else(|| mismatch(path, "int (milliseconds)", json))
            }
            JsonShape::Color => match json.as_str().and_then(parse_color) {
                Some(rgba) => Ok(Value::Color(rgba)),
                None => Err(mismatch(path, "color (#rrggbb or #rrggbbaa)", json)),
            },
            JsonShape::Bool => match json {
                Json::Bool(b) => Ok(Value::Bool(*b)),
                _ => Err(mismatch(path, "bool", json)),
            },
            JsonShape::Str => match json {
                Json::String(s) => Ok(Value::Str(s.as_str().into())),
                _ => Err(mismatch(path, "string", json)),
            },
            JsonShape::Unit => match json {
                Json::Null => Ok(Value::Unit),
                _ => Err(mismatch(path, "null", json)),
            },
            JsonShape::Tuple(shapes) => {
                let Json::Array(items) = json else {
                    return Err(mismatch(path, &format!("array of {}", shapes.len()), json));
                };
                if items.len() != shapes.len() {
                    return Err(format!("{path}: expected {} items, got {}", shapes.len(), items.len()));
                }
                let values = self.items(shapes, items, path)?;
                Ok(Value::Tuple(Rc::from(values)))
            }
            JsonShape::Array(item) => {
                let Json::Array(items) = json else {
                    return Err(mismatch(path, "array", json));
                };
                let mut values = Vec::with_capacity(items.len());
                for (i, x) in items.iter().enumerate() {
                    values.push(self.value(item, x, &format!("{path}[{i}]"))?);
                }
                Ok(Value::Array(Rc::new(values)))
            }
            JsonShape::Map(item) => {
                let Json::Object(object) = json else {
                    return Err(mismatch(path, "object", json));
                };
                let mut entries = IndexMap::new();
                for (k, x) in object.iter() {
                    let v = self.value(item, x, &format!("{path}.{k}"))?;
                    entries.insert(Key(Value::Str(k.as_str().into())), v);
                }
                Ok(Value::Map(Rc::new(entries)))
            }
            JsonShape::Record(fields) => {
                let Json::Object(object) = json else {
                    return Err(mismatch(path, "object", json));
                };
                let mut values = Vec::with_capacity(fields.len());
                for (label, field) in fields {
                    let child = format!("{path}.{label}");
                    let value = match object.get(label) {
                        Some(x) => self.value(field, x, &child)?,
                        // A missing `Option` field is `None`; any other missing field is a mismatch.
                        None if matches!(field, JsonShape::Option(_)) => self.none(),
                        None => return Err(format!("{path}: missing field {label}")),
                    };
                    values.push((Rc::from(label.as_str()), value));
                }
                Ok(Value::Record(Rc::new(values)))
            }
            JsonShape::Option(inner) => match json {
                Json::Null => Ok(self.none()),
                _ => {
                    let v = self.value(inner, json, path)?;
                    let (enum_id, tag, _) = self.option;
                    Ok(Value::Variant {
                        enum_id,
                        tag,
                        payload: Rc::from(vec![v]),
                    })
                }
            },
            JsonShape::Enum(index) => self.enum_value(*index, json, path),
        }
    }

    fn none(&self) -> Value {
        let (enum_id, _, tag) = self.option;
        Value::Variant {
            enum_id,
            tag,
            payload: Rc::from(Vec::new()),
        }
    }

    /// Decodes the items of a tuple, each with its shape.
    fn items(&self, shapes: &[JsonShape], items: &[Json], path: &str) -> Result<Vec<Value>, String> {
        shapes
            .iter()
            .zip(items)
            .enumerate()
            .map(|(i, (shape, x))| self.value(shape, x, &format!("{path}[{i}]")))
            .collect()
    }

    /// An enum (ADR 0020): a variant without payload is its name as a string; one with payload is an object
    /// with the name as its only key, and the payload (one value, or an array for several).
    fn enum_value(&self, index: usize, json: &Json, path: &str) -> Decoded {
        let shape = &self.schema.enums[index];
        let enum_id = self
            .program
            .enums
            .iter()
            .position(|d| d.id == shape.id)
            .expect("every enum of a schema is in the program");
        let expected = format!("a variant of {}", shape.name);
        match json {
            Json::String(name) => match shape.variants.iter().position(|(n, _)| n == name) {
                Some(tag) if shape.variants[tag].1.is_empty() => Ok(Value::Variant {
                    enum_id,
                    tag,
                    payload: Rc::from(Vec::new()),
                }),
                _ => Err(format!("{path}: expected {expected}, got string \"{name}\"")),
            },
            Json::Object(object) if object.len() == 1 => {
                let (name, body) = object.iter().next().expect("one key");
                let Some(tag) = shape.variants.iter().position(|(n, _)| n == name) else {
                    return Err(format!("{path}: expected {expected}, got object with key \"{name}\""));
                };
                let child = format!("{path}.{name}");
                let shapes = &shape.variants[tag].1;
                let payload = match (shapes.len(), body) {
                    (0, _) => return Err(format!("{path}: expected {expected}, got object with key \"{name}\"")),
                    (1, _) => vec![self.value(&shapes[0], body, &child)?],
                    (n, Json::Array(items)) if items.len() == n => self.items(shapes, items, &child)?,
                    (n, _) => return Err(mismatch(&child, &format!("array of {n}"), body)),
                };
                Ok(Value::Variant {
                    enum_id,
                    tag,
                    payload: Rc::from(payload),
                })
            }
            _ => Err(mismatch(path, &expected, json)),
        }
    }
}

/// The message of a mismatch: the path, what was expected, and what was found.
fn mismatch(path: &str, expected: &str, found: &Json) -> String {
    let got = match found {
        Json::Null => "null".to_string(),
        Json::Bool(_) => "bool".to_string(),
        Json::Number(n) => format!("number {n}"),
        Json::String(_) => "string".to_string(),
        Json::Array(_) => "array".to_string(),
        Json::Object(_) => "object".to_string(),
    };
    format!("{path}: expected {expected}, got {got}")
}

/// An int: a JSON integer in the range of `i64`, or a number with no fraction in that range (`2.0`).
fn as_int(json: &Json) -> Option<i64> {
    let Json::Number(n) = json else {
        return None;
    };
    if let Some(i) = n.as_i64() {
        return Some(i);
    }
    let f = n.as_f64()?;
    // The range is -2^63 up to 2^63 (exclusive): every integral float in it fits an `i64`.
    (f.fract() == 0.0 && (-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(&f)).then_some(f as i64)
}

fn as_float(json: &Json) -> Option<f64> {
    match json {
        Json::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// `#rrggbb` or `#rrggbbaa`, in either case; the alpha of the short form is `ff`.
fn parse_color(s: &str) -> Option<[u8; 4]> {
    let hex = s.strip_prefix('#')?;
    if !(hex.len() == 6 || hex.len() == 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    let alpha = if hex.len() == 8 { byte(6)? } else { 0xff };
    Some([byte(0)?, byte(2)?, byte(4)?, alpha])
}
