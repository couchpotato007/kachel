//! `std/json` at run time (M2 ticket #22, ADR 0020; M3-06, ADR 0036 "Services (M3-06)"). `encode` is the native of
//! `kachel-rt`. `decode` follows the schema the checker recorded for the call and builds the words of the result on the
//! runtime layout; the interpreter converts them at the call. The error says where the text does not fit.

use crate::words;
use crate::{Component, EnumDef, JsonEnum, JsonSchema, JsonShape, Program};
use kachel_rt::build::{record, tuple, variant};
use kachel_rt::subst::{close, Subst};
use kachel_rt::{array_new, map_new, str_new, type_info, MapEntry, Owned, Part};
use kachel_sema::Ty;
use serde_json::Value as Json;
use std::sync::Arc;

/// `to_json_value` is the JSON value of a value of a `serde` type, as `encode` prints it (the scene JSON of `kachel
/// render`). A signal or a region is `null`.
pub fn to_json_value(v: &Owned) -> Json {
    if matches!(v.info().ty(), Ty::Signal | Ty::Element) {
        return Json::Null;
    }
    kachel_rt::natives::json::to_json(v.info().ty(), v.words())
}

/// `json.decode`: the `Result[T, string]` of decoding `text` as the type of `schema`: `Ok(value)`, or `Err(message)` with
/// the JSON path of the first mismatch (`$.workspaces[2].id: expected int, got string`), or the position of invalid JSON
/// text. The words are owned; the interpreter converts them to its values.
pub fn decode(program: &Program, schema: &JsonSchema, text: &str) -> Owned {
    decode_with(&DecodeEnums::of(&program.enums), schema, text)
}

/// `decode` with the prelude enums given (the JIT's `json.decode` calls it with the enums of its program).
pub fn decode_with(enums: &DecodeEnums, schema: &JsonSchema, text: &str) -> Owned {
    let decoder = Decoder::new(enums, schema);
    let root = decoder.ty_of(&schema.root);
    let (result_id, ok, err) = decoder.result;
    let ty = Ty::Enum { id: result_id, name: "Result".to_string(), args: vec![root.clone(), Ty::Str] };
    let info = type_info(&ty);
    let parsed = serde_json::from_str::<Json>(text).map_err(invalid_json);
    let words = match parsed.and_then(|json| decoder.value(&schema.root, &json, "$")) {
        Ok(value) => variant(info, ok as u64, vec![part_of(&root)], &value.into_words()),
        Err(message) => variant(info, err as u64, vec![part_of(&Ty::Str)], &[str_new(&message)]),
    };
    Owned::new(words, info)
}

