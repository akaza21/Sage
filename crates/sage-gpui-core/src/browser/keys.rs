//! Commands of a browser tab, and the key contexts they work in.

use gpui::{Context, InteractiveElement, actions};

use super::BrowserPane;
use super::warm_start::EngineSurface;
use crate::shell_shared::keybindings::{NavigateBack, NavigateForward};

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
        BrowserToggleConsole,
        BrowserZoomIn,
        BrowserZoomOut,
        BrowserResetZoom
    ]
);

pub(super) fn with_page_commands<E: InteractiveElement>(pane: E, cx: &Context<BrowserPane>) -> E {
    pane.on_action(cx.listener(|this, _: &BrowserZoomIn, _, cx| this.adjust_zoom(25, cx)))
        .on_action(cx.listener(|this, _: &BrowserZoomOut, _, cx| this.adjust_zoom(-25, cx)))
        .on_action(cx.listener(|this, _: &BrowserResetZoom, _, cx| this.reset_zoom(cx)))
        .on_action(cx.listener(|this, _: &NavigateBack, _, cx| {
            if matches!(this.surface, EngineSurface::Idle) {
                cx.propagate();
            } else {
                this.go_back(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &NavigateForward, _, cx| {
            if matches!(this.surface, EngineSurface::Idle) {
                cx.propagate();
            } else {
                this.go_forward(cx);
            }
        }))
}
