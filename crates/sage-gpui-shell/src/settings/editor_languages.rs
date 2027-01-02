//! Settings -> Editor -> Languages catalog: curated tools
//! (status, custom path override, 1-click curated install, SHA-256 integrity-checked download, remove).

mod drawer;

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AppContext as _, Context, Entity, ParentElement, Render, Styled, Task, Window,
    prelude::*, px,
};
use gpui_component::input::InputState;
use gpui_component::{ActiveTheme as _, h_flex, v_flex};
use sage_lsp::catalog::{archive_format_for_url, curated_release_asset};
use sage_lsp::{
    ArchiveFormat, InstallMethod, LspActivationMode, LspDownloadSpec, ServerId, ServerSpec,
    ToolKind, catalog, spec_for,
};

use self::drawer::render_lsp_dl_progress;
use super::editor_choices::lsp_badge_meta;
use super::ui::{
    card_row, card_section, chevron_button, divider, linear_card, muted_text, row_title,
    status_badge, subtle_action_button, switch_control,
};
use sage_gpui_core::runtime::{LspCatalogEntry, LspRuntime, LspRuntimeEvent};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::toast;

pub(super) struct EditorLanguagesView {
    pub(super) state: Entity<WorkbenchState>,
    expanded: Option<ServerId>,
    pub(super) path_input: Entity<InputState>,
    pub(super) url_input: Entity<InputState>,
    pub(super) sha_input: Entity<InputState>,
    _lsp_watcher: Task<()>,
}

fn shown_root(st: &WorkbenchState) -> Option<PathBuf> {
    let project = st
        .active_project
        .as_ref()
        .filter(|_| !st.active_host_id().is_remote())?;
    let root = st.repositories.roots.first()?;
    st.runtime.project_root_path(&project.id, &root.root_id)
}

