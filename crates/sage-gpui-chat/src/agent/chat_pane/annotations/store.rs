use gpui::{App, Entity};
use sage_core::artifacts::{
    ArtifactAnnotation, CreateAnnotationInput, SpatialAnchor, format_anchor_badge,
};
use sage_core::text::counted;

use sage_gpui_core::state::citation_format::{
    sanitize_multiline_bounded, sanitize_single_line_bounded,
};
use sage_gpui_core::state::{DRAFT_CHAT_KEY, WorkbenchState};

const MAX_NOTES_PER_ARTIFACT: usize = 64;
const MAX_QUOTE_BYTES: usize = 1024;
const MAX_ANCHOR_BYTES: usize = 256;
const MAX_COMMENT_BYTES: usize = 2048;

#[derive(Debug, Clone, Default)]
pub struct AnnotationStore {
    notes: Vec<ArtifactAnnotation>,
    last_number: u64,
}

impl AnnotationStore {
    pub fn from_saved(notes: &[ArtifactAnnotation]) -> Self {
        let numbers = notes
            .iter()
            .filter_map(|note| note.id.strip_prefix("ann-")?.parse().ok());
        Self {
            last_number: numbers.max().unwrap_or(0).max(notes.len() as u64),
            notes: notes.to_vec(),
        }
    }

    /// Replaces only the saved annotations belonging to `artifact_id`, preserving other
    /// hydrated artifacts' annotations when switching tabs under on-demand hydration (`#1386`).
    pub fn replace_for_artifact(&mut self, artifact_id: &str, notes: &[ArtifactAnnotation]) {
        self.notes.retain(|note| note.artifact_id != artifact_id);
        self.notes.extend(notes.iter().cloned());
        let max_num = self
            .notes
            .iter()
            .filter_map(|note| note.id.strip_prefix("ann-")?.parse().ok())
            .max()
            .unwrap_or(0);
        self.last_number = self.last_number.max(max_num).max(self.notes.len() as u64);
    }

    pub fn add(
        &mut self,
        mut note: CreateAnnotationInput,
    ) -> Result<CreateAnnotationInput, &'static str> {
        note.quote = sanitize_multiline_bounded(&note.quote, MAX_QUOTE_BYTES);
        if note.quote.trim().is_empty() {
            return Err("Select text to annotate first.");
        }
        note.comment = sanitize_multiline_bounded(&note.comment, MAX_COMMENT_BYTES);
        if note.comment.trim().is_empty() {
            return Err("Enter or dictate a comment before saving.");
        }
        if self.of(&note.artifact_id).count() >= MAX_NOTES_PER_ARTIFACT {
            return Err("Annotation limit reached for this item (max 64).");
        }
        note.anchor = sanitize_single_line_bounded(&note.anchor, MAX_ANCHOR_BYTES);
        self.last_number = self.last_number.saturating_add(1);
        note.id = format!("ann-{}", self.last_number);
        let anchor_kind = note
            .anchor_kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("text")
            .to_owned();
        note.anchor_kind = Some(anchor_kind.clone());
        let kept = note.clone();
        self.notes.push(ArtifactAnnotation {
            id: kept.id,
            project_id: kept.project_id,
            chat_id: kept.chat_id,
            artifact_id: kept.artifact_id,
            version: kept.version.unwrap_or(1),
            quote: kept.quote,
            anchor: kept.anchor,
            anchor_kind,
            anchor_json: kept.anchor_json,
            comment: kept.comment,
            resolved: false,
            created_at: kept.now_ms,
            resolved_at: None,
        });
        Ok(note)
    }

    fn of(&self, artifact_id: &str) -> impl Iterator<Item = &ArtifactAnnotation> {
        self.notes
            .iter()
            .filter(move |note| note.artifact_id == artifact_id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut ArtifactAnnotation> {
        self.notes.iter_mut().find(|note| note.id == id)
    }

    pub fn get(&self, id: &str) -> Option<&ArtifactAnnotation> {
        self.notes.iter().find(|note| note.id == id)
    }

    pub fn toggle_resolved(&mut self, id: &str) -> Option<bool> {
        let note = self.get_mut(id)?;
        note.resolved = !note.resolved;
        Some(note.resolved)
    }

    pub fn edit_comment(
        &mut self,
        id: &str,
        comment: &str,
    ) -> Result<Option<&ArtifactAnnotation>, &'static str> {
        let comment = sanitize_multiline_bounded(comment, MAX_COMMENT_BYTES);
        if comment.trim().is_empty() {
            return Err("Comment cannot be empty.");
        }
        Ok(self.get_mut(id).map(|note| {
            note.comment = comment;
            &*note
        }))
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.notes.len();
        self.notes.retain(|note| note.id != id);
        self.notes.len() != before
    }

    pub fn notes_for(&self, artifact_id: &str) -> Vec<ArtifactAnnotation> {
        let mut notes: Vec<_> = self.of(artifact_id).cloned().collect();
        notes.sort_by_key(|note| (note.resolved, note.created_at));
        notes
    }

    pub fn open_notes_for(&self, artifact_id: &str) -> Vec<ArtifactAnnotation> {
        let mut notes = self.notes_for(artifact_id);
        notes.retain(|note| !note.resolved);
        notes
    }

    pub fn open_count_for(&self, artifact_id: &str) -> usize {
        self.of(artifact_id).filter(|note| !note.resolved).count()
    }
}