/// The props of a component decoded from the JSON text of `kachel render --props` (SPEC 10.1, ADR 0020): one entry
/// per prop, in declaration order. A prop that is left out has `None` if it has a default (the caller computes it);
/// any other missing prop, invalid JSON, or a value of the wrong shape is an error, with the JSON path (E0006).
pub fn decode_props(program: &Program, component: &Component, text: &str) -> Result<PropValues, String> {
    let Some(schema) = &component.schema else {
        return Err(format!("the props of `{}` cannot be decoded from JSON", component.name));
    };
    words::install(program);
    let json: Json = serde_json::from_str(text).map_err(invalid_json)?;
    let Json::Object(object) = &json else {
        return Err(mismatch("$", "object", &json));
    };
    let JsonShape::Record(fields) = &schema.root else {
        unreachable!("the schema of a component's props is a record");
    };
    let decoder = Decoder::new(&DecodeEnums::of(&program.enums), schema);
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
pub fn decode_value(program: &Program, schema: &JsonSchema, text: &str) -> Result<Owned, String> {
    words::install(program);
    let json: Json = serde_json::from_str(text).map_err(invalid_json)?;
    let decoder = Decoder::new(&DecodeEnums::of(&program.enums), schema);
    decoder.value(&schema.root, &json, "$")
}

/// The global id of a prelude enum, the id a `Ty::Enum` of it carries (`Option`, `Result`, `Async`).
pub(crate) fn prelude_id(program: &Program, name: &str) -> usize {
    let index = program
        .enums
        .iter()
        .position(|d| d.prelude && d.name == name)
        .unwrap_or_else(|| panic!("the prelude declares {name}"));
    program.enums[index].id
}

/// The enum index and the tag of a variant of a prelude enum.
pub(crate) fn prelude_variant(program: &Program, enum_name: &str, variant: &str) -> (usize, usize) {
    prelude_variant_in(&program.enums, enum_name, variant)
}

/// The schema of the closed type `ty` (ADR 0124): the schema the checker makes for a call of `json.decode` of that type
/// (`json_shape` in kachel-sema), built here at run time for an instance of a generic function. It has the same shape
/// for the same type: an enum is entered once per instance of its arguments, so a recursive enum refers to itself.
pub fn schema_of(program: &Program, ty: &Ty) -> JsonSchema {
    let mut enums = Vec::new();
    let mut memo = Vec::new();
    let root = shape_of(program, &close(ty, &Subst::new()), &mut enums, &mut memo);
    JsonSchema { root, enums }
}

/// The shape of a closed type, as `schema_of` builds it.
fn shape_of(
    program: &Program,
    t: &Ty,
    enums: &mut Vec<JsonEnum>,
    memo: &mut Vec<(usize, Vec<Ty>, usize)>,
) -> JsonShape {
    match t {
        Ty::Int => JsonShape::Int,
        Ty::Float => JsonShape::Float,
        Ty::Length => JsonShape::Length,
        Ty::Duration => JsonShape::Duration,
        Ty::Time => JsonShape::Time,
        Ty::Color => JsonShape::Color,
        Ty::Vec(n) => JsonShape::Vec(*n),
        Ty::Bool => JsonShape::Bool,
        Ty::Str => JsonShape::Str,
        Ty::Unit => JsonShape::Unit,
        Ty::Tuple(items) => JsonShape::Tuple(items.iter().map(|i| shape_of(program, i, enums, memo)).collect()),
        Ty::Record(fields, _) => JsonShape::Record(
            fields.iter().map(|(label, ft)| (label.clone(), shape_of(program, ft, enums, memo))).collect(),
        ),
        Ty::Array(item) => JsonShape::Array(Box::new(shape_of(program, item, enums, memo))),
        Ty::Map(_, v) => JsonShape::Map(Box::new(shape_of(program, v, enums, memo))),
        Ty::Alias { ty, .. } => shape_of(program, ty, enums, memo),
        Ty::Enum { id, name, args } => {
            let Some(def) = program.enums.iter().find(|e| e.id == *id) else {
                unreachable!("every enum of a type is in the program's enum table")
            };
            if def.prelude && def.name == "Option" {
                return JsonShape::Option(Box::new(shape_of(program, &args[0], enums, memo)));
            }
            if let Some((_, _, index)) = memo.iter().find(|(mid, margs, _)| mid == id && margs == args) {
                return JsonShape::Enum(*index);
            }
            let index = enums.len();
            enums.push(JsonEnum { id: *id, name: name.clone(), variants: Vec::new() });
            memo.push((*id, args.clone(), index));
            let map: Subst = def.params.iter().copied().zip(args.iter().cloned()).collect();
            let mut variants = Vec::new();
            for (variant, payload) in &def.variants {
                let shapes = payload.iter().map(|p| shape_of(program, &close(p, &map), enums, memo)).collect();
                variants.push((variant.clone(), shapes));
            }
            enums[index].variants = variants;
            JsonShape::Enum(index)
        }
        // Such a program does not run, so the shape is never used (ADR 0087).
        Ty::Error => JsonShape::Unit,
        Ty::Fn(..) | Ty::Range | Ty::Regex | Ty::Bytes | Ty::Element | Ty::Signal | Ty::Var(_) => {
            unreachable!("serde rejects functions, ranges, regexes, bytes, elements, signals and variables")
        }
    }
}

/// `prelude_variant` over the enum table of a program (the JIT's `MonoProgram` has the same table).
fn prelude_variant_in(enums: &[EnumDef], enum_name: &str, variant: &str) -> (usize, usize) {
    let id =
        enums.iter().position(|d| d.prelude && d.name == enum_name).expect("the prelude declares Option and Result");
    let tag = enums[id].variants.iter().position(|(name, _)| name == variant).expect("the prelude variant exists");
    (id, tag)
}

/// The prelude enums a `json.decode` builds its values of: `Option` (`Some`, `None`) and `Result` (`Ok`, `Err`), by
/// their global ids and tags (ADR 0020). The interpreter takes them from the program; the JIT takes them once, at
/// compile time, so both build the same words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeEnums {
    option: (usize, usize, usize),
    result: (usize, usize, usize),
}

