use std::{fs, time::Instant};

use sage_core::error::{AppError, AppResult};
use sage_db::database::Database;

use crate::{
    acp, browser, launch_profile::LaunchProfile, launch_trace, settings_store::SettingsStore,
};

pub(crate) struct ParallelStores {
    pub database: AppResult<Database>,
    pub settings: AppResult<SettingsStore>,
    pub passwords: browser::passwords::PasswordsState,
}

/// Opens independent durable stores (`sage.db` vs `settings.db`, `pi-bridge`,
/// password vault metadata, and optional WebView2 user-data directory) in
/// parallel once `ProfileLock` guarantees exclusive profile ownership.
pub(crate) fn open_parallel_stores(profile: &LaunchProfile) -> ParallelStores {
    let durable_dir = profile.durable_dir().to_path_buf();
    let webview_dir = profile.webview_dir().map(ToOwned::to_owned);
    let (settings, passwords, parallel_prep_ms, database) = std::thread::scope(|scope| {
        let prep_handle = scope.spawn(move || {
            let started = Instant::now();
            acp::bindings::pi::bridge::install::use_profile_copy(durable_dir.join("pi-bridge"));
            if let Some(dir) = webview_dir.as_deref() {
                let _ = fs::create_dir_all(dir);
            }
            let passwords = browser::passwords::PasswordsState::new(&durable_dir);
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
    let passwords =
        passwords.unwrap_or_else(|| browser::passwords::PasswordsState::new(profile.durable_dir()));
    ParallelStores {
        database,
        settings,
        passwords,
    }
}
