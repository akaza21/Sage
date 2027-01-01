use std::collections::HashMap;

use gpui::{
    InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, prelude::FluentBuilder as _, px,
    transparent_black,
};
use gpui_component::h_flex;
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::artifacts::ArtifactSummary;
use sage_core::time::now_millis;
use sage_host_protocol::id::HostId;

use super::entries::{Entry, EntryIcon, Run};
use crate::shell::chat_search_text::find_case_insensitive_match_ranges;
use sage_gpui_chat::agent::artifact_surface::artifact_kind_icon;
use sage_gpui_chat::agent::format_relative_age;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{PendingArtifactFocus, SurfacePage, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ResultKey {
    Thread {
        project: String,
        chat: String,
    },
    Artifact {
        host_id: HostId,
        project_id: String,
        chat_id: String,
        artifact_id: String,
    },
    Project {
        host_id: HostId,
        project_id: String,
    },
}

pub(super) fn result_key(entry: &Entry) -> Option<ResultKey> {
    match &entry.run {
        Some(Run::OpenThread { project, chat }) => Some(ResultKey::Thread {
            project: project.clone(),
            chat: chat.clone(),
        }),
        Some(Run::OpenArtifact {
            host_id,
            project_id,
            chat_id,
            artifact_id,
        }) => Some(ResultKey::Artifact {
            host_id: *host_id,
            project_id: project_id.clone(),
            chat_id: chat_id.clone(),
            artifact_id: artifact_id.clone(),
        }),
        Some(Run::OpenProject {
            host_id,
            project_id,
            ..
        }) => Some(ResultKey::Project {
            host_id: *host_id,
            project_id: project_id.clone(),
        }),
        _ => None,
    }
}

pub(super) fn open_artifact(
    state: &mut WorkbenchState,
    host_id: HostId,
    project_id: &str,
    chat_id: String,
    artifact_id: String,
    cx: &mut gpui::Context<WorkbenchState>,
) {
    if !state.open_chat_of_host(host_id, project_id, chat_id.clone(), cx) {
        return;
    }
    if state.active_chat_id.as_deref() != Some(chat_id.as_str()) {
        state.select_chat(chat_id.clone(), cx);
    }
    if state.active_chat_id.as_deref() != Some(chat_id.as_str()) {
        state.push_toast("Could not open that artifact's chat.", true);
        return;
    }
    state.sync_overview_db_artifacts_async(cx);
    state.open_artifact_in_right_pane(Some(PendingArtifactFocus::Id(artifact_id)), cx);
}

pub(super) fn open_project(
    state: &mut WorkbenchState,
    host_id: HostId,
    project_id: &str,
    chat_id: Option<String>,
    cx: &mut gpui::Context<WorkbenchState>,
) {
    if let Some(chat_id) = chat_id {
        state.open_chat_of_host(host_id, project_id, chat_id, cx);
    } else {
        if host_id != state.active_host_id() {
            state.switch_host(host_id, cx);
        }
        state.open_surface_page(SurfacePage::Projects, cx);
    }
}

pub(super) const ARTIFACT_SEARCH_LIMIT: usize = 25;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SearchScope {
    #[default]
    All,
    Threads,
    Artifacts,
    Projects,
    Messages,
}

impl SearchScope {
    pub(super) const ALL: [Self; 5] = [
        Self::All,
        Self::Threads,
        Self::Artifacts,
        Self::Projects,
        Self::Messages,
    ];

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Threads => "threads",
            Self::Artifacts => "artifacts",
            Self::Projects => "projects",
            Self::Messages => "messages",
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Threads => "Threads",
            Self::Artifacts => "Artifacts",
            Self::Projects => "Projects",
            Self::Messages => "Messages",
        }
    }

    pub(super) const fn cycle(self, forward: bool) -> Self {
        let idx = match self {
            Self::All => 0,
            Self::Threads => 1,
            Self::Artifacts => 2,
            Self::Projects => 3,
            Self::Messages => 4,
        };
        let next = if forward {
            (idx + 1) % Self::ALL.len()
        } else {
            (idx + Self::ALL.len() - 1) % Self::ALL.len()
        };
        Self::ALL[next]
    }
}