impl DecodeEnums {
    /// The prelude enums of the enum table `enums`.
    pub fn of(enums: &[EnumDef]) -> Self {
        let (option_index, some) = prelude_variant_in(enums, "Option", "Some");
        let (_, none) = prelude_variant_in(enums, "Option", "None");
        let (result_index, ok) = prelude_variant_in(enums, "Result", "Ok");
        let (_, err) = prelude_variant_in(enums, "Result", "Err");
        DecodeEnums { option: (enums[option_index].id, some, none), result: (enums[result_index].id, ok, err) }
    }
}

/// The props decoded by `decode_props`: each name with its value, or `None` for a default the caller computes.
type PropValues = Vec<(Arc<str>, Option<Owned>)>;

/// The message of invalid JSON text: serde_json ends its message with the position; the position is written here in the
/// same way.
fn invalid_json(e: serde_json::Error) -> String {
    let full = e.to_string();
    let reason = full.rsplit_once(" at line").map_or(full.as_str(), |(reason, _)| reason);
    format!("$: invalid JSON at line {} column {}: {reason}", e.line(), e.column())
}

/// A part of a value: its type and its pointer mask.
fn part_of(ty: &Ty) -> Part {
    (ty.clone(), type_info(ty).layout().ptrs().to_vec())
}

/// The decoder of one schema. It builds the words of each value on the layout of its type, which it derives from the
/// shape (`ty_of`): a record's fields are in label order, as the checker sorts them.
struct Decoder<'a> {
    schema: &'a JsonSchema,
    /// The global id of `Option`, and the tags of `Some` and `None`.
    option: (usize, usize, usize),
    /// The global id of `Result`, and the tags of `Ok` and `Err`.
    result: (usize, usize, usize),
}

/// A decoded value, or the message of the first mismatch.
type Decoded = Result<Owned, String>;

impl<'a> Decoder<'a> {
    fn new(enums: &DecodeEnums, schema: &'a JsonSchema) -> Self {
        Decoder { schema, option: enums.option, result: enums.result }
    }

    /// The type of a shape. A generic enum has no arguments here: its layout depends on its id only.
    fn ty_of(&self, shape: &JsonShape) -> Ty {
        match shape {
            JsonShape::Int => Ty::Int,
            JsonShape::Float => Ty::Float,
            JsonShape::Length => Ty::Length,
            JsonShape::Time => Ty::Time,
            JsonShape::Duration => Ty::Duration,
            JsonShape::Color => Ty::Color,
            JsonShape::Vec(n) => Ty::Vec(*n),
            JsonShape::Bool => Ty::Bool,
            JsonShape::Str => Ty::Str,
            JsonShape::Unit => Ty::Unit,
            JsonShape::Tuple(shapes) => Ty::Tuple(shapes.iter().map(|s| self.ty_of(s)).collect()),
            JsonShape::Record(fields) => {
                Ty::Record(fields.iter().map(|(label, s)| (label.clone(), self.ty_of(s))).collect(), None)
            }
            JsonShape::Array(item) => Ty::Array(Box::new(self.ty_of(item))),
            JsonShape::Map(item) => Ty::Map(Box::new(Ty::Str), Box::new(self.ty_of(item))),
            JsonShape::Option(inner) => {
                Ty::Enum { id: self.option.0, name: "Option".to_string(), args: vec![self.ty_of(inner)] }
            }
            JsonShape::Enum(index) => {
                let decl = &self.schema.enums[*index];
                Ty::Enum { id: decl.id, name: decl.name.clone(), args: Vec::new() }
            }
        }
    }

