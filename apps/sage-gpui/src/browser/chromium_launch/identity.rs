//! Consistent Chromium client-hint identity derived directly from Chromium's own
//! `Browser.getVersion` + `navigator.userAgentData.getHighEntropyValues` (`Scope Cut 3`, `W50-P2-3`).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::cdp_pipe::CdpPipeBus;

const CACHE_FILE: &str = ".sage-client-identity.json";
const MAX_CACHE_BYTES: u64 = 16 * 1024;
type CacheKey = (String, String, String);
static LIVE_PROBES: AtomicU64 = AtomicU64::new(0);
static MEM_CACHE: Mutex<Option<(Option<PathBuf>, CacheKey, ClientIdentity)>> = Mutex::new(None);

pub(in crate::browser) fn identity_live_probe_count() -> u64 {
    LIVE_PROBES.load(Ordering::Relaxed)
}

fn cache_key(binary: &Path, version_info: &Value) -> Option<CacheKey> {
    let bin = binary.to_string_lossy().trim().to_owned();
    let prod = version_info["product"].as_str()?.trim().to_owned();
    let ua = version_info["userAgent"].as_str()?.trim().to_owned();
    (!bin.is_empty() && !prod.is_empty() && !ua.is_empty()).then_some((bin, prod, ua))
}

const HIGH_ENTROPY_HINTS_JS: &str = "navigator.userAgentData \
  ? navigator.userAgentData.getHighEntropyValues([\
      'architecture','bitness','fullVersionList','model','platform','platformVersion','wow64'\
    ]).then((v) => ({ brands: navigator.userAgentData.brands || [], mobile: !!navigator.userAgentData.mobile, ...v })) \
  : null";

#[derive(Clone)]
pub(in crate::browser) struct ClientIdentity {
    pub ua_override: Value,
    pub mobile_ua_override: Value,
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
    })
}

fn valid_ua(v: &Value) -> bool {
    let ok_list = |k| {
        v["userAgentMetadata"][k].as_array().is_some_and(|a| {
            !a.is_empty()
                && a.iter().all(|e| {
                    e["brand"]
                        .as_str()
                        .is_some_and(|b| !b.is_empty() && !b.eq_ignore_ascii_case("HeadlessChrome"))
                        && e["version"].as_str().is_some_and(|s| !s.is_empty())
                })
        })
    };
    v["userAgent"]
        .as_str()
        .is_some_and(|s| !s.is_empty() && !s.contains("HeadlessChrome/"))
        && ok_list("brands")
        && ok_list("fullVersionList")
}

fn load_disk_identity(dir: &Path, (bin, prod, ua): &CacheKey) -> Option<ClientIdentity> {
    let path = dir.join(CACHE_FILE);
    let m = std::fs::symlink_metadata(&path).ok()?;
    if m.file_type().is_symlink() || !m.is_file() || m.len() > MAX_CACHE_BYTES {
        return None;
    }
    let v: Value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let matched = v["binary_path"].as_str() == Some(bin)
        && v["product"].as_str() == Some(prod)
        && v["user_agent"].as_str() == Some(ua);
    let id = ClientIdentity {
        ua_override: v["ua_override"].clone(),
        mobile_ua_override: v["mobile_ua_override"].clone(),
    };
    (matched && valid_ua(&id.ua_override) && valid_ua(&id.mobile_ua_override)).then_some(id)
}

fn save_disk_identity(dir: &Path, (bin, prod, ua): &CacheKey, id: &ClientIdentity) {
    let path = dir.join(CACHE_FILE);
    let blocked =
        || std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink() || m.is_dir());
    let Ok(bytes) = serde_json::to_vec(&json!({
        "binary_path": bin, "product": prod, "user_agent": ua,
        "ua_override": id.ua_override, "mobile_ua_override": id.mobile_ua_override,
    })) else {
        return;
    };
    if blocked() {
        return;
    }
    let tmp = dir.join(format!("{CACHE_FILE}.tmp-{}", uuid::Uuid::new_v4()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let ok = opts
        .open(&tmp)
        .and_then(|mut f| f.write_all(&bytes))
        .is_ok();
    if !ok || blocked() || std::fs::rename(&tmp, &path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Resolves `ClientIdentity` from in-process or profile disk cache keyed by `(binary_path,
/// product, user_agent)`, falling back fail-closed to a live `chrome://version` probe (`T1.3`).
pub(in crate::browser) fn probe_startup_identity(
    bus: &CdpPipeBus,
    binary: &Path,
    profile_dir: Option<&Path>,
    version_info: &Value,
) -> Result<ClientIdentity, String> {
    let key = cache_key(binary, version_info);
    if let Some(ref k) = key {
        if let Some((d, ck, id)) = MEM_CACHE.lock().unwrap_or_else(|p| p.into_inner()).as_ref()
            && d.as_deref() == profile_dir
            && ck == k
        {
            return Ok(id.clone());
        }
        if let Some(dir) = profile_dir
            && let Some(id) = load_disk_identity(dir, k)
        {
            *MEM_CACHE.lock().unwrap_or_else(|p| p.into_inner()) =
                Some((Some(dir.to_path_buf()), k.clone(), id.clone()));
            return Ok(id);
        }
    }
    LIVE_PROBES.fetch_add(1, Ordering::Relaxed);
    let id = probe_startup_identity_live(bus, version_info)?;
    if let Some(k) = key {
        if let Some(dir) = profile_dir {
            save_disk_identity(dir, &k, &id);
        }
        *MEM_CACHE.lock().unwrap_or_else(|p| p.into_inner()) =
            Some((profile_dir.map(Path::to_path_buf), k, id.clone()));
    }
    Ok(id)
}

fn probe_startup_identity_live(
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
