//! Consistent Chromium client-hint identity derived directly from Chromium's own
//! `Browser.getVersion` + `navigator.userAgentData.getHighEntropyValues` (`Scope Cut 3`, `W50-P2-3`).

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::cdp_pipe::CdpPipeBus;

const HIGH_ENTROPY_HINTS_JS: &str = "navigator.userAgentData \
  ? navigator.userAgentData.getHighEntropyValues([\
      'architecture','bitness','fullVersionList','model','platform','platformVersion','wow64'\
    ]).then((v) => ({ brands: navigator.userAgentData.brands || [], mobile: !!navigator.userAgentData.mobile, ...v })) \
  : null";

fn replace_headless_brand(list: &Value) -> Vec<Value> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let brand = item["brand"].as_str()?;
            let version = item["version"].as_str()?;
            let normalized = if brand.eq_ignore_ascii_case("HeadlessChrome") {
                "Google Chrome"
            } else {
                brand
            };
            Some(json!({ "brand": normalized, "version": version }))
        })
        .collect()
}

/// Builds one `Network.setUserAgentOverride` payload from Chromium's real `getHighEntropyValues`
/// output, swapping only `"HeadlessChrome"` -> `"Google Chrome"`.
fn build_identity_from_high_entropy(version_info: &Value, hev: &Value) -> Option<Value> {
    let ua = version_info["userAgent"]
        .as_str()
        .filter(|s| !s.is_empty())?
        .replace("HeadlessChrome/", "Chrome/");
    let brands = replace_headless_brand(&hev["brands"]);
    let full_list = replace_headless_brand(&hev["fullVersionList"]);
    if brands.is_empty() || full_list.is_empty() {
        return None;
    }
    let full_version = version_info["product"]
        .as_str()
        .and_then(|p| p.split('/').nth(1))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    Some(json!({
        "userAgent": ua,
        "userAgentMetadata": {
            "brands": brands,
            "fullVersionList": full_list,
            "fullVersion": full_version,
            "platform": hev["platform"].as_str().unwrap_or(""),
            "platformVersion": hev["platformVersion"].as_str().unwrap_or(""),
            "architecture": hev["architecture"].as_str().unwrap_or(""),
            "model": hev["model"].as_str().unwrap_or(""),
            "mobile": hev["mobile"].as_bool().unwrap_or(false),
            "bitness": hev["bitness"].as_str().unwrap_or(""),
            "wow64": hev["wow64"].as_bool().unwrap_or(false)
        }
    }))
}

/// Probes `navigator.userAgentData.getHighEntropyValues` on `chrome://version` under bounded
/// per-call timeouts, retrying once with an explicit `chrome://version` target if needed, and
/// failing closed (`Err`) so we never run with `HeadlessChrome` defaults (`PP1`, `W52-P2-1`).
pub(in crate::browser) fn probe_startup_identity(
    bus: &CdpPipeBus,
    version_info: &Value,
) -> Result<Value, String> {
    let params = json!({
        "expression": HIGH_ENTROPY_HINTS_JS,
        "awaitPromise": true,
        "returnByValue": true,
    });
    for attempt in 0..2 {
        let deadline = Instant::now() + Duration::from_millis(2500);
        let mut sid = if attempt == 1
            && let Some(rem) = deadline.checked_duration_since(Instant::now())
            && let Ok(c) = bus.send_command_timeout(
                None,
                "Target.createTarget",
                json!({ "url": "chrome://version" }),
                rem,
            )
            && let Some(tid) = c["targetId"].as_str().filter(|s| !s.is_empty())
            && let Some(rem) = deadline.checked_duration_since(Instant::now())
        {
            bus.attach_target_id_timeout(tid, rem).ok()
        } else {
            None
        };
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            if sid.is_none() {
                sid = bus
                    .attach_page_target_timeout(Some("chrome://version"), rem)
                    .ok()
                    .flatten();
            }
            if let Some(s) = sid.as_deref()
                && let Some(rem) = deadline.checked_duration_since(Instant::now())
                && let Ok(v) =
                    bus.send_command_timeout(Some(s), "Runtime.evaluate", params.clone(), rem)
                && let Some(id) =
                    build_identity_from_high_entropy(version_info, &v["result"]["value"])
            {
                bus.unregister_session(s);
                return Ok(id);
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        if let Some(s) = sid.as_deref() {
            bus.unregister_session(s);
        }
    }
    Err("Chromium client identity probe returned no high-entropy brands.".to_owned())
}
