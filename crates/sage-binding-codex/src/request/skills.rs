use serde_json::{Value, json};

use super::{OutgoingRequest, RequestError, RequestKind};

impl OutgoingRequest {
    pub(crate) fn skills_list(id: u64, root: &str, reload: bool) -> Result<Self, RequestError> {
        let params = if reload {
            json!({"cwds": [root], "forceReload": true})
        } else {
            json!({"cwds": [root]})
        };
        Self::build(id, RequestKind::SkillsList, params)
    }

    pub(crate) fn with_skill(self, name: &str, path: &str) -> Result<Self, RequestError> {
        let mut value: Value =
            serde_json::from_slice(&self.bytes).map_err(|_| RequestError::Encoding)?;
        let input = value["params"]["input"]
            .as_array_mut()
            .ok_or(RequestError::Encoding)?;
        let typed = input
            .iter_mut()
            .find(|item| item["type"] == "text")
            .ok_or(RequestError::Encoding)?;
        let rest = typed["text"]
            .as_str()
            .and_then(|text| text.strip_prefix(&format!("/{name}")))
            .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
            .ok_or(RequestError::Encoding)?
            .trim_start()
            .to_owned();
        typed["text"] = Value::String(rest);
        input.retain(|item| item["type"] != "text" || item["text"] != "");
        input.insert(0, json!({"type": "skill", "name": name, "path": path}));
        Self::build(self.id, self.kind, value["params"].take())
    }
}
