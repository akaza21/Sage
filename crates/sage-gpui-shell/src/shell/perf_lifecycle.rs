//! Shell-level `#1383` first-frame action completion, `#1385` owner memory snapshot aggregation,
//! and `#1443` bounded concurrent quit wait helpers.

use std::time::Duration;

use gpui::{App, Context, Window};
use sage_core::perf_trace::{ActionOutcome, complete_action, is_enabled, mark_first_frame};
use sage_resource_monitor::OwnerMemoryStat;
use tokio::task::JoinHandle;

use super::WorkbenchView;

const SHELL_QUIT_REMOTE_BUDGET: Duration = Duration::from_secs(2);

impl WorkbenchView {
    /// Schedules `FirstGpuiFrame` completion for any pending `#1383` traced actions after the
    /// next painted GPUI frame. Zero-cost single atomic load when tracing is disabled.
    pub(super) fn schedule_perf_frame_completion(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !is_enabled() {
            return;
        }
        let pending = self
            .state
            .update(cx, |s, _| s.take_pending_perf_frame_actions());
        if pending.is_empty() {
            return;
        }
        window.on_next_frame(move |_, _| {
            for aid in pending {
                let _ = mark_first_frame(Some(aid));
                let _ = complete_action(Some(aid), ActionOutcome::Completed);
            }
        });
        window.refresh();
    }

    pub(super) fn on_editor_sleep(&mut self, cx: &mut Context<Self>) {
        self.editor_sleep_task = None;
        if self.state.read(cx).window_mode != sage_domain::chat::WorkbenchWindowMode::Editor {
            self.state
                .read(cx)
                .runtime
                .shared_diff_cache()
                .trim_on_sleep();
            self.editor_view.update(cx, |e, cx| e.sleep_clean_views(cx));
        }
    }

    /// Aggregates per-owner live memory and job counts across runtime, state, editor,
    /// agent caches, mermaid, browser tabs, and terminal dock for `#1385` memory churn / soak evaluation.
    pub fn collect_owner_memory_stats(&self, cx: &App) -> Vec<OwnerMemoryStat> {
        let state = self.state.read(cx);
        let mut stats = state.runtime.runtime_owner_memory_stats();
        stats.extend(state.host_owner_memory_stats());
        stats.push(state.hosts.owner_memory_stat());
        stats.push(state.threads_owner_memory_stat());
        stats.extend(self.editor_view.read(cx).editor_owner_memory_stats(cx));
        stats.push(self.terminal_dock.read(cx).owner_memory_stat());
        stats.push(
            self.agent_view
                .read(cx)
                .right_pane()
                .read(cx)
                .browser_tabs_owner_memory_stat(),
        );
        stats.push(sage_gpui_chat::agent::image_budget::image_cache_memory_stat(cx));
        stats.push(sage_gpui_chat::agent::markdown_offscreen_memory_stat(cx));
        stats.push(sage_gpui_chat::agent::find_parse_memory_stat(cx));
        stats.push(sage_gpui_diagrams::mermaid::diagram_cache_memory_stat());
        stats.push(sage_gpui_diagrams::mermaid::viewport_raster_memory_stat(cx));
        stats.push(state.html_thumb_cache.memory_stat());
        stats
    }
}

pub(super) async fn await_unfinished_within(
    tokio: tokio::runtime::Handle,
    unfinished: Vec<JoinHandle<bool>>,
) {
    if unfinished.is_empty() {
        return;
    }
    let _ = tokio
        .spawn(async move {
            let mut set = tokio::task::JoinSet::new();
            for handle in unfinished {
                set.spawn(async move {
                    let _ = handle.await;
                });
            }
            let _ = tokio::time::timeout(SHELL_QUIT_REMOTE_BUDGET, async {
                while set.join_next().await.is_some() {}
            })
            .await;
            set.abort_all();
        })
        .await;
}
