use std::sync::Arc;

use base64::Engine as _;
use sage_core::limits::prompt_files::DISPATCH_BYTES;
use sha2::{Digest, Sha256};

use super::{Mentions, Prompt, Resources};

impl Mentions {
    pub fn blocks(&self, embedded: bool) -> impl Iterator<Item = serde_json::Value> + '_ {
        self.0.iter().flat_map(|all| all.iter()).map(move |m| {
            match m.text.as_deref().filter(|_| embedded) {
                Some(text) => serde_json::json!({
                    "type": "resource",
                    "resource": {"uri": m.uri, "text": text},
                }),
                None => serde_json::json!({
                    "type": "resource_link",
                    "uri": m.uri,
                    "name": m.name,
                    "size": m.size,
                }),
            }
        })
    }
}

impl Prompt {
    fn dispatch_bytes(&self, files: &Resources) -> usize {
        self.retained_bytes() - self.images.retained_bytes() + files.retained_bytes()
    }

    pub fn mention_budget(&self, files: &Resources) -> usize {
        DISPATCH_BYTES.saturating_sub(self.dispatch_bytes(files))
    }

    pub fn fits_dispatch(&self, files: &Resources) -> bool {
        self.dispatch_bytes(files) <= DISPATCH_BYTES
    }
}

impl Resources {
    pub fn same_selection(&self, other: &Self) -> bool {
        (self.0.is_empty() && other.0.is_empty()) || Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn wire(
        &self,
        text: &str,
        supported: bool,
    ) -> Result<Vec<serde_json::Value>, &'static str> {
        if !self.0.is_empty() && !supported {
            return Err(
                "This harness does not advertise embedded-resource prompt support. Remove the file attachments or choose another harness.",
            );
        }
        let mut blocks = Vec::with_capacity(1 + self.0.len());
        blocks.push(serde_json::json!({"type":"text","text":text}));
        for r in self.0.iter() {
            let mut uri = url::Url::parse("sage-attachment:///").expect("static URI");
            uri.set_path(&format!("{}/{}", r.id, r.name));
            let resource = match std::str::from_utf8(&r.bytes) {
                Ok(text)
                    if serde_json::to_string(text)
                        .is_ok_and(|s| s.len() <= r.bytes.len() * 4 / 3 + 4) =>
                {
                    serde_json::json!({"uri":uri.as_str(),"mimeType":"text/plain","text":text})
                }
                _ => {
                    serde_json::json!({"uri":uri.as_str(),"mimeType":"application/octet-stream","blob":base64::engine::general_purpose::STANDARD.encode(&r.bytes)})
                }
            };
            blocks.push(serde_json::json!({"type":"resource","resource":resource}));
        }
        Ok(blocks)
    }

    pub fn inline(&self, text: &str) -> String {
        let mut inline = String::with_capacity(text.len());
        self.write_inline(text, |part| inline.push_str(part));
        inline
    }

    pub fn inline_digest(&self, text: &str) -> [u8; 32] {
        let mut digest = Sha256::new();
        self.write_inline(text, |part| digest.update(part.as_bytes()));
        digest.finalize().into()
    }

    fn write_inline(&self, text: &str, mut write: impl FnMut(&str)) {
        write(text);
        for r in self.0.iter() {
            let name = r.name.replace(['"', '<', '>', '\n', '\r'], "_");
            write("\n\n<context name=\"");
            write(&name);
            write("\">\n");
            match std::str::from_utf8(&r.bytes) {
                Ok(body) if !body.contains('\0') => write(body),
                _ => write("(Binary file not shown: only text files can be sent to this harness.)"),
            }
            write("\n</context>");
        }
    }
}
