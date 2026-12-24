//! The base protocol of LSP: a `Content-Length` header, a blank line, and the JSON of the message.

use serde_json::Value;
use std::io::{self, BufRead, Write};

/// One message read from the client: its JSON, or the reason its body is not JSON.
pub enum Frame {
    Json(Value),
    Invalid(String),
}

/// Reads the next frame. `Ok(None)` is the end of the input.
pub fn read_frame(input: &mut impl BufRead) -> io::Result<Option<Frame>> {
    let mut length: Option<usize> = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("Content-Length") {
                length = value.trim().parse().ok();
            }
        }
    }
    let Some(length) = length else {
        return Ok(Some(Frame::Invalid("no Content-Length header".into())));
    };
    let mut body = vec![0u8; length];
    input.read_exact(&mut body)?;
    Ok(Some(match serde_json::from_slice(&body) {
        Ok(value) => Frame::Json(value),
        Err(e) => Frame::Invalid(e.to_string()),
    }))
}

/// Writes one message with its header and flushes.
pub fn write_frame(out: &mut impl Write, value: &Value) -> io::Result<()> {
    let body = value.to_string();
    write!(out, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frames_round_trip_and_end_at_the_input_end() {
        let mut bytes = Vec::new();
        write_frame(&mut bytes, &serde_json::json!({"id": 1})).unwrap();
        let mut input = Cursor::new(bytes);
        match read_frame(&mut input).unwrap() {
            Some(Frame::Json(v)) => assert_eq!(v["id"], 1),
            _ => panic!("a frame"),
        }
        assert!(read_frame(&mut input).unwrap().is_none());
    }

    #[test]
    fn a_body_that_is_not_json_is_invalid_and_consumed() {
        let mut input = Cursor::new(b"Content-Length: 3\r\n\r\n{x}Content-Length: 2\r\n\r\n{}".to_vec());
        assert!(matches!(read_frame(&mut input).unwrap(), Some(Frame::Invalid(_))));
        assert!(matches!(read_frame(&mut input).unwrap(), Some(Frame::Json(_))));
    }
}
