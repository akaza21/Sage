use std::cmp::Reverse;
use std::sync::Arc;

use gpui::Context;
use sage_workbench_store::ThreadOrder;

use super::ThreadsPage;
use crate::later;
use crate::state::ThreadRow;

pub(super) const EACH_ORDER: [ThreadOrder; 2] = [ThreadOrder::LastActivity, ThreadOrder::Created];

pub(super) const fn order_label(order: ThreadOrder) -> &'static str {
    match order {
        ThreadOrder::LastActivity => "Last activity",
        ThreadOrder::Created => "Date created",
    }
}

pub(super) fn arrange(order: ThreadOrder, rows: &mut [&Arc<ThreadRow>]) {
    if order == ThreadOrder::Created {
        rows.sort_by_key(|row| Reverse(row.thread.created_at));
    }
}

impl ThreadsPage {
    pub(super) fn set_has_pull_request(&mut self, has_pull_request: bool, cx: &mut Context<Self>) {
        self.has_pull_request = has_pull_request;
        self.show_from_top(cx);
    }

    pub(super) fn load_order(&mut self, cx: &Context<Self>) {
        let runtime = self.state.read(cx).runtime.clone();
        self.load_order = Some(later::load(
            cx,
            move || runtime.settings().thread_order(),
            |this, saved, cx| {
                if let Ok(order) = saved
                    && this.order != order
                {
                    this.order = order;
                    this.rebuild(cx);
                }
            },
        ));
    }

    pub(super) fn set_order(&mut self, order: ThreadOrder, cx: &mut Context<Self>) {
        self.load_order = None;
        self.order = order;
        self.show_from_top(cx);
        self.state.update(cx, |state, cx| {
            state.save_thread_order(order, cx);
        });
    }
}
