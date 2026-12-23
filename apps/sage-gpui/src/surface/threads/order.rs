use std::cmp::Reverse;
use std::sync::Arc;

use gpui::{AppContext as _, Context};
use sage_workbench_store::SidebarEnrichment;

use super::ThreadsPage;
use crate::state::ThreadRow;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ThreadOrder {
    #[default]
    LastActivity,
    DateCreated,
}

impl ThreadOrder {
    pub(super) const EACH: [Self; 2] = [Self::LastActivity, Self::DateCreated];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::LastActivity => "Last activity",
            Self::DateCreated => "Date created",
        }
    }

    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::LastActivity => SidebarEnrichment::SORT_LAST_ACTIVITY,
            Self::DateCreated => SidebarEnrichment::SORT_CREATED,
        }
    }

    pub(super) fn from_key(key: &str) -> Self {
        let mut each = Self::EACH.into_iter();
        each.find(|each| each.key() == key).unwrap_or_default()
    }

    pub(super) fn arrange(self, rows: &mut [&Arc<ThreadRow>]) {
        if self == Self::DateCreated {
            rows.sort_by_key(|row| Reverse(row.thread.created_at));
        }
    }
}

impl ThreadsPage {
    pub(super) fn set_has_pull_request(&mut self, has_pull_request: bool, cx: &mut Context<Self>) {
        self.has_pull_request = has_pull_request;
        self.show_from_top(cx);
    }

    pub(super) fn load_order(&mut self, cx: &Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        let saved = cx.background_spawn(async move { runtime.settings().sidebar_inbox_prefs() });
        self.load_order = Some(cx.spawn(async move |this, cx| {
            let Ok((_, order, ..)) = saved.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let order = ThreadOrder::from_key(order);
                if this.order != order {
                    this.order = order;
                    this.rebuild(cx);
                }
            });
        }));
    }

    pub(super) fn set_order(&mut self, order: ThreadOrder, cx: &mut Context<Self>) {
        self.load_order = None;
        self.order = order;
        self.show_from_top(cx);
        self.state.update(cx, |state, cx| {
            state.set_inbox_display_option(None, Some(order.key()), None, None, cx);
        });
    }
}
