//! Bounded multi-root `.gitignore`-aware workspace search and file-walk helpers.

use std::ops::ControlFlow;
use std::path::Path;

use sage_core::error::{AppError, AppResult};
use sage_domain::project::WorkspaceEntry;
use sage_domain::resource::ResourceRef;
use sage_workbench_store::ProjectRegistryStore;
use sage_workspace::Workspace;
use sage_workspace::ignore_rules::{FolderChain, IgnoreRules, RuleFiles, global_excludes_path};
use sage_workspace::search::replace::{ReplaceSpec, Replacer};

use super::{BackendRuntime, MAX_SEARCH_MATCHES, SearchHit};

const MAX_QUICK_OPEN_FILES: usize = 5_000;
const MAX_WALK_FILES: usize = 200_000;

impl BackendRuntime {
    /// Bounded multi-root workspace search respecting `.gitignore` (default case-insensitive).
    pub fn search_workspace(&self, project_id: &str, query: &str) -> AppResult<Vec<SearchHit>> {
        self.search_workspace_with_options(project_id, query, false, false, false)
    }

    /// Multi-root `.gitignore`-aware search supporting case-sensitive, whole-word, and regex modes.
    pub fn search_workspace_with_options(
        &self,
        project_id: &str,
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
        use_regex: bool,
    ) -> AppResult<Vec<SearchHit>> {
        self.search_workspace_with_options_bounded(
            project_id,
            query,
            case_sensitive,
            whole_word,
            use_regex,
        )
        .map(|(hits, _)| hits)
    }

    /// Multi-root `.gitignore`-aware search returning `(hits, truncated)` with explicit
    /// fail-closed truncation propagation from the bounded file walk.
    pub fn search_workspace_with_options_bounded(
        &self,
        project_id: &str,
        query: &str,
        case_sensitive: bool,
        whole_word: bool,
        use_regex: bool,
    ) -> AppResult<(Vec<SearchHit>, bool)> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok((Vec::new(), false));
        }
        let matcher = if case_sensitive || whole_word || use_regex {
            let replacer = Replacer::new(&ReplaceSpec {
                query: trimmed.to_owned(),
                replacement: String::new(),
                case_sensitive,
                whole_word,
                use_regex,
                preserve_case: false,
            })?;
            LineMatcher::Replacer(Box::new(replacer))
        } else if trimmed.is_ascii() {
            LineMatcher::AsciiSubstr(trimmed.as_bytes().to_ascii_lowercase())
        } else {
            LineMatcher::SubstrLower(trimmed.to_lowercase())
        };
        let workspaces = self.project_workspaces(project_id)?;
        let global_excludes = global_excludes_path();
        let mut hits = Vec::new();
        let mut scanned = 0usize;
        let mut truncated = false;
        for workspace in workspaces {
            if hits.len() >= MAX_SEARCH_MATCHES || scanned >= MAX_WALK_FILES {
                truncated = true;
                break;
            }
            let root_id = workspace.root_id().to_owned();
            let rules = IgnoreRules::load(workspace.root(), true, global_excludes.as_deref());
            let root_chain = rules.enter(
                &FolderChain::default(),
                "",
                RuleFiles::probe(workspace.root()),
            );
            let root_trunc = match walk_files_bounded(
                workspace.root(),
                "",
                &rules,
                &root_chain,
                &mut scanned,
                &mut |rel, full| {
                    if hits.len() >= MAX_SEARCH_MATCHES {
                        return ControlFlow::Break(true);
                    }
                    if let Ok(meta) = std::fs::metadata(full)
                        && meta.len() > 2 * 1024 * 1024
                    {
                        return ControlFlow::Continue(());
                    }
                    if let Some(content) = read_searchable_text(full) {
                        for (idx, line) in content.lines().enumerate() {
                            if matcher.matches(line) {
                                hits.push(SearchHit {
                                    resource: ResourceRef {
                                        root_id: root_id.clone(),
                                        relative_path: rel.to_owned(),
                                    },
                                    line_number: idx + 1,
                                    preview: line.trim().chars().take(160).collect(),
                                });
                                if hits.len() >= MAX_SEARCH_MATCHES {
                                    return ControlFlow::Break(true);
                                }
                            }
                        }
                    }
                    ControlFlow::Continue(())
                },
            ) {
                ControlFlow::Break(t) | ControlFlow::Continue(t) => t,
            };
            truncated |= root_trunc;
        }
        Ok((hits, truncated))
    }

    /// Walks all project roots respecting `.gitignore` with explicit fail-closed truncation.
    pub fn list_workspace_files_bounded(
        &self,
        project_id: &str,
    ) -> AppResult<(Vec<WorkspaceEntry>, bool)> {
        let workspaces = self.project_workspaces(project_id)?;
        let global_excludes = global_excludes_path();
        let mut entries = Vec::new();
        let mut scanned = 0usize;
        let mut truncated = false;
        for workspace in workspaces {
            if entries.len() >= MAX_QUICK_OPEN_FILES || scanned >= MAX_WALK_FILES {
                truncated = true;
                break;
            }
            let root_id = workspace.root_id().to_owned();
            let rules = IgnoreRules::load(workspace.root(), true, global_excludes.as_deref());
            let root_chain = rules.enter(
                &FolderChain::default(),
                "",
                RuleFiles::probe(workspace.root()),
            );
            let root_trunc = match walk_files_bounded(
                workspace.root(),
                "",
                &rules,
                &root_chain,
                &mut scanned,
                &mut |rel, _| {
                    if entries.len() >= MAX_QUICK_OPEN_FILES {
                        return ControlFlow::Break(true);
                    }
                    let name = rel.rsplit('/').next().unwrap_or(rel).to_owned();
                    entries.push(WorkspaceEntry {
                        name,
                        resource: ResourceRef {
                            root_id: root_id.clone(),
                            relative_path: rel.to_owned(),
                        },
                        kind: "file".into(),
                        byte_len: None,
                        ignored: false,
                    });
                    ControlFlow::Continue(())
                },
            ) {
                ControlFlow::Break(t) => t,
                ControlFlow::Continue(t) => t,
            };
            truncated |= root_trunc;
        }
        Ok((entries, truncated))
    }

    fn project_workspaces(&self, project_id: &str) -> AppResult<Vec<Workspace>> {
        let roots = self.inner.database.root_records(project_id)?;
        if roots.is_empty() {
            return Err(AppError::InvalidRequest("project has no roots".into()));
        }
        let mut out = Vec::with_capacity(roots.len());
        for root in roots {
            if let Ok(ws) = Workspace::open(project_id, &root.id, Path::new(&root.absolute_path)) {
                out.push(ws);
            }
        }
        if out.is_empty() {
            return Err(AppError::InvalidRequest(
                "no project roots are accessible".into(),
            ));
        }
        Ok(out)
    }
}

