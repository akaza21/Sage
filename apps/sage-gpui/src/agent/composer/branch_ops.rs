//! Async Git branch listing, checkout, and creation handlers for `ComposerView`.

use gpui::{Context, Window};

use super::ComposerView;
use super::target::{slot_project, slot_repositories};
use crate::ui::toast;

impl ComposerView {
    pub(super) fn open_branch_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.creating_branch = false;
        self.branch_filter_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
            inp.focus(window, cx);
        });
        let (pid, rid, rt) = {
            let s = self.state.read(cx);
            (
                slot_project(s, self.slot).map(|project| project.id),
                slot_repositories(s, self.slot)
                    .roots
                    .first()
                    .map(|r| r.root_id.clone()),
                s.runtime.clone(),
            )
        };
        let (Some(pid), Some(rid)) = (pid, rid) else {
            self.branch_list = None;
            self.branch_loading = false;
            return;
        };
        self.branch_loading = true;
        self.branch_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { rt.git_branches(&pid, &rid) })
                .await;
            let _ = this.update(cx, |c, cx| {
                c.branch_loading = false;
                c.branch_task = None;
                match res {
                    Ok(list) => c.branch_list = Some(list),
                    Err(err) => {
                        let msg = format!("Failed to list branches: {}", err.public_message());
                        toast(&c.state, msg, true, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn begin_create_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.creating_branch = true;
        self.new_branch_input.update(cx, |inp, cx| {
            inp.set_value("", window, cx);
            inp.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn checkout_branch(
        &mut self,
        root_id: String,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (pid, rt) = {
            let s = self.state.read(cx);
            (
                slot_project(s, self.slot).map(|project| project.id),
                s.runtime.clone(),
            )
        };
        let Some(pid) = pid else {
            return;
        };
        self.close_popover(window, cx);
        let br_label = branch.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { rt.git_checkout_branch(&pid, &root_id, &branch) })
                .await;
            let _ = this.update(cx, |c, cx| {
                c.branch_list = None;
                c.state.update(cx, |s, cx| match res {
                    Ok(()) => {
                        s.push_toast(format!("Switched to branch {br_label}"), false);
                        cx.notify();
                    }
                    Err(err) => {
                        let reason = sage_git::public_error::checkout(&err);
                        s.push_toast(format!("Checkout failed: {reason}"), true);
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    pub(super) fn submit_create_branch(
        &mut self,
        root_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.new_branch_input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let (pid, rt) = {
            let s = self.state.read(cx);
            (
                slot_project(s, self.slot).map(|project| project.id),
                s.runtime.clone(),
            )
        };
        let Some(pid) = pid else {
            return;
        };
        self.creating_branch = false;
        self.close_popover(window, cx);
        let br_label = name.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { rt.git_create_branch(&pid, &root_id, &name, None) })
                .await;
            let _ = this.update(cx, |c, cx| {
                c.branch_list = None;
                c.state.update(cx, |s, cx| match res {
                    Ok(()) => {
                        s.push_toast(format!("Created and switched to {br_label}"), false);
                        cx.notify();
                    }
                    Err(err) => {
                        let reason = sage_git::public_error::create_branch(&err);
                        s.push_toast(format!("Create branch failed: {reason}"), true);
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }
}
