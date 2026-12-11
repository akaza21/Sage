//! Harness-agnostic editable artifact state, diffing, inline review comments, and pure helpers.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::Path;

use gpui::{Entity, Task};
use gpui_component::input::{InputState, TextareaState};
use similar::{ChangeTag, TextDiff};

pub(super) const MAX_COMMENTS: usize = 32;
pub(super) const MAX_DRAFTS: usize = 16;
pub(super) const MAX_DIFF_DISPLAY_LINES: usize = 600;
pub(super) const DRAFT_CAP_ERR: &str =
    "Too many unsent artifact drafts (max 16). Send or reset one first.";
const MAX_PATH_LEN: usize = 200;
const MAX_QUOTE_CHARS: usize = 80;

pub(super) type DraftKey = (String, String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ArtifactViewMode {
    #[default]
    Preview,
    Edit,
    Diff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CommentSide {
    New,
    Old,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SaveOutcome {
    Written,
    AlreadyExists,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ArtifactComment {
    pub(super) id: u64,
    pub(super) side: CommentSide,
    /// `0` denotes a general artifact note; `1..` denotes a 1-based line number.
    pub(super) line: usize,
    pub(super) quote: String,
    pub(super) body: String,
}

#[derive(Debug, Clone)]
pub(super) struct ArtifactDraft {
    pub(super) source_markdown: String,
    pub(super) original: String,
    pub(super) edited: String,
    pub(super) comments: Vec<ArtifactComment>,
}

impl ArtifactDraft {
    pub(super) fn is_dirty(&self) -> bool {
        self.edited != self.original
    }

    pub(super) fn has_feedback(&self) -> bool {
        self.is_dirty() || !self.comments.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiffRowKind {
    Context,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DiffRow {
    pub(super) kind: DiffRowKind,
    pub(super) old_line: Option<usize>,
    pub(super) new_line: Option<usize>,
    pub(super) text: String,
}

impl DiffRow {
    pub(super) fn comment_target(&self) -> (CommentSide, usize) {
        if self.kind == DiffRowKind::Removed {
            (CommentSide::Old, self.old_line.unwrap_or(1))
        } else {
            (
                CommentSide::New,
                self.new_line.or(self.old_line).unwrap_or(1),
            )
        }
    }
}

pub(super) struct ArtifactEditorState {
    pub(super) mode: ArtifactViewMode,
    pub(super) active_key: Option<DraftKey>,
    pub(super) drafts: HashMap<DraftKey, ArtifactDraft>,
    pub(super) draft_order: VecDeque<DraftKey>,
    pub(super) draft_cap_warned_key: Option<DraftKey>,
    pub(super) editor_input: Entity<TextareaState>,
    pub(super) comment_input: Entity<InputState>,
    pub(super) save_path_input: Entity<InputState>,
    pub(super) commenting_target: Option<(CommentSide, usize)>,
    pub(super) review_lines_open: bool,
    pub(super) save_form_open: bool,
    pub(super) pending_overwrite_path: Option<String>,
    pub(super) save_task: Option<Task<()>>,
    pub(super) next_comment_id: u64,
    pub(super) pending_sync_editor: Option<String>,
    pub(super) pending_sync_save_path: Option<String>,
    pub(super) suppress_editor_sync: bool,
    pub(super) focus_comment_pending: bool,
    pub(super) focus_save_pending: bool,
    pub(super) focus_editor_pending: bool,
}

impl ArtifactEditorState {
    pub(super) fn draft_for(&self, chat_id: &str, artifact_id: &str) -> Option<&ArtifactDraft> {
        self.drafts
            .get(&(chat_id.to_owned(), artifact_id.to_owned()))
    }

    pub(super) fn touch_draft_order(&mut self, key: &DraftKey) {
        if let Some(pos) = self.draft_order.iter().position(|k| k == key) {
            if let Some(existing) = self.draft_order.remove(pos) {
                self.draft_order.push_back(existing);
            }
        } else if self.drafts.contains_key(key) {
            self.draft_order.push_back(key.clone());
        }
    }

    pub(super) fn ensure_active_draft(
        &mut self,
        chat_id: &str,
        art_id: &str,
        markdown: &str,
        suggested_path: String,
    ) -> Result<(), &'static str> {
        let key = (chat_id.to_owned(), art_id.to_owned());
        let switched = self.active_key.as_ref() != Some(&key);
        let mut cap_err = None;
        if let Some(existing) = self.drafts.get_mut(&key) {
            if existing.source_markdown != markdown {
                let untouched =
                    !existing.is_dirty() && existing.original == existing.source_markdown;
                existing.source_markdown = markdown.to_owned();
                if untouched {
                    existing.original = markdown.to_owned();
                    existing.edited = markdown.to_owned();
                    if !switched {
                        self.pending_sync_editor = Some(markdown.to_owned());
                    }
                }
            }
            self.touch_draft_order(&key);
        } else if let Err(err) = evict_oldest_clean_draft(&mut self.drafts, &mut self.draft_order) {
            cap_err = Some(err);
        } else {
            let md = markdown.to_owned();
            self.draft_order.push_back(key.clone());
            self.drafts.insert(
                key.clone(),
                ArtifactDraft {
                    source_markdown: md.clone(),
                    original: md.clone(),
                    edited: md,
                    comments: Vec::new(),
                },
            );
        }
        if switched {
            let edited = self
                .drafts
                .get(&key)
                .map_or_else(|| markdown.to_owned(), |d| d.edited.clone());
            self.active_key = Some(key);
            self.commenting_target = None;
            self.save_form_open = false;
            self.pending_overwrite_path = None;
            self.pending_sync_editor = Some(edited);
            self.pending_sync_save_path = Some(suggested_path);
        }
        cap_err.map_or(Ok(()), Err)
    }

    pub(super) fn update_active_edited(&mut self, next: String) {
        if let Some(key) = self.active_key.clone()
            && let Some(draft) = self.drafts.get_mut(&key)
        {
            draft.edited = next;
            self.touch_draft_order(&key);
        }
    }
}

fn evict_oldest_clean_draft(
    drafts: &mut HashMap<DraftKey, ArtifactDraft>,
    order: &mut VecDeque<DraftKey>,
) -> Result<(), &'static str> {
    while drafts.len() >= MAX_DRAFTS {
        let Some(pos) = order
            .iter()
            .position(|k| drafts.get(k).is_none_or(|d| !d.has_feedback()))
        else {
            return Err(DRAFT_CAP_ERR);
        };
        if let Some(evicted) = order.remove(pos) {
            drafts.remove(&evicted);
        }
    }
    Ok(())
}

/// Computes a bounded line-by-line unified diff between original agent output and user edits.
pub(super) fn build_unified_diff(original: &str, edited: &str) -> Vec<DiffRow> {
    TextDiff::from_lines(original, edited)
        .iter_all_changes()
        .take(MAX_DIFF_DISPLAY_LINES)
        .map(|change| DiffRow {
            kind: match change.tag() {
                ChangeTag::Equal => DiffRowKind::Context,
                ChangeTag::Insert => DiffRowKind::Added,
                ChangeTag::Delete => DiffRowKind::Removed,
            },
            old_line: change.old_index().map(|i| i + 1),
            new_line: change.new_index().map(|i| i + 1),
            text: change.value().trim_end_matches(['\r', '\n']).to_owned(),
        })
        .collect()
}

pub(super) fn extract_comment_quote(
    original: &str,
    edited: &str,
    side: CommentSide,
    line: usize,
) -> String {
    let src = if side == CommentSide::Old {
        original
    } else {
        edited
    };
    line.checked_sub(1)
        .and_then(|i| src.lines().nth(i))
        .map(|l| clamp_quote(l.trim()))
        .unwrap_or_default()
}

fn markdown_fence_for(body: &str) -> String {
    let max_run = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(max_run.max(2) + 1)
}

/// Builds a crisp, harness-agnostic revision request containing edits and/or inline review notes.
pub(super) fn compose_revision_prompt(
    title: &str,
    kind: &str,
    original: &str,
    edited: &str,
    comments: &[ArtifactComment],
) -> Option<String> {
    let has_edits = edited != original;
    if !has_edits && comments.is_empty() {
        return None;
    }
    let mut out = format!("Revision feedback for {kind} \"{title}\":\n");
    if has_edits {
        let raw_udiff = TextDiff::from_lines(original, edited)
            .unified_diff()
            .context_radius(2)
            .header("original", "edited")
            .to_string();
        let mut lines: Vec<&str> = raw_udiff.lines().collect();
        let truncated = lines.len() > MAX_DIFF_DISPLAY_LINES;
        lines.truncate(MAX_DIFF_DISPLAY_LINES);
        let mut diff_body = lines.join("\n");
        if truncated {
            diff_body.push_str("\n... (diff truncated)");
        }
        let fence = markdown_fence_for(&diff_body);
        out.push_str(&format!(
            "\nDirect edits (unified diff):\n{fence}diff\n{diff_body}\n{fence}\n"
        ));
    }
    if !comments.is_empty() {
        out.push_str("\nInline review notes:\n");
        for (idx, c) in comments.iter().enumerate() {
            let n = idx + 1;
            if c.line == 0 {
                out.push_str(&format!("{n}. [General] {}\n", c.body));
                continue;
            }
            let tag = if c.side == CommentSide::Old {
                format!("[Removed L{}]", c.line)
            } else {
                format!("[L{}]", c.line)
            };
            let q = c.quote.replace('`', "'");
            let snippet = if q.is_empty() {
                String::new()
            } else {
                format!("`{q}` — ")
            };
            out.push_str(&format!("{n}. {tag} {snippet}{}\n", c.body));
        }
    }
    out.push_str("\nPlease update the artifact to incorporate this feedback.");
    Some(out)
}

/// Validates and normalizes a workspace-relative save path.
pub(super) fn validate_relative_artifact_path(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Enter a workspace-relative path (e.g. docs/plan.md).");
    }
    if trimmed.len() > MAX_PATH_LEN || trimmed.bytes().any(|b| b < 0x20) {
        return Err("Path is too long or contains invalid control characters.");
    }
    if trimmed.contains(':') {
        return Err("Path must not contain `:` (drive letters or alternate data streams).");
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') || Path::new(&normalized).is_absolute() {
        return Err("Path must be relative to the project root.");
    }
    if normalized.ends_with('/') {
        return Err("Path must include a file name.");
    }
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err("Path must not contain empty, `.`, or `..` segments.");
        }
        if seg.eq_ignore_ascii_case(".git") {
            return Err("Saving inside `.git/` is not permitted.");
        }
    }
    Ok(normalized)
}

pub(super) fn write_artifact_file(
    root: &Path,
    rel_path: &str,
    content: &str,
    overwrite: bool,
) -> Result<SaveOutcome, String> {
    let rel_path = validate_relative_artifact_path(rel_path)?;
    let canon_root = root
        .canonicalize()
        .map_err(|e| format!("Resolve workspace root failed: {e}"))?;
    let resolve_safe = |p: &Path| -> Result<std::path::PathBuf, String> {
        let c = p
            .canonicalize()
            .map_err(|e| format!("Resolve destination failed: {e}"))?;
        let rel = c
            .strip_prefix(&canon_root)
            .map_err(|_| "Destination escapes workspace root.".to_owned())?;
        if rel.components().any(|seg| {
            seg.as_os_str()
                .to_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(".git"))
        }) {
            return Err("Saving inside `.git/` is not permitted.".into());
        }
        Ok(c)
    };
    let (dirs, file_name) = rel_path.rsplit_once('/').unwrap_or(("", rel_path.as_str()));
    let mut cur = canon_root.clone();
    for dir in dirs.split('/').filter(|s| !s.is_empty()) {
        cur.push(dir);
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
                return Err("Destination parent is not a safe workspace directory.".into());
            }
            Ok(_) => {
                resolve_safe(&cur)?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                fs::create_dir(&cur).map_err(|e| format!("Create directory failed: {e}"))?;
            }
            Err(e) => return Err(format!("Inspect directory failed: {e}")),
        }
    }
    let target = resolve_safe(&cur)?.join(file_name);
    if let Ok(m) = fs::symlink_metadata(&target) {
        if m.file_type().is_symlink() || m.is_dir() {
            return Err("Refusing to overwrite symlink or directory.".into());
        }
        resolve_safe(&target)?;
    }
    if !overwrite {
        return match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(mut f) => f
                .write_all(content.as_bytes())
                .map(|()| SaveOutcome::Written)
                .map_err(|e| format!("Write failed: {e}")),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(SaveOutcome::AlreadyExists),
            Err(e) => Err(format!("Write failed: {e}")),
        };
    }
    fs::write(&target, content.as_bytes()).map_err(|e| format!("Write failed: {e}"))?;
    Ok(SaveOutcome::Written)
}

