use gpui::{App, Entity};
use sage_core::artifacts::{ArtifactAnnotation, CreateAnnotationInput};

use crate::state::citation_format::{sanitize_multiline_bounded, sanitize_single_line_bounded};
use crate::state::{DRAFT_CHAT_KEY, WorkbenchState};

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
        let kept = note.clone();
        self.notes.push(ArtifactAnnotation {
            id: kept.id,
            project_id: kept.project_id,
            chat_id: kept.chat_id,
            artifact_id: kept.artifact_id,
            version: kept.version.unwrap_or(1),
            quote: kept.quote,
            anchor: kept.anchor,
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

fn count_of(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

pub fn compose_annotations_feedback(title: &str, notes: &[ArtifactAnnotation]) -> Option<String> {
    let open: Vec<_> = notes.iter().filter(|note| !note.resolved).collect();
    if open.is_empty() {
        return None;
    }
    let mut out = format!(
        "Review feedback on \"{}\" ({}):\n",
        title_or_artifact(title),
        count_of(open.len(), "open annotation")
    );
    for (idx, note) in open.into_iter().enumerate() {
        let (anchor, version) = (note.anchor.trim(), format!("v{}", note.version));
        let names_version = anchor
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == version);
        let place = [
            (!names_version).then_some(version),
            (!anchor.is_empty()).then(|| anchor.to_owned()),
            Some(format!("id={}", note.id)),
        ];
        let place = place.into_iter().flatten().collect::<Vec<_>>().join(" · ");
        out.push_str(&format!("\n{}. [{place}]\n", idx + 1));
        for line in note.quote.trim().lines() {
            out.push_str(&format!("> {line}\n"));
        }
        out.push_str(&format!("Comment: {}\n", note.comment.trim()));
    }
    out.push_str("\nPlease address these annotations and update the artifact accordingly.");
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
        format!("{title} ({})", count_of(open_count, "comment"))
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
