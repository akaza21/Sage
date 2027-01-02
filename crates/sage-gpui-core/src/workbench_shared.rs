//! Small cross-layer workbench metadata, constants, and lightweight GPUI global hooks shared
//! across core, editor, chat, and shell without pulling in higher-layer views.

use std::time::Duration;

use gpui::{App, Global, Hsla, SharedString};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessBrand;

use crate::agent_shared::chat_brand::harness_of_binding;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub const EDITOR_CHAT_WIDTH: f32 = 340.0;
pub const MESSAGE_LIST_ID: &str = "message-list";
pub const AGES_CHANGE_AFTER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatSlot {
    Primary,
    Secondary,
    NewThread,
    Editor,
    /// Read-only host for the active right-pane Subagent tab (never owns a chat or composer).
    RightSubagent,
}

impl ChatSlot {
    pub const fn tag(self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Secondary => "secondary",
            Self::NewThread => "new-thread",
            Self::Editor => "editor",
            Self::RightSubagent => "subagent",
        }
    }

    pub fn is_on_screen(self, state: &WorkbenchState) -> bool {
        match self {
            Self::Editor => state.shows_editor_chat(),
            _ => state.window_mode == WorkbenchWindowMode::Agent,
        }
    }
}

pub fn brand_color(brand: Option<HarnessBrand>, palette: &SagePalette) -> Hsla {
    match brand {
        Some(HarnessBrand::Claude) => palette.brand_claude,
        Some(HarnessBrand::Codex) => palette.brand_codex,
        Some(HarnessBrand::Antigravity) => palette.brand_antigravity,
        Some(HarnessBrand::Pi) => palette.brand_pi,
        Some(HarnessBrand::OpenCode) => palette.accent,
        None => palette.text_muted,
    }
}

pub fn agent_name(state: &WorkbenchState, binding: &str) -> Option<SharedString> {
    let harness = harness_of_binding(binding, &state.harnesses)?;
    Some(harness.name.clone().into())
}

#[derive(Default)]
pub struct EditorLanguagesTabRequest {
    pub open_requested: bool,
}

impl Global for EditorLanguagesTabRequest {}

pub fn request_editor_languages_tab(cx: &mut App) {
    cx.default_global::<EditorLanguagesTabRequest>()
        .open_requested = true;
}

pub fn take_editor_languages_tab_request(cx: &mut App) -> bool {
    cx.has_global::<EditorLanguagesTabRequest>()
        && std::mem::take(&mut cx.global_mut::<EditorLanguagesTabRequest>().open_requested)
}
