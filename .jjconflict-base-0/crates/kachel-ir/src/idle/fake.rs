//! The fake of `kachel/idle` for `--fake idle=FILE` (ADR 0118, #311). The file is `{"input_ms": [1000, 90000]}`: the times of
//! input in ms since the start of the run on the fake clock. The file is checked as a whole when it is read (E0513): a time
//! that is negative, and a file of another shape, are refused, and the message names the place.

use serde::Deserialize;

/// The raw file: the times of input.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    input_ms: Vec<i64>,
}

/// A checked file: the times of input, in ms since the start of the run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FakeIdle {
    pub inputs: Vec<i64>,
}

/// Reads the contents of a fake idle file. The error is the message of E0513.
pub fn parse_fake_idle(text: &str) -> Result<FakeIdle, String> {
    let raw: RawFile = serde_json::from_str(text).map_err(|e| format!("the fake idle file is not valid: {e}"))?;
    for (index, ms) in raw.input_ms.iter().enumerate() {
        if *ms < 0 {
            return Err(format!("the fake idle file: input_ms[{index}] must be zero or more, found {ms}"));
        }
    }
    Ok(FakeIdle { inputs: raw.input_ms })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_times_of_input_are_read_in_their_order() {
        let file = parse_fake_idle(r#"{"input_ms": [1000, 90000]}"#).expect("a valid file");
        assert_eq!(file.inputs, vec![1000, 90000]);
        assert_eq!(parse_fake_idle(r#"{"input_ms": []}"#).expect("no input").inputs, Vec::<i64>::new());
    }

    #[test]
    fn a_negative_time_and_a_file_of_another_shape_are_refused() {
        let negative = parse_fake_idle(r#"{"input_ms": [5, -1]}"#).unwrap_err();
        assert_eq!(negative, "the fake idle file: input_ms[1] must be zero or more, found -1");
        assert!(parse_fake_idle(r#"{"input": [5]}"#).unwrap_err().starts_with("the fake idle file is not valid"));
        assert!(parse_fake_idle(r#"{"input_ms": [5], "x": 1}"#)
            .unwrap_err()
            .starts_with("the fake idle file is not valid"));
        assert!(parse_fake_idle(r#"{"input_ms": ["5"]}"#).unwrap_err().starts_with("the fake idle file is not valid"));
    }
}