fn title_or_artifact(title: &str) -> &str {
    match title.trim() {
        "" => "Artifact",
        title => title,
    }
}

pub fn compose_annotations_feedback(
    title: &str,
    artifact_id: Option<&str>,
    notes: &[ArtifactAnnotation],
) -> Option<String> {
    let open: Vec<_> = notes.iter().filter(|note| !note.resolved).collect();
    if open.is_empty() {
        return None;
    }
    let title = title_or_artifact(title);
    let count = counted(open.len(), "open annotation");
    let max_ver = open.iter().map(|n| n.version).max().unwrap_or(1).max(1);
    let ids = open
        .iter()
        .map(|n| format!("\"{}\"", n.id))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = if let Some(id) = artifact_id {
        format!("Review feedback on \"{title}\" (artifact_id=\"{id}\", v{max_ver}, {count}):\n")
    } else {
        format!("Review feedback on \"{title}\" ({count}):\n")
    };
    for (idx, note) in open.into_iter().enumerate() {
        let badge = format_anchor_badge(&note.anchor);
        let (anchor, version) = (badge.trim(), format!("v{}", note.version));
        let spatial = SpatialAnchor::parse(&note.anchor_kind, note.anchor_json.as_deref());
        let spatial_label = spatial.map(|s| format!("{} {}", s.kind_str(), s.format_label()));
        let names_version = anchor
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == version);
        let place = [
            (!names_version).then_some(version),
            spatial_label.or_else(|| (!anchor.is_empty()).then(|| anchor.to_owned())),
            artifact_id.map(|_| format!("id={}", note.id)),
        ];
        let place = place.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        out.push_str(&format!("\n{}. [{place}]\n", idx + 1));
        for line in note.quote.trim().lines() {
            out.push_str(&format!("> {line}\n"));
        }
        out.push_str(&format!("Comment: {}\n", note.comment.trim()));
    }
    let tail = if let Some(id) = artifact_id {
        format!(
            "\nUpdate existing artifact artifact_id=\"{id}\" in place using sage_patch_artifact or sage_update_artifact and pass resolved_annotation_ids=[{ids}]. Do NOT create a new artifact."
        )
    } else {
        format!("\nPlease revise \"{title}\" to address these notes.")
    };
    out.push_str(&tail);
    Some(out)
}

pub fn stage_annotations_feedback_in_composer(
    state: &Entity<WorkbenchState>,
    artifact_id: &str,
    title: &str,
    open_count: usize,
    feedback: &str,
    cx: &mut App,
) -> bool {
    let (feedback, title) = (feedback.trim(), title_or_artifact(title));
    if feedback.is_empty() {
        return false;
    }
    let label = if open_count > 0 {
        format!("{title} ({})", counted(open_count, "comment"))
    } else {
        format!("{title} feedback")
    };
    let lines = feedback.lines().map(str::trim).filter(|l| !l.is_empty());
    let details = lines.take(6).map(str::to_owned).collect();
    let key = format!("art-feedback:{artifact_id}");
    state.update(cx, |s, cx| {
        let chat = s.active_chat_id.clone();
        let chat = chat.unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        s.upsert_deduped_context_chip(&chat, key, label, feedback.to_owned(), details, cx)
    })
}
