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
    pub mobile_ua_override: Value,
    pub worker_extra_headers: Value,
}

impl ClientIdentity {
    pub(in crate::browser) fn ua_override_for(&self, mobile: bool) -> &Value {
        if mobile {
            &self.mobile_ua_override
        } else {
            &self.ua_override
        }
    }
}

fn derive_mobile_ua(desktop_ua: &str) -> String {
    let swapped = if let (Some(open), Some(close)) = (desktop_ua.find('('), desktop_ua.find(')'))
        && open < close
    {
        format!(
            "{}(Linux; Android 14; Pixel 7){}",
            &desktop_ua[..open],
            &desktop_ua[close + 1..]
        )
    } else {
        desktop_ua.to_owned()
    };
    if swapped.contains("Mobile Safari/") {
        swapped
    } else {
        swapped.replace("Safari/", "Mobile Safari/")
    }
}

fn quote_sf_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn replace_headless_brand(list: &Value) -> Vec<Value> {
    let mut out = Vec::new();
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
    }
    out
}

/// Builds one client-identity payload from Chromium's real `getHighEntropyValues` output,
/// swapping only `"HeadlessChrome"` -> `"Google Chrome"`.
fn build_identity_from_high_entropy(version_info: &Value, hev: &Value) -> Option<ClientIdentity> {
    let ua = version_info["userAgent"]
        .as_str()
        .filter(|s| !s.is_empty())?
        .replace("HeadlessChrome/", "Chrome/");
    let brands = replace_headless_brand(&hev["brands"]);
    let full_list = replace_headless_brand(&hev["fullVersionList"]);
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
    let sec_ch_ua = brands
        .iter()
        .filter_map(|b| {
            Some(format!(
                "{};v={}",
                quote_sf_string(b["brand"].as_str()?),
                quote_sf_string(b["version"].as_str()?)
            ))
        })
        .collect::<Vec<_>>()
        .join(", ");
    let worker_extra_headers = json!({
        "headers": {
            "User-Agent": ua,
            "Sec-CH-UA": sec_ch_ua,
            "Sec-CH-UA-Mobile": if mobile { "?1" } else { "?0" },
            "Sec-CH-UA-Platform": quote_sf_string(platform),
        }
    });
    let mobile_ua = derive_mobile_ua(&ua);
    let mobile_ua_override = json!({
        "userAgent": mobile_ua,
        "userAgentMetadata": {
            "brands": brands,
            "fullVersionList": full_list,
            "fullVersion": full_version,
            "platform": "Android",
            "platformVersion": "14.0.0",
            "architecture": "",
            "model": "Pixel 7",
            "mobile": true,
            "bitness": "",
            "wow64": false
        }
    });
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
        mobile_ua_override,
        worker_extra_headers,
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
