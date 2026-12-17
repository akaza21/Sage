//! Consistent Chromium client-hint identity derived directly from Chromium's own
//! `Browser.getVersion` + `navigator.userAgentData.getHighEntropyValues` (`Scope Cut 3`, `W50-P2-3`).

use std::path::Path;

use serde_json::{Value, json};

const UA_OS: &str = if cfg!(target_os = "windows") {
    "Windows NT 10.0; Win64; x64"
} else if cfg!(target_os = "macos") {
    "Macintosh; Intel Mac OS X 10_15_7"
} else {
    "X11; Linux x86_64"
};

pub(in crate::browser) fn launch_user_agent_for_binary(binary: Option<&Path>) -> Option<String> {
    let major = binary?
        .parent()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let name = e.ok()?.file_name().into_string().ok()?;
            let mut parts = name.split('.');
            let maj: u32 = parts.next()?.parse().ok()?;
            (parts.clone().count() == 3 && parts.all(|p| p.parse::<u32>().is_ok())).then_some(maj)
        })
        .max()?;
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
/// output, swapping only `"HeadlessChrome"` -> `"Google Chrome"`. If high-entropy hints are
/// unavailable, sends only the cleaned `userAgent` string (never synthetic GREASE brands).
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
        return Some(json!({ "userAgent": ua }));
    }
    let full_version = version_info["product"]
        .as_str()
        .and_then(|p| p.split('/').nth(1))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| full_list[0]["version"].as_str())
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
            "bitness": hev["bitness"].as_str().unwrap_or("64"),
            "wow64": hev["wow64"].as_bool().unwrap_or(false)
        }
    }))
}
