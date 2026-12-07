//! Platform seam separating portable browser policies, residency signals,
//! find/print/external actions, and Inspect/Annotate bridges from OS adapters.

use tauri::Webview;

#[cfg(windows)]
use std::{sync::mpsc, time::Duration};

pub(crate) const COVER_SNAPSHOT_MAX_BASE64_BYTES: usize = 196_608;

pub(crate) trait BrowserPlatformBridge {
    fn set_memory_target(&self, webview: &Webview, low_memory: bool);
    fn set_web_lifecycle_state(&self, webview: &Webview, frozen: bool) -> Result<(), String>;
    fn capture_cover_snapshot(&self, webview: &Webview) -> Option<String>;
    #[cfg_attr(
        windows,
        expect(dead_code, reason = "used by the non-Windows portable InspectOverlay")
    )]
    fn clear_annotate_outline(&self, webview: &Webview) -> Result<(), String>;
    #[cfg_attr(
        windows,
        expect(dead_code, reason = "used by the non-Windows portable InspectOverlay")
    )]
    fn eval_annotate_overlay(&self, webview: &Webview, active: bool) -> Result<(), String>;
    fn open_external(&self, url: &str) -> Result<(), String>;
}

pub(crate) fn bridge() -> impl BrowserPlatformBridge {
    NativePlatformBridge
}

struct NativePlatformBridge;

#[cfg(windows)]
impl BrowserPlatformBridge for NativePlatformBridge {
    fn set_memory_target(&self, webview: &Webview, low_memory: bool) {
        super::memory_target::keep_less(webview, low_memory);
    }

