//! Repeated reads by a remote client answered with diffs (`#1408`, `#1409`, `#1410`),
//! featuring authoritative Bootstrap validity fast-path and host-side settled-turn reuse.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use sage_acp_store::TurnProjection;
use sage_core::perf_trace::TraceStage;
use sage_host_protocol::json_patch::JsonPatch;
use sage_host_protocol::rpc::{
    ChangedRead, HostRequest, HostResponse, HostRpcError, RemoteChatPage, RepeatedReadKey,
};
use serde_json::Value;
use uuid::Uuid;

use crate::dispatch_trace::RpcStageTimer;
use crate::git_wire_repository::invalid;
use crate::kept_reads::{
    BootstrapValidity, CachedTurnJson, KeptChatPagePredecessor, KeptRead, KeptReadScope,
    estimate_json_bytes,
};
use crate::local_engine::{LocalHostEngine, map_app_error};

impl LocalHostEngine {
    pub(crate) fn kept_read_scope(&self, client_id: &str) -> KeptReadScope {
        KeptReadScope {
            guest_project: self.guest_project(),
            access_limit: self.access_limit_of(client_id),
        }
    }

    /// Computes an authoritative validity token for `HostRequest::Bootstrap` (`#1408`).
    ///
    /// Fails closed (returns `None`) whenever `deleted_worktrees` is non-empty or
    /// unreadable, because `mark_deleted_worktrees` stats the filesystem in that case.
    pub(crate) fn bootstrap_validity(&self, client_id: &str) -> Option<BootstrapValidity> {
        let deleted = self.settings().deleted_worktrees().ok()?;
        if !deleted.is_empty() {
            return None;
        }
        Some(BootstrapValidity {
            event_log_id: self.event_log_id(),
            guest_project: self.guest_project(),
            access_limit: self.access_limit_of(client_id),
            db_gen: self.database().write_generation(),
            settings_gen: self.settings().write_generation(),
            catalog_gen: self.inner.harnesses.revision(),
        })
    }

    pub(crate) async fn read_changes(
        self: &Arc<Self>,
        client_id: &str,
        read: HostRequest,
        since: Option<u64>,
    ) -> Result<HostResponse, HostRpcError> {
        let Some(key) = read.repeated_read_key() else {
            return Err(invalid("only repeated reads can be answered with changes"));
        };
        let scope = self.kept_read_scope(client_id);

        // `#1408`: Authoritative Bootstrap fast-path skipping rebuild, JSON conversion, and diff.
        if matches!(key, RepeatedReadKey::Bootstrap)
            && let Some(since_ver) = since
            && let Some(validity) = self.bootstrap_validity(client_id)
            && self
                .inner
                .kept_reads
                .matches_bootstrap_valid(client_id, since_ver, &validity)
        {
            self.inner
                .bootstrap_fast_hits
                .fetch_add(1, Ordering::Relaxed);
            return Ok(HostResponse::ChangedSince(ChangedRead {
                version: since_ver,
                changes: JsonPatch::empty(),
            }));
        }

        let kept = self
            .inner
            .kept_reads
            .take(client_id, &key, &scope)
            .filter(|entry| since == Some(entry.version));

        // `#1410`: Streaming remote chat page refresh reusing host predecessor & settled-turn JSON.
        if let RepeatedReadKey::LoadChatPageNewest {
            project_id,
            chat_id,
        } = key
        {
            return self.read_chat_page_changes(client_id, scope, kept, project_id, chat_id);
        }

        let before_validity = if matches!(key, RepeatedReadKey::Bootstrap) {
            self.inner
                .bootstrap_full_builds
                .fetch_add(1, Ordering::Relaxed);
            self.bootstrap_validity(client_id)
        } else {
            None
        };

        let read_timer = RpcStageTimer::start(TraceStage::SqliteRead);
        let answer_resp = Box::pin(self.dispatch(client_id, read)).await?;
        read_timer.finish(0);

        let bootstrap_validity = match (before_validity, matches!(key, RepeatedReadKey::Bootstrap))
        {
            (Some(before), true) => {
                // `project_snapshot_with_catalog` invokes `repair_active_project` via
                // `Database::change` once when `guest_project.is_none()`, advancing `db_gen`
                // by +1. Any further delta means a concurrent write raced -> fail closed.
                let allowed_db_delta = if before.guest_project.is_none() { 1 } else { 0 };
                self.bootstrap_validity(client_id).filter(|after| {
                    after.event_log_id == before.event_log_id
                        && after.guest_project == before.guest_project
                        && after.access_limit == before.access_limit
                        && after.settings_gen == before.settings_gen
                        && after.catalog_gen == before.catalog_gen
                        && after.db_gen >= before.db_gen
                        && after.db_gen <= before.db_gen.saturating_add(allowed_db_delta)
                })
            }
            _ => None,
        };

        let proj_timer = RpcStageTimer::start(TraceStage::Projection);
        let answer = serde_json::to_value(answer_resp).map_err(invalid)?;
        let version = Uuid::new_v4().as_u64_pair().0;
        let changes = match kept {
            Some(prev) => JsonPatch::between(&prev.answer, &answer),
            None => JsonPatch::whole(answer.clone()),
        };
        proj_timer.finish(0);

        self.inner.kept_reads.keep(
            client_id,
            KeptRead::new(key, scope, version, answer, bootstrap_validity, None),
        );
        Ok(HostResponse::ChangedSince(ChangedRead { version, changes }))
    }

