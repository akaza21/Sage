use gpui::{AppContext as _, Context, FocusHandle, Focusable as _, Subscription, Window};
use sage_host_protocol::id::HostId;
use sage_workspace::search::SearchControl;

use super::scope::{
    SearchScope, artifact_search_context, merge_artifact_hits, search_artifacts_on_host,
};
use super::{QuickOpen, TYPING_PAUSE};
use sage_gpui_core::state::ActiveOverlay;

impl QuickOpen {
    pub(super) fn intercept_scope_tab(
        tab_focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Subscription {
        let _ = window;
        let weak = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            let key = &event.keystroke;
            if key.key != "tab"
                || key.modifiers.control
                || key.modifiers.platform
                || key.modifiers.alt
                || !tab_focus.is_focused(window)
            {
                return;
            }
            let handled = weak
                .update(cx, |this, cx| {
                    if !this.searches_threads()
                        || this.state.read(cx).overlay != Some(ActiveOverlay::ChatSearch)
                    {
                        return false;
                    }
                    let next = this.scope.cycle(!key.modifiers.shift);
                    this.set_scope(next, cx);
                    true
                })
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        })
    }

    pub(super) fn cancel_artifact_search(&mut self) {
        self.artifact_control.cancel();
        self.artifact_tasks.clear();
        self.artifacts_pending = 0;
    }

    pub(super) fn set_scope(&mut self, scope: SearchScope, cx: &mut Context<Self>) {
        if self.scope == scope {
            return;
        }
        self.scope = scope;
        self.list_found(cx);
        if matches!(scope, SearchScope::All | SearchScope::Artifacts)
            && self.artifacts_loaded_for.as_deref() != Some(self.chats.query.as_str())
        {
            self.find_threads(self.chats.query.clone(), cx);
        }
    }

    pub(super) fn start_artifact_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.cancel_artifact_search();
        let state = self.state.read(cx);
        let runtime = state.runtime.clone();
        let ctx = artifact_search_context(state);
        if ctx.hosts.is_empty() {
            self.artifacts_loaded_for = Some(query);
            return;
        }
        let control = SearchControl::default();
        self.artifact_control = control.clone();
        self.artifacts_pending = ctx.hosts.len();
        let debounce = !query.trim().is_empty();
        for (host_id, host_name) in ctx.hosts {
            let (runtime, projects, control) =
                (runtime.clone(), ctx.projects.clone(), control.clone());
            let bg_control = control.clone();
            let q = query.clone();
            let expected = query.clone();
            let task = cx.spawn(async move |this, cx| {
                if debounce && host_id != HostId::Local {
                    cx.background_executor().timer(TYPING_PAUSE).await;
                }
                if control.is_cancelled() {
                    return;
                }
                let found = cx
                    .background_spawn(async move {
                        if bg_control.is_cancelled() {
                            return Vec::new();
                        }
                        search_artifacts_on_host(&runtime, host_id, host_name, &projects, &q)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if control.is_cancelled() || this.chats.query != expected {
                        return;
                    }
                    merge_artifact_hits(&mut this.artifacts, found, &expected);
                    this.artifacts_pending = this.artifacts_pending.saturating_sub(1);
                    if this.artifacts_pending == 0 {
                        this.artifacts_loaded_for = Some(expected);
                    }
                    this.list_found(cx);
                });
            });
            self.artifact_tasks.push(task);
        }
    }
}

pub(super) fn tab_focus_of(
    input: &gpui::Entity<gpui_component::input::InputState>,
    cx: &gpui::App,
) -> FocusHandle {
    input.focus_handle(cx)
}
