use std::{
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use crate::updates::PublishedRelease;
use sage_acp_core::ReleaseVersion;
use sage_domain::harness::HarnessUpdate;

const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Debug, Default)]
struct Checked {
    /// Bumped by `forget`, so a check begun before it cannot write back.
    epoch: u64,
    started: Option<Instant>,
    covered: Vec<&'static str>,
    releases: Vec<PublishedRelease>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct PublishedReleases(Arc<RwLock<Checked>>);

impl PublishedReleases {
    pub(crate) fn check_current(&self, epoch: u64) -> bool {
        self.0
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .epoch
            == epoch
    }

    /// `None` while a check started within the interval already covers them;
    /// otherwise the epoch `finish_check` must present.
    pub(crate) fn begin_check(&self, harness_ids: &[&'static str]) -> Option<u64> {
        let mut checked = self.0.write().unwrap_or_else(|error| error.into_inner());
        let recent = checked
            .started
            .is_some_and(|started| started.elapsed() < CHECK_INTERVAL);
        if harness_ids.is_empty()
            || (recent && harness_ids.iter().all(|id| checked.covered.contains(id)))
        {
            return None;
        }
        checked.started = Some(Instant::now());
        checked.covered = harness_ids.to_vec();
        Some(checked.epoch)
    }

    /// `None` (failed) keeps earlier results and lets the next refresh retry; a
    /// harness missing from `found` keeps its earlier result and is retried too.
    /// A check begun before the last `forget` is dropped.
    pub(crate) fn finish_check(&self, epoch: u64, found: Option<Vec<PublishedRelease>>) {
        let mut checked = self.0.write().unwrap_or_else(|error| error.into_inner());
        if checked.epoch != epoch {
            return;
        }
        let Some(found) = found else {
            checked.started = None;
            return;
        };
        checked
            .covered
            .retain(|id| found.iter().any(|release| release.harness_id == *id));
        for release in found {
            checked
                .releases
                .retain(|known| known.harness_id != release.harness_id);
            checked.releases.push(release);
        }
    }

    /// Turning checks off drops what earlier checks found, so nothing stale
    /// shows, and lets the next enabled refresh check at once. A check still
    /// running belongs to the old epoch and cannot write back.
    pub(crate) fn forget(&self) {
        let mut checked = self.0.write().unwrap_or_else(|error| error.into_inner());
        *checked = Checked {
            epoch: checked.epoch.wrapping_add(1),
            ..Checked::default()
        };
    }

    pub(crate) fn latest_for(&self, harness_id: &str) -> Option<String> {
        let checked = self.0.read().unwrap_or_else(|error| error.into_inner());
        checked
            .releases
            .iter()
            .find(|release| release.harness_id == harness_id)
            .map(|release| release.version.clone())
    }

    pub(crate) fn update_for(
        &self,
        harness_id: &str,
        installed: Option<&str>,
    ) -> Option<HarnessUpdate> {
        let installed = ReleaseVersion::parse(installed?)?;
        let checked = self.0.read().unwrap_or_else(|error| error.into_inner());
        let release = checked
            .releases
            .iter()
            .find(|release| release.harness_id == harness_id)?;
        (ReleaseVersion::parse(&release.version)? > installed).then(|| HarnessUpdate {
            latest_version: release.version.clone(),
            command: release.command.clone(),
            unlocks: Vec::new(),
        })
    }
}
