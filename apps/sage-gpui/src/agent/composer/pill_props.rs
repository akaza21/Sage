use gpui::SharedString;
use sage_domain::harness::HarnessDefinition;

use super::ComposerView;
use super::busy_send::BusySend;
use crate::state::{ComposerAttachment, ComposerContextChip, WorkbenchState};

pub(super) struct PillProps<'a> {
    pub view: &'a ComposerView,
    pub workbench: &'a WorkbenchState,
    pub chat_key: &'a str,
    pub narrow: bool,
    pub active_turn: bool,
    pub dictating: bool,
    pub dictate_label: SharedString,
    pub draft_text: &'a str,
    pub has_content: bool,
    pub busy_send: Option<BusySend>,
    pub send_ok: bool,
    pub disabled_reason: Option<String>,
    pub harness_status: Option<String>,
    pub harness: Option<&'a HarnessDefinition>,
    pub model_name: String,
    pub effort_label: Option<String>,
    pub context_pct: Option<u32>,
    pub attachments: &'a [ComposerAttachment],
    pub chips: &'a [ComposerContextChip],
}