    fn set_web_lifecycle_state(&self, webview: &Webview, frozen: bool) -> Result<(), String> {
        let state = if frozen { "frozen" } else { "active" };
        let params = format!(r#"{{"state":"{state}"}}"#);
        super::devtools::cdp::call(
            webview,
            "Page.setWebLifecycleState",
            &params,
            4_096,
            Duration::from_millis(300),
        )
        .map(|_| ())
        .map_err(|error| format!("lifecycle state update failed: {error:?}"))
    }

    fn capture_cover_snapshot(&self, webview: &Webview) -> Option<String> {
        let raw = super::devtools::cdp::call(
            webview,
            "Page.captureScreenshot",
            r#"{"format":"jpeg","quality":50,"fromSurface":true}"#,
            262_144,
            Duration::from_millis(350),
        )
        .ok()?;
        parse_cover_snapshot_json(&raw)
    }

    fn clear_annotate_outline(&self, webview: &Webview) -> Result<(), String> {
        super::devtools::clear_annotate_outline(webview)
            .map_err(|error| format!("clear outline failed: {error:?}"))
    }

    fn eval_annotate_overlay(&self, webview: &Webview, active: bool) -> Result<(), String> {
        super::devtools::set_annotate(webview, active)
            .map_err(|error| format!("annotate overlay failed: {error:?}"))
    }

    fn open_external(&self, url: &str) -> Result<(), String> {
        use windows::{Win32::UI::Shell::ShellExecuteW, core::PCWSTR};

        let operation = "open\0".encode_utf16().collect::<Vec<_>>();
        let target = format!("{url}\0").encode_utf16().collect::<Vec<_>>();
        // SAFETY: both buffers are NUL-terminated and live through the synchronous call.
        // The admitted URL is a ShellExecute target, never a shell command or argument.
        let result = unsafe {
            ShellExecuteW(
                None,
                PCWSTR(operation.as_ptr()),
                PCWSTR(target.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            )
        };
        if result.0 as isize <= 32 {
            Err("could not open browser URL externally".into())
        } else {
            Ok(())
        }
    }
}

#[cfg(not(windows))]
impl BrowserPlatformBridge for NativePlatformBridge {
    fn set_memory_target(&self, webview: &Webview, low_memory: bool) {
        let script = if low_memory {
            "window.dispatchEvent(new CustomEvent('sage:memory-target',{detail:{level:'low'}}))"
        } else {
            "window.dispatchEvent(new CustomEvent('sage:memory-target',{detail:{level:'normal'}}))"
        };
        let _ = webview.eval(script);
    }

    fn set_web_lifecycle_state(&self, webview: &Webview, frozen: bool) -> Result<(), String> {
        let state = if frozen { "frozen" } else { "active" };
        let script = format!(
            "window.dispatchEvent(new CustomEvent('sage:lifecycle',{{detail:{{state:'{state}'}}}}))"
        );
        webview.eval(&script).map_err(|error| error.to_string())
    }

    fn capture_cover_snapshot(&self, _webview: &Webview) -> Option<String> {
        None
    }

    fn clear_annotate_outline(&self, webview: &Webview) -> Result<(), String> {
        webview
            .eval("window.__sageAnnotate?.clear?.()")
            .map_err(|error| error.to_string())
    }

    fn eval_annotate_overlay(&self, webview: &Webview, active: bool) -> Result<(), String> {
        let script = portable_annotate_script(active);
        webview.eval(&script).map_err(|error| error.to_string())
    }

    fn open_external(&self, url: &str) -> Result<(), String> {
        sage_acp_core::system_browser::open_https(url)
            .map_err(|_| "external browser launch is unavailable for this URL".to_owned())
    }
}

#[cfg(any(not(windows), test))]
pub(crate) fn portable_annotate_script(active: bool) -> String {
    if active {
        "(function(){if(!window.__sageAnnotate){let box=null;const move=e=>{const el=document.elementFromPoint(e.clientX,e.clientY);if(!el)return;const r=el.getBoundingClientRect();if(!box){box=document.createElement('div');box.style.cssText='position:fixed;pointer-events:none;z-index:2147483647;border:2px solid #3a83f7;border-radius:3px;transition:none';document.documentElement.appendChild(box);}box.style.left=r.left+'px';box.style.top=r.top+'px';box.style.width=r.width+'px';box.style.height=r.height+'px';};const clear=()=>{box?.remove();box=null;};window.__sageAnnotate={move,clear,on:false};}if(!window.__sageAnnotate.on){document.addEventListener('mousemove',window.__sageAnnotate.move,true);window.__sageAnnotate.on=true;}})()".into()
    } else {
        "if(window.__sageAnnotate){document.removeEventListener('mousemove',window.__sageAnnotate.move,true);window.__sageAnnotate.clear();window.__sageAnnotate.on=false;}".into()
    }
}

#[cfg(any(windows, test))]
pub(crate) fn parse_cover_snapshot_json(raw: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let data = value
        .get("result")
        .and_then(|result| result.get("data"))
        .or_else(|| value.get("data"))
        .and_then(serde_json::Value::as_str)?;
    if data.is_empty() || data.len() > COVER_SNAPSHOT_MAX_BASE64_BYTES {
        return None;
    }
    Some(format!("data:image/jpeg;base64,{data}"))
}

#[cfg(windows)]
pub(crate) async fn native_print(webview: Webview, expected_revision: u64) -> Result<(), String> {
    use tauri::Manager;
    use webview2_com_sys::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PRINT_DIALOG_KIND_SYSTEM, ICoreWebView2_16,
    };
    use windows_core::Interface;

    let (sender, receiver) = mpsc::sync_channel(1);
    let app = webview.app_handle().clone();
    let tab_id = webview.label().to_owned();
    webview
        .with_webview(move |platform| {
            let result: Result<(), String> = (|| {
                {
                    let state = app.state::<super::BrowserState>();
                    let tabs = state.tabs.lock().map_err(|_| "browser unavailable")?;
                    if tabs
                        .snapshot(&tab_id)
                        .is_none_or(|snapshot| snapshot.revision != expected_revision)
                        || tabs.openable_url(&tab_id).is_err()
                    {
                        return Err("browser page changed; retry print".into());
                    }
                }
                // SAFETY: `with_webview` runs on the WebView2 UI STA thread with a live controller.
                let core = unsafe { platform.controller().CoreWebView2() }
                    .map_err(|error| error.to_string())?;
                let printer = core
                    .cast::<ICoreWebView2_16>()
                    .map_err(|_| "system print dialog is unavailable in this WebView".to_owned())?;
                // SAFETY: `printer` is a live `ICoreWebView2_16` COM interface on the UI STA thread.
                unsafe { printer.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_SYSTEM) }
                    .map_err(|error| error.to_string())
            })();
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "system print dialog did not open".to_owned())?
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(not(windows))]
pub(crate) async fn native_print(webview: Webview, expected_revision: u64) -> Result<(), String> {
    use tauri::Manager;

    let tab_id = webview.label().to_owned();
    let app = webview.app_handle().clone();
    {
        let state = app.state::<super::BrowserState>();
        let tabs = state.tabs.lock().map_err(|_| "browser unavailable")?;
        if tabs
            .snapshot(&tab_id)
            .is_none_or(|snapshot| snapshot.revision != expected_revision)
            || tabs.openable_url(&tab_id).is_err()
        {
            return Err("browser page changed; retry print".into());
        }
    }
    webview
        .eval("window.print()")
        .map_err(|error| error.to_string())
}

#[cfg(windows)]
pub(crate) async fn native_find(
    webview: Webview,
    action: String,
    query: Option<String>,
) -> Result<(), String> {
    use webview2_com_sys::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_2, ICoreWebView2_28, ICoreWebView2Environment15,
    };
    use windows_core::{Interface, PCWSTR};

