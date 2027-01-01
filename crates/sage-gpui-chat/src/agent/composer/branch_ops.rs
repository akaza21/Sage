//! Async Git branch listing, checkout, and creation handlers for `ComposerView`.

use gpui::{AppContext as _, Context, Entity, Window};
use gpui_component::input::InputState;
use sage_git::public_error;

use super::target::{primary_git_root, slot_project, slot_repositories};
use super::{ComposerPopover, ComposerView};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::ui::toast;

#[derive(Default, PartialEq, Eq)]
pub(super) enum NewBranch {
    #[default]
    Closed,
    Typing {
        problem: Option<String>,
    },
    Creating,
}

pub(super) fn start_typing(
    input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut Context<ComposerView>,
) {
    input.update(cx, |input, cx| {
        input.set_value("", window, cx);
        input.focus(window, cx);
    });
}

impl ComposerView {
    pub(super) fn open_branch_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_branch = NewBranch::Closed;
        start_typing(&self.branch_filter_input, window, cx);
        let s = self.state.read(cx);
        let project = slot_project(s, self.slot);
        let root = primary_git_root(&slot_repositories(s, self.slot)).cloned();
        let (Some(project), Some(root)) = (project, root) else {
            self.branch_list = None;
            self.branch_loading = false;
            return;
        };
        let runtime = s.runtime.clone();
        let listed =
            cx.background_spawn(async move { runtime.git_branches(&project.id, &root.root_id) });
        self.branch_loading = true;
        self.branch_task = Some(cx.spawn(async move |this, cx| {
            let listed = listed.await;
            let _ = this.update(cx, |c, cx| {
                c.branch_loading = false;
                c.branch_task = None;
                match listed {
                    Ok(list) => c.branch_list = Some(list),
                    Err(err) => {
                        let msg = format!("Could not list branches: {}", err.public_message());
                        toast(&c.state, msg, true, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn begin_create_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_branch = NewBranch::Typing { problem: None };
        start_typing(&self.new_branch_input, window, cx);
        cx.notify();
    }

    pub(super) fn checkout_branch(
        &mut self,
        root_id: String,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let done = format!("Switched to branch {branch}");
        let switch = move |runtime: &BackendRuntime, project: &str| {
            let switched = runtime.git_checkout_branch(project, &root_id, &branch);
            switched.map_err(|err| {
                format!(
                    "Could not switch the branch: {}",
                    public_error::checkout(&err)
                )
            })
        };
        let s = self.state.read(cx);
        let Some(project) = slot_project(s, self.slot) else {
            return;
        };
        let runtime = s.runtime.clone();
        self.close_popover(window, cx);
        let switched = cx.background_spawn(async move { switch(&runtime, &project.id) });
        cx.spawn(async move |this, cx| {
            let switched = switched.await;
            let _ = this.update(cx, |c, cx| {
                c.branch_list = None;
                let failed = switched.is_err();
                toast(&c.state, switched.err().unwrap_or(done), failed, cx);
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
        let s = self.state.read(cx);
        let Some(project) = slot_project(s, self.slot) else {
            return;
        };
        if name.is_empty() || self.new_branch == NewBranch::Creating {
            return;
        }
        let runtime = s.runtime.clone();
        let done = format!("Created and switched to {name}");
        self.new_branch = NewBranch::Creating;
        cx.notify();
        let created = cx.background_spawn(async move {
            let created = runtime.git_create_branch(&project.id, &root_id, &name, None);
            created.map_err(|err| public_error::create_branch(&err))
        });
        cx.spawn_in(window, async move |this, cx| {
            let created = created.await;
            let _ = this.update_in(cx, |c, window, cx| {
                let is_shown = c.active_popover == Some(ComposerPopover::Branch)
                    && c.new_branch == NewBranch::Creating;
                match created {
                    Err(problem) if is_shown => {
                        c.new_branch = NewBranch::Typing {
                            problem: Some(problem),
                        };
                        cx.notify();
                    }
                    Err(problem) => {
                        let words = format!("Could not create the branch: {problem}");
                        toast(&c.state, words, true, cx);
                    }
                    Ok(_) => {
                        c.branch_list = None;
                        if is_shown {
                            c.close_popover(window, cx);
                        }
                        toast(&c.state, done, false, cx);
                    }
                }
            });
        })
        .detach();
    }
}
