//! One-click harness install/update terminal execution and bounded post-command rediscovery /
//! sign-in refresh watches (`#1450`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use gpui::{Context, EntityId};
use sage_acp_core::{TerminalShellKind, format_harness_terminal_command};
use sage_core::sync::lock;
use sage_domain::harness::HarnessInstallState;
use sage_host_protocol::id::RemoteOsKind;

use crate::state::{
    ActiveOverlay, PendingTerminalCommand, TerminalCommandFollowUp, WorkbenchState,
};

const HARNESS_WATCH_TTL: Duration = Duration::from_secs(180);
const HARNESS_INSTALL_POLL: Duration = Duration::from_secs(3);
const MAX_INSTALL_POLL_TICKS: usize = 60;
const MAX_ACTIVE_WATCHES: usize = 32;

#[derive(Clone)]
struct PendingHarnessWatch {
    generation: u64,
    follow_up: TerminalCommandFollowUp,
    started_at: Instant,
    baseline_version: Option<String>,
    was_missing: bool,
}

static HARNESS_WATCHES: LazyLock<Mutex<HashMap<EntityId, PendingHarnessWatch>>> =
    LazyLock::new(Mutex::default);
static NEXT_WATCH_GEN: AtomicU64 = AtomicU64::new(1);

impl WorkbenchState {
    /// Runs a harness install command in Sage's integrated terminal and polls for installation.
    pub fn install_harness_in_terminal(
        &mut self,
        harness_id: String,
        harness_name: String,
        command: String,
        cx: &mut Context<Self>,
    ) {
        let shell = TerminalShellKind::from_shell_path(
            None,
            self.active_host_os() == RemoteOsKind::Windows,
        );
        let formatted = format_harness_terminal_command(&command, None, shell);
        let hint = format!("Installing {harness_name}…");
        self.run_harness_terminal_command(
            formatted,
            hint,
            None,
            Some(TerminalCommandFollowUp::HarnessInstall {
                harness_id,
                harness_name,
            }),
            cx,
        );
    }

    /// Runs a harness update command in Sage's integrated terminal and watches for version change.
    pub fn update_harness_in_terminal(
        &mut self,
        harness_id: String,
        harness_name: String,
        command: String,
        cx: &mut Context<Self>,
    ) {
        let resolved = self
            .harnesses
            .iter()
            .find(|h| h.id == harness_id)
            .and_then(|h| h.resolved_path.clone());
        let shell = TerminalShellKind::from_shell_path(
            None,
            self.active_host_os() == RemoteOsKind::Windows,
        );
        let formatted =
            format_harness_terminal_command(&command, resolved.as_deref().map(Path::new), shell);
        let hint = format!("Updating {harness_name}…");
        self.run_harness_terminal_command(
            formatted,
            hint,
            resolved,
            Some(TerminalCommandFollowUp::HarnessUpdate {
                harness_id,
                harness_name,
            }),
            cx,
        );
    }

    pub(crate) fn run_harness_terminal_command(
        &mut self,
        command: String,
        hint: String,
        resolved_executable: Option<String>,
        follow_up: Option<TerminalCommandFollowUp>,
        cx: &mut Context<Self>,
    ) {
        let command = command.trim().to_owned();
        if command.is_empty() {
            return;
        }
        self.pending_terminal_command = Some(PendingTerminalCommand {
            command: command.clone(),
            hint: hint.clone(),
            resolved_executable,
            follow_up: follow_up.clone(),
        });
        self.overlay.take_if(|o| *o == ActiveOverlay::Onboarding);
        let msg = if hint.trim().is_empty() {
            format!("Running `{command}` in Terminal…")
        } else {
            format!("Running `{command}` in Terminal. {hint}")
        };
        self.push_toast(msg, false);
        if let Some(follow_up) = follow_up
            && self.active_host_id().is_local()
        {
            self.begin_harness_terminal_watch(follow_up, cx);
        }
        self.open_terminal_surface(cx);
    }