    fn value(&self, shape: &JsonShape, json: &Json, path: &str) -> Decoded {
        let ty = self.ty_of(shape);
        let words = self.words(shape, &ty, json, path)?;
        Ok(Owned::new(words, type_info(&ty)))
    }

    /// The words of the value of `shape` (of type `ty`) read from `json`.
    fn words(&self, shape: &JsonShape, ty: &Ty, json: &Json, path: &str) -> Result<Vec<u64>, String> {
        match shape {
            JsonShape::Int => as_int(json).map(|n| vec![n as u64]).ok_or_else(|| mismatch(path, "int", json)),
            JsonShape::Float => as_float(json).map(|x| vec![x.to_bits()]).ok_or_else(|| mismatch(path, "float", json)),
            JsonShape::Length => {
                as_float(json).map(|x| vec![x.to_bits()]).ok_or_else(|| mismatch(path, "Length", json))
            }
            JsonShape::Time => {
                as_int(json).map(|n| vec![n as u64]).ok_or_else(|| mismatch(path, "int (milliseconds)", json))
            }
            JsonShape::Duration => {
                as_int(json).map(|n| vec![n as u64]).ok_or_else(|| mismatch(path, "int (milliseconds)", json))
            }
            JsonShape::Color => match json.as_str().and_then(parse_color) {
                Some(rgba) => Ok(vec![u64::from(u32::from_le_bytes(rgba))]),
                None => Err(mismatch(path, "color (#rrggbb or #rrggbbaa)", json)),
            },
            // A vector is an array of exactly its components, each a number (ADR 0084).
            JsonShape::Vec(n) => {
                let Json::Array(items) = json else {
                    return Err(mismatch(path, &format!("array of {n} numbers"), json));
                };
                if items.len() != usize::from(*n) {
                    return Err(format!("{path}: expected {n} numbers, got {}", items.len()));
                }
                items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| {
                        as_float(item).map(f64::to_bits).ok_or_else(|| mismatch(&format!("{path}[{i}]"), "float", item))
                    })
                    .collect()
            }
            JsonShape::Bool => match json {
                Json::Bool(b) => Ok(vec![u64::from(*b)]),
                _ => Err(mismatch(path, "bool", json)),
            },
            JsonShape::Str => match json {
                Json::String(s) => Ok(vec![str_new(s)]),
                _ => Err(mismatch(path, "string", json)),
            },
            JsonShape::Unit => match json {
                Json::Null => Ok(Vec::new()),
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
                Ok(tuple(type_info(ty), values.into_iter().map(Owned::into_words).collect()))
            }
            JsonShape::Array(item) => {
                let Json::Array(items) = json else {
                    return Err(mismatch(path, "array", json));
                };
                // The items are `Owned` until all of them decode: a failure drops the ones built so far, and releases them.
                let mut values = Vec::with_capacity(items.len());
                for (i, x) in items.iter().enumerate() {
                    values.push(self.value(item, x, &format!("{path}[{i}]"))?);
                }
                let words: Vec<u64> = values.into_iter().flat_map(Owned::into_words).collect();
                let elem = self.ty_of(item);
                let mask = type_info(&elem).layout().ptrs().to_vec();
                Ok(vec![array_new(elem, mask, items.len(), words)])
            }
            JsonShape::Map(item) => {
                let Json::Object(object) = json else {
                    return Err(mismatch(path, "object", json));
                };
                // Keys and values stay `Owned` until all entries decode (see `Array`).
                let mut pairs: Vec<(Owned, Owned)> = Vec::with_capacity(object.len());
                for (k, x) in object.iter() {
                    let v = self.value(item, x, &format!("{path}.{k}"))?;
                    pairs.push((Owned::new(vec![str_new(k)], type_info(&Ty::Str)), v));
                }
                let entries: Vec<MapEntry> =
                    pairs.into_iter().map(|(key, v)| (key.into_words(), v.into_words())).collect();
                Ok(vec![map_new(part_of(&Ty::Str), part_of(&self.ty_of(item)), entries)])
            }
            JsonShape::Record(fields) => {
                let Json::Object(object) = json else {
                    return Err(mismatch(path, "object", json));
                };
                // The fields stay `Owned` until all of them decode (see `Array`).
                let mut labelled: Vec<(&str, Owned)> = Vec::with_capacity(fields.len());
                for (label, field) in fields {
                    let child = format!("{path}.{label}");
                    let value = match object.get(label) {
                        Some(x) => self.value(field, x, &child)?,
                        // A missing `Option` field is `None`; any other missing field is a mismatch.
                        None if matches!(field, JsonShape::Option(_)) => {
                            let field_ty = self.ty_of(field);
                            Owned::new(self.none(&field_ty), type_info(&field_ty))
                        }
                        None => return Err(format!("{path}: missing field {label}")),
                    };
                    labelled.push((label.as_str(), value));
                }
                let labelled: Vec<(&str, Vec<u64>)> =
                    labelled.into_iter().map(|(label, v)| (label, v.into_words())).collect();
                Ok(record(type_info(ty), labelled))
            }
            JsonShape::Option(inner) => match json {
                Json::Null => Ok(self.none(ty)),
                _ => {
                    let v = self.value(inner, json, path)?;
                    let part = part_of(&self.ty_of(inner));
                    Ok(variant(type_info(ty), self.option.1 as u64, vec![part], &v.into_words()))
                }
            },
            JsonShape::Enum(index) => self.enum_words(*index, ty, json, path),
        }
    }

    /// `None` of the option type `ty`.
    fn none(&self, ty: &Ty) -> Vec<u64> {
        variant(type_info(ty), self.option.2 as u64, Vec::new(), &[])
    }

    /// Decodes the items of a tuple or of a variant's payload, each with its shape.
    fn items(&self, shapes: &[JsonShape], items: &[Json], path: &str) -> Result<Vec<Owned>, String> {
        shapes
            .iter()
            .zip(items)
            .enumerate()
            .map(|(i, (shape, x))| self.value(shape, x, &format!("{path}[{i}]")))
            .collect()
    }

    /// An enum (ADR 0020): a variant without payload is its name as a string; one with payload is an object
    /// with the name as its only key, and the payload (one value, or an array for several).
    fn enum_words(&self, index: usize, ty: &Ty, json: &Json, path: &str) -> Result<Vec<u64>, String> {
        let shape = &self.schema.enums[index];
        let info = type_info(ty);
        let expected = format!("a variant of {}", shape.name);
        match json {
            Json::String(name) => match shape.variants.iter().position(|(n, _)| n == name) {
                Some(tag) if shape.variants[tag].1.is_empty() => Ok(variant(info, tag as u64, Vec::new(), &[])),
                _ => Err(format!("{path}: expected {expected}, got string \"{name}\"")),
            },
            Json::Object(object) if object.len() == 1 => {
                let (name, body) = object.iter().next().expect("one key");
                let Some(tag) = shape.variants.iter().position(|(n, _)| n == name) else {
                    return Err(format!("{path}: expected {expected}, got object with key \"{name}\""));
                };
                let child = format!("{path}.{name}");
                let shapes = &shape.variants[tag].1;
                let values = match (shapes.len(), body) {
                    (0, _) => return Err(format!("{path}: expected {expected}, got object with key \"{name}\"")),
                    (1, _) => vec![self.value(&shapes[0], body, &child)?],
                    (n, Json::Array(items)) if items.len() == n => self.items(shapes, items, &child)?,
                    (n, _) => return Err(mismatch(&child, &format!("array of {n}"), body)),
                };
                let parts = shapes.iter().map(|s| part_of(&self.ty_of(s))).collect();
                let words: Vec<u64> = values.into_iter().flat_map(Owned::into_words).collect();
                Ok(variant(info, tag as u64, parts, &words))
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
