use std::ffi::OsString;

use super::profile::StandardAcpProfile;

#[cfg(windows)]
pub(crate) const WINDOWS_PROCESS_BASELINE_KEYS: [&str; 10] = [
    "APPDATA",
    "ComSpec",
    "LOCALAPPDATA",
    "PATH",
    "PATHEXT",
    "SystemRoot",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "WINDIR",
];

#[cfg(not(windows))]
pub(crate) const UNIX_PROCESS_BASELINE_KEYS: [&str; 11] = [
    "DBUS_SESSION_BUS_ADDRESS",
    "DISPLAY",
    "HOME",
    "LANG",
    "PATH",
    "TERM",
    "TMPDIR",
    "USER",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

pub(crate) fn launch_environment(
    profile: &StandardAcpProfile,
    read: impl Fn(&str) -> Option<OsString>,
) -> Option<Vec<(OsString, OsString)>> {
    let mut entries = baseline(&read)?;
    for (key, value) in passthrough(profile, &read) {
        if !contains_key(&entries, &key) {
            entries.push((key, value));
        }
    }
    for &(key, value) in profile.launch_env {
        let key_os = OsString::from(key);
        entries.retain(|(present, _)| !present.to_string_lossy().eq_ignore_ascii_case(key));
        entries.push((key_os, OsString::from(value)));
    }
    Some(entries)
}

pub(crate) fn extend_passthrough(
    entries: &mut Vec<(OsString, OsString)>,
    names: &[String],
    read: impl Fn(&str) -> Option<OsString>,
) {
    for name in names {
        let key = OsString::from(name);
        if contains_key(entries, &key) {
            continue;
        }
        if let Some(value) = read(name).filter(|value| !value.is_empty()) {
            entries.push((key, value));
        }
    }
}

fn collect_keys(
    keys: &[&str],
    read: &impl Fn(&str) -> Option<OsString>,
) -> Vec<(OsString, OsString)> {
    keys.iter()
        .filter_map(|key| {
            let value = read(key).filter(|value| !value.is_empty())?;
            Some((OsString::from(*key), value))
        })
        .collect()
}

#[cfg(windows)]
fn baseline(read: &impl Fn(&str) -> Option<OsString>) -> Option<Vec<(OsString, OsString)>> {
    let entries = collect_keys(&WINDOWS_PROCESS_BASELINE_KEYS, read);
    contains_key(&entries, std::ffi::OsStr::new("SystemRoot")).then_some(entries)
}

#[cfg(not(windows))]
fn baseline(read: &impl Fn(&str) -> Option<OsString>) -> Option<Vec<(OsString, OsString)>> {
    Some(collect_keys(&UNIX_PROCESS_BASELINE_KEYS, read))
}

fn contains_key(entries: &[(OsString, OsString)], key: &std::ffi::OsStr) -> bool {
    entries.iter().any(|(present, _)| {
        present
            .to_string_lossy()
            .eq_ignore_ascii_case(key.to_string_lossy().as_ref())
    })
}

pub(crate) fn passthrough(
    profile: &StandardAcpProfile,
    read: impl Fn(&str) -> Option<OsString>,
) -> Vec<(OsString, OsString)> {
    collect_keys(profile.passthrough_env, &read)
}
