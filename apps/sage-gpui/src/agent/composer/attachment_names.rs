//! Per-pane render cache of attached image filenames, avoiding repeat base64 decoding or hashing
//! on the UI thread.

use std::collections::{HashMap, VecDeque};

const MAX_PANE_ATTACHMENT_NAME_CACHE: usize = 256;

/// Per-pane bounded cache mapping `(item_id, image_index, data_url_len)` to resolved display names
/// so `render_turn` never re-decodes base64 or re-hashes image bytes across render frames.
#[derive(Debug, Default)]
pub struct AttachmentNameCache {
    map: HashMap<(String, usize, usize), Option<String>>,
    order: VecDeque<(String, usize, usize)>,
}

impl AttachmentNameCache {
    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    pub fn resolve_or_insert<F>(
        &mut self,
        item_id: &str,
        image_index: usize,
        data_url_len: usize,
        resolve: F,
    ) -> Option<String>
    where
        F: FnOnce() -> Option<String>,
    {
        let key = (item_id.to_owned(), image_index, data_url_len);
        if let Some(hit) = self.map.get(&key) {
            return hit.clone();
        }
        let resolved = resolve();
        while self.map.len() >= MAX_PANE_ATTACHMENT_NAME_CACHE {
            if let Some(oldest) = self.order.pop_front() {
                self.map.remove(&oldest);
            } else {
                break;
            }
        }
        self.map.insert(key.clone(), resolved.clone());
        self.order.push_back(key);
        resolved
    }
}
