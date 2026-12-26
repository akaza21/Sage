use sage_core::limits::BROWSER_LIMITS;
use serde_json::{Value, json};

pub(super) const TOOLS: [&str; 9] = [
    "listSurfaces",
    "openTab",
    "navigate",
    "snapshotPage",
    "act",
    "waitFor",
    "screenshot",
    "readConsole",
    "readNetwork",
];

pub(super) fn tools(developer: bool) -> Vec<Value> {
    TOOLS.into_iter().chain(developer.then_some("cdp"))
        .map(|name| {
            let scope = json!({"type":"object","description":"Optional target: omit for attached tab, or set tabId (N from browser-N) or appId (from listSurfaces).","properties":{
                "tabId":{"type":"integer","minimum":1},
                "appId":{"type":"string","minLength":1,"maxLength":64}},
                "additionalProperties":false});
            let (fields, required) = match name {
                "listSurfaces" => (json!({
                    "includeChatTabs":{"type":"boolean","description":"Include chat tabs (default true)."},
                    "includePinnedApps":{"type":"boolean","description":"Include pinned apps (default true)."}
                }), vec![]),
                "openTab" | "navigate" => (json!({"url":{"type":"string","maxLength":BROWSER_LIMITS.url_bytes}}), vec!["url"]),
                "act" => (json!({"action":action_schema()}), vec!["action"]),
                "waitFor" => (json!({"condition":condition_schema(),"timeoutMs":{"type":"integer","minimum":1,"maximum":BROWSER_LIMITS.wait_timeout_ms}}), vec!["condition","timeoutMs"]),
                "screenshot" => (json!({"region":region_schema()}), vec![]),
                "readConsole" | "readNetwork" => (json!({"cursor":{"type":["integer","null"],"minimum":0},"limit":{"type":"integer","minimum":1,"maximum":BROWSER_LIMITS.diagnostic_entries}}), vec!["limit"]),
                "cdp" => (json!({"method":{"type":"string","enum":super::super::developer::allowed_methods()},"params":{"type":"object"}}), vec!["method"]),
                _ => (json!({}), vec![]),
            };
            let mut properties = fields.as_object().cloned().expect("schema object");
            if name != "openTab" && name != "listSurfaces" {
                properties.insert("scope".into(), scope);
            }
            let description = match name {
                "listSurfaces" => "List available chat browser tabs and authenticated sidebar Pinned Apps without waking dormant WebViews.",
                "openTab" => "Open a visible HTTP(S) browser tab when no tab is attached and no matching pinned app exists in listSurfaces. Returns tab metadata only; call snapshotPage afterward to read page text and handles.",
                "navigate" => "Navigate the target tab or interactive pinned app (same-origin only) to an HTTP(S) URL.",
                "snapshotPage" => "Capture bounded page text and interactive element handles from the target tab or pinned app.",
                "act" => "Act on a snapshotPage handle with flat action fields (action.kind, handle, ...). Needs interactive access on pinned apps.",
                "waitFor" => "Wait for text or an element handle on the target tab or pinned app.",
                "screenshot" => "Capture a bounded JPEG screenshot of the target tab or pinned app.",
                "readConsole" => "Read recent console messages from the target tab or pinned app.",
                "readNetwork" => "Read recent redacted network request metadata from the target tab or pinned app.",
                "cdp" => "Developer mode: run one allowlisted CDP method on this tab (approval required; params <=12 KiB, result <=256 KiB). Plain objects in Runtime.evaluate return a stub; select specific paths like app.state.count.",
                _ => "",
            };
            json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}})
        }).collect()
}

fn action_schema() -> Value {
    let handle = json!({"type":"string","maxLength":BROWSER_LIMITS.handle_bytes});
    json!({"description":"Flat action selected by kind using a snapshotPage handle.","examples":[
        {"kind":"click","handle":"h1"},
        {"kind":"fill","handle":"h1","value":"Ada"},
        {"kind":"key","handle":"h1","key":"A"},
        {"kind":"scroll","handle":"h1","deltaX":0,"deltaY":1}
    ],"oneOf":[
        {"type":"object","properties":{"kind":{"const":"click"},"handle":handle},"required":["kind","handle"],"additionalProperties":false},
        {"type":"object","properties":{"kind":{"const":"fill"},"handle":handle,"value":{"type":"string","maxLength":BROWSER_LIMITS.fill_bytes}},"required":["kind","handle","value"],"additionalProperties":false},
        {"type":"object","properties":{"kind":{"const":"key"},"handle":handle,"key":{"type":"string","maxLength":BROWSER_LIMITS.key_bytes}},"required":["kind","handle","key"],"additionalProperties":false},
        {"type":"object","properties":{"kind":{"const":"scroll"},"handle":handle,"deltaX":{"type":"integer","minimum":-BROWSER_LIMITS.scroll_delta,"maximum":BROWSER_LIMITS.scroll_delta},"deltaY":{"type":"integer","minimum":-BROWSER_LIMITS.scroll_delta,"maximum":BROWSER_LIMITS.scroll_delta}},"required":["kind","handle","deltaX","deltaY"],"additionalProperties":false}
    ]})
}

fn condition_schema() -> Value {
    json!({"oneOf":[
        {"type":"object","properties":{"kind":{"const":"handle"},"handle":{"type":"string","maxLength":BROWSER_LIMITS.handle_bytes}},"required":["kind","handle"],"additionalProperties":false},
        {"type":"object","properties":{"kind":{"const":"text"},"text":{"type":"string","maxLength":BROWSER_LIMITS.wait_text_bytes}},"required":["kind","text"],"additionalProperties":false}
    ]})
}

fn region_schema() -> Value {
    json!({"type":["object","null"],"properties":{
        "x":{"type":"integer","minimum":0},"y":{"type":"integer","minimum":0},
        "width":{"type":"integer","minimum":1,"maximum":BROWSER_LIMITS.screenshot_width},
        "height":{"type":"integer","minimum":1,"maximum":BROWSER_LIMITS.screenshot_height}
    },"required":["x","y","width","height"],"additionalProperties":false})
}
