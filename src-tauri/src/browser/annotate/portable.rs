//! Portable Webview::eval-backed InspectOverlay adapter for non-Windows hosts
//! where Chromium DevTools Protocol is absent.

use tauri::{Manager, Webview};

use super::{InspectOverlay, PortableOverlay, UNAVAILABLE_REASON, selection::Selection};
use crate::browser::platform::{self, BrowserPlatformBridge};

impl PortableOverlay<'_> {
    fn webview(&self, label: &str) -> Result<Webview, String> {
        self.0
            .webview_for_tab(label)
            .ok_or("browser tab unavailable".into())
    }
}

impl InspectOverlay for PortableOverlay<'_> {
    fn start(&self, label: &str) -> Result<(), String> {
        let webview = self.webview(label)?;
        platform::bridge().eval_annotate_overlay(&webview, true)
    }

    fn stop(&self, label: &str, closing: bool) -> Result<(), String> {
        if closing {
            return Ok(());
        }
        let webview = self.webview(label)?;
        platform::bridge().eval_annotate_overlay(&webview, false)
    }

    fn pick(&self, _: &str, _: u64, _: Option<&str>, _: &dyn Fn()) -> Result<Selection, String> {
        Err(UNAVAILABLE_REASON
            .unwrap_or("element picking requires CDP bridge")
            .into())
    }

    fn release(&self, label: &str, reveal: bool, resume: bool) -> Result<(), String> {
        let webview = self.webview(label)?;
        if reveal {
            let _ = webview.show();
        }
        if resume {
            platform::bridge().eval_annotate_overlay(&webview, true)?;
        }
        Ok(())
    }

    fn focus(&self, label: &str, page: bool) -> Result<(), String> {
        if page {
            return self.webview(label)?.set_focus().map_err(|e| e.to_string());
        }
        self.1
            .get_webview("main")
            .ok_or("browser annotate unavailable")?
            .set_focus()
            .map_err(|e| e.to_string())
    }

    fn clear_outline(&self, label: &str) -> Result<(), String> {
        let webview = self.webview(label)?;
        platform::bridge().clear_annotate_outline(&webview)
    }
}
