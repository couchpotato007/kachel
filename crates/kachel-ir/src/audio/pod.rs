//! Reads SPA PODs, the binary values of PipeWire's parameters and events (ADR 0113, #287). Pure: bytes in, values out. Every read
//! is bounds-checked and returns `None` on broken bytes; nothing here panics on any input.
//!
//! Layout (PipeWire 1.6.12, `spa/pod/pod.h`): a POD is `size: u32, type: u32` and `size` bytes of body, padded to 8 bytes. An
//! object body is `type: u32, id: u32` and then its properties, each `key: u32, flags: u32` and a POD value.

/// `SPA_TYPE_Bool`.
pub const TYPE_BOOL: u32 = 2;
/// `SPA_TYPE_Int`.
pub const TYPE_INT: u32 = 4;
/// `SPA_TYPE_Float`.
pub const TYPE_FLOAT: u32 = 6;
/// `SPA_TYPE_Array`.
pub const TYPE_ARRAY: u32 = 13;
/// `SPA_TYPE_Object`.
pub const TYPE_OBJECT: u32 = 15;
/// `SPA_TYPE_OBJECT_Props`: the object of a node's `Props` parameter.
pub const OBJECT_PROPS: u32 = 0x40002;
/// `SPA_TYPE_OBJECT_ParamRoute`: the object of a device's Route parameter (`SPA_PARAM_Route`, id 13).
pub const OBJECT_PARAM_ROUTE: u32 = 0x40009;
/// `SPA_PARAM_ROUTE_index`: an Int, the index of the route.
pub const ROUTE_INDEX: u32 = 1;
/// `SPA_PARAM_ROUTE_device`: an Int, the card profile device of the route.
pub const ROUTE_DEVICE: u32 = 3;
/// `SPA_PARAM_ROUTE_props`: an object of the Props type.
pub const ROUTE_PROPS: u32 = 10;
/// `SPA_PARAM_ROUTE_save`: a Bool; WirePlumber remembers the route when it is true.
pub const ROUTE_SAVE: u32 = 13;
/// `SPA_PROP_volume`: a Float, the linear volume of the whole device or stream.
pub const PROP_VOLUME: u32 = 0x10003;
/// `SPA_PROP_mute`: a Bool.
pub const PROP_MUTE: u32 = 0x10004;
/// `SPA_PROP_channelVolumes`: an Array of Float, one linear volume per channel.
pub const PROP_CHANNEL_VOLUMES: u32 = 0x10008;

/// One POD: its type and its body (without the header and the padding).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pod<'a> {
    pub kind: u32,
    pub body: &'a [u8],
}

/// One property of an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prop<'a> {
    pub key: u32,
    pub flags: u32,
    pub value: Pod<'a>,
}

/// An object: its type, its id, and its properties in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object<'a> {
    pub kind: u32,
    pub id: u32,
    pub props: Vec<Prop<'a>>,
}

/// Splits the first POD off `bytes`: the POD and the bytes after its padding. `None` when the header or the body does not fit.
pub fn split(bytes: &[u8]) -> Option<(Pod<'_>, &[u8])> {
    let size = u32::from_le_bytes(bytes.get(0..4)?.try_into().ok()?) as usize;
    let kind = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?);
    let body = bytes.get(8..8usize.checked_add(size)?)?;
    // The padding after the body may be missing at the very end of a buffer; the next POD then starts at the end.
    let padded = 8usize.checked_add(size)?.checked_add(7)? & !7;
    let rest = bytes.get(padded..).unwrap_or(&[]);
    Some((Pod { kind, body }, rest))
}

