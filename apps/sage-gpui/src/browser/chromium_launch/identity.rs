//! Consistent Chromium client-hint identity derived directly from Chromium's own
//! `Browser.getVersion` + `navigator.userAgentData.getHighEntropyValues` (`Scope Cut 3`, `W50-P2-3`).

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::cdp_pipe::CdpPipeBus;

const UA_OS: &str = if cfg!(target_os = "windows") {
    "Windows NT 10.0; Win64; x64"
} else if cfg!(target_os = "macos") {
    "Macintosh; Intel Mac OS X 10_15_7"
} else {
    "X11; Linux x86_64"
};

fn scan_version_major(dir: &Path) -> Option<u32> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| {
            let name = e.ok()?.file_name().into_string().ok()?;
            let mut parts = name.split('.');
            let maj: u32 = parts.next()?.parse().ok()?;
            (parts.clone().count() == 3 && parts.all(|p| p.parse::<u32>().is_ok())).then_some(maj)
        })
        .max()
}

pub(in crate::browser) fn launch_user_agent_for_binary(binary: Option<&Path>) -> Option<String> {
    let dir = binary?.parent()?;
    let major = scan_version_major(dir).or_else(|| {
        let fw = dir.parent()?.join("Frameworks");
        std::fs::read_dir(fw)
            .ok()?
            .filter_map(|e| scan_version_major(&e.ok()?.path().join("Versions")))
            .max()
    })?;
    Some(format!(
        "Mozilla/5.0 ({UA_OS}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
    ))
}

pub(in crate::browser) const HIGH_ENTROPY_HINTS_JS: &str = "navigator.userAgentData \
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
/// output, swapping only `"HeadlessChrome"` -> `"Google Chrome"`. Returns `None` when high-entropy
/// hints are unavailable so we never send a metadata-less override that strips `Sec-CH-UA*`.
pub(in crate::browser) fn build_identity_from_high_entropy(
    version_info: &Value,
    hev: &Value,
) -> Option<Value> {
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

/// Probes `navigator.userAgentData.getHighEntropyValues` on Chromium's existing initial
/// `chrome://version` startup target (secure context, zero extra renderer/target created) so
/// `Network.setUserAgentOverride` always carries full `userAgentMetadata` (`PP1`, `W50-P2-3`).
pub(in crate::browser) fn probe_startup_identity(
    bus: &CdpPipeBus,
    version_info: &Value,
) -> Option<Value> {
    let deadline = Instant::now() + Duration::from_millis(1200);
    let mut sid: Option<String> = None;
    let params = json!({
        "expression": HIGH_ENTROPY_HINTS_JS,
        "awaitPromise": true,
        "returnByValue": true,
    });
    while Instant::now() < deadline {
        if sid.is_none() {
            sid = bus.attach_first_page_target().ok().flatten();
        }
        if let Some(s) = sid.as_deref()
            && let Ok(v) = bus.send_command(Some(s), "Runtime.evaluate", params.clone())
            && let Some(id) = build_identity_from_high_entropy(version_info, &v["result"]["value"])
        {
            bus.unregister_session(s);
            return Some(id);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    if let Some(s) = sid.as_deref() {
        bus.unregister_session(s);
    }
    tracing::warn!("browser client identity probe returned no high-entropy brands");
    None
}
