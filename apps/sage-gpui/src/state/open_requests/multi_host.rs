//! Multi-host `open_requests` aggregation, lookup, and targeted refresh helpers.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::Context;
use sage_acp_protocol::contract::SageServerRequestId;
use sage_acp_store::OpenRequest;
use sage_host_protocol::id::HostId;
use sage_ui_model::RailAttention;

use super::{OpenRequests, open_request_attention};
use crate::state::WorkbenchState;

impl WorkbenchState {
    pub fn open_requests_for_host(&self, host_id: HostId) -> Option<&OpenRequests> {
        if host_id == self.active_host_id() {
            Some(&self.open_requests)
        } else {
            self.hosts
                .workspaces
                .get(&host_id)
                .map(|ws| &ws.open_requests)
        }
    }

    pub fn all_waiting_open_requests(&self) -> Vec<(HostId, &OpenRequest)> {
        let active = self.active_host_id();
        let mut out: Vec<(HostId, &OpenRequest)> = self
            .open_requests
            .waiting()
            .map(|req| (active, req))
            .collect();
        for (&host_id, ws) in self.hosts.workspaces.iter() {
            if host_id == active {
                continue;
            }
            for req in ws.open_requests.waiting() {
                if !self.open_requests.is_answering(req.request_id.as_str()) {
                    out.push((host_id, req));
                }
            }
        }
        out
    }

    pub fn open_request_host(&self, request_id: &str) -> Option<HostId> {
        if self
            .open_requests
            .list()
            .iter()
            .any(|r| r.request_id.as_str() == request_id)
        {
            return Some(self.active_host_id());
        }
        self.hosts.workspaces.iter().find_map(|(&host_id, ws)| {
            ws.open_requests
                .list()
                .iter()
                .any(|r| r.request_id.as_str() == request_id)
                .then_some(host_id)
        })
    }

    pub(super) fn has_open_request(
        &self,
        host_id: HostId,
        request_id: &SageServerRequestId,
    ) -> bool {
        self.open_requests_for_host(host_id).is_some_and(|reqs| {
            reqs.list()
                .iter()
                .any(|open| open.request_id == *request_id)
        })
    }

    pub(crate) fn live_open_request_keys(&self) -> HashSet<(HostId, String)> {
        let active = self.active_host_id();
        let mut keys: HashSet<(HostId, String)> = self
            .open_requests
            .list()
            .iter()
            .map(|r| (active, r.request_id.as_str().to_owned()))
            .collect();
        for (&host_id, ws) in self.hosts.workspaces.iter() {
            for r in ws.open_requests.list().iter() {
                keys.insert((host_id, r.request_id.as_str().to_owned()));
            }
        }
        keys
    }

    pub fn open_requests_question_in(
        &self,
        host_id: HostId,
        chat_ids: &[impl AsRef<str>],
    ) -> Option<&str> {
        self.open_requests_for_host(host_id)?.question_in(chat_ids)
    }

    pub fn open_requests_question_in_row(&self, row: &crate::state::ThreadRow) -> Option<&str> {
        self.open_requests_question_in(row.host_id, &row.main_chat.chat_ids)
            .or_else(|| {
                row.side_chats.iter().find_map(|side| {
                    self.open_requests_question_in(side.host_id, &side.work.chat_ids)
                })
            })
            .or_else(|| self.open_requests_question_in(row.host_id, &row.chat_ids))
    }

    pub fn open_request_attention_for_host(
        &self,
        host_id: HostId,
        chat_id: &str,
    ) -> Option<RailAttention> {
        let reqs = self.open_requests_for_host(host_id)?;
        open_request_attention(reqs.list(), chat_id)
    }

    pub(super) fn remove_resolved_open_request(
        &mut self,
        host_id: HostId,
        request_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.active_host_id() == host_id {
            let next: Arc<[OpenRequest]> = self
                .open_requests
                .list()
                .iter()
                .filter(|open| open.request_id.as_str() != request_id)
                .cloned()
                .collect();
            self.set_open_requests(next, cx);
        } else if let Some(ws) = self.hosts.workspaces.get(&host_id) {
            let next: Arc<[OpenRequest]> = ws
                .open_requests
                .list()
                .iter()
                .filter(|open| open.request_id.as_str() != request_id)
                .cloned()
                .collect();
            let entry = self.hosts.workspaces.entry_mut(host_id);
            if *entry.open_requests.list() != next {
                entry.open_requests.replace_list(next);
                self.hosts.open_requests_revision =
                    self.hosts.open_requests_revision.wrapping_add(1);
                self.drop_withdrawn_answers(cx);
            }
        }
    }

    pub(super) fn refresh_open_requests_for_host(
        &mut self,
        host_id: HostId,
        cx: &mut Context<Self>,
    ) {
        if self.active_host_id() == host_id {
            self.refresh_open_requests(cx);
        } else {
            match host_id {
                HostId::Remote(iid) => self.spawn_remote_resync(iid, cx),
                HostId::Local => self.refresh_background_local_open_requests(cx),
            }
        }
    }
}
