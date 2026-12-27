//! Editor File / Diff tab identity, kept in step with Explorer renames and trash.

use gpui::Context;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{HostId, RemoteOsKind, RemotePath};
use sage_ui_model::{
    EditorChatPopoverMode, EditorReviewFile, EditorReviewIntent, reduce_editor_review,
};

use sage_workbench_store::{CommittedChange, EditorPlace};

use super::{ChatTurnFilter, Comparison, EditorTab, EditorTabKind, RightPaneLens, WorkbenchState};

impl EditorTabKind {
    pub(crate) const fn exists_once(&self) -> bool {
        matches!(self, Self::Settings | Self::Welcome | Self::Review { .. })
    }

    const fn is_committed(&self) -> bool {
        matches!(
            self,
            Self::Diff {
                compared: Some(Comparison::Committed(_)),
                ..
            }
        )
    }

    pub(crate) fn is_untitled(&self) -> bool {
        self.project_resource()
            .is_some_and(|(_, resource)| resource.is_untitled())
    }

    /// `(project_id, resource)` of a File, Diff or Review tab; `None` for Settings and Welcome.
    pub fn project_resource(&self) -> Option<(&str, &ResourceRef)> {
        match self {
            Self::File {
                project_id,
                resource,
                ..
            }
            | Self::Diff {
                project_id,
                resource,
                ..
            }
            | Self::Review {
                project_id,
                resource,
            } => Some((project_id, resource)),
            Self::Settings | Self::Welcome => None,
        }
    }
}

/// Tab id of a `file` or `diff` tab, and its title (the resource's file name).
pub(crate) fn editor_tab_id(kind: &str, project_id: &str, res: &ResourceRef) -> (String, String) {
    let id = format!("{kind}:{project_id}:{}:{}", res.root_id, res.relative_path);
    let name = res.relative_path.rsplit('/').next().unwrap_or_default();
    (id, name.to_owned())
}

pub(crate) fn committed_tab_id(
    change: &CommittedChange,
    project_id: &str,
    res: &ResourceRef,
) -> String {
    let kind = match change {
        CommittedChange::Commit(oid) => format!("commit-{oid}"),
        CommittedChange::PullRequest { number, base, .. } => format!("pull-{number}-{base}"),
    };
    editor_tab_id(&kind, project_id, res).0
}

pub(crate) fn short_oid(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

/// Joins a secondary workspace root path and relative path using `RemoteOsKind` separator rules
/// (never local `PathBuf::join`), preserving `/` normalization for local comments on Windows.
pub(crate) fn join_secondary_root_path(
    root: &str,
    relative: &str,
    os: RemoteOsKind,
    is_local: bool,
) -> String {
    let joined = RemotePath::new(root)
        .and_then(|base| base.join_display(os, relative))
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|_| relative.to_owned());
    if is_local {
        joined.replace('\\', "/")
    } else {
        joined
    }
}

impl WorkbenchState {
    pub fn active_host_id(&self) -> HostId {
        self.hosts.active_host_id
    }

    pub fn active_host_os(&self) -> RemoteOsKind {
        self.host_os_kind(&self.hosts.active_host_id)
    }

