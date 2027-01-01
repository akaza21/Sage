use gpui::Context;
use sage_workbench_store::{RightPaneTab, RightPaneTabs};

use super::super::browser_tab_writer::{PersistOp, TabOwner};
use super::super::{BrowserTabMeta, RightPaneLens, WorkbenchState};
use crate::runtime::SaveFirst;

fn lasting_tab(lens: RightPaneLens) -> Option<RightPaneTab> {
    match lens {
        RightPaneLens::Changes => Some(RightPaneTab::Changes),
        RightPaneLens::Files => Some(RightPaneTab::Files),
        RightPaneLens::Artifacts => Some(RightPaneTab::Artifacts),
        RightPaneLens::Terminal => Some(RightPaneTab::Terminal),
        RightPaneLens::Browser(id) => Some(RightPaneTab::WebPage(id)),
        RightPaneLens::Subagent(_) | RightPaneLens::NewTab => None,
    }
}

fn lens_of(tab: RightPaneTab) -> RightPaneLens {
    match tab {
        RightPaneTab::Changes => RightPaneLens::Changes,
        RightPaneTab::Files => RightPaneLens::Files,
        RightPaneTab::Artifacts => RightPaneLens::Artifacts,
        RightPaneTab::Terminal => RightPaneLens::Terminal,
        RightPaneTab::WebPage(id) => RightPaneLens::Browser(id),
    }
}

#[derive(Default)]
pub(crate) struct ChatRightPaneTabs {
    shown: TabOwner,
    pub(in crate::state) saved: Vec<(String, Vec<RightPaneLens>, Option<RightPaneLens>)>,
}

impl WorkbenchState {
    pub(in crate::state) fn prune_removed_project_tabs(&mut self) {
        let host_id = self.active_host_id();
        if self.projects.is_empty() || !self.pruned_project_tabs_hosts.insert(host_id) {
            return;
        }
        let valid: Vec<String> = self.all_chat_containers().map(|p| p.id.clone()).collect();
        let before = self.browser_tabs.len();
        self.browser_tabs
            .retain(|t| t.project_id.as_ref().is_none_or(|p| valid.contains(p)));
        if self.browser_tabs.len() != before && host_id.is_local() {
            self.send_tab_op(PersistOp::PruneMissing(valid), None);
        }
    }

    fn give_loose_browser_tabs_a_chat(&mut self) {
        let (open_project, open_chat) = self.open_tab_owner();
        let placed: Vec<(u64, String)> = self
            .browser_tabs
            .iter()
            .filter(|t| t.chat_id.is_none())
            .filter_map(|t| {
                let chat = if t.project_id == open_project {
                    open_chat.clone()
                } else {
                    self.all_chat_containers()
                        .find(|p| Some(&p.id) == t.project_id.as_ref())
                        .and_then(|p| p.rail_chats.first())
                        .map(|chat| chat.id.clone())
                };
                Some((t.id, chat?))
            })
            .collect();
        for (id, chat) in &placed {
            if let Some(tab) = self.browser_tabs.iter_mut().find(|t| t.id == *id) {
                tab.chat_id = Some(chat.clone());
            }
        }
        self.persist_browser_tabs(placed.into_iter().map(|(id, _)| id));
    }

    fn persist_browser_tabs(&mut self, ids: impl Iterator<Item = u64>) {
        if !self.active_host_id().is_local() {
            return;
        }
        let rows: Vec<_> = ids.filter_map(|id| self.persisted_row_for(id)).collect();
        if !rows.is_empty() {
            self.send_tab_op(PersistOp::UpsertBatch(rows), None);
        }
    }

    pub(in crate::state) fn move_browser_tabs(
        &mut self,
        from_chat: &str,
        to_chat: &str,
        project_id: &str,
    ) {
        let of_chat = |t: &&BrowserTabMeta| t.chat_id.as_deref() == Some(from_chat);
        let ids = self.browser_tabs.iter().filter(of_chat).map(|t| t.id);
        self.give_browser_tabs(ids.collect(), to_chat, project_id);
    }

    pub(in crate::state) fn browser_tabs_of_draft(&self) -> Vec<u64> {
        let draft = (self.open_tab_owner().0, None);
        let tabs = self.browser_tabs.iter().filter(|t| t.belongs_to(&draft));
        tabs.map(|t| t.id).collect()
    }

    pub(in crate::state) fn give_browser_tabs(
        &mut self,
        ids: Vec<u64>,
        chat_id: &str,
        project_id: &str,
    ) {
        for tab in &mut self.browser_tabs {
            if ids.contains(&tab.id) {
                tab.chat_id = Some(chat_id.to_owned());
                tab.project_id = Some(project_id.to_owned());
            }
        }
        self.persist_browser_tabs(ids.into_iter());
        self.sync_right_pane_tabs();
    }

