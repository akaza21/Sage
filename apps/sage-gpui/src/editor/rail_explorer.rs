//! Async workspace file explorer panel for Pure Editor Mode.
//!
//! Skips `.git`, `node_modules`, and root `target`, caps rendered tree rows at
//! `MAX_EXPLORER_ENTRIES` (500), and runs all directory reads on `cx.background_executor()`.

use std::collections::{HashMap, HashSet};

use gpui::{AnyElement, Context, Entity, FontWeight, Task, div, prelude::*, px};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::project::{DirectoryListing, WorkspaceEntry};

use crate::runtime::MAX_EXPLORER_ENTRIES;
use crate::state::{WorkbenchState, prompt_open_project_folder};
use crate::theme::SagePalette;

use super::rail::{EditorRail, active_tab_resource, project_and_runtime, section_header};
use super::rail_rows::{TreeRow, notice_text, render_tree_row};

pub(super) struct ExplorerState {
    pub(super) loaded_project_id: Option<String>,
    expanded_dirs: HashSet<(String, String)>,
    dir_cache: HashMap<(String, String), Vec<WorkspaceEntry>>,
    dir_truncated: bool,
    explorer_error: Option<String>,
    loading: bool,
    load_task: Option<Task<()>>,
    expand_task: Option<Task<()>>,
}

impl ExplorerState {
    pub(super) fn new() -> Self {
        Self {
            loaded_project_id: None,
            expanded_dirs: HashSet::new(),
            dir_cache: HashMap::new(),
            dir_truncated: false,
            explorer_error: None,
            loading: false,
            load_task: None,
            expand_task: None,
        }
    }

    pub(super) fn reset_for_project(
        &mut self,
        state: &Entity<WorkbenchState>,
        pid: Option<String>,
        cx: &mut Context<EditorRail>,
    ) {
        self.loaded_project_id = pid;
        self.expanded_dirs.clear();
        self.dir_cache.clear();
        self.dir_truncated = false;
        self.explorer_error = None;
        self.load_task = None;
        self.expand_task = None;
        self.loading = false;
        self.load_roots(state, cx);
    }

    pub(super) fn refresh(&mut self, state: &Entity<WorkbenchState>, cx: &mut Context<EditorRail>) {
        self.dir_cache.clear();
        self.dir_truncated = false;
        self.explorer_error = None;
        self.load_roots(state, cx);
        cx.notify();
    }

