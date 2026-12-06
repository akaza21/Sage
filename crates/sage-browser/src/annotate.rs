use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub jpeg_base64: String,
    pub width: u32,
    pub height: u32,
}