    pub fn trash_name(&self) -> &'static str {
        sage_workspace::resource_trash::trash_name(self.active_host_os() == RemoteOsKind::Windows)
    }

    pub fn active_editor_file(&self) -> Option<(&str, &ResourceRef)> {
        let active = self.active_editor_tab_id.as_ref()?;
        let tab = self.editor_tabs.iter().find(|tab| tab.id == *active)?;
        tab.kind.project_resource()
    }

    pub(crate) fn shows_editor_file(&self) -> bool {
        let is_shown = |tab: &EditorTab| Some(&tab.id) == self.active_editor_tab_id.as_ref();
        let is_file = |tab: &EditorTab| matches!(tab.kind, EditorTabKind::File { .. });
        self.window_mode == WorkbenchWindowMode::Editor
            && self
                .editor_tabs
                .iter()
                .any(|tab| is_shown(tab) && is_file(tab))
    }

    pub fn has_multiple_roots(&self) -> bool {
        self.active_project
            .as_ref()
            .is_some_and(|p| p.roots.len() > 1)
    }

    pub fn root_display_name(&self, root_id: &str) -> Option<&str> {
        self.active_project
            .as_ref()
            .and_then(|p| p.roots.iter().find(|r| r.id == root_id))
            .map(|r| r.name.as_str())
            .filter(|name| !name.is_empty())
    }

    /// Prefixes `relative_path` with `root_name/` for UI display (headers, badges) in multi-root
    /// projects; never sent as a prompt path to agents.
    pub fn disambiguated_resource_path(&self, resource: &ResourceRef) -> String {
        if self.has_multiple_roots()
            && let Some(root_name) = self.root_display_name(&resource.root_id)
        {
            return format!("{root_name}/{}", resource.relative_path);
        }
        resource.relative_path.clone()
    }

    /// Returns a path the agent can actually open for inline line comments (`R1`):
    /// - Primary root (the chat's working folder): `relative_path` directly.
    /// - Secondary root in a multi-root project: resolved absolute path on disk.
    pub fn agent_comment_path(&self, project_id: &str, resource: &ResourceRef) -> String {
        let is_primary = self
            .active_project
            .as_ref()
            .and_then(|p| p.roots.first())
            .is_none_or(|r| r.id == resource.root_id);
        if is_primary {
            return resource.relative_path.clone();
        }
        if let Some(root_dir) = self
            .runtime
            .project_root_path(project_id, &resource.root_id)
        {
            return join_secondary_root_path(
                &root_dir.to_string_lossy(),
                &resource.relative_path,
                self.active_host_os(),
                self.active_host_id().is_local(),
            );
        }
        resource.relative_path.clone()
    }

    /// Formats an Editor File or Diff tab title, prefixing `root_name/` in multi-root projects.
    pub fn disambiguated_tab_title(&self, resource: &ResourceRef, is_diff: bool) -> String {
        let name = resource
            .relative_path
            .rsplit('/')
            .next()
            .unwrap_or_default();
        let base = if !resource.is_untitled()
            && self.has_multiple_roots()
            && let Some(root_name) = self.root_display_name(&resource.root_id)
        {
            format!("{root_name}/{name}")
        } else {
            name.to_owned()
        };
        if is_diff {
            format!("{base} (Working Tree)")
        } else {
            base
        }
    }

    pub(crate) fn open_changes_tab(
        &mut self,
        project_id: String,
        resource: ResourceRef,
        compared: Option<Comparison>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.ensure_project_active(&project_id, cx) {
            return false;
        }
        self.editor_folders.moved_tab_id = None;
        let tab = self.changes_tab(project_id, resource, compared);
        let id = tab.id.clone();
        if !self.editor_tabs.iter().any(|t| t.id == id) {
            if !self.ensure_editor_tab_slot() {
                cx.notify();
                return false;
            }
            self.editor_tabs.push(tab);
        }
        self.activate_resource_tab(id, cx);
        true
    }

    pub(super) fn changes_tab(
        &self,
        project_id: String,
        resource: ResourceRef,
        compared: Option<Comparison>,
    ) -> EditorTab {
        let file = self.disambiguated_tab_title(&resource, false);
        let (id, title) = match &compared {
            None => (
                editor_tab_id("diff", &project_id, &resource).0,
                self.disambiguated_tab_title(&resource, true),
            ),
            Some(Comparison::Committed(change)) => {
                let of = match change {
                    CommittedChange::Commit(oid) => short_oid(oid).to_owned(),
                    CommittedChange::PullRequest { number, .. } => format!("#{number}"),
                };
                (
                    committed_tab_id(change, &project_id, &resource),
                    format!("{file} ({of})"),
                )
            }
            Some(Comparison::File(original)) => {
                let name = original.file_name().unwrap_or_default().to_string_lossy();
                let kind = format!("compare-{}", original.display());
                (
                    editor_tab_id(&kind, &project_id, &resource).0,
                    format!("{name} ↔ {file}"),
                )
            }
            Some(Comparison::RemoteFile(scoped)) => {
                let os = self.host_os_kind(&scoped.host_id);
                let name = scoped.value.basename(os);
                let kind = format!("compare-{}:{}", scoped.host_id, scoped.value.as_str());
                (
                    editor_tab_id(&kind, &project_id, &resource).0,
                    format!("{name} ↔ {file}"),
                )
            }
        };
        EditorTab {
            id,
            title,
            kind: EditorTabKind::Diff {
                project_id,
                resource,
                compared,
            },
            place: EditorPlace::default(),
        }
    }

    pub fn select_editor_tab(&mut self, tab_id: String, cx: &mut Context<Self>) {
        self.active_editor_tab_id = Some(tab_id);
        self.save_editor_tabs_soon(cx);
        cx.notify();
    }

    /// Active pinned older turn id for the right-pane `ThisTurn` lens (`R12`, `R13`).
    pub fn active_right_pane_pinned_turn(&self) -> Option<&str> {
        let cid = self.active_chat_id.as_deref()?;
        self.right_pane_diff_turn_id
            .as_ref()
            .filter(|(pinned_cid, _)| pinned_cid == cid)
            .map(|(_, tid)| tid.as_str())
    }

    /// Returns the active chat's right-pane `ThisTurn` turn and files (honoring an older-turn pin, or
    /// following `LatestEditingTurn` when unpinned) (`R12`, `R13`).
    pub fn right_pane_this_turn(
        &self,
    ) -> (Option<String>, Vec<sage_domain::repository::FileChange>) {
        let Some(cid) = self.active_chat_id.as_deref() else {
            return Default::default();
        };
        let filter = self
            .active_right_pane_pinned_turn()
            .map_or(ChatTurnFilter::LatestEditingTurn, ChatTurnFilter::TurnId);
        self.chat_edited_files_for(cid, filter)
    }

    /// Opens a file's diff inside the Agent right-pane `Changes` lens without leaving Agent mode,
    /// focusing `chat_id` in split mode and pinning `turn_id` ONLY when older than the latest
    /// editing turn (`R2`, `R12`).
    pub fn open_diff_in_right_pane_for_chat(
        &mut self,
        chat_id: Option<String>,
        turn_id: Option<String>,
        resource: ResourceRef,
        cx: &mut Context<Self>,
    ) {
        if let Some(cid) = chat_id.as_deref()
            && self.active_chat_id.as_deref() != Some(cid)
        {
            if self.visible_chat_ids().iter().any(|id| id == cid) {
                self.focus_visible_chat(cid.to_owned(), cx);
            } else {
                self.select_chat(cid.to_owned(), cx);
            }
        }
        let target_chat = chat_id.or_else(|| self.active_chat_id.clone());
        let latest_turn = target_chat.as_deref().and_then(|cid| {
            self.chat_edited_files_for(cid, ChatTurnFilter::LatestEditingTurn)
                .0
        });
        let older_turn = turn_id
            .as_deref()
            .filter(|tid| latest_turn.as_deref() != Some(*tid))
            .map(str::to_owned);
        self.right_pane_diff_turn_id = target_chat.zip(older_turn);
        self.pending_right_pane_prefer_turn = turn_id.is_some();
        self.pending_right_pane_diff = Some(resource);
        self.open_right_pane_lens(RightPaneLens::Changes, cx);
    }

    /// Keeps an active `EditorReviewSession` in sync with chat page reloads and `TurnSettled`.
    /// Preserves an explicitly pinned older turn (`turn_pinned == true`) even on `TurnSettled` (`R9`).
    pub fn sync_editor_review_for_chat(&mut self, chat_id: &str, advance_turn: bool) {
        if let Some((pinned_cid, pinned_tid)) = self.right_pane_diff_turn_id.as_ref()
            && pinned_cid == chat_id
            && !self.chat_pages.get(chat_id).is_some_and(|l| {
                l.page
                    .turns
                    .as_slice()
                    .iter()
                    .any(|t| t.id.as_str() == pinned_tid)
            })
        {
            self.right_pane_diff_turn_id = None;
        }
        let Some((current_turn_id, turn_pinned)) = self
            .editor_review
            .session
            .as_ref()
            .filter(|s| s.chat_id == chat_id)
            .map(|s| (s.turn_id.clone(), s.turn_pinned))
        else {
            return;
        };
        let keep_pinned_turn = (turn_pinned || !advance_turn)
            && current_turn_id.as_deref().is_some_and(|tid| {
                self.chat_pages
                    .get(chat_id)
                    .is_some_and(|l| l.page.turns.as_slice().iter().any(|t| t.id.as_str() == tid))
            });
        let (resolved_turn_id, turn_changes) = if keep_pinned_turn {
            let tid = current_turn_id.as_deref().unwrap_or_default();
            self.chat_edited_files_for(chat_id, ChatTurnFilter::TurnId(tid))
        } else {
            self.chat_edited_files_for(chat_id, ChatTurnFilter::LatestEditingTurn)
        };
        let (_, chat_changes) = self.chat_edited_files_for(chat_id, ChatTurnFilter::AllTurns);
        let turn_files = turn_changes
            .into_iter()
            .map(|c| EditorReviewFile::from(c.resource))
            .collect();
        let chat_files = chat_changes
            .into_iter()
            .map(|c| EditorReviewFile::from(c.resource))
            .collect();
        self.editor_review = reduce_editor_review(
            &self.editor_review,
            EditorReviewIntent::SyncFiles {
                turn_id: resolved_turn_id,
                turn_files,
                chat_files,
            },
        );
    }

    /// Closes the File and Diff tabs of a resource that was renamed or moved to the Trash.
    pub fn close_resource_tabs(&mut self, pid: &str, gone: &ResourceRef, cx: &mut Context<Self>) {
        let tabs = self.every_editor_tab();
        let gone_tabs = tabs.filter(|t| {
            t.id != EditorTab::REVIEW_ID
                && !t.is_unsaved()
                && !t.kind.is_committed()
                && t.kind.project_resource() == Some((pid, gone))
        });
        let ids: Vec<String> = gone_tabs.map(|t| t.id.clone()).collect();
        ids.iter().for_each(|id| self.close_editor_tab(id, cx));
    }

    pub(super) fn end_review_out_of_sight(&mut self) {
        let has_tab = self
            .every_editor_tab()
            .any(|tab| tab.id == EditorTab::REVIEW_ID);
        self.editor_review
            .session
            .take_if(|review| !has_tab && review.popover_mode == EditorChatPopoverMode::Closed);
    }

    pub(crate) fn workspace_roots(&self, pid: &str) -> Vec<(String, std::path::PathBuf)> {
        self.repositories
            .roots
            .iter()
            .filter_map(|r| {
                self.runtime
                    .project_root_path(pid, &r.root_id)
                    .map(|p| (r.root_id.clone(), p))
            })
            .collect()
    }

    pub(crate) fn workspace_root_for_resource(
        &self,
        pid: &str,
        res: &ResourceRef,
    ) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        if res.root_id == "__sage_external_def__" {
            let root = self
                .repositories
                .roots
                .first()
                .and_then(|r| self.runtime.project_root_path(pid, &r.root_id))?;
            let file = self
                .runtime
                .lsp()
                .external_definition_path(pid, res)
                .unwrap_or_else(|| std::path::PathBuf::from(&res.relative_path));
            return Some((root, file));
        }
        let root = (!res.is_untitled())
            .then(|| self.runtime.project_root_path(pid, &res.root_id))
            .flatten()?;
        Some((root.clone(), root.join(&res.relative_path)))
    }
}