enum LineMatcher {
    AsciiSubstr(Vec<u8>),
    SubstrLower(String),
    Replacer(Box<Replacer>),
}

impl LineMatcher {
    fn matches(&self, line: &str) -> bool {
        match self {
            Self::AsciiSubstr(needle) => {
                let hay = line.as_bytes();
                let n = needle.len();
                n == 0
                    || (hay.len() >= n
                        && hay.windows(n).any(|w| {
                            w.iter()
                                .zip(needle)
                                .all(|(a, b)| a.to_ascii_lowercase() == *b)
                        }))
            }
            Self::SubstrLower(needle) => line.to_lowercase().contains(needle),
            Self::Replacer(rep) => rep
                .replace(line, None, 0, line.len().saturating_add(16))
                .is_ok_and(|res| res.count > 0),
        }
    }
}

/// S-020: skips binary files via a 1 KiB NUL-byte peek before allocating the full UTF-8 buffer.
fn read_searchable_text(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len == 0 || len > 2 * 1024 * 1024 {
        return None;
    }
    let mut head = [0u8; 1024];
    let n = f.read(&mut head).ok()?;
    if head[..n].contains(&0) {
        return None;
    }
    let mut bytes = Vec::with_capacity(len as usize);
    bytes.extend_from_slice(&head[..n]);
    f.read_to_end(&mut bytes).ok()?;
    String::from_utf8(bytes).ok()
}

fn walk_files_bounded(
    dir: &Path,
    prefix: &str,
    rules: &IgnoreRules,
    chain: &FolderChain,
    scanned: &mut usize,
    visit: &mut impl FnMut(&str, &Path) -> ControlFlow<bool>,
) -> ControlFlow<bool, bool> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return ControlFlow::Continue(true);
    };
    let mut truncated = false;
    for entry in entries {
        let Ok(entry) = entry else {
            return ControlFlow::Continue(true);
        };
        if *scanned >= MAX_WALK_FILES {
            return ControlFlow::Break(true);
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if matches!(
            name_str,
            ".git" | "node_modules" | "dist" | "build" | ".next" | ".turbo"
        ) || (prefix.is_empty() && name_str == "target")
        {
            continue;
        }
        let full = entry.path();
        let rel = if prefix.is_empty() {
            name_str.to_owned()
        } else {
            format!("{prefix}/{name_str}")
        };
        let Ok(ft) = entry.file_type() else {
            truncated = true;
            continue;
        };
        let is_dir = ft.is_dir();
        if rules.is_ignored(chain, &rel, is_dir) {
            continue;
        }
        *scanned += 1;
        if is_dir {
            let child_chain = rules.enter(chain, &rel, RuleFiles::probe(&full));
            match walk_files_bounded(&full, &rel, rules, &child_chain, scanned, visit) {
                ControlFlow::Break(t) => return ControlFlow::Break(t || truncated),
                ControlFlow::Continue(t) => truncated |= t,
            }
        } else if ft.is_file()
            && let ControlFlow::Break(t) = visit(&rel, &full)
        {
            return ControlFlow::Break(t || truncated);
        }
    }
    ControlFlow::Continue(truncated)
}