fn clamp_quote(line: &str) -> String {
    if line.chars().count() <= MAX_QUOTE_CHARS {
        line.to_owned()
    } else {
        let prefix: String = line.chars().take(MAX_QUOTE_CHARS - 1).collect();
        format!("{prefix}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_prompt_and_path_contracts() {
        let rows = build_unified_diff("a\nb\n", "a\nc\n");
        assert_eq!(rows.len(), 3);
        assert_eq!(
            (rows[1].kind, rows[1].comment_target()),
            (DiffRowKind::Removed, (CommentSide::Old, 2))
        );
        assert_eq!(
            (rows[2].kind, rows[2].comment_target()),
            (DiffRowKind::Added, (CommentSide::New, 2))
        );
        assert!(compose_revision_prompt("Plan", "Plan", "x", "x", &[]).is_none());

        // Removed-line quoting must come from original ("b"), NOT edited ("c").
        let old_quote = extract_comment_quote("a\nb\n", "a\nc\n", CommentSide::Old, 2);
        assert_eq!(old_quote, "b");
        let notes = [
            ArtifactComment {
                id: 1,
                side: CommentSide::Old,
                line: 2,
                quote: old_quote,
                body: "keep b".into(),
            },
            ArtifactComment {
                id: 2,
                side: CommentSide::New,
                line: 2,
                quote: extract_comment_quote("a\nb\n", "a\nc\n", CommentSide::New, 2),
                body: "rename c".into(),
            },
        ];
        let prompt = compose_revision_prompt("Plan", "Plan", "a\nb\n", "a\nc\n", &notes).unwrap();
        assert!(prompt.contains("```diff"));
        assert!(prompt.contains("[Removed L2] `b` — keep b"));
        assert!(!prompt.contains("[Removed L2] `c`"));
        assert!(prompt.contains("[L2] `c` — rename c"));

        // Dynamic fence grows beyond backtick runs inside the diff.
        let fenced = compose_revision_prompt(
            "Doc",
            "Doc",
            "```rust\nlet x = 1;\n```\n",
            "```rust\nlet x = 2;\n```\n",
            &[],
        )
        .unwrap();
        assert!(fenced.contains("````diff\n") && fenced.contains("\n````\n"));

        // Path validation rejects drive letters, Windows ADS, traversal, and .git.
        assert_eq!(
            validate_relative_artifact_path(r"docs\plan.md"),
            Ok("docs/plan.md".into())
        );
        for bad in [
            "",
            "/etc/passwd",
            r"C:\a.md",
            "a.md:stream",
            "../x.md",
            ".git/config",
            "docs/",
        ] {
            assert!(
                validate_relative_artifact_path(bad).is_err(),
                "expected err for {bad}"
            );
        }

        // write_artifact_file refuses silent overwrite and rejects .git.
        let root = std::env::temp_dir().join(format!(
            "sage-artifact-save-contract-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".git")).unwrap();
        assert_eq!(
            write_artifact_file(&root, "docs/plan.md", "v1", false),
            Ok(SaveOutcome::Written)
        );
        assert_eq!(
            write_artifact_file(&root, "docs/plan.md", "v2", false),
            Ok(SaveOutcome::AlreadyExists)
        );
        assert_eq!(fs::read_to_string(root.join("docs/plan.md")).unwrap(), "v1");
        assert_eq!(
            write_artifact_file(&root, "docs/plan.md", "v2", true),
            Ok(SaveOutcome::Written)
        );
        assert_eq!(fs::read_to_string(root.join("docs/plan.md")).unwrap(), "v2");
        assert!(write_artifact_file(&root, ".git/config", "bad", true).is_err());
        let _ = fs::remove_dir_all(&root);

        // Clean-only draft eviction preserves all dirty drafts when at capacity.
        let mut drafts = HashMap::new();
        let mut order = VecDeque::new();
        for i in 0..MAX_DRAFTS {
            let key = ("c".into(), format!("a{i}"));
            order.push_back(key.clone());
            drafts.insert(
                key,
                ArtifactDraft {
                    source_markdown: "orig".into(),
                    original: "orig".into(),
                    edited: if i == 1 {
                        "orig".into()
                    } else {
                        "dirty".into()
                    },
                    comments: Vec::new(),
                },
            );
        }
        assert!(evict_oldest_clean_draft(&mut drafts, &mut order).is_ok());
        assert!(!drafts.contains_key(&("c".into(), "a1".into())));
        assert!(drafts.contains_key(&("c".into(), "a0".into())));
        let dirty_key = ("c".into(), "a99".into());
        order.push_back(dirty_key.clone());
        drafts.insert(
            dirty_key,
            ArtifactDraft {
                source_markdown: "orig".into(),
                original: "orig".into(),
                edited: "dirty".into(),
                comments: Vec::new(),
            },
        );
        assert!(evict_oldest_clean_draft(&mut drafts, &mut order).is_err());
        assert_eq!(drafts.len(), MAX_DRAFTS);
    }
}
