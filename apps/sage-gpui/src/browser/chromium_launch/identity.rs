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

#[derive(Clone)]
pub(in crate::browser) struct ClientIdentity {
    pub ua_override: Value,
    pub worker_ch_headers: Value,
}

fn sf_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn replace_headless_brand(list: &Value) -> (Vec<Value>, String) {
    let mut out = Vec::new();
    let mut header = Vec::new();
    for item in list.as_array().into_iter().flatten() {
        let (Some(brand), Some(version)) = (item["brand"].as_str(), item["version"].as_str())
        else {
            continue;
        };
        let name = if brand.eq_ignore_ascii_case("HeadlessChrome") {
            "Google Chrome"
        } else {
            brand
        };
        out.push(json!({ "brand": name, "version": version }));
        header.push(format!("{};v={}", sf_quote(name), sf_quote(version)));
    }
    (out, header.join(", "))
}

/// Builds one client-identity payload from Chromium's real `getHighEntropyValues` output,
/// swapping only `"HeadlessChrome"` -> `"Google Chrome"`.
fn build_identity_from_high_entropy(version_info: &Value, hev: &Value) -> Option<ClientIdentity> {
    let ua = version_info["userAgent"]
        .as_str()
        .filter(|s| !s.is_empty())?
        .replace("HeadlessChrome/", "Chrome/");
    let (brands, sec_ch_ua) = replace_headless_brand(&hev["brands"]);
    let (full_list, _) = replace_headless_brand(&hev["fullVersionList"]);
    if brands.is_empty() || full_list.is_empty() {
        return None;
    }
    let platform = hev["platform"].as_str().unwrap_or("");
    let mobile = hev["mobile"].as_bool().unwrap_or(false);
    let full_version = version_info["product"]
        .as_str()
        .and_then(|p| p.split('/').nth(1))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    Some(ClientIdentity {
        ua_override: json!({
            "userAgent": ua,
            "userAgentMetadata": {
                "brands": brands,
                "fullVersionList": full_list,
                "fullVersion": full_version,
                "platform": platform,
                "platformVersion": hev["platformVersion"].as_str().unwrap_or(""),
                "architecture": hev["architecture"].as_str().unwrap_or(""),
                "model": hev["model"].as_str().unwrap_or(""),
                "mobile": mobile,
                "bitness": hev["bitness"].as_str().unwrap_or(""),
                "wow64": hev["wow64"].as_bool().unwrap_or(false)
            }
        }),
        worker_ch_headers: json!({
            "Sec-CH-UA": sec_ch_ua,
            "Sec-CH-UA-Mobile": if mobile { "?1" } else { "?0" },
            "Sec-CH-UA-Platform": sf_quote(platform),
        }),
    })
}

/// Probes `navigator.userAgentData.getHighEntropyValues` on an explicit `chrome://version` target
/// under bounded per-call timeouts (working identically on Chrome and Edge), closing it afterwards
/// and failing closed on miss (`W53-P2-3`, `W54-P3-6`).
pub(in crate::browser) fn probe_startup_identity(
    bus: &CdpPipeBus,
    version_info: &Value,
) -> Result<ClientIdentity, String> {
    let params = json!({
        "expression": HIGH_ENTROPY_HINTS_JS,
        "awaitPromise": true,
        "returnByValue": true,
    });
    let budget = Duration::from_millis(2500);
    let deadline = Instant::now() + budget;
    let created_tid = bus
        .send_command_timeout(
            None,
            "Target.createTarget",
            json!({ "url": "chrome://version" }),
            budget,
        )
        .ok()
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
    probed
        .ok_or_else(|| "Chromium client identity probe returned no high-entropy brands".to_owned())
}