    fn load_roots(&mut self, state: &Entity<WorkbenchState>, cx: &mut Context<EditorRail>) {
        let (project, runtime) = {
            let st = state.read(cx);
            let proj = (!st.is_active_project_private())
                .then(|| st.active_project.clone())
                .flatten();
            (proj, st.runtime.clone())
        };
        let Some(project) = project else {
            self.loading = false;
            self.load_task = None;
            return;
        };
        let expected_pid = project.id.clone();
        let root_ids: Vec<String> = project.roots.iter().map(|r| r.id.clone()).collect();
        self.loading = true;
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let results: Vec<(String, Result<DirectoryListing, String>)> = cx
                .background_executor()
                .spawn(async move {
                    root_ids
                        .into_iter()
                        .map(|rid| {
                            let res = runtime
                                .list_directory(&project.id, &rid, "")
                                .map_err(|err| err.to_string());
                            (rid, res)
                        })
                        .collect()
                })
                .await;
            let _ = this.update(cx, |rail, cx| {
                if rail.explorer.loaded_project_id.as_deref() != Some(expected_pid.as_str()) {
                    return;
                }
                rail.explorer.loading = false;
                rail.explorer.load_task = None;
                let mut any_error = None;
                for (rid, res) in results {
                    match res {
                        Ok(listing) => {
                            rail.explorer.dir_truncated |= listing.truncated;
                            rail.explorer
                                .dir_cache
                                .insert((rid, String::new()), listing.entries);
                        }
                        Err(err) => any_error = Some(err),
                    }
                }
                rail.explorer.explorer_error = any_error;
                cx.notify();
            });
        }));
    }

    pub(super) fn toggle_dir(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        rel_path: String,
        cx: &mut Context<EditorRail>,
    ) {
        let key = (root_id.clone(), rel_path.clone());
        if self.expanded_dirs.remove(&key) {
            cx.notify();
            return;
        }
        self.expanded_dirs.insert(key.clone());
        if self.dir_cache.contains_key(&key) {
            cx.notify();
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            cx.notify();
            return;
        };
        let expected_pid = pid.clone();
        self.expand_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    runtime
                        .list_directory(&pid, &root_id, &rel_path)
                        .map_err(|err| err.to_string())
                })
                .await;
            let _ = this.update(cx, |rail, cx| {
                if rail.explorer.loaded_project_id.as_deref() != Some(expected_pid.as_str()) {
                    return;
                }
                rail.explorer.expand_task = None;
                match res {
                    Ok(listing) => {
                        rail.explorer.dir_truncated |= listing.truncated;
                        rail.explorer.dir_cache.insert(key, listing.entries);
                        rail.explorer.explorer_error = None;
                    }
                    Err(err) => rail.explorer.explorer_error = Some(err),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn collect_tree_rows(
        &self,
        root_id: &str,
        rel_path: &str,
        depth: usize,
        out: &mut Vec<TreeRow>,
        capped: &mut bool,
    ) {
        if out.len() >= MAX_EXPLORER_ENTRIES {
            *capped = true;
            return;
        }
        if depth > 12 {
            return;
        }
        let Some(entries) = self
            .dir_cache
            .get(&(root_id.to_owned(), rel_path.to_owned()))
        else {
            return;
        };
        for entry in entries {
            if matches!(entry.name.as_str(), ".git" | "node_modules")
                || (depth == 0 && entry.name == "target")
            {
                continue;
            }
            if out.len() >= MAX_EXPLORER_ENTRIES {
                *capped = true;
                break;
            }
            let is_dir = entry.kind == "directory";
            let key = (
                entry.resource.root_id.clone(),
                entry.resource.relative_path.clone(),
            );
            let expanded = is_dir && self.expanded_dirs.contains(&key);
            out.push(TreeRow {
                entry: entry.clone(),
                depth,
                expanded,
            });
            if expanded {
                self.collect_tree_rows(&key.0, &key.1, depth + 1, out, capped);
            }
        }
    }

    pub(super) fn render(
        &self,
        rail: &EditorRail,
        palette: SagePalette,
        cx: &mut Context<EditorRail>,
    ) -> AnyElement {
        let st = rail.state.read(cx);
        let active_res = active_tab_resource(st);
        let has_user_project = st.active_project.is_some() && !st.is_active_project_private();
        let roots = if has_user_project {
            st.active_project
                .as_ref()
                .map(|p| p.roots.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let (mut rows, mut hit_cap) = (Vec::new(), false);
        for root in &roots {
            self.collect_tree_rows(&root.id, "", 0, &mut rows, &mut hit_cap);
        }
        let truncated = self.dir_truncated || hit_cap;
        let header = section_header(
            "EXPLORER",
            "rail-explorer-refresh",
            "Refresh files",
            palette,
            cx.listener(|this, _, _, cx| this.explorer.refresh(&this.state, cx)),
        );
        let open_st = rail.state.clone();
        let body = if let Some(err) = &self.explorer_error {
            notice_text(err.clone(), palette.danger)
        } else if self.loading && rows.is_empty() {
            notice_text("Loading workspace files…".into(), palette.text_muted)
        } else if !has_user_project {
            v_flex()
                .p_3()
                .gap_2p5()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_secondary)
                        .child("No Folder Opened"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_muted)
                        .child("You have not yet opened a folder."),
                )
                .child(
                    h_flex()
                        .id("rail-explorer-open-folder")
                        .h(px(28.0))
                        .w_full()
                        .px_3()
                        .gap_1p5()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.0))
                        .bg(palette.accent)
                        .text_color(palette.text_inverse)
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(move |s| s.opacity(0.9))
                        .on_click(move |_, _, cx| {
                            prompt_open_project_folder(open_st.clone(), cx);
                        })
                        .child(
                            Icon::new(AssetIcon::FolderPlus)
                                .size(px(13.0))
                                .text_color(palette.text_inverse),
                        )
                        .child("Open Folder"),
                )
                .into_any_element()
        } else if rows.is_empty() {
            notice_text("This folder is empty.".into(), palette.text_muted)
        } else {
            let items = rows
                .into_iter()
                .enumerate()
                .map(|(idx, row)| render_tree_row(idx, row, active_res.as_ref(), palette, cx));
            v_flex()
                .flex_1()
                .min_h_0()
                .py_1()
                .gap(px(1.0))
                .children(items)
                .when(truncated, |this| {
                    this.child(notice_text(
                        format!("Showing first {MAX_EXPLORER_ENTRIES} entries (cap reached)."),
                        palette.text_muted,
                    ))
                })
                .overflow_y_scrollbar()
                .id("rail-explorer-scroll")
                .into_any_element()
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(header)
            .child(body)
            .into_any_element()
    }
}