#[derive(Debug, Clone)]
pub(super) struct ArtifactSearchHit {
    pub(super) host_id: HostId,
    pub(super) host_name: String,
    pub(super) project_name: String,
    pub(super) summary: ArtifactSummary,
}

pub(super) struct ArtifactSearchContext {
    pub(super) hosts: Vec<(HostId, String)>,
    pub(super) projects: HashMap<(HostId, String), String>,
}

pub(super) fn artifact_search_context(state: &WorkbenchState) -> ArtifactSearchContext {
    let hosts: Vec<_> = state
        .all_known_hosts()
        .into_iter()
        .filter(|id| match id {
            HostId::Local => true,
            HostId::Remote(iid) => {
                state.is_host_connected(id) && state.runtime.remote_host_searches_artifacts(*iid)
            }
        })
        .map(|id| (id, state.host_display_name(&id)))
        .collect();
    let mut projects = HashMap::new();
    for (host_id, _) in &hosts {
        for project in state.projects_on(*host_id) {
            let name = match project.name.trim() {
                "" => "No project".to_owned(),
                _ => project.name.clone(),
            };
            projects.insert((*host_id, project.id.clone()), name);
        }
    }
    ArtifactSearchContext { hosts, projects }
}

pub(super) fn search_artifacts_on_host(
    runtime: &BackendRuntime,
    host_id: HostId,
    host_name: String,
    projects: &HashMap<(HostId, String), String>,
    query: &str,
) -> Vec<ArtifactSearchHit> {
    let Ok(items) = runtime.search_artifacts_for_host(host_id, query, ARTIFACT_SEARCH_LIMIT) else {
        return Vec::new();
    };
    items
        .into_iter()
        .map(|summary| {
            let project_name = projects
                .get(&(host_id, summary.project_id.clone()))
                .cloned()
                .unwrap_or_else(|| "No project".to_owned());
            ArtifactSearchHit {
                host_id,
                host_name: host_name.clone(),
                project_name,
                summary,
            }
        })
        .collect()
}

pub(super) fn merge_artifact_hits(
    hits: &mut Vec<ArtifactSearchHit>,
    incoming: Vec<ArtifactSearchHit>,
    query: &str,
) {
    let needle = query.trim().to_lowercase();
    hits.extend(incoming);
    hits.sort_by(|a, b| {
        let a_title = !needle.is_empty() && a.summary.title.to_lowercase().contains(&needle);
        let b_title = !needle.is_empty() && b.summary.title.to_lowercase().contains(&needle);
        b_title
            .cmp(&a_title)
            .then_with(|| b.summary.updated_at.cmp(&a.summary.updated_at))
            .then_with(|| a.summary.id.cmp(&b.summary.id))
            .then_with(|| a.summary.chat_id.cmp(&b.summary.chat_id))
    });
    hits.dedup_by(|a, b| {
        a.host_id == b.host_id
            && a.summary.project_id == b.summary.project_id
            && a.summary.chat_id == b.summary.chat_id
            && a.summary.id == b.summary.id
    });
    hits.truncate(ARTIFACT_SEARCH_LIMIT);
}