impl EditorLanguagesView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let st = state.read(cx);
        let rt = st.runtime.clone();
        rt.lsp().refresh_installed_async(shown_root(st).as_deref());
        let mut rx = rt.lsp().subscribe();
        let watcher = cx.spawn(async move |this, cx| {
            loop {
                let hit = match rx.recv().await {
                    Ok(ev) => matches!(
                        ev,
                        LspRuntimeEvent::Lsp(_)
                            | LspRuntimeEvent::LintUpdated(..)
                            | LspRuntimeEvent::ServerError(..)
                            | LspRuntimeEvent::ServerStarting { .. }
                            | LspRuntimeEvent::DownloadProgress { .. }
                            | LspRuntimeEvent::DownloadFinished { .. }
                            | LspRuntimeEvent::OverridesChanged
                            | LspRuntimeEvent::StatsUpdated
                    ),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if hit && this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let mut inp =
            |h, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(h));
        Self {
            state,
            expanded: None,
            path_input: inp("Absolute binary path override", cx),
            url_input: inp(
                "https://github.com/<owner>/<repo>/releases/download/...",
                cx,
            ),
            sha_input: inp("Expected SHA-256 hex digest", cx),
            _lsp_watcher: watcher,
        }
    }

    fn toggle_expand(&mut self, id: ServerId, w: &mut Window, cx: &mut Context<Self>) {
        if self.expanded == Some(id) {
            self.expanded = None;
            return cx.notify();
        }
        self.expanded = Some(id);
        let (custom, _) = self.state.read(cx).runtime.lsp().server_override(id);
        let url = curated_release_asset(id)
            .map(|(repo, asset, _)| {
                format!("https://github.com/{repo}/releases/latest/download/{asset}")
            })
            .or_else(|| match spec_for(id).install {
                InstallMethod::GithubReleaseArchive { repo, .. } => {
                    Some(format!("https://github.com/{repo}/releases/latest"))
                }
                _ => None,
            })
            .unwrap_or_default();
        self.path_input
            .update(cx, |i, cx| i.set_value(custom.unwrap_or_default(), w, cx));
        self.url_input.update(cx, |i, cx| i.set_value(url, w, cx));
        self.sha_input.update(cx, |i, cx| i.set_value("", w, cx));
        cx.notify();
    }

    pub(super) fn start_curated_install(&mut self, id: ServerId, cx: &mut Context<Self>) {
        match self.state.read(cx).runtime.lsp().start_curated_install(id) {
            Ok(()) => cx.notify(),
            Err(e) => toast(&self.state, e.public_message(), true, cx),
        }
    }

    pub(super) fn start_download(&mut self, spec: &'static ServerSpec, cx: &mut Context<Self>) {
        let (url, sha) = (
            self.url_input.read(cx).value().trim().to_owned(),
            self.sha_input.read(cx).value().trim().to_owned(),
        );
        if url.is_empty() || sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
            return toast(
                &self.state,
                "Enter an allowlisted HTTPS release URL and 64-char SHA-256 hex digest.",
                true,
                cx,
            );
        }
        let fallback = match spec.install {
            InstallMethod::GithubReleaseArchive { archive, .. } => archive,
            _ => ArchiveFormat::Raw,
        };
        let archive = match archive_format_for_url(&url) {
            ArchiveFormat::Raw
                if !url
                    .split(['?', '#'])
                    .next()
                    .unwrap_or(&url)
                    .to_ascii_lowercase()
                    .ends_with(".exe") =>
            {
                fallback
            }
            detected => detected,
        };
        let dl = LspDownloadSpec {
            server_id: spec.id,
            url,
            binary_name: spec.binary_name.to_owned(),
            expected_sha256: sha,
            expected_bytes: None,
            archive,
        };
        match self.state.read(cx).runtime.lsp().start_download(dl) {
            Ok(()) => cx.notify(),
            Err(e) => toast(&self.state, e.public_message(), true, cx),
        }
    }

    pub(super) fn save_path(
        &mut self,
        spec: &'static ServerSpec,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let raw = self.path_input.read(cx).value().trim().to_owned();
        let p = (!raw.is_empty()).then_some(raw.as_str());
        if p.is_some_and(|check| !Path::new(check).is_file()) {
            return toast(&self.state, "Binary path does not exist on disk.", true, cx);
        }
        match self
            .state
            .read(cx)
            .runtime
            .lsp()
            .set_server_override(spec.id, p, enabled)
        {
            Ok(()) => toast(
                &self.state,
                format!(
                    "Saved path for {}. Restart server to apply.",
                    spec.display_name
                ),
                false,
                cx,
            ),
            Err(e) => toast(&self.state, e.public_message(), true, cx),
        }
        cx.notify();
    }

    fn render_row(
        &self,
        e: LspCatalogEntry,
        ws: Option<PathBuf>,
        mode: LspActivationMode,
        pal: SagePalette,
        mono: &gpui::SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (spec, id, en, custom) = (e.spec, e.spec.id, e.enabled, e.custom_path.clone());
        let kind = match spec.kind {
            ToolKind::Lsp => "LSP",
            ToolKind::Linter => "Linter",
            ToolKind::Both => "LSP + Linter",
        };
        let (b_txt, b_bg, b_fg) = lsp_badge_meta(&e, pal);
        let path_txt = e
            .installed_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| format!("{} not found on PATH", spec.binary_name));
        let rt = self.state.read(cx).runtime.clone();
        let usable_ws = ws.filter(|_| !e.is_missing() && en);
        let is_server = matches!(spec.kind, ToolKind::Lsp | ToolKind::Both);
        let asks_first = if is_server {
            spec.requires_project_opt_in && mode.allows_on_demand()
        } else {
            mode != LspActivationMode::Off
                && (spec.requires_project_opt_in || mode == LspActivationMode::OnDemand)
        };
        let opted_in = e.project_opted_in;
        let opt_in = usable_ws.clone().filter(|_| asks_first).map(|ws| {
            let rt = rt.clone();
            let label = if opted_in { "Disable" } else { "Enable" };
            let on_act = cx.listener(move |_, _, _, cx| {
                rt.lsp().set_project_tool_enabled(ws.clone(), id, !opted_in);
                cx.notify();
            });
            subtle_action_button(format!("lsp-opt-{}", id.id()), label, pal, on_act)
        });
        let project_code = (is_server && opt_in.is_some()).then_some(if opted_in {
            "This project's build scripts and macros may run until Sage closes."
        } else {
            "Errors and macros are limited. Enable lets this project's own code run, such as build scripts and macros, until Sage closes."
        });
        let start_stop = usable_ws
            .filter(|_| is_server && !e.is_removing)
            .and_then(|ws| {
                if !e.running && !mode.allows_on_demand() {
                    return None;
                }
                let stop = e.running;
                let label = if stop { "Stop" } else { "Start" };
                let on_act = cx.listener(move |_, _, _, cx| {
                    if stop {
                        rt.lsp().stop_server_async(ws.clone(), id);
                    } else {
                        rt.lsp()
                            .start_server_async(ws.clone(), id, mode, true, false);
                    }
                    cx.notify();
                });
                Some(subtle_action_button(
                    format!("lsp-act-{}", id.id()),
                    label,
                    pal,
                    on_act,
                ))
            });
        let quick_install = e.offers_install().then(|| {
            subtle_action_button(
                format!("lsp-install-{}", id.id()),
                "Install",
                pal,
                cx.listener(move |t, _, _, cx| t.start_curated_install(id, cx)),
            )
            .into_any_element()
        });
        let cfg_btn = chevron_button(
            format!("lsp-cfg-{}", id.id()),
            if e.installed_path.is_some()
                || matches!(spec.install, InstallMethod::GithubReleaseArchive { .. })
            {
                "Configure"
            } else {
                "Install"
            },
            self.expanded == Some(id),
            pal,
            cx.listener(move |t, _, w, cx| t.toggle_expand(id, w, cx)),
        );
        let sw_btn = switch_control(
            format!("lsp-en-{}", id.id()),
            spec.display_name,
            en,
            pal,
            cx.listener(move |t, _, _, cx| {
                let _ =
                    t.state
                        .read(cx)
                        .runtime
                        .lsp()
                        .set_server_override(id, custom.as_deref(), !en);
                cx.notify();
            }),
        );
        let note = if e.is_stand_in {
            let words = "The program at this path does not work here. Install gets one that does.";
            Some((words.to_owned(), pal.text_muted))
        } else {
            e.start_error.clone().map(|reason| (reason, pal.danger))
        };
        let title_row = h_flex()
            .gap(px(8.0))
            .child(row_title(spec.display_name, pal))
            .child(status_badge(kind, pal.row_selected, pal.text_muted))
            .child(status_badge(b_txt, b_bg, b_fg));
        let sub_lbl = format!("{} · {path_txt}", spec.languages.join(", "));
        let meta = v_flex()
            .flex_1()
            .min_w(px(200.0))
            .gap(px(2.0))
            .child(title_row)
            .child(
                muted_text(px(11.5), sub_lbl, pal)
                    .font_family(mono.clone())
                    .truncate(),
            )
            .children(note.map(|(words, color)| muted_text(px(11.5), words, pal).text_color(color)))
            .children(project_code.map(|words| muted_text(px(11.5), words, pal)));
        let ctrls = h_flex()
            .gap(px(8.0))
            .flex_shrink_0()
            .children(opt_in)
            .children(start_stop)
            .children(quick_install)
            .child(cfg_btn)
            .child(sw_btn);
        let header = card_row().gap(px(6.0)).child(
            h_flex()
                .w_full()
                .justify_between()
                .gap(px(10.0))
                .flex_wrap()
                .child(meta)
                .child(ctrls),
        );
        let dl = e
            .download
            .as_ref()
            .filter(|d| d.downloading || d.error.is_some())
            .map(|dl| render_lsp_dl_progress(id, dl, pal, cx.entity().downgrade()));
        let drawer =
            (self.expanded == Some(id)).then(|| drawer::render_drawer(self, e, pal, mono, cx));
        v_flex()
            .child(header)
            .when_some(dl, |c, p| c.child(card_row().pt_0().child(p)))
            .when_some(drawer, |c, d| c.child(d))
            .into_any_element()
    }
}

impl Render for EditorLanguagesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (pal, mono) = (
            self.state.read(cx).palette(),
            cx.theme().mono_font_family.clone(),
        );
        let (ws, rt, mode) = {
            let st = self.state.read(cx);
            (
                shown_root(st),
                st.runtime.clone(),
                LspRuntime::mode_from_editor_settings(&st.editor_settings),
            )
        };
        if let Some(root) = ws.as_deref() {
            rt.lsp().sync_workspace_mode(root, mode);
        }
        let mut card = linear_card(pal);
        for (idx, spec) in catalog().iter().enumerate() {
            if idx > 0 {
                card = card.child(divider(pal));
            }
            card = card.child(self.render_row(
                rt.lsp().server_status_for(ws.as_deref(), spec.id),
                ws.clone(),
                mode,
                pal,
                &mono,
                cx,
            ));
        }
        card_section(
            "Language Tools",
            Some(
                "Language servers stay at 0 B until started. Tools that run a project's own code need your permission for each project, and only until Sage closes.",
            ),
            card,
            pal,
        )
    }
}
