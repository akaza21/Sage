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
    let method = msg["method"].as_str().unwrap_or("");
    if !matches!(method, "Target.targetCreated" | "Target.targetInfoChanged") {
        return PopupTargetAction::Ignore;
    }
    let Some(info) = msg.pointer("/params/targetInfo") else {
        return PopupTargetAction::Ignore;
    };
    if info["type"].as_str() != Some("page") {
        return PopupTargetAction::Ignore;
    }
    let Some(tid) = info["targetId"].as_str().filter(|s| !s.is_empty()) else {
        return PopupTargetAction::Ignore;
    };
    if known_targets.contains(tid) {
        return PopupTargetAction::Ignore;
    }
    let url = info["url"].as_str().unwrap_or("");
    if let Some(opener_id) = info["openerId"].as_str().filter(|s| !s.is_empty()) {
        if known_targets.contains(opener_id) {
            return PopupTargetAction::Adopt {
                opener_id: opener_id.to_owned(),
                target_id: tid.to_owned(),
                url: url.to_owned(),
            };
        }
        return PopupTargetAction::Close(tid.to_owned());
    }
    let is_orphan_noopener = !creating_tab && !url.is_empty() && url != "about:blank";
    if is_orphan_noopener {
        PopupTargetAction::Close(tid.to_owned())
    } else {
        PopupTargetAction::Ignore
    }
}
