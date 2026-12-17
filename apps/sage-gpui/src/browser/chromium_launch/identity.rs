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

/// Minimal UA-only override stripping `HeadlessChrome/` with no hardcoded brands list (`W53-P3-5`).
pub(in crate::browser) fn fallback_ua_override(version_info: &Value) -> Option<Value> {
    let ua = version_info["userAgent"]
        .as_str()
        .filter(|s| !s.is_empty())?
        .replace("HeadlessChrome/", "Chrome/");
    Some(json!({ "userAgent": ua }))
}

/// Probes `navigator.userAgentData.getHighEntropyValues` on an explicit `chrome://version` target
/// under bounded per-call timeouts (working identically on Chrome and Edge without URL-prefix
/// scanning), closing it afterwards and falling back to a UA-only override on miss (`W53-P2-3`).
pub(in crate::browser) fn probe_startup_identity(bus: &CdpPipeBus, version_info: &Value) -> Value {
    let params = json!({
        "expression": HIGH_ENTROPY_HINTS_JS,
        "awaitPromise": true,
        "returnByValue": true,
    });
    let deadline = Instant::now() + Duration::from_millis(2500);
    let created_tid = deadline
        .checked_duration_since(Instant::now())
        .and_then(|rem| {
            bus.send_command_timeout(
                None,
                "Target.createTarget",
                json!({ "url": "chrome://version" }),
                rem,
            )
            .ok()
        })
        .and_then(|c| {
            c["targetId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        });
    let mut probed = None;
    if let Some(tid) = created_tid.as_deref()
        && let Some(rem) = deadline.checked_duration_since(Instant::now())
        && let Ok(sid) = bus.attach_target_id_timeout(tid, rem)
    {
        while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
            if let Ok(v) =
                bus.send_command_timeout(Some(&sid), "Runtime.evaluate", params.clone(), rem)
                && let Some(id) =
                    build_identity_from_high_entropy(version_info, &v["result"]["value"])
            {
                probed = Some(id);
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        bus.unregister_session(&sid);
    }
    if let Some(tid) = created_tid {
        let _ = bus.send_command_async(None, "Target.closeTarget", json!({ "targetId": tid }));
    }
    probed.unwrap_or_else(|| {
        tracing::warn!(
            "Chromium client identity probe returned no high-entropy brands; using UA-only fallback"
        );
        fallback_ua_override(version_info).unwrap_or_else(|| json!({}))
    })
}