    fn begin_harness_terminal_watch(
        &mut self,
        follow_up: TerminalCommandFollowUp,
        cx: &mut Context<Self>,
    ) {
        let entity_id = cx.entity_id();
        let generation = NEXT_WATCH_GEN.fetch_add(1, Ordering::Relaxed);
        let target_id = follow_up_harness_id(&follow_up);
        let current = self.harnesses.iter().find(|h| h.id == target_id);
        let was_missing =
            current.is_none_or(|h| h.install_state == HarnessInstallState::NotInstalled.as_str());
        let baseline_version = current.and_then(|h| h.version.clone());
        let is_poll_watch = matches!(
            follow_up,
            TerminalCommandFollowUp::HarnessInstall { .. }
                | TerminalCommandFollowUp::HarnessUpdate { .. }
        );
        {
            let mut watches = lock(&HARNESS_WATCHES);
            watches.retain(|_, w| w.started_at.elapsed() < HARNESS_WATCH_TTL);
            if watches.len() >= MAX_ACTIVE_WATCHES
                && !watches.contains_key(&entity_id)
                && let Some(oldest) = watches
                    .iter()
                    .min_by_key(|(_, w)| w.started_at)
                    .map(|(k, _)| *k)
            {
                watches.remove(&oldest);
            }
            watches.insert(
                entity_id,
                PendingHarnessWatch {
                    generation,
                    follow_up,
                    started_at: Instant::now(),
                    baseline_version,
                    was_missing,
                },
            );
        }
        if !is_poll_watch {
            return;
        }
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            for _ in 0..MAX_INSTALL_POLL_TICKS {
                cx.background_executor().timer(HARNESS_INSTALL_POLL).await;
                let Some(active) = active_watch_if_current(entity_id, generation) else {
                    return;
                };
                let rt = runtime.clone();
                let notices = cx
                    .background_executor()
                    .spawn(async move { rt.recheck_harness_binaries() })
                    .await;
                let keep_going = this
                    .update(cx, |s, cx| s.apply_install_watch_tick(&active, notices, cx))
                    .unwrap_or(false);
                if !keep_going {
                    clear_watch_if_current(entity_id, generation);
                    return;
                }
            }
            clear_watch_if_current(entity_id, generation);
        })
        .detach();
    }

    fn apply_install_watch_tick(
        &mut self,
        active: &PendingHarnessWatch,
        notices: Vec<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.active_host_id().is_local() {
            return false;
        }
        if !notices.is_empty() {
            self.harnesses = self.runtime.harness_definitions();
        }
        match &active.follow_up {
            TerminalCommandFollowUp::HarnessInstall {
                harness_id,
                harness_name,
            } => {
                let installed = self.harnesses.iter().any(|h| {
                    h.id == *harness_id
                        && h.install_state != HarnessInstallState::NotInstalled.as_str()
                });
                if installed && active.was_missing {
                    self.push_toast(
                        format!("{harness_name} is ready — click Sign in to connect."),
                        false,
                    );
                    cx.notify();
                    return false;
                }
            }
            TerminalCommandFollowUp::HarnessUpdate {
                harness_id,
                harness_name,
            } => {
                let updated = self.harnesses.iter().any(|h| {
                    h.id == *harness_id
                        && h.version.is_some()
                        && h.version != active.baseline_version
                });
                if updated {
                    self.push_toast(
                        format!("{harness_name} updated — restart a chat's session to use it."),
                        false,
                    );
                    cx.notify();
                    return false;
                }
            }
            TerminalCommandFollowUp::HarnessSignIn { .. } => return false,
        }
        for notice in notices {
            self.push_toast(notice, false);
            cx.notify();
        }
        true
    }

    pub(crate) fn recheck_pending_harness_watch_on_focus(&mut self, cx: &mut Context<Self>) {
        if !self.active_host_id().is_local() {
            return;
        }
        let entity_id = cx.entity_id();
        let active = {
            let mut watches = lock(&HARNESS_WATCHES);
            watches.retain(|_, w| w.started_at.elapsed() < HARNESS_WATCH_TTL);
            watches.get(&entity_id).cloned()
        };
        let Some(watch) = active else {
            return;
        };
        if let TerminalCommandFollowUp::HarnessSignIn { harness_id, .. } = watch.follow_up {
            self.spawn_sign_in_recheck(entity_id, Some(watch.generation), harness_id, cx);
        }
    }

    pub(crate) fn finish_harness_terminal_command(
        &mut self,
        follow_up: TerminalCommandFollowUp,
        cx: &mut Context<Self>,
    ) {
        let entity_id = cx.entity_id();
        let removed = {
            let mut watches = lock(&HARNESS_WATCHES);
            let same = watches.get(&entity_id).is_some_and(|w| {
                follow_up_harness_id(&w.follow_up) == follow_up_harness_id(&follow_up)
            });
            same.then(|| watches.remove(&entity_id)).flatten()
        };
        if !self.active_host_id().is_local() {
            return;
        }
        match follow_up {
            TerminalCommandFollowUp::HarnessSignIn { harness_id, .. } => {
                self.spawn_sign_in_recheck(entity_id, None, harness_id, cx);
            }
            TerminalCommandFollowUp::HarnessInstall { .. }
            | TerminalCommandFollowUp::HarnessUpdate { .. } => {
                let Some(active) = removed else {
                    return;
                };
                let runtime = self.runtime.clone();
                cx.spawn(async move |this, cx| {
                    let notices = cx
                        .background_executor()
                        .spawn(async move { runtime.recheck_harness_binaries() })
                        .await;
                    let _ = this.update(cx, |s, cx| {
                        let _ = s.apply_install_watch_tick(&active, notices, cx);
                    });
                })
                .detach();
            }
        }
    }

    fn spawn_sign_in_recheck(
        &self,
        entity_id: EntityId,
        generation: Option<u64>,
        harness_id: String,
        cx: &mut Context<Self>,
    ) {
        let runtime = self.runtime.clone();
        let checked_id = harness_id.clone();
        cx.spawn(async move |this, cx| {
            let ok = cx
                .background_executor()
                .spawn(async move { runtime.engine().recheck_harness_after_sign_in(&checked_id) })
                .await;
            if ok {
                if let Some(watch_gen) = generation {
                    clear_watch_if_current(entity_id, watch_gen);
                }
                let _ = this.update(cx, |s, cx| s.note_signed_in(harness_id, cx));
            }
        })
        .detach();
    }
}

fn follow_up_harness_id(follow_up: &TerminalCommandFollowUp) -> &str {
    match follow_up {
        TerminalCommandFollowUp::HarnessInstall { harness_id, .. }
        | TerminalCommandFollowUp::HarnessUpdate { harness_id, .. }
        | TerminalCommandFollowUp::HarnessSignIn { harness_id, .. } => harness_id,
    }
}

fn active_watch_if_current(entity_id: EntityId, generation: u64) -> Option<PendingHarnessWatch> {
    let mut watches = lock(&HARNESS_WATCHES);
    let current = watches.get(&entity_id)?;
    if current.generation != generation || current.started_at.elapsed() >= HARNESS_WATCH_TTL {
        if current.generation == generation {
            watches.remove(&entity_id);
        }
        return None;
    }
    Some(current.clone())
}

fn clear_watch_if_current(entity_id: EntityId, generation: u64) {
    let mut watches = lock(&HARNESS_WATCHES);
    if watches
        .get(&entity_id)
        .is_some_and(|w| w.generation == generation)
    {
        watches.remove(&entity_id);
    }
}
