use std::fs;

use sage_core::error::AppError;
use sage_workspace::development_workspace_root;
use tauri::Manager;
use tracing::{info, warn};

#[cfg(all(windows, feature = "acp-fixture"))]
use crate::launch_profile::{DesktopFixtureMode, resolve_desktop_fixture_mode_from_environment};
use crate::{
    browser, commands, database,
    launch_profile::{reject_unavailable_fixture_environment_inputs, resolve_launch_profile},
    launch_trace, notifications, profile_handoff,
    profile_lock::{ProfileLock, ProfileLockError},
    startup_prep,
    startup_refusal::{self, Refusal},
    state::AppState,
    voice_input,
};
use sage_workbench_store::{BrowserTabNumberStore, ProjectCreateStore, ProjectRegistryStore};

pub(super) fn setup_app(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    launch_trace::mark(launch_trace::LaunchMilestone::SetupStart);
    let disposable_root = std::env::var_os("SAGE_DISPOSABLE_PROFILE_ROOT");
    let profile = resolve_launch_profile(
        disposable_root.as_deref(),
        std::env::var_os("SAGE_PROJECT_ROOT").as_deref(),
        app.path().app_data_dir()?,
        app.path().app_local_data_dir()?,
    )?;
    fs::create_dir_all(profile.durable_dir())?;
    crate::app_log::attach_log_dir(&profile.durable_dir().join("logs"));
    let profile_lock = match ProfileLock::acquire(profile.durable_dir()) {
        Ok(lock) => lock,
        Err(ProfileLockError::Held(_)) => {
            startup_refusal::exit(app.handle(), Refusal::ProfileInUse, &profile)
        }
        Err(error) => return Err(error.into()),
    };
    app.manage(profile_lock);
    app.manage(std::sync::Arc::new(
        sage_resource_monitor::ResourceMonitor::new(),
    ));
    reject_unavailable_fixture_environment_inputs()?;
    #[cfg(all(windows, feature = "acp-fixture"))]
    let fixture_mode = resolve_desktop_fixture_mode_from_environment(&profile)?;
    #[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
    let native_fixture_mode = matches!(
        &fixture_mode,
        DesktopFixtureMode::CodexFixture(_)
            | DesktopFixtureMode::ClaudeFixture(_)
            | DesktopFixtureMode::PiFixture(_)
    );
    let startup_prep::ParallelStores {
        database,
        settings,
        passwords: passwords_state,
    } = startup_prep::open_parallel_stores(&profile);
    let database = match database {
        Ok(database) => database,
        Err(error @ AppError::NewerProfile { .. }) => startup_refusal::exit(
            app.handle(),
            Refusal::NewerProfile(error.to_string()),
            &profile,
        ),
        Err(error) => return Err(error.into()),
    };
    let settings = match settings {
        Ok(settings) => settings,
        Err(error @ AppError::NewerProfile { .. }) => startup_refusal::exit(
            app.handle(),
            Refusal::NewerProfile(error.to_string()),
            &profile,
        ),
        Err(error) => return Err(error.into()),
    };
    let seed_project_root = if profile.is_disposable() {
        profile.project_root().map(ToOwned::to_owned)
    } else {
        development_workspace_root()
    };
    if database.project_count()? == 0
        && let Some(root) = seed_project_root
    {
        database.create_project_from_root(&root)?;
    }
    let active_project_roots = database
        .repair_active_project()?
        .map(|id| database.root_records(&id))
        .transpose()?
        .unwrap_or_default()
        .into_iter()
        .map(|record| record.absolute_path)
        .collect::<Vec<_>>();
    let next_browser_tab_number = database.next_browser_tab_number()?;
    launch_trace::mark(launch_trace::LaunchMilestone::DbReady);
    let browser_state = browser::BrowserState::new(
        &profile,
        app.path().app_local_data_dir()?,
        &active_project_roots,
        next_browser_tab_number,
    )
    .map_err(std::io::Error::other)?;
    browser_state
        .attach_site_settings(settings.clone())
        .map_err(std::io::Error::other)?;
    app.manage(browser_state);
    app.manage(commands::project::create::ProjectSourcePicks::default());
    app.manage(passwords_state);
    #[cfg(all(windows, feature = "acp-fixture"))]
    let state = match fixture_mode {
        DesktopFixtureMode::GenericCharacterization(binding) => {
            AppState::try_new_characterization_desktop(
                database,
                settings,
                app.handle().clone(),
                binding,
            )?
        }
        #[cfg(debug_assertions)]
        DesktopFixtureMode::CodexFixture(selection) => AppState::try_new_codex_fixture_desktop(
            database,
            settings,
            app.handle().clone(),
            selection,
        )?,
        #[cfg(debug_assertions)]
        DesktopFixtureMode::ClaudeFixture(selection) => AppState::try_new_claude_fixture_desktop(
            database,
            settings,
            app.handle().clone(),
            selection,
        )?,
        #[cfg(debug_assertions)]
        DesktopFixtureMode::PiFixture(selection) => AppState::try_new_pi_fixture_desktop(
            database,
            settings,
            app.handle().clone(),
            selection,
        )?,
        DesktopFixtureMode::Ordinary => {
            AppState::try_new_desktop(database, settings, app.handle().clone())?
        }
    };
    #[cfg(not(all(windows, feature = "acp-fixture")))]
    let state = AppState::try_new_desktop(database, settings, app.handle().clone())?;
    app.manage(state);
    notifications::start(app.handle());
    let voice_root = profile
        .disposable_root()
        .map(|root| root.join("voice"))
        .unwrap_or_else(|| {
            app.path()
                .app_local_data_dir()
                .unwrap_or_else(|_| profile.durable_dir().to_owned())
                .join("voice")
        });
    app.manage(voice_input::VoiceInputState::new(voice_root));
    let spill_root = profile
        .disposable_root()
        .map(|root| root.join("spill"))
        .unwrap_or_else(|| {
            app.path()
                .app_local_data_dir()
                .unwrap_or_else(|_| profile.durable_dir().to_owned())
                .join("spill")
        });
    let output_spill = std::sync::Arc::new(sage_acp_runtime::OutputSpillStore::new(spill_root));
    if let Some(stale_dir) = output_spill.detach_stale_dir() {
        tauri::async_runtime::spawn_blocking(move || {
            let _ = std::fs::remove_dir_all(stale_dir);
        });
    }
    app.manage(output_spill);
    launch_trace::mark(launch_trace::LaunchMilestone::BackendReady);
    super::window::build_main_window(app, &profile)?;
    launch_trace::mark(launch_trace::LaunchMilestone::WindowBuilt);
    #[cfg(all(feature = "browser-bridge", debug_assertions))]
    crate::dev_bridge::start(
        app.handle(),
        profile.is_disposable().then(|| profile.durable_dir()),
    )?;
    if !profile.is_disposable()
        && let Err(error) = profile_handoff::listen(app.handle(), profile.durable_dir())
    {
        warn!(
            ?error,
            "a second launch will not bring this Sage to the front"
        );
    }
    #[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
    if !native_fixture_mode {
        AppState::refresh_harnesses_after_window_shown(app.handle().clone());
    }
    #[cfg(not(all(windows, feature = "acp-fixture", debug_assertions)))]
    AppState::refresh_harnesses_after_window_shown(app.handle().clone());
    database::schedule_deferred_image_gc(app.state::<AppState>().database.clone());
    AppState::release_idle_runtimes_periodically(app.handle().clone());
    info!("Sage application state initialized");
    Ok(())
}
