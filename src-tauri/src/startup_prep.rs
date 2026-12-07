use std::{fs, path::PathBuf, time::Instant};

use sage_core::error::{AppError, AppResult};
use sage_db::database::Database;

use crate::{launch_profile::LaunchProfile, launch_trace};
use sage_workbench_store::settings_store::SettingsStore;

pub(crate) struct ParallelStores {
    pub database: AppResult<Database>,
    pub settings: AppResult<SettingsStore>,
    pub passwords: sage_browser::passwords::PasswordsState,
}

pub(crate) fn open_parallel_stores(profile: &LaunchProfile) -> ParallelStores {
    let durable_dir = profile.durable_dir().to_path_buf();
    let webview_dir = profile.webview_dir().map(ToOwned::to_owned);
    let (settings, passwords, parallel_prep_ms, database) = std::thread::scope(|scope| {
        let prep_handle = scope.spawn(move || {
            let started = Instant::now();
            sage_acp_service::service::registry::use_pi_bridge_profile_copy(
                pi_bridge_resources(),
                durable_dir.join("pi-bridge"),
            );
            if let Some(dir) = webview_dir.as_deref() {
                let _ = fs::create_dir_all(dir);
            }
            let passwords = sage_browser::passwords::PasswordsState::new(&durable_dir);
            let settings = SettingsStore::open(&durable_dir.join("settings.db"));
            let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            (settings, passwords, elapsed)
        });
        let database = crate::database::open_database_deferred_image_gc(
            &profile.durable_dir().join("sage.db"),
        );
        match prep_handle.join() {
            Ok((settings, passwords, prep_ms)) => (settings, Some(passwords), prep_ms, database),
            Err(_) => (
                Err(AppError::InvalidRequest(
                    "parallel startup worker failed".into(),
                )),
                None,
                0,
                database,
            ),
        }
    });
    launch_trace::record_parallel_prep_ms(parallel_prep_ms);
    let passwords = passwords
        .unwrap_or_else(|| sage_browser::passwords::PasswordsState::new(profile.durable_dir()));
    ParallelStores {
        database,
        settings,
        passwords,
    }
}

fn pi_bridge_resources() -> Option<PathBuf> {
    if cfg!(any(test, debug_assertions)) && (cfg!(test) || tauri::is_dev()) {
        return sage_acp_service::service::registry::pi_bridge_checkout_root();
    }
    let package = tauri::utils::PackageInfo {
        name: "Sage".into(),
        version: env!("CARGO_PKG_VERSION").parse().ok()?,
        authors: "",
        description: "",
        crate_name: "sage",
    };
    tauri::utils::platform::resource_dir(&package, &tauri::Env::default())
        .ok()
        .map(|dir| dir.join("_up_"))
}
