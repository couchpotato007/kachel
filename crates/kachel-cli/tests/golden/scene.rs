//! Finds a whole scene in the output of a case (ADR 0080): only a `*_format` case may keep one.

use serde_json::Value;

/// Whether `text` holds a scene: as JSON (the whole text or one of its lines, also inside a JSON string, as in an MCP
/// result), or as the outline of `kachel inspect tree`.
pub fn holds_scene(text: &str) -> bool {
    json_text_holds_scene(text) || text.lines().any(json_text_holds_scene) || holds_outline(text)
}

fn json_text_holds_scene(text: &str) -> bool {
    text.trim_start().starts_with(['{', '[']) && serde_json::from_str(text).is_ok_and(|value| value_holds_scene(&value))
}

/// A node of a scene that lists its children: an object with `bounds` and `children`. A single node without them (the answer
/// of `find`) is no scene.
fn value_holds_scene(value: &Value) -> bool {
    match value {
        Value::Object(map) => {
            (map.contains_key("bounds") && map.contains_key("children")) || map.values().any(value_holds_scene)
        }
        Value::Array(items) => items.iter().any(value_holds_scene),
        Value::String(text) => json_text_holds_scene(text),
        _ => false,
    }
}

/// `surface NAME`, followed by the line of its root node: `  Bar [0.0,0.0 1920.0x30.0]`.
fn holds_outline(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    lines.windows(2).any(|pair| {
        pair[0].starts_with("surface ") && pair[1].starts_with("  ") && pair[1].contains(" [") && pair[1].contains(']')
    })
}

#[cfg(test)]
mod tests {
    use super::holds_scene;

    #[test]
    fn a_scene_is_found_in_json_in_a_string_and_as_an_outline() {
        let node = r#"{"surface": {"root": {"type": "Bar", "bounds": {"x": 0}, "children": []}}}"#;
        assert!(holds_scene(node));
        assert!(holds_scene(&format!("a line before\n{node}\n")));
        let nested = serde_json::json!({"content": [{"type": "text", "text": node}]}).to_string();
        assert!(holds_scene(&nested), "an MCP result holds the scene as a string");
        assert!(holds_scene("surface bar-DP-1\n  Bar [0.0,0.0 1920.0x30.0]\n"));
    }

    #[test]
    fn a_single_node_and_other_output_are_no_scene() {
        assert!(!holds_scene(r#"{"matches": [{"id": "go", "bounds": {"x": 0}}]}"#));
        assert!(!holds_scene(r#"{"diagnostics": [], "files_checked": 1}"#));
        assert!(!holds_scene("clicked 0/0/0\nsurface bar is not open\n"));
        assert!(!holds_scene(""));
    }
}
