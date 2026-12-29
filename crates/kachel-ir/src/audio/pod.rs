//! Reads SPA PODs, the binary values of PipeWire's parameters and events (ADR 0113, #287). Pure: bytes in, values out. Every read
//! is bounds-checked and returns `None` on broken bytes; nothing here panics on any input.
//!
//! Layout (PipeWire 1.6.12, `spa/pod/pod.h`): a POD is `size: u32, type: u32` and `size` bytes of body, padded to 8 bytes. An
//! object body is `type: u32, id: u32` and then its properties, each `key: u32, flags: u32` and a POD value.

/// `SPA_TYPE_Bool`.
pub const TYPE_BOOL: u32 = 2;
/// `SPA_TYPE_Float`.
pub const TYPE_FLOAT: u32 = 6;
/// `SPA_TYPE_Array`.
pub const TYPE_ARRAY: u32 = 13;
/// `SPA_TYPE_Object`.
pub const TYPE_OBJECT: u32 = 15;
/// `SPA_TYPE_OBJECT_Props`: the object of a node's `Props` parameter.
pub const OBJECT_PROPS: u32 = 0x40002;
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

#[cfg(test)]
mod tests {
    use super::*;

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
