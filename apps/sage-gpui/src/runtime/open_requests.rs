use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use sage_acp_store::OpenRequest;
use sage_core::error::{AppError, AppResult};

use super::BackendRuntime;
use super::voice::lock_or_recover as lock;

#[derive(Default)]
pub(super) struct OpenRequestWatch {
    watched: Mutex<Watched>,
    load: Mutex<()>,
}

#[derive(Default)]
struct Watched {
    chats: HashSet<String>,
    announced: bool,
}

impl OpenRequestWatch {
    pub(super) fn may_have_opened(&self, chat_id: &str) -> bool {
        let mut watched = lock(&self.watched);
        watched.chats.insert(chat_id.to_owned());
        !std::mem::replace(&mut watched.announced, true)
    }

    pub(super) fn committed(&self, chat_id: &str) -> bool {
        let mut watched = lock(&self.watched);
        watched.chats.contains(chat_id) && !std::mem::replace(&mut watched.announced, true)
    }
}

impl BackendRuntime {
    pub fn open_requests(&self) -> AppResult<Arc<[OpenRequest]>> {
        let watch = &self.inner.open_request_watch;
        let _loading = lock(&watch.load);
        lock(&watch.watched).announced = false;
        let requests = sage_acp_store::load_open_requests(&self.inner.database)
            .map_err(|err| AppError::InvalidRequest(format!("open requests: {err}")))?;
        let mut watched = lock(&watch.watched);
        if !watched.announced {
            watched.chats = requests
                .iter()
                .map(|request| request.item.chat_id.as_str().to_owned())
                .collect();
        }
        Ok(requests.into())
    }
}
