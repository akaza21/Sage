//! Editor File / Diff tab identity, kept in step with Explorer renames and trash.

use gpui::Context;
use sage_domain::resource::ResourceRef;
use sage_ui_model::{EditorReviewFile, EditorReviewIntent, reduce_editor_review};

use super::{ChatTurnFilter, EditorTabKind, RightPaneLens, WorkbenchState};

impl EditorTabKind {
    /// `(project_id, resource)` of a File or Diff tab; `None` for Settings.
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
            } => Some((project_id, resource)),
            Self::Settings => None,
        }
    }
}

/// Tab id of a `file` or `diff` tab, and its title (the resource's file name).
pub(crate) fn editor_tab_id(kind: &str, project_id: &str, res: &ResourceRef) -> (String, String) {
    let id = format!("{kind}:{project_id}:{}:{}", res.root_id, res.relative_path);
    let name = res.relative_path.rsplit('/').next().unwrap_or_default();
    (id, name.to_owned())
}

impl WorkbenchState {
    pub fn active_editor_file(&self) -> Option<(&str, &ResourceRef)> {
        let active = self.active_editor_tab_id.as_ref()?;
        let tab = self.editor_tabs.iter().find(|tab| tab.id == *active)?;
        tab.kind.project_resource()
    }

    pub fn go_to_line_in_active_file(&mut self, line: usize, cx: &mut Context<Self>) {
        let file = self.active_editor_file();
        let Some((project, resource)) = file.map(|(id, file)| (id.to_owned(), file.clone())) else {
            return;
        };
        if self.open_file_tab_for_project(project, resource.clone(), cx) {
            self.editor_pending_line = Some((resource, Some(line)));
            cx.notify();
        }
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
            let joined = root_dir.join(&resource.relative_path);
            return joined.to_string_lossy().replace('\\', "/");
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
        let base = if self.has_multiple_roots()
            && let Some(root_name) = self.root_display_name(&resource.root_id)
        {
            format!("{root_name}/{name}")
        } else {
            name.to_owned()
        };
        if is_diff {
            format!("{base} (Diff)")
        } else {
            base
        }
    }

    /// Selects an Editor tab and syncs any active review session to that Diff tab's `ResourceRef`.
    pub fn select_editor_tab(&mut self, tab_id: String, cx: &mut Context<Self>) {
        let diff_resource = self
            .editor_tabs
            .iter()
            .find(|t| t.id == tab_id)
            .and_then(|t| match &t.kind {
                EditorTabKind::Diff { resource, .. } => Some(resource.clone()),
                EditorTabKind::File { .. } | EditorTabKind::Settings => None,
            });
        self.active_editor_tab_id = Some(tab_id);
        if let Some(resource) = diff_resource
            && self.editor_review.session.is_some()
        {
            self.dispatch_review_intent(
                EditorReviewIntent::SetActiveResource {
                    active_resource: Some(resource),
                },
                cx,
            );
        } else {
            cx.notify();
        }
    }

    /// Active pinned older turn id for the right-pane `ThisTurn` lens (`R12`, `R13`).
    pub fn active_right_pane_pinned_turn(&self) -> Option<&str> {
        let cid = self.active_chat_id.as_deref()?;
        self.right_pane_diff_turn_id
            .as_ref()
            .filter(|(pinned_cid, _)| pinned_cid == cid)
            .map(|(_, tid)| tid.as_str())
    }

    /// Returns the active chat's right-pane `ThisTurn` files (honoring an older-turn pin, or
    /// following `LatestEditingTurn` when unpinned) (`R12`, `R13`).
    pub fn right_pane_this_turn_files(&self) -> Vec<sage_domain::repository::FileChange> {
        let Some(cid) = self.active_chat_id.as_deref() else {
            return Vec::new();
        };
        let filter = self
            .active_right_pane_pinned_turn()
            .map_or(ChatTurnFilter::LatestEditingTurn, ChatTurnFilter::TurnId);
        self.chat_edited_files_for(cid, filter).1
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

    /// Whether the File tab for `resource` holds unsaved edits (rename and trash refuse then).
    pub fn has_dirty_editor_tab(&self, project_id: &str, resource: &ResourceRef) -> bool {
        self.editor_tabs.iter().any(|t| {
            matches!(t.kind, EditorTabKind::File { dirty: true, .. })
                && t.kind.project_resource() == Some((project_id, resource))
        })
    }

    /// Closes the File and Diff tabs of a resource that was renamed or moved to the Trash.
    pub fn close_resource_tabs(&mut self, pid: &str, gone: &ResourceRef, cx: &mut Context<Self>) {
        let tabs = self.editor_tabs.iter();
        let gone_tabs = tabs.filter(|t| t.kind.project_resource() == Some((pid, gone)));
        let ids: Vec<String> = gone_tabs.map(|t| t.id.clone()).collect();
        ids.iter().for_each(|id| self.close_editor_tab(id, cx));
    }
}
