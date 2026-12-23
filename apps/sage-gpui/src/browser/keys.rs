//! Commands of a browser tab, and the key contexts they work in.

use gpui::actions;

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