pub(super) fn artifact_entries(
    hits: &[ArtifactSearchHit],
    query: &str,
    show_host: bool,
) -> Vec<Entry> {
    let now = now_millis();
    hits.iter()
        .map(|hit| {
            let summary = &hit.summary;
            let icon = artifact_kind_icon(
                summary.kind.as_str(),
                summary.language.as_deref().unwrap_or(""),
            );
            let detail = if show_host || hit.host_id.is_remote() {
                format!("{} · {}", hit.project_name, hit.host_name)
            } else {
                hit.project_name.clone()
            };
            let snippet = (!summary.summary.trim().is_empty()).then(|| {
                let text = summary.summary.trim().to_owned();
                let matches = find_case_insensitive_match_ranges(&text, query);
                (text, matches)
            });
            Entry {
                icon: Some(EntryIcon::Artifact(icon)),
                label: summary.title.clone(),
                matches: find_case_insensitive_match_ranges(&summary.title, query),
                detail,
                snippet,
                age: format_relative_age(Some(summary.updated_at).filter(|at| *at > 0), now),
                run: Some(Run::OpenArtifact {
                    host_id: hit.host_id,
                    project_id: summary.project_id.clone(),
                    chat_id: summary.chat_id.clone(),
                    artifact_id: summary.id.clone(),
                }),
                ..Default::default()
            }
        })
        .collect()
}

pub(super) fn project_entries(state: &WorkbenchState, query: &str) -> Vec<Entry> {
    let needle = query.trim().to_lowercase();
    let show_host = !state.hosts.records.is_empty();
    let hosts: Vec<_> = state
        .all_known_hosts()
        .into_iter()
        .map(|id| (id, state.host_display_name(&id)))
        .collect();
    let mut rows = Vec::new();
    for (host_id, host_name) in hosts {
        for project in state.projects_on(host_id) {
            let name = match project.name.trim() {
                "" => continue,
                _ => project.name.clone(),
            };
            if !needle.is_empty() && !name.to_lowercase().contains(&needle) {
                continue;
            }
            let latest_chat = project
                .rail_chats
                .iter()
                .max_by_key(|chat| chat.updated_at.unwrap_or(0))
                .map(|chat| chat.id.clone());
            let chats = project.rail_chats.len();
            let count = if chats == 1 {
                "1 thread".to_owned()
            } else {
                format!("{chats} threads")
            };
            let detail = if show_host || host_id.is_remote() {
                format!("{host_name} · {count}")
            } else {
                count
            };
            rows.push(Entry {
                icon: Some(EntryIcon::Glyph(AssetIcon::Folder)),
                label: name,
                matches: find_case_insensitive_match_ranges(&project.name, query),
                detail,
                run: Some(Run::OpenProject {
                    host_id,
                    project_id: project.id.clone(),
                    chat_id: latest_chat,
                }),
                ..Default::default()
            });
        }
    }
    rows.sort_by_key(|a| a.label.to_lowercase());
    rows
}

pub(super) fn render_scope_chips(
    active: SearchScope,
    palette: &SagePalette,
    on_pick: impl Fn(SearchScope, &mut gpui::Window, &mut gpui::App) + Clone + 'static,
) -> impl IntoElement {
    let (hover_bg, hover_fg) = (palette.fill_soft, palette.text_primary);
    h_flex()
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(4.0))
        .items_center()
        .border_b_1()
        .border_color(palette.hairline)
        .children(SearchScope::ALL.into_iter().map(|scope| {
            let selected = scope == active;
            let id = SharedString::from(format!("quick-open-scope-{}", scope.id()));
            let selector = id.to_string();
            let on_pick = on_pick.clone();
            h_flex()
                .id(id)
                .debug_selector(move || selector)
                .role(Role::Tab)
                .aria_selected(selected)
                .h(px(22.0))
                .px(px(9.0))
                .items_center()
                .rounded(px(6.0))
                .border_1()
                .text_size(ui_px(11.5))
                .cursor_pointer()
                .map(|chip| match selected {
                    true => chip
                        .bg(palette.accent_surface)
                        .border_color(palette.accent.opacity(0.45))
                        .text_color(palette.accent_text),
                    false => chip
                        .bg(transparent_black())
                        .border_color(transparent_black())
                        .text_color(palette.text_muted)
                        .hover(move |s| s.bg(hover_bg).text_color(hover_fg)),
                })
                .on_click(move |_, window, cx| on_pick(scope, window, cx))
                .child(scope.label())
        }))
}