    fn read_chat_page_changes(
        &self,
        client_id: &str,
        scope: KeptReadScope,
        kept: Option<KeptRead>,
        project_id: String,
        chat_id: String,
    ) -> Result<HostResponse, HostRpcError> {
        let read_timer = RpcStageTimer::start(TraceStage::SqliteRead);
        let (mut raw_page, prev_pred, prev_answer) = match kept {
            Some(prev) => match prev.chat_predecessor {
                Some(pred) => {
                    let refreshed = self
                        .refresh_chat_page_measured_for_remote(
                            &project_id,
                            &chat_id,
                            &pred.measured.page,
                            &pred.measured.sizes,
                        )
                        .map_err(map_app_error)?;
                    self.inner.chat_refresh_reused_terminal_turns.fetch_add(
                        refreshed.measured.sizes.reused_terminal_turns as u64,
                        Ordering::Relaxed,
                    );
                    self.inner.chat_refresh_reused_live_items.fetch_add(
                        refreshed.measured.sizes.reused_live_items as u64,
                        Ordering::Relaxed,
                    );
                    (refreshed, Some(pred), Some(prev.answer))
                }
                None => (
                    self.load_chat_page_measured_for_remote(&project_id, &chat_id)
                        .map_err(map_app_error)?,
                    None,
                    Some(prev.answer),
                ),
            },
            None => (
                self.load_chat_page_measured_for_remote(&project_id, &chat_id)
                    .map_err(map_app_error)?,
                None,
                None,
            ),
        };
        read_timer.finish(0);

        let proj_timer = RpcStageTimer::start(TraceStage::Projection);
        let (answer, next_cached_turns, reused_json) =
            self.encode_remote_chat_page_value(&mut raw_page.measured.page, prev_pred.as_ref())?;
        if reused_json > 0 {
            self.inner
                .chat_refresh_reused_turn_json
                .fetch_add(reused_json, Ordering::Relaxed);
        }
        let version = Uuid::new_v4().as_u64_pair().0;
        let changes = match prev_answer {
            Some(prev) => JsonPatch::between(&prev, &answer),
            None => JsonPatch::whole(answer.clone()),
        };
        proj_timer.finish(0);

        let key = RepeatedReadKey::LoadChatPageNewest {
            project_id,
            chat_id,
        };
        let predecessor =
            KeptChatPagePredecessor::new(raw_page.into_raw_predecessor(), next_cached_turns);
        self.inner.kept_reads.keep(
            client_id,
            KeptRead::new(key, scope, version, answer, None, Some(predecessor)),
        );
        Ok(HostResponse::ChangedSince(ChangedRead { version, changes }))
    }

