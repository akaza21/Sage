use std::collections::HashSet;
use std::sync::Arc;

use sage_acp_store::AcpChatPage;
use sage_host_protocol::id::HostId;

use crate::agent::artifact_surface::{ChatArtifact, extract_older_turn_artifacts};
use crate::state::{OverviewArtifactsState, WorkbenchState};

pub(super) const MAX_OLDER_ARTIFACTS: usize = 256;

impl OverviewArtifactsState {
    pub(super) fn add_older(
        &mut self,
        (host_id, project_id, chat_id): (HostId, String, String),
        incoming: Vec<ChatArtifact>,
        are_newer: bool,
    ) {
        let mut incoming: Vec<Arc<ChatArtifact>> = incoming.into_iter().map(Arc::new).collect();
        let (_, _, _, listed) =
            (self.older).get_or_insert_with(|| (host_id, project_id, chat_id, Vec::new()));
        if are_newer {
            std::mem::swap(listed, &mut incoming);
        }
        let mut seen: HashSet<String> = listed.iter().map(|art| art.id.clone()).collect();
        listed.extend(
            incoming
                .into_iter()
                .filter(|art| seen.insert(art.id.clone())),
        );
        listed.truncate(MAX_OLDER_ARTIFACTS);
        self.older_revision = self.older_revision.wrapping_add(1);
    }

    pub(super) fn should_continue_local_scan(
        &self,
        host_id: HostId,
        prepend_gap: bool,
        overview_open: bool,
    ) -> bool {
        let reached_cap = self
            .older
            .as_ref()
            .is_some_and(|(_, _, _, items)| items.len() >= MAX_OLDER_ARTIFACTS);
        host_id.is_local()
            && !prepend_gap
            && overview_open
            && !reached_cap
            && self.next_older_cursor.is_some()
    }
}

impl WorkbenchState {
    pub(in crate::state) fn keep_artifacts_leaving_the_page(
        &mut self,
        chat_id: &str,
        next: &AcpChatPage,
    ) {
        let host_id = self.active_host_id();
        let older = &self.overview_artifacts;
        let Some(chat) =
            (older.older_loaded_chat.clone()).filter(|(h, _, id)| *h == host_id && id == chat_id)
        else {
            return;
        };
        let Some(shown) = self.chat_pages.get(chat_id).map(|loaded| &loaded.page) else {
            return;
        };
        let newest = |page: &AcpChatPage| Some(page.turns.as_slice().first()?.created_at);
        if newest(next) < newest(shown) {
            self.overview_artifacts.older_loaded_chat = None;
            return;
        }
        let follows = (older.older_head_cursor.as_ref())
            .is_none_or(|head| shown.next_cursor.as_ref() == Some(head));
        if !follows || next.next_cursor.is_none() || next.next_cursor == shown.next_cursor {
            return;
        }
        let turns = shown.turns.as_slice();
        let Some(leaving) = (next.turns.as_slice().last())
            .and_then(|turn| turn.items.as_slice().first())
            .and_then(|oldest| {
                turns.iter().position(|turn| {
                    let mut items = turn.items.as_slice().iter();
                    items.any(|item| item.id == oldest.id)
                })
            })
        else {
            return;
        };
        let changes = self.flattened_repo_changes();
        let artifacts =
            extract_older_turn_artifacts(&turns[leaving..], &changes, MAX_OLDER_ARTIFACTS);
        self.overview_artifacts.add_older(chat, artifacts, true);
        (self.overview_artifacts.older_head_cursor).clone_from(&next.next_cursor);
    }
}
