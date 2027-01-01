use gpui::{AppContext as _, Context, Window};
use gpui_kit_assets::IconName as AssetIcon;
use sage_git::BranchDetail;

use super::entries::{Entry, EntryIcon, MAX_ROWS, Run};
use super::{MORE_ROWS, QuickOpen};
use crate::shell::chat_search_text::find_case_insensitive_match_ranges;
use sage_core::time::now_millis;
use sage_gpui_chat::agent::format_relative_age;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_editor::editor::BranchAction;
use sage_gpui_editor::editor::git_rules::admit_local_branch_name;

#[derive(Clone, Default)]
pub(super) enum BranchStep {
    #[default]
    Switch,
    Base,
    Name {
        from: Option<String>,
    },
    Delete,
}

#[derive(Default)]
pub(super) struct BranchList {
    pub(super) step: BranchStep,
    all: Option<Vec<BranchDetail>>,
    place: String,
}

impl BranchList {
    pub(super) fn name_repository(&mut self, state: &WorkbenchState) {
        let root = state.branch_repository();
        let root = root.filter(|_| state.has_multiple_roots());
        let name = root.and_then(|root| Some(state.root_display_name(&root)?.to_owned()));
        self.place = name.map_or_else(String::new, |name| format!(" in {name}"));
    }

    pub(super) fn hint(&self) -> String {
        let hint = match self.step {
            BranchStep::Switch => "Select a branch to switch to",
            BranchStep::Base => "Select the branch to start from",
            BranchStep::Name { .. } => "Type the name of the new branch",
            BranchStep::Delete => "Select a branch to delete",
        };
        format!("{hint}{}", self.place)
    }

    fn entries(&self, query: &str) -> Vec<Entry> {
        let all = self.all.as_deref().unwrap_or_default();
        let wanted = query.to_lowercase();
        let fits = |label: &str| label.to_lowercase().contains(&wanted);
        let branches = all.iter().filter(|branch| fits(&branch.name));
        let entry = |branch: &BranchDetail, run| branch_entry(branch, query, run);
        match &self.step {
            BranchStep::Name { from } => vec![name_entry(query, from.as_deref(), all)],
            BranchStep::Base => branches
                .map(|branch| {
                    let from = Some(branch.name.clone());
                    entry(branch, Run::BranchStep(BranchStep::Name { from }))
                })
                .collect(),
            BranchStep::Delete => branches
                .filter(|branch| !branch.is_current && branch.other_worktree.is_none())
                .map(|branch| {
                    let action = BranchAction::Delete(branch.name.clone());
                    entry(branch, Run::Branch(action))
                })
                .collect(),
            BranchStep::Switch => {
                let steps = [
                    (
                        "Create new branch…",
                        AssetIcon::Plus,
                        Run::BranchStep(BranchStep::Name { from: None }),
                    ),
                    (
                        "Create new branch from…",
                        AssetIcon::Plus,
                        Run::BranchStep(BranchStep::Base),
                    ),
                    (
                        "Create new worktree…",
                        AssetIcon::FolderGit2,
                        Run::Branch(BranchAction::CreateWorktree),
                    ),
                    (
                        "Delete branch…",
                        AssetIcon::Trash,
                        Run::BranchStep(BranchStep::Delete),
                    ),
                ];
                let steps = steps.into_iter().filter(|(label, ..)| fits(label));
                let mut entries: Vec<_> = steps
                    .map(|(label, icon, run)| Entry {
                        icon: Some(EntryIcon::Glyph(icon)),
                        label: label.to_owned(),
                        run: Some(run),
                        ..Default::default()
                    })
                    .collect();
                let first = entries.len();
                entries.extend(branches.map(|branch| {
                    let action = BranchAction::Switch(branch.name.clone());
                    entry(branch, Run::Branch(action))
                }));
                if let Some(first) = entries.get_mut(first) {
                    first.group = Some(format!("branches{}", self.place).into());
                }
                let is_new = !all.iter().any(|branch| branch.name == query);
                let is_name = is_new && admit_local_branch_name(query);
                if !query.is_empty() && (is_name || entries.is_empty()) {
                    entries.push(name_entry(query, None, all));
                }
                entries
            }
        }
    }
}

fn branch_entry(branch: &BranchDetail, query: &str, run: Run) -> Entry {
    let folder = branch.other_worktree.as_deref();
    let (icon, detail) = if branch.is_current {
        (AssetIcon::Check, "Current branch".to_owned())
    } else if let Some(folder) = folder {
        let name = folder.file_name().unwrap_or(folder.as_os_str());
        (
            AssetIcon::FolderGit2,
            format!("Open in {}", name.to_string_lossy()),
        )
    } else {
        let age = format_relative_age(
            branch.committed_at.map(|seconds| seconds * 1000),
            now_millis(),
        );
        let unpublished = if branch.has_upstream {
            ""
        } else {
            " · Not published"
        };
        (
            AssetIcon::GitBranch,
            format!("{} {age}{unpublished}", branch.short_sha),
        )
    };
    Entry {
        icon: Some(EntryIcon::Glyph(icon)),
        matches: find_case_insensitive_match_ranges(&branch.name, query),
        label: branch.name.clone(),
        detail,
        run: Some(run),
        ..Default::default()
    }
}

fn name_entry(name: &str, from: Option<&str>, all: &[BranchDetail]) -> Entry {
    let problem = if name.is_empty() {
        Some("Type a name, then press Enter.".to_owned())
    } else if all.iter().any(|branch| branch.name == name) {
        Some(format!("There is already a branch “{name}”."))
    } else if !admit_local_branch_name(name) {
        Some("A branch name has no spaces or special characters.".to_owned())
    } else {
        None
    };
    let run = problem.is_none().then(|| {
        Run::Branch(BranchAction::Create {
            name: name.to_owned(),
            from: from.map(str::to_owned),
        })
    });
    let start = from.map_or_else(String::new, |from| format!(" from “{from}”"));
    Entry {
        label: problem.unwrap_or_else(|| format!("Create branch “{name}”{start} and switch to it")),
        run,
        ..Default::default()
    }
}

impl QuickOpen {
    fn show_branches(&mut self, query: &str) {
        self.entries = self.branches.entries(query);
        self.note = (self.entries.len() > MAX_ROWS).then_some(MORE_ROWS);
        self.entries.truncate(MAX_ROWS);
    }

    pub(super) fn find_branches(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.branches.all.is_some() {
            return self.show_branches(query);
        }
        let state = self.state.read(cx);
        let project = state.active_project.as_ref().map(|it| it.id.clone());
        let (Some(project), Some(root)) = (project, state.branch_repository()) else {
            return;
        };
        let runtime = state.runtime.clone();
        self.is_listing = true;
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let found = cx
                .background_spawn(async move { runtime.git_branch_details(&project, &root) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                match found {
                    Ok(found) => {
                        this.branches.all = Some(found);
                        let query = this.typed.trim().to_owned();
                        this.show_branches(&query);
                    }
                    Err(_) => this.note = Some("Git could not list the branches."),
                }
                this.pick(0, cx);
                this.finish_listing(window, cx);
            });
        }));
    }
}
