//! App Updates state and background check/download/restart actions for `SettingsView`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{AppContext as _, Context, Entity, Task, Window};
use gpui_component::input::InputState;

use super::SettingsView;
use crate::shell::close_guard::{UpdateQuitOutcome, request_quit_for_update};
use sage_gpui_core::updater::{
    CurrentBuild, PlatformAsset, ReleaseOffer, UPDATE_DIR_ENV, UPDATE_FEED_URL_ENV,
    UpdateCheckOutcome, UpdateSource, UpdateState, feed, load_local_update_dir,
    resolve_update_source, save_local_update_dir, staging,
};

pub(super) struct AppUpdatesState {
    pub state: UpdateState,
    pub source_dir_input: Entity<InputState>,
    pub saved_source_dir: Option<String>,
    pub env_override_label: Option<String>,
    cancel: Option<Arc<AtomicBool>>,
    task: Option<Task<()>>,
}

impl AppUpdatesState {
    pub(super) fn new(
        profile_dir: &Path,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) -> Self {
        let saved_source_dir = load_local_update_dir(profile_dir);
        let source_dir_input = cx.new(|cx| {
            let mut input = InputState::new(window, cx)
                .placeholder("GitHub Releases (default) or local build folder");
            if let Some(saved) = saved_source_dir.as_deref() {
                input.set_value(saved.to_owned(), window, cx);
            }
            input
        });
        let env_override_label = [UPDATE_DIR_ENV, UPDATE_FEED_URL_ENV]
            .into_iter()
            .find_map(|k| {
                let raw = std::env::var_os(k)?;
                let val = raw.to_string_lossy().trim().to_owned();
                (!val.is_empty()).then(|| format!("{k}={val}"))
            });
        Self {
            state: UpdateState::Idle,
            source_dir_input,
            saved_source_dir,
            env_override_label,
            cancel: None,
            task: None,
        }
    }

    fn reset_cancel(&mut self) -> Arc<AtomicBool> {
        if let Some(flag) = self.cancel.take() {
            flag.store(true, Ordering::Release);
        }
        self.task = None;
        let next = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&next));
        next
    }

    fn finish(&mut self, cancel: &AtomicBool, next: UpdateState) -> bool {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        self.cancel = None;
        self.task = None;
        self.state = next;
        true
    }
}

impl SettingsView {
    pub(super) fn check_for_app_updates(&mut self, cx: &mut Context<Self>) {
        let cancel = self.updates.reset_cancel();
        self.updates.state = UpdateState::Checking;
        let source = resolve_update_source(Path::new(&self.profile_dir));
        let asset = PlatformAsset::current();
        cx.notify();

        let cancel_bg = Arc::clone(&cancel);
        self.updates.task = Some(cx.spawn(async move |this, cx| {
            let res = sage_core::rt::spawn_blocking(move || {
                feed::check_for_update(&source, &CurrentBuild::detect(), asset, &cancel_bg)
            })
            .await;
            let next = match res {
                Ok(Ok(UpdateCheckOutcome::Available(offer))) => UpdateState::Available(offer),
                Ok(Ok(UpdateCheckOutcome::UpToDate)) => UpdateState::UpToDate,
                Ok(Ok(UpdateCheckOutcome::NoPublishedRelease)) => UpdateState::NoPublishedRelease,
                Ok(Err(err)) => UpdateState::Error(err.to_string()),
                Err(_) => UpdateState::Error("Update check stopped unexpectedly.".into()),
            };
            let _ = this.update(cx, |this, cx| {
                if this.updates.finish(&cancel, next) {
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn download_app_update(&mut self, offer: ReleaseOffer, cx: &mut Context<Self>) {
        let cancel = self.updates.reset_cancel();
        let label = offer.label.clone();
        self.updates.state = UpdateState::Downloading {
            label: label.clone(),
            downloaded: 0,
            total: offer.expected_bytes,
        };
        let profile_dir = PathBuf::from(&self.profile_dir);
        let allow_loopback = matches!(
            resolve_update_source(&profile_dir),
            UpdateSource::GitHubRelease { ref api_url } if feed::is_loopback_feed_url(api_url)
        );
        let Some(asset) = PlatformAsset::current() else {
            self.updates.state = UpdateState::Error(
                "No prebuilt Sage package is published for this CPU architecture.".into(),
            );
            cx.notify();
            return;
        };
        cx.notify();

        let (prog_tx, mut prog_rx) = tokio::sync::mpsc::channel::<(u64, Option<u64>)>(8);
        let cancel_bg = Arc::clone(&cancel);
        let bg = sage_core::rt::spawn_blocking(move || {
            let mut on_progress = |d, t| {
                let _ = prog_tx.try_send((d, t));
            };
            staging::stage_update(
                &profile_dir,
                &offer,
                asset,
                allow_loopback,
                &cancel_bg,
                &mut on_progress,
            )
        });
        self.updates.task = Some(cx.spawn(async move |this, cx| {
            while let Some((downloaded, total)) = prog_rx.recv().await {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let ok = this.update(cx, |this, cx| {
                    this.updates.state = UpdateState::Downloading {
                        label: label.clone(),
                        downloaded,
                        total,
                    };
                    cx.notify();
                });
                if ok.is_err() {
                    return;
                }
            }
            let next = match bg.await {
                Ok(Ok(staged)) => UpdateState::ReadyToInstall {
                    staged,
                    error: None,
                },
                Ok(Err(err)) => UpdateState::Error(err.to_string()),
                Err(_) => UpdateState::Error("Update download stopped unexpectedly.".into()),
            };
            let _ = this.update(cx, |this, cx| {
                if this.updates.finish(&cancel, next) {
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn cancel_app_update(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = self.updates.cancel.take() {
            flag.store(true, Ordering::Release);
        }
        self.updates.task = None;
        self.updates.state = UpdateState::Idle;
        cx.notify();
    }

    pub(super) fn restart_to_apply_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let UpdateState::ReadyToInstall { staged, .. } = self.updates.state.clone() else {
            return;
        };
        let label = staged.label.clone();
        match request_quit_for_update(&self.state, staged.clone(), window, cx) {
            Ok(UpdateQuitOutcome::Quitting) => self.updates.state = UpdateState::Applying { label },
            Ok(UpdateQuitOutcome::Confirming) => {
                self.updates.state = UpdateState::ReadyToInstall {
                    staged,
                    error: None,
                };
            }
            Err(err) => {
                self.updates.state = UpdateState::ReadyToInstall {
                    staged,
                    error: Some(err.to_string()),
                };
            }
        }
        cx.notify();
    }

    pub(super) fn save_update_source_dir(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = self.updates.cancel.take() {
            flag.store(true, Ordering::Release);
        }
        self.updates.task = None;
        let raw = self.updates.source_dir_input.read(cx).value().to_string();
        let next = (!raw.trim().is_empty()).then(|| raw.trim().to_owned());
        match save_local_update_dir(Path::new(&self.profile_dir), next.as_deref()) {
            Ok(()) => {
                self.updates.saved_source_dir = next;
                self.updates.state = UpdateState::Idle;
                self.state.update(cx, |s, cx| {
                    s.push_toast("Saved update source setting.", false);
                    cx.notify();
                });
            }
            Err(err) => self.updates.state = UpdateState::Error(err.to_string()),
        }
        cx.notify();
    }

    pub(super) fn clear_update_source_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.updates
            .source_dir_input
            .update(cx, |inp, cx| inp.set_value(String::new(), window, cx));
        self.save_update_source_dir(cx);
    }
}
