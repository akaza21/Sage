//! Browser-scoped keyboard chord reservation (`BP-1`, `d5`).
//!
//! Checked before `BrowserPane::dispatch_key` forwards keystrokes to the live Chromium page so
//! `Ctrl+T` / `Cmd+T`, `Ctrl+W` / `Cmd+W` / `Ctrl+F4`, and `Ctrl+L` / `Cmd+L` / `Alt+D` / `F6`
//! always reach Sage's browser tab actions rather than being swallowed by the page.

use gpui::{KeyDownEvent, actions};

pub const BROWSER_TAB_KEY_CONTEXT: &str = "BrowserTab";
pub const BROWSER_PAGE_KEY_CONTEXT: &str = "BrowserPage";

actions!(
    sage_browser_keys,
    [
        BrowserNewTab,
        BrowserCloseTab,
        BrowserFocusAddressBar,
        BrowserFindInPage,
        BrowserToggleCommentMode,
        BrowserToggleConsole
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserChord {
    NewTab,
    CloseTab,
    FocusAddressBar,
    FindInPage,
    ToggleCommentMode,
    ToggleConsole,
}

/// Returns `Some(chord)` when `ev` is a reserved Sage browser shortcut that must NOT be
/// forwarded to the remote Chromium page.
pub fn reserved_browser_chord(ev: &KeyDownEvent) -> Option<BrowserChord> {
    let ks = &ev.keystroke;
    let m = &ks.modifiers;
    let primary = if cfg!(target_os = "macos") {
        m.platform && !m.control
    } else {
        m.control && !m.platform
    };
    if primary && !m.alt && !m.shift {
        if ks.key.eq_ignore_ascii_case("t") {
            return Some(BrowserChord::NewTab);
        }
        if ks.key.eq_ignore_ascii_case("w") {
            return Some(BrowserChord::CloseTab);
        }
        if ks.key.eq_ignore_ascii_case("l") {
            return Some(BrowserChord::FocusAddressBar);
        }
        if ks.key.eq_ignore_ascii_case("f") {
            return Some(BrowserChord::FindInPage);
        }
        if !cfg!(target_os = "macos") && ks.key.eq_ignore_ascii_case("f4") {
            return Some(BrowserChord::CloseTab);
        }
    }
    if primary && !m.alt && m.shift {
        if matches!(ks.key.as_str(), "." | ">") {
            return Some(BrowserChord::ToggleCommentMode);
        }
        if ks.key.eq_ignore_ascii_case("j") {
            return Some(BrowserChord::ToggleConsole);
        }
    }
    if !cfg!(target_os = "macos")
        && m.alt
        && !m.control
        && !m.platform
        && !m.shift
        && ks.key.eq_ignore_ascii_case("d")
    {
        return Some(BrowserChord::FocusAddressBar);
    }
    if !m.control && !m.platform && !m.alt && !m.shift {
        if ks.key.eq_ignore_ascii_case("f6") {
            return Some(BrowserChord::FocusAddressBar);
        }
        if ks.key.eq_ignore_ascii_case("f12") {
            return Some(BrowserChord::ToggleConsole);
        }
    }
    None
}
