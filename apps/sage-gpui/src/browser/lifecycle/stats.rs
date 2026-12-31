//! Lifecycle accounting snapshot and `#1385` `OwnerMemoryStat` for `BrowserTabLifecycle`.

use sage_resource_monitor::{OwnerMemoryStat, OwnerRetentionClass};

use super::{BrowserTabLifecycle, BrowserTabState};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BrowserLifecycleStats {
    pub total_tabs: usize,
    pub awake_tabs: usize,
    pub waking_tabs: usize,
    pub frozen_tabs: usize,
    pub unloaded_tabs: usize,
    pub keep_alive_tabs: usize,
    pub protected_download_tabs: usize,
    pub protected_automation_tabs: usize,
    pub transition_count: u64,
}

impl BrowserTabLifecycle {
    pub fn lifecycle_stats(&self) -> BrowserLifecycleStats {
        let mut stats = BrowserLifecycleStats {
            total_tabs: self.tabs.len(),
            transition_count: self.transition_count,
            ..BrowserLifecycleStats::default()
        };
        for slot in self.tabs.values() {
            match slot.state {
                BrowserTabState::Awake => stats.awake_tabs += 1,
                BrowserTabState::Waking => stats.waking_tabs += 1,
                BrowserTabState::Frozen => stats.frozen_tabs += 1,
                BrowserTabState::Unloaded => stats.unloaded_tabs += 1,
            }
            if slot.keep_alive {
                stats.keep_alive_tabs += 1;
            }
            if slot.active_downloads {
                stats.protected_download_tabs += 1;
            }
            if slot.automation_active {
                stats.protected_automation_tabs += 1;
            }
        }
        stats
    }

    pub fn owner_memory_stat(&self, total_memory_bytes: u64) -> OwnerMemoryStat {
        let stats = self.lifecycle_stats();
        let active_workers = stats.awake_tabs + stats.waking_tabs + stats.frozen_tabs;
        OwnerMemoryStat {
            owner_key: "browser.tabs".to_owned(),
            class: OwnerRetentionClass::IntentionalWarmCache,
            live_bytes: total_memory_bytes,
            live_count: active_workers,
            cap_bytes: Some(self.policy.max_memory_bytes),
            cap_count: Some(self.policy.max_frozen_tabs + stats.awake_tabs.max(1)),
            active_jobs: stats.protected_download_tabs + stats.protected_automation_tabs,
            active_subscriptions: active_workers,
        }
    }
}