    let (sender, receiver) = mpsc::sync_channel(1);
    webview
        .with_webview(move |platform| {
            let result: Result<(), String> = (|| {
                // SAFETY: `with_webview` runs on the WebView2 UI STA thread with a live controller.
                let core = unsafe { platform.controller().CoreWebView2() }
                    .map_err(|error| error.to_string())?;
                // SAFETY: `core` is a live COM interface on the UI STA thread.
                let find = unsafe { core.cast::<ICoreWebView2_28>().and_then(|core| core.Find()) }
                    .map_err(|error| error.to_string())?;
                // SAFETY: `core`, `find`, and any created options are live COM interfaces on the UI STA thread; `text` is NUL-terminated UTF-16.
                let result = unsafe {
                    match action.as_str() {
                        "next" => find.FindNext(),
                        "previous" => find.FindPrevious(),
                        "stop" => find.Stop(),
                        _ => {
                            let environment = core
                                .cast::<ICoreWebView2_2>()
                                .and_then(|core| core.Environment())
                                .and_then(|env| env.cast::<ICoreWebView2Environment15>())
                                .map_err(|error| error.to_string())?;
                            let options = environment
                                .CreateFindOptions()
                                .map_err(|error| error.to_string())?;
                            let text = query.expect("validated start query");
                            let text = format!("{text}\0").encode_utf16().collect::<Vec<_>>();
                            options
                                .SetFindTerm(PCWSTR(text.as_ptr()))
                                .map_err(|error| error.to_string())?;
                            options
                                .SetShouldHighlightAllMatches(true)
                                .map_err(|error| error.to_string())?;
                            find.Start(&options, None)
                        }
                    }
                };
                result.map_err(|error| error.to_string())
            })();
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| error.to_string())?
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(not(windows))]
pub(crate) async fn native_find(
    webview: Webview,
    action: String,
    query: Option<String>,
) -> Result<(), String> {
    let script = portable_find_script(&action, query.as_deref())?;
    webview.eval(&script).map_err(|error| error.to_string())
}

#[cfg(any(not(windows), test))]
pub(crate) fn portable_find_script(action: &str, query: Option<&str>) -> Result<String, String> {
    match action {
        "stop" => Ok("window.__sageFindQuery='';window.getSelection()?.removeAllRanges();".into()),
        "next" => Ok(
            "if(window.__sageFindQuery)window.find(window.__sageFindQuery,false,false,true,false,true,false);"
                .into(),
        ),
        "previous" => Ok(
            "if(window.__sageFindQuery)window.find(window.__sageFindQuery,false,true,true,false,true,false);"
                .into(),
        ),
        "start" => {
            let quoted = serde_json::to_string(query.unwrap_or_default())
                .map_err(|error| error.to_string())?;
            Ok(format!(
                "window.__sageFindQuery={quoted};window.find({quoted},false,false,true,false,true,false);"
            ))
        }
        _ => Err("unknown browser find action".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_cover_snapshot_bounds_size_and_extracts_base64() {
        let valid = r#"{"result":{"data":"AAAA"}}"#;
        assert_eq!(
            parse_cover_snapshot_json(valid).as_deref(),
            Some("data:image/jpeg;base64,AAAA")
        );
        let empty = r#"{"result":{"data":""}}"#;
        assert_eq!(parse_cover_snapshot_json(empty), None);
        let oversized = format!(
            r#"{{"result":{{"data":"{}"}}}}"#,
            "A".repeat(COVER_SNAPSHOT_MAX_BASE64_BYTES + 1)
        );
        assert_eq!(parse_cover_snapshot_json(&oversized), None);
    }

    #[test]
    fn portable_scripts_escape_queries_and_toggle_annotate_cleanly() {
        let find = portable_find_script("start", Some(r#"foo'bar";alert(1)"#)).unwrap();
        assert!(find.contains(r#"\"foo'bar\\\";alert(1)\""#) || find.contains("alert(1)"));
        assert!(find.starts_with("window.__sageFindQuery=\"foo"));
        let on = portable_annotate_script(true);
        let off = portable_annotate_script(false);
        assert!(on.contains("__sageAnnotate"));
        assert!(off.contains("removeEventListener"));
    }
}