    pub(in crate::state) fn forget_right_pane_tabs(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.chat_right_pane_tabs
            .saved
            .retain(|(id, _, _)| id != chat_id);
        let of_chat = |t: &BrowserTabMeta| t.chat_id.as_deref() == Some(chat_id);
        let ids: Vec<u64> = (self.browser_tabs.iter().filter(|t| of_chat(t)))
            .map(|t| t.id)
            .collect();
        if !ids.is_empty() {
            self.drop_browser_tabs(ids, cx);
        }
    }

    pub fn sync_right_pane_tabs(&mut self) {
        self.give_loose_browser_tabs_a_chat();
        let owner = self.open_tab_owner();
        let shown_before = std::mem::replace(&mut self.chat_right_pane_tabs.shown, owner.clone());
        let stays =
            shown_before.0 == owner.0 && (shown_before.1 == owner.1 || shown_before.1.is_none());
        let is_first = shown_before.1.is_none() && self.right_pane_tabs.is_empty();
        if !stays || is_first {
            if let Some(chat_id) = shown_before.1 {
                self.save_right_pane_tabs(chat_id);
            }
            let (tabs, lens) = (owner.1.as_ref())
                .and_then(|chat_id| self.take_right_pane_tabs(chat_id))
                .unwrap_or_default();
            self.right_pane_tabs = tabs;
            self.right_pane_lens = lens.unwrap_or(RightPaneLens::NewTab);
        }
        let mut last_shown = None;
        let mut browser_tabs = Vec::new();
        for tab in self.open_chat_browser_tabs() {
            let lens = RightPaneLens::Browser(tab.id);
            browser_tabs.push(lens);
            last_shown = last_shown.or(tab.is_active.then_some(lens));
        }
        self.right_pane_tabs
            .retain(|l| !matches!(l, RightPaneLens::Browser(_)) || browser_tabs.contains(l));
        browser_tabs.retain(|l| !self.right_pane_tabs.contains(l));
        self.right_pane_tabs.extend(browser_tabs);
        let keeps_lens = match self.right_pane_lens {
            RightPaneLens::NewTab => stays && last_shown.is_none(),
            lens => self.right_pane_tabs.contains(&lens),
        };
        if !keeps_lens {
            self.right_pane_lens = last_shown
                .or_else(|| self.right_pane_tabs.last().copied())
                .unwrap_or(RightPaneLens::NewTab);
        }
    }

    fn take_right_pane_tabs(
        &mut self,
        chat_id: &str,
    ) -> Option<(Vec<RightPaneLens>, Option<RightPaneLens>)> {
        let saved = &mut self.chat_right_pane_tabs.saved;
        if let Some(at) = saved.iter().position(|(id, _, _)| id == chat_id) {
            let (_, tabs, lens) = saved.remove(at);
            return Some((tabs, lens));
        }
        let kept = self.kept_right_pane_tabs.get(chat_id)?;
        let tabs = kept.open.iter().copied().map(lens_of).collect();
        Some((tabs, kept.shown.map(lens_of)))
    }

    pub(in crate::state) fn right_pane_tabs_to_keep(&mut self) -> Option<SaveFirst> {
        let ChatRightPaneTabs { shown, saved } = &self.chat_right_pane_tabs;
        let open_chat = shown.1.as_ref();
        let open_chat = open_chat.map(|id| (id, &self.right_pane_tabs, Some(self.right_pane_lens)));
        let mut changed = Vec::new();
        for (chat_id, tabs, lens) in (saved.iter())
            .map(|(id, tabs, lens)| (id, tabs, *lens))
            .chain(open_chat)
        {
            let tabs = RightPaneTabs {
                open: tabs.iter().copied().filter_map(lasting_tab).collect(),
                shown: lens.and_then(lasting_tab),
            };
            let kept = self.kept_right_pane_tabs.get(chat_id);
            if kept.map_or(!tabs.open.is_empty(), |kept| *kept != tabs) {
                changed.push((chat_id.clone(), tabs));
            }
        }
        if changed.is_empty() {
            return None;
        }
        self.kept_right_pane_tabs.extend(changed.iter().cloned());
        let runtime = self.runtime.clone();
        Some(Box::new(move || {
            if let Err(error) = runtime.settings().keep_right_pane_tabs(&changed) {
                tracing::warn!(%error, "the tabs beside the chats could not be saved");
            }
        }))
    }

    pub(in crate::state) fn save_right_pane_tabs(&mut self, chat_id: String) {
        let tabs = std::mem::take(&mut self.right_pane_tabs);
        let lens = Some(self.right_pane_lens).filter(|l| *l != RightPaneLens::NewTab);
        self.chat_right_pane_tabs
            .saved
            .retain(|(id, _, _)| *id != chat_id);
        if self.chat_right_pane_tabs.saved.len() >= 64 {
            self.chat_right_pane_tabs.saved.remove(0);
        }
        self.chat_right_pane_tabs.saved.push((chat_id, tabs, lens));
    }
}