/// The POD as an object, when it is one: its properties, each with its value.
pub fn object(pod: Pod<'_>) -> Option<Object<'_>> {
    if pod.kind != TYPE_OBJECT || pod.body.len() < 8 {
        return None;
    }
    let kind = u32::from_le_bytes(pod.body[0..4].try_into().ok()?);
    let id = u32::from_le_bytes(pod.body[4..8].try_into().ok()?);
    let mut rest = &pod.body[8..];
    let mut props = Vec::new();
    while !rest.is_empty() {
        let key = u32::from_le_bytes(rest.get(0..4)?.try_into().ok()?);
        let flags = u32::from_le_bytes(rest.get(4..8)?.try_into().ok()?);
        let (value, after) = split(rest.get(8..)?)?;
        props.push(Prop { key, flags, value });
        rest = after;
    }
    Some(Object { kind, id, props })
}

/// The value of a Float POD.
pub fn float(pod: Pod<'_>) -> Option<f32> {
    if pod.kind != TYPE_FLOAT {
        return None;
    }
    Some(f32::from_le_bytes(pod.body.get(0..4)?.try_into().ok()?))
}

/// The value of a Bool POD.
pub fn bool(pod: Pod<'_>) -> Option<bool> {
    if pod.kind != TYPE_BOOL {
        return None;
    }
    Some(i32::from_le_bytes(pod.body.get(0..4)?.try_into().ok()?) != 0)
}

/// The values of an Array POD whose elements are Floats.
pub fn floats(pod: Pod<'_>) -> Option<Vec<f32>> {
    if pod.kind != TYPE_ARRAY || pod.body.len() < 8 {
        return None;
    }
    let child_size = u32::from_le_bytes(pod.body[0..4].try_into().ok()?) as usize;
    let child_kind = u32::from_le_bytes(pod.body[4..8].try_into().ok()?);
    let elements = &pod.body[8..];
    if child_kind != TYPE_FLOAT || child_size != 4 || !elements.len().is_multiple_of(4) {
        return None;
    }
    Some(elements.as_chunks::<4>().0.iter().map(|chunk| f32::from_le_bytes(*chunk)).collect())
}

/// A POD of `kind` with `body`, padded to 8 bytes: the header is the body's size and the type.
fn build_pod(kind: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len() + 7);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(body);
    while out.len() % 8 != 0 {
        out.push(0);
    }
    out
}

/// An Int POD.
pub fn build_int(value: i32) -> Vec<u8> {
    build_pod(TYPE_INT, &value.to_le_bytes())
}

/// A Bool POD.
pub fn build_bool(value: bool) -> Vec<u8> {
    build_pod(TYPE_BOOL, &i32::from(value).to_le_bytes())
}

/// A Float POD.
pub fn build_float(value: f32) -> Vec<u8> {
    build_pod(TYPE_FLOAT, &value.to_le_bytes())
}

/// An Array POD of Floats.
pub fn build_float_array(values: &[f32]) -> Vec<u8> {
    let mut body = Vec::with_capacity(8 + 4 * values.len());
    body.extend_from_slice(&4u32.to_le_bytes());
    body.extend_from_slice(&TYPE_FLOAT.to_le_bytes());
    for value in values {
        body.extend_from_slice(&value.to_le_bytes());
    }
    build_pod(TYPE_ARRAY, &body)
}

/// An object POD: its type, its id, and its properties, each a key with a POD value (a whole POD, padded).
pub fn build_object(kind: u32, id: u32, props: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&kind.to_le_bytes());
    body.extend_from_slice(&id.to_le_bytes());
    for (key, value) in props {
        body.extend_from_slice(&key.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(value);
    }
    build_pod(TYPE_OBJECT, &body)
}

