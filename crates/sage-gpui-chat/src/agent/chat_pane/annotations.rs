pub mod composer;
pub mod popover;
pub mod store;
pub use sage_gpui_core::agent_shared::marks;
use sage_gpui_core::agent_shared::quote_places;

pub use self::composer::{AnnotationComposerCallbacks, AnnotationComposerView, comment_card};
pub use self::marks::ScopedAnnotationMarks;
pub use self::popover::{pane_size, point_in_pane, render_selection_popover};
pub(crate) use self::quote_places::places_in_parts;
pub use self::store::{
    AnnotationStore, compose_annotations_feedback, stage_annotations_feedback_in_composer,
};

pub const SELECT_TEXT_COMMENT_HINT: &str = "Highlight text to add a comment or dictate feedback.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionSource {
    ArtifactPreview,
    ChatTranscript,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextSelectionAnchor {
    pub source: SelectionSource,
    pub target_id: String,
    pub quote: String,
    pub anchor_label: String,
    pub anchor_x: f32,
    pub anchor_y: f32,
}
