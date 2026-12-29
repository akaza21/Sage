//! Async Git branch listing, checkout, and creation handlers for `ComposerView`.

use gpui::{AppContext as _, Context, Entity, Window};
use gpui_component::input::InputState;
use sage_git::public_error;

use super::ComposerView;
use super::target::{primary_git_root, slot_project, slot_repositories};
use crate::runtime::BackendRuntime;
use crate::ui::toast;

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
        self.creating_branch = false;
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
        self.creating_branch = true;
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
        self.change_branch(done, switch, window, cx);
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
        let done = format!("Created and switched to {name}");
        let create = move |runtime: &BackendRuntime, project: &str| {
            let created = runtime.git_create_branch(project, &root_id, &name, None);
            created.map_err(|err| {
                format!(
                    "Could not create the branch: {}",
                    public_error::create_branch(&err)
                )
            })
        };
        self.change_branch(done, create, window, cx);
    }

    fn change_branch(
        &mut self,
        done: String,
        change: impl FnOnce(&BackendRuntime, &str) -> Result<(), String> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let s = self.state.read(cx);
        let Some(project) = slot_project(s, self.slot) else {
            return;
        };
        let runtime = s.runtime.clone();
        self.creating_branch = false;
        self.close_popover(window, cx);
        let changed = cx.background_spawn(async move { change(&runtime, &project.id) });
        cx.spawn(async move |this, cx| {
            let changed = changed.await;
            let _ = this.update(cx, |c, cx| {
                c.branch_list = None;
                let failed = changed.is_err();
                toast(&c.state, changed.err().unwrap_or(done), failed, cx);
            });
        })
        .detach();
    }
}
