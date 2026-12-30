use serde_json::{Map, Value};

use crate::host_tools::ends_with_tool;

pub fn canonical_artifact_tool_name(name: &str) -> Option<&'static str> {
    [
        "sage_create_artifact",
        "sage_update_artifact",
        "sage_patch_artifact",
        "sage_publish_file_artifact",
    ]
    .into_iter()
    .find(|tool| ends_with_tool(name.trim(), tool, &['_', '/', ':', '.']))
}

pub(super) fn read_unfinished_object(raw: &str) -> Option<Map<String, Value>> {
    let mut closers = Vec::new();
    let mut in_string = false;
    let mut last_escapes = [0; 2];
    let mut last_field_end = 0;
    let mut bytes = raw.bytes().enumerate();
    while let Some((at, byte)) = bytes.next() {
        match byte {
            b'"' => {
                in_string = !in_string;
                last_escapes = [at + 1; 2];
            }
            b'\\' if in_string => {
                last_escapes = [last_escapes[1], at];
                bytes.next();
            }
            _ if in_string => {}
            b'{' => closers.push('}'),
            b'[' => closers.push(']'),
            b'}' | b']' => {
                closers.pop();
            }
            b',' if closers.len() == 1 => last_field_end = at,
            _ => {}
        }
    }
    let quote = if in_string { "\"" } else { "" };
    let closing: String = quote.chars().chain(closers.into_iter().rev()).collect();
    let [earlier_escape, last_escape] = last_escapes;
    [
        (raw.len(), closing.as_str()),
        (last_escape, &closing),
        (earlier_escape, &closing),
        (last_field_end, "}"),
    ]
    .into_iter()
    .find_map(|(end, closing)| serde_json::from_str(&format!("{}{closing}", &raw[..end])).ok())
}
