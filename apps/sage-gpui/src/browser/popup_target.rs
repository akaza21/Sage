//! Popup target adoption classifier (`EE6`, pure leaf module).
//!
//! When a live tab opens a popup (`window.open`, OAuth sign-in), Chromium creates a new page
//! target carrying `openerId` pointing to the opener's `targetId`. Instead of closing that
//! target and losing `window.opener`, we adopt the live target as a new browser tab placed
//! immediately next to the opener while closing unknown-opener and orphan `noopener` targets.

use std::collections::HashSet;

use serde_json::Value;

/// Action decided by the shared Chromium host's `Target.setDiscoverTargets` listener (`EE6`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopupTargetAction {
    /// Adopt a popup opened by a known live Sage tab, keeping `window.opener` intact.
    Adopt {
        opener_id: String,
        target_id: String,
        url: String,
    },
    /// Close an unowned popup or orphan `noopener` target so hidden pages never leak.
    Close(String),
    Ignore,
}

/// Pure classifier for `Target.targetCreated` / `Target.targetInfoChanged` events (`EE6`).
pub fn classify_popup_target(
    msg: &Value,
    known_targets: &HashSet<String>,
    creating_tab: bool,
) -> PopupTargetAction {
    let info = &msg["params"]["targetInfo"];
    let text = |key: &str| info[key].as_str().filter(|s| !s.is_empty());
    let announced = matches!(
        msg["method"].as_str(),
        Some("Target.targetCreated" | "Target.targetInfoChanged")
    );
    let Some(target_id) = text("targetId")
        .filter(|id| announced && text("type") == Some("page") && !known_targets.contains(*id))
    else {
        return PopupTargetAction::Ignore;
    };
    let url = text("url").unwrap_or_default();
    match text("openerId") {
        Some(opener_id) if known_targets.contains(opener_id) => PopupTargetAction::Adopt {
            opener_id: opener_id.to_owned(),
            target_id: target_id.to_owned(),
            url: url.to_owned(),
        },
        None if creating_tab || matches!(url, "" | "about:blank") => PopupTargetAction::Ignore,
        _ => PopupTargetAction::Close(target_id.to_owned()),
    }
}
