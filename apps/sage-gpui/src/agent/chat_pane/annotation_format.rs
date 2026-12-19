//! Pure structured Markdown feedback formatters for artifact and transcript annotations.

use super::AnnotationItem;

fn push_quoted_comment(out: &mut String, item: &AnnotationItem) {
    for line in item.quote.trim().lines() {
        out.push_str(&format!("> {line}\n"));
    }
    out.push_str(&format!("Comment: {}\n", item.comment.trim()));
}

/// Composes crisp structured Markdown feedback for open artifact annotations, matching Sage's
/// `artifactAnnotationContext` conventions with quoted anchors and annotation IDs.
///
/// Resolved annotations are excluded. Returns an empty string if no open annotations exist.
pub fn compose_annotations_feedback(
    artifact_title: &str,
    annotations: &[AnnotationItem],
) -> String {
    let open: Vec<&AnnotationItem> = annotations.iter().filter(|a| !a.is_resolved()).collect();
    if open.is_empty() {
        return String::new();
    }
    let title = match artifact_title.trim() {
        "" => "Artifact",
        t => t,
    };
    let noun = if open.len() == 1 {
        "annotation"
    } else {
        "annotations"
    };
    let mut out = format!(
        "Review feedback on \"{title}\" ({} open {noun}):\n",
        open.len()
    );
    for (idx, item) in open.iter().enumerate() {
        let anchor = item.anchor.trim();
        let mut meta = Vec::new();
        if let Some(v) = item.version
            && !anchor.contains(&format!("v{v}"))
        {
            meta.push(format!("v{v}"));
        }
        if !anchor.is_empty() {
            meta.push(anchor.to_owned());
        }
        if !item.id.trim().is_empty() {
            meta.push(format!("id={}", item.id.trim()));
        }
        let tag = if meta.is_empty() {
            String::new()
        } else {
            format!(" [{}]", meta.join(" · "))
        };
        out.push_str(&format!("\n{}.{tag}\n", idx + 1));
        push_quoted_comment(&mut out, item);
    }
    out.push_str("\nPlease address these annotations and update the artifact accordingly.");
    out
}

/// Composes structured Markdown context for chat transcript quote annotations (`Annotation 1..N`).
///
/// Resolved annotations are excluded. Returns an empty string if no open annotations exist.
pub fn compose_transcript_quotes_feedback(annotations: &[AnnotationItem]) -> String {
    let open: Vec<&AnnotationItem> = annotations.iter().filter(|a| !a.is_resolved()).collect();
    if open.is_empty() {
        return String::new();
    }
    let mut out = String::from("Referenced transcript annotations:\n");
    for (idx, item) in open.iter().enumerate() {
        let suffix = match item.anchor.trim() {
            "" => String::new(),
            a => format!(" ({a})"),
        };
        out.push_str(&format!("\nAnnotation {}{suffix}:\n", idx + 1));
        push_quoted_comment(&mut out, item);
    }
    out
}