/// The Route parameter that sets a device's route: its index, its device, its Props (`props`, a Props object POD) and
/// whether WirePlumber saves it (`save`), as `SPA_PARAM_Route` takes it.
pub fn build_route(index: i32, device: i32, props: Vec<u8>, save: bool) -> Vec<u8> {
    build_object(
        OBJECT_PARAM_ROUTE,
        13,
        &[
            (ROUTE_INDEX, build_int(index)),
            (ROUTE_DEVICE, build_int(device)),
            (ROUTE_PROPS, props),
            (ROUTE_SAVE, build_bool(save)),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    /// The bytes that `spa_pod_builder` makes for a Route with index 5, device 3, a Props object with channel volumes
    /// 0.5 and 0.25, and save = true: `.agent-notes/layout/route_probe.c` (PipeWire 1.6.12 headers).
    const ROUTE_FROM_HEADERS: &str = "880000000f000000090004000d0000000100000000000000040000000400000005000000000000000300000000000000040000000400000003000000000000000a00000000000000280000000f00000002000400020000000800010000000000100000000d00000004000000060000000000003f0000803e0d0000000000000004000000020000000100000000000000";

    #[test]
    fn a_route_param_is_built_as_spa_pod_builder_builds_it() {
        let props = build_object(OBJECT_PROPS, 2, &[(PROP_CHANNEL_VOLUMES, build_float_array(&[0.5, 0.25]))]);
        let bytes = build_route(5, 3, props, true);
        assert_eq!(bytes, hex(ROUTE_FROM_HEADERS));
        let (value, _) = split(&bytes).expect("a POD");
        let parsed = object(value).expect("an object");
        assert_eq!(parsed.kind, OBJECT_PARAM_ROUTE);
        assert_eq!(
            parsed.props.iter().map(|p| p.key).collect::<Vec<_>>(),
            vec![ROUTE_INDEX, ROUTE_DEVICE, ROUTE_PROPS, ROUTE_SAVE]
        );
    }

    #[test]
    fn a_props_object_with_volume_and_mute_parses_back() {
        let props = build_object(OBJECT_PROPS, 2, &[(PROP_VOLUME, build_float(0.75)), (PROP_MUTE, build_bool(true))]);
        let (value, _) = split(&props).expect("a POD");
        let parsed = object(value).expect("an object");
        assert_eq!(parsed.kind, OBJECT_PROPS);
        assert_eq!(float(parsed.props[0].value), Some(0.75));
        assert_eq!(bool(parsed.props[1].value), Some(true));
    }

    /// A POD with a header of `size` and `kind`, the body, and the padding to 8 bytes.
    fn pod(kind: u32, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(body);
        while out.len() % 8 != 0 {
            out.push(0);
        }
        out
    }

    fn float_pod(value: f32) -> Vec<u8> {
        pod(TYPE_FLOAT, &value.to_le_bytes())
    }

    fn bool_pod(value: bool) -> Vec<u8> {
        pod(TYPE_BOOL, &(value as i32).to_le_bytes())
    }

    /// An object of the Props type with the given (key, value POD) pairs.
    fn props_object(props: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&OBJECT_PROPS.to_le_bytes());
        body.extend_from_slice(&7u32.to_le_bytes());
        for (key, value) in props {
            body.extend_from_slice(&key.to_le_bytes());
            body.extend_from_slice(&0u32.to_le_bytes());
            body.extend_from_slice(value);
        }
        pod(TYPE_OBJECT, &body)
    }

    fn channel_array(values: &[f32]) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&4u32.to_le_bytes());
        body.extend_from_slice(&TYPE_FLOAT.to_le_bytes());
        for value in values {
            body.extend_from_slice(&value.to_le_bytes());
        }
        pod(TYPE_ARRAY, &body)
    }

    #[test]
    fn split_reads_the_header_and_skips_the_padding() {
        let mut bytes = float_pod(0.5);
        bytes.extend_from_slice(&bool_pod(true));
        let (first, rest) = split(&bytes).expect("a float");
        assert_eq!(first.kind, TYPE_FLOAT);
        assert_eq!(first.body, &0.5f32.to_le_bytes());
        let (second, rest) = split(rest).expect("a bool");
        assert_eq!(second.kind, TYPE_BOOL);
        assert!(rest.is_empty());
    }

    #[test]
    fn split_refuses_a_size_longer_than_the_bytes() {
        let mut bytes = float_pod(0.5);
        bytes[0] = 64; // the body claims 64 bytes
        assert_eq!(split(&bytes), None);
    }

    #[test]
    fn split_refuses_a_header_that_is_cut_short() {
        assert_eq!(split(&[]), None);
        assert_eq!(split(&[4, 0, 0, 0]), None);
    }

    #[test]
    fn a_huge_size_does_not_overflow() {
        let bytes = [0xff, 0xff, 0xff, 0xff, 6, 0, 0, 0];
        assert_eq!(split(&bytes), None);
    }

    #[test]
    fn float_and_bool_read_their_values() {
        let float_bytes = float_pod(0.25);
        let (pod_value, _) = split(&float_bytes).unwrap();
        assert_eq!(float(pod_value), Some(0.25));
        let bool_bytes = bool_pod(true);
        let (bool_value, _) = split(&bool_bytes).unwrap();
        assert_eq!(bool(bool_value), Some(true));
        assert_eq!(float(bool_value), None, "a bool is not a float");
        assert_eq!(bool(pod_value), None, "a float is not a bool");
    }

    #[test]
    fn floats_read_an_array_of_floats() {
        let bytes = channel_array(&[0.5, 0.25]);
        let (pod_value, _) = split(&bytes).unwrap();
        assert_eq!(floats(pod_value), Some(vec![0.5, 0.25]));
    }

    #[test]
    fn floats_refuse_an_array_with_a_part_element() {
        let mut body = Vec::new();
        body.extend_from_slice(&4u32.to_le_bytes());
        body.extend_from_slice(&TYPE_FLOAT.to_le_bytes());
        body.extend_from_slice(&[0, 0, 0, 0, 0, 0]); // one float and two bytes
        let bytes = pod(TYPE_ARRAY, &body);
        let (pod_value, _) = split(&bytes).unwrap();
        assert_eq!(floats(pod_value), None);
    }

    #[test]
    fn object_reads_the_props_with_their_keys() {
        let bytes = props_object(&[(PROP_VOLUME, float_pod(0.4)), (PROP_MUTE, bool_pod(true))]);
        let (pod_value, _) = split(&bytes).unwrap();
        let object = object(pod_value).expect("an object");
        assert_eq!(object.kind, OBJECT_PROPS);
        assert_eq!(object.id, 7);
        assert_eq!(object.props.len(), 2);
        assert_eq!(object.props[0].key, PROP_VOLUME);
        assert_eq!(float(object.props[0].value), Some(0.4));
        assert_eq!(object.props[1].key, PROP_MUTE);
        assert_eq!(bool(object.props[1].value), Some(true));
    }

    #[test]
    fn object_refuses_a_value_pod_that_is_cut_short() {
        let mut bytes = props_object(&[(PROP_VOLUME, float_pod(0.4))]);
        let cut = bytes.len() - 8;
        bytes.truncate(cut);
        let len = (bytes.len() - 8) as u32;
        bytes[0..4].copy_from_slice(&len.to_le_bytes());
        let (pod_value, _) = split(&bytes).unwrap();
        assert_eq!(object(pod_value), None);
    }

    #[test]
    fn object_refuses_a_pod_that_is_not_an_object() {
        let not_object = float_pod(0.1);
        let (pod_value, _) = split(&not_object).unwrap();
        assert_eq!(object(pod_value), None);
    }

    #[test]
    fn every_cut_of_a_valid_object_is_refused_or_read_without_panic() {
        let bytes = props_object(&[(PROP_VOLUME, float_pod(0.4)), (PROP_CHANNEL_VOLUMES, channel_array(&[0.1, 0.2]))]);
        for cut in 0..bytes.len() {
            let mut shortened = bytes[..cut].to_vec();
            // The header still claims the full body, so a cut is a broken POD everywhere.
            if shortened.len() >= 4 {
                let len = (shortened.len().saturating_sub(8)) as u32;
                shortened[0..4].copy_from_slice(&len.to_le_bytes());
            }
            if let Some((pod_value, _)) = split(&shortened) {
                let _ = object(pod_value);
            }
        }
    }

    #[test]
    fn a_broken_value_inside_an_object_does_not_panic() {
        let mut body = Vec::new();
        body.extend_from_slice(&OBJECT_PROPS.to_le_bytes());
        body.extend_from_slice(&7u32.to_le_bytes());
        body.extend_from_slice(&PROP_VOLUME.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f, 6, 0, 0, 0]); // a value claiming 2 GB
        let bytes = pod(TYPE_OBJECT, &body);
        let (pod_value, _) = split(&bytes).unwrap();
        assert_eq!(object(pod_value), None);
    }
}