    fn encode_remote_chat_page_value(
        &self,
        page: &mut sage_acp_store::AcpChatPage,
        prev_pred: Option<&KeptChatPagePredecessor>,
    ) -> Result<(Value, HashMap<String, CachedTurnJson>, u64), HostRpcError> {
        let (project_id, chat_id) = (
            page.project_id.as_str().to_owned(),
            page.chat_id.as_str().to_owned(),
        );
        let access_binding_id = match page.current_or_last_session() {
            Some(session) => Some(session.binding_id.as_str().to_owned()),
            None => (self.settings().chat_draft_access(&chat_id))
                .map_err(map_app_error)?
                .map(|draft| draft.binding_id),
        };
        let access_mode = access_binding_id
            .as_deref()
            .and_then(|binding| self.saved_access_mode(&project_id, &chat_id, binding));

        // Serialize lightweight page envelope with empty turns, then assemble turns reusing
        // cached settled-turn JSON values so unchanged completed turns are never re-serialized.
        let turns = std::mem::take(&mut page.turns);
        let mut page_json = serde_json::to_value(&*page).map_err(invalid)?;
        page.turns = turns;

        let mut turns_json = Vec::with_capacity(page.turns.as_slice().len());
        let mut next_cached = HashMap::with_capacity(page.turns.as_slice().len());
        let mut reused_json = 0u64;

        for turn in page.turns.as_slice() {
            let reused = turn.terminal_at.and_then(|term_at| {
                let pred = prev_pred?;
                let cached = pred.cached_turn_json.get(turn.id.as_str())?;
                if cached.revision != turn.revision.get()
                    || cached.updated_at != turn.updated_at
                    || cached.terminal_at != term_at
                    || cached.access_mode != turn.access_mode
                {
                    return None;
                }
                let prev_turn = pred
                    .measured
                    .page
                    .turns
                    .as_slice()
                    .iter()
                    .find(|candidate| candidate.id == turn.id)?;
                turns_match_ignoring_access_mode(prev_turn, turn)
                    .then(|| (cached.json.clone(), cached.estimated_bytes))
            });
            let (turn_value, est_bytes) = match reused {
                Some((val, bytes)) => {
                    reused_json += 1;
                    (val, bytes)
                }
                None => {
                    let val = serde_json::to_value(turn).map_err(invalid)?;
                    let bytes = estimate_json_bytes(&val);
                    (val, bytes)
                }
            };
            if let Some(term_at) = turn.terminal_at {
                next_cached.insert(
                    turn.id.as_str().to_owned(),
                    CachedTurnJson {
                        revision: turn.revision.get(),
                        updated_at: turn.updated_at,
                        terminal_at: term_at,
                        access_mode: turn.access_mode,
                        json: turn_value.clone(),
                        estimated_bytes: est_bytes,
                    },
                );
            }
            turns_json.push(turn_value);
        }

        if let Some(obj) = page_json.as_object_mut() {
            obj.insert("turns".to_owned(), Value::Array(turns_json));
        }
        let mut envelope = serde_json::to_value(HostResponse::ChatPage(RemoteChatPage {
            project_id,
            chat_id,
            page_json: Value::Null,
            access_mode,
            access_binding_id,
        }))
        .map_err(invalid)?;
        if let Some(data) = envelope.get_mut("data").and_then(Value::as_object_mut) {
            data.insert("pageJson".to_owned(), page_json);
        }
        Ok((envelope, next_cached, reused_json))
    }
}

fn turns_match_ignoring_access_mode(a: &TurnProjection, b: &TurnProjection) -> bool {
    a.id == b.id
        && a.session_id == b.session_id
        && a.runtime_epoch == b.runtime_epoch
        && a.ordinal == b.ordinal
        && a.state == b.state
        && a.revision == b.revision
        && a.created_at == b.created_at
        && a.updated_at == b.updated_at
        && a.terminal_at == b.terminal_at
        && a.conversation_target == b.conversation_target
        && a.attached_context == b.attached_context
        && a.session_action == b.session_action
        && a.command == b.command
        && a.usage == b.usage
        && a.terminal_reason == b.terminal_reason
        && a.items == b.items
        && a.activities == b.activities
        && a.browser_operations == b.browser_operations
        && a.browser_operations_collapsed == b.browser_operations_collapsed
        && a.session_activities == b.session_activities
}
