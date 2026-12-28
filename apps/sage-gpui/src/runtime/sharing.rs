//! Lets other computers use this Sage, over SSH and over the tailnet.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sage_core::error::AppResult;
use sage_core::sync::lock;
use sage_host::pair::{
    PairError, PairedClientEntry, PendingPairingCode, create_pairing_code, discard_pairing_codes,
    forget_paired_device, paired_devices,
};
use sage_host::share::SharedComputer;
use sage_remote_transport::tailscale_serve::{publish, unpublish};
use sage_workbench_store::SharingPreferences;
use tokio::task::AbortHandle;

use super::{BackendRuntime, RuntimeEvent};

const ROUTE_CHECK_INTERVAL: Duration = Duration::from_secs(60);
const QUIT_LIMIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SharingStatus {
    pub address: Option<String>,
    pub problem: Option<String>,
    pub devices: Vec<PairedClientEntry>,
}

#[derive(Default)]
pub(super) struct Sharing {
    status: Mutex<SharingStatus>,
    running: tokio::sync::Mutex<Option<Running>>,
    starts: AtomicU64,
}

struct Running {
    computer: Arc<SharedComputer>,
    https_port: Option<u16>,
    route_keeper: AbortHandle,
}

impl BackendRuntime {
    pub(crate) fn sharing_status(&self) -> SharingStatus {
        lock(&self.inner.sharing.status).clone()
    }

    pub fn sharing_preferences(&self) -> SharingPreferences {
        self.settings().sharing_preferences().unwrap_or_default()
    }

    pub fn set_sharing_preferences(&self, prefs: SharingPreferences) -> AppResult<()> {
        self.settings().set_sharing_preferences(prefs)?;
        self.follow_sharing_preferences();
        Ok(())
    }

    pub fn follow_sharing_preferences(&self) {
        let runtime = self.clone();
        self.tokio_handle().spawn(async move {
            let mut running = runtime.inner.sharing.running.lock().await;
            let prefs = runtime.sharing_preferences();
            let is_current = match &*running {
                Some(running) => prefs.is_shared && running.https_port == prefs.https_port,
                None => !prefs.is_shared,
            };
            if is_current {
                return;
            }
            if let Some(old) = running.take() {
                old.stop().await;
            }
            runtime.set_sharing_status(SharingStatus::default());
            if prefs.is_shared {
                *running = runtime.start_sharing(prefs.https_port).await;
            }
        });
    }

    async fn start_sharing(&self, https_port: Option<u16>) -> Option<Running> {
        let computer = match SharedComputer::start(Arc::clone(self.engine())).await {
            Ok(computer) => Arc::new(computer),
            Err(error) => {
                self.set_sharing_status(SharingStatus {
                    address: None,
                    problem: Some(format!("Could not share this computer: {error}.")),
                    devices: self.read_paired_devices(),
                });
                self.start_again_later();
                return None;
            }
        };
        self.set_sharing_status(SharingStatus {
            devices: self.read_paired_devices(),
            ..SharingStatus::default()
        });
        let keeping = self.clone().keep_route(Arc::clone(&computer), https_port);
        Some(Running {
            computer,
            https_port,
            route_keeper: self.tokio_handle().spawn(keeping).abort_handle(),
        })
    }

    fn start_again_later(&self) {
        let runtime = self.clone();
        let start = self.inner.sharing.starts.fetch_add(1, Ordering::AcqRel) + 1;
        self.tokio_handle().spawn(async move {
            tokio::time::sleep(ROUTE_CHECK_INTERVAL).await;
            if runtime.inner.sharing.starts.load(Ordering::Acquire) == start {
                runtime.follow_sharing_preferences();
            }
        });
    }

    async fn keep_route(self, computer: Arc<SharedComputer>, https_port: Option<u16>) {
        let mut device_changes = computer.device_changes();
        loop {
            let (port, last_port) = (computer.local_port(), computer.last_local_port());
            let published = match https_port {
                Some(https_port) => publish(port, last_port, https_port).await.map(Some),
                None => Ok(None),
            };
            let (address, problem) = match published {
                Ok(address) => (address, None),
                Err(error) => (None, Some(format!("Not reachable over Tailscale. {error}"))),
            };
            self.set_sharing_status(SharingStatus {
                address,
                problem,
                devices: self.read_paired_devices(),
            });
            let _ = tokio::time::timeout(ROUTE_CHECK_INTERVAL, device_changes.changed()).await;
        }
    }

    fn read_paired_devices(&self) -> Vec<PairedClientEntry> {
        paired_devices(self.profile_dir()).unwrap_or_default()
    }

    fn set_sharing_status(&self, status: SharingStatus) {
        let old = std::mem::replace(&mut *lock(&self.inner.sharing.status), status.clone());
        if old != status {
            let _ = self.inner.runtime_events.send(RuntimeEvent::ConnectingStep);
        }
    }

    /// The new code replaces the earlier ones, which no longer show on the screen.
    pub async fn new_pairing_code(&self) -> Result<PendingPairingCode, String> {
        self.change_pairing(|profile_dir| {
            discard_pairing_codes(profile_dir)?;
            create_pairing_code(profile_dir)
        })
        .await
    }

    async fn change_pairing<T: Send + 'static>(
        &self,
        change: impl FnOnce(&Path) -> Result<T, PairError> + Send + 'static,
    ) -> Result<T, String> {
        let profile_dir = self.profile_dir().to_owned();
        let changing = self
            .tokio_handle()
            .spawn_blocking(move || change(&profile_dir));
        let changed = changing.await.map_err(|error| error.to_string())?;
        changed.map_err(|error| error.to_string())
    }

    pub async fn forget_paired_device(&self, token_sha256: String) -> Result<(), String> {
        self.change_pairing(move |profile_dir| {
            forget_paired_device(profile_dir, &token_sha256)?;
            discard_pairing_codes(profile_dir)
        })
        .await?;
        let runtime = self.clone();
        self.run_tokio(async move {
            match &*runtime.inner.sharing.running.lock().await {
                Some(running) => running.computer.devices_changed(),
                None => {
                    let devices = runtime.read_paired_devices();
                    let status = runtime.sharing_status();
                    runtime.set_sharing_status(SharingStatus { devices, ..status });
                }
            }
            Ok::<_, String>(())
        })
        .await
    }

    pub(super) fn end_sharing_before_quit(&self) {
        let runtime = self.clone();
        let ending = async move {
            if let Some(running) = runtime.inner.sharing.running.lock().await.take() {
                running.stop().await;
            }
        };
        self.tokio_handle().block_on(async {
            let _ = tokio::time::timeout(QUIT_LIMIT, ending).await;
        });
    }
}

impl Running {
    async fn stop(self) {
        self.route_keeper.abort();
        self.computer.stop().await;
        if let Some(https_port) = self.https_port
            && let Err(error) = unpublish(self.computer.local_port(), https_port).await
        {
            tracing::info!(%error, "the tailnet address of this computer was not removed");
        }
    }
}
