//! Complete host teardown, derived offline indicators (`#1398`), and `#1385` host memory telemetry.

use gpui::Context;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_resource_monitor::{OwnerMemoryStat, OwnerRetentionClass};

use crate::state::{HostRegistryState, SideChat, ThreadRow, WorkbenchState};

impl HostRegistryState {
    /// Read-only `#1385` soak monitor stat for cross-host cached remote thread rows and tasks.
    pub fn owner_memory_stat(&self) -> OwnerMemoryStat {
        OwnerMemoryStat {
            owner_key: "hosts.cached_threads".into(),
            class: OwnerRetentionClass::IntentionalWarmCache,
            live_bytes: self.cached_threads.total_bytes() as u64,
            live_count: self.cached_threads.total_rows(),
            cap_bytes: Some(self.cached_threads.budget_bytes() as u64),
            cap_count: None,
            active_jobs: self.thread_reads.len() + self.connect_retries.len(),
            active_subscriptions: 0,
        }
    }
}

impl WorkbenchState {
    /// Derived offline/cached indicator (`#1398`): computed from host connection state so
    /// switching hosts or going offline performs 0 deep `ThreadRow` clones.
    pub fn is_row_offline_cached(&self, row: &ThreadRow) -> bool {
        row.host_id.is_remote() && !self.is_host_connected(&row.host_id)
    }

    /// Derived offline/cached indicator for a side chat (`#1398`).
    pub fn is_side_chat_offline_cached(&self, side: &SideChat) -> bool {
        side.host_id.is_remote() && !self.is_host_connected(&side.host_id)
    }

    /// Releases every cached row, background task, resync flag, warning, and workspace entry
    /// belonging to `host_id` without disturbing peer hosts' drafts or caches (`#1398`).
    pub fn remove_deleted_host_state(&mut self, host_id: &str, cx: &mut Context<Self>) {
        self.hosts.connect_retries.remove(host_id);
        self.hosts.asked_to_connect.remove(host_id);
        if self.hosts.chosen_when_ready.as_deref() == Some(host_id) {
            self.hosts.chosen_when_ready = None;
        }
        if let Ok(iid) = HostInstanceId::parse(host_id) {
            let target = HostId::Remote(iid);
            if self.hosts.active_host_id == target {
                self.switch_host(HostId::Local, cx);
            }
            self.hosts.thread_reads.remove(&iid);
            self.hosts.load_warnings.remove(&iid);
            self.hosts.load_warning_said_at.remove(&iid);
            self.hosts.statuses.remove(&iid);
            self.hosts.cached_summaries.remove(&iid);
            self.hosts.cached_threads.remove(&iid);
            self.hosts.dev_ports.remove(&iid);
            self.hosts.workspaces.take(&target);
            self.async_refresh.resyncs.remove(&iid);
            self.async_refresh.bg_rail_refresh.remove(&target);
            self.async_refresh.remote_project_ops.remove(&target);
            self.async_refresh.threads.forget_host(target);
            self.forget_new_thread_host(target);
            self.remote_browser_leases
                .retain(|_, lease| lease.host_id != target);
            crate::browser::clear_remote_host_proxy_ports(iid);
        }
        self.refresh_host_registry();
        self.hosts.hosts_revision = self.hosts.hosts_revision.wrapping_add(1);
        self.hosts.open_requests_revision = self.hosts.open_requests_revision.wrapping_add(1);
        self.async_refresh.threads.all_changed();
    }
}
