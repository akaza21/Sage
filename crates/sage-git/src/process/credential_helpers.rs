use std::path::{Path, PathBuf};

use sage_core::error::GitCredentialHelperFailure as Fail;

use crate::gh_program::same_gh;

const ALLOWED: &str = "manager manager-core wincred osxkeychain libsecret gnome-keyring cache";
pub(super) const HOST_ENV: &str = "HOME USERPROFILE HOMEDRIVE HOMEPATH XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_SYSTEM GIT_CONFIG_NOSYSTEM PATH SystemRoot";
#[cfg(windows)]
pub(super) const REMOTE_ENV: &str =
    "LOCALAPPDATA APPDATA USERPROFILE HOMEDRIVE HOMEPATH PATH TEMP TMP";
#[cfg(not(windows))]
pub(super) const REMOTE_ENV: &str =
    "HOME PATH XDG_CONFIG_HOME XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS";

pub(super) fn env_pairs(k: &'static str) -> Vec<(&'static str, std::ffi::OsString)> {
    k.split(' ')
        .filter_map(|n| std::env::var_os(n).map(|v| (n, v)))
        .collect()
}

/// `key=value` settings for Git, in the order of the person's own.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct HostHelpers {
    pub(crate) settings: Vec<String>,
    pub(crate) failure: Option<Fail>,
}

impl From<Fail> for HostHelpers {
    fn from(failure: Fail) -> Self {
        Self {
            settings: Vec::new(),
            failure: Some(failure),
        }
    }
}

/// `same_gh` answers with the program to start when a path names the `gh` that Sage itself uses.
pub(crate) fn parse_host_helpers(
    sys: &[u8],
    glob: &[u8],
    same_gh: impl Fn(&Path) -> Option<PathBuf>,
) -> HostHelpers {
    let has = |k: &[u8], p: &[u8], s: &[u8]| {
        k.len() >= p.len() + s.len() - 1
            && k[..p.len()].eq_ignore_ascii_case(p)
            && k[k.len() - s.len()..].eq_ignore_ascii_case(s)
    };
    let (mut settings, mut saw, mut refused) = (Vec::new(), false, false);
    for rec in [sys, glob].into_iter().flat_map(|b| b.split(|c| *c == 0)) {
        let Some(sp) = rec.iter().position(|b| *b == b'\n') else {
            continue;
        };
        let (k, v) = (&rec[..sp], &rec[sp + 1..]);
        if k.eq_ignore_ascii_case(b"include.path")
            || (k.len() > 15 && has(k, b"includeif.", b".path"))
        {
            return Fail::NotAdmitted.into();
        }
        if k.len() == 18 || !has(k, b"credential.", b".helper") {
            continue;
        }
        saw = true;
        if k.len() > 17 {
            let Some(host) = https_host(&k[11..k.len() - 7]) else {
                continue;
            };
            let cleared = format!("credential.https://{host}.helper=");
            if v.is_empty() {
                settings.retain(|setting: &String| !setting.starts_with(&cleared));
                settings.push(cleared);
            } else if let Some(gh) = gh_helper(v).and_then(&same_gh) {
                settings.push(format!("{cleared}!'{}' auth git-credential", gh.display()));
            } else {
                refused |= settings.contains(&cleared);
            }
        } else if v.is_empty() {
            settings.clear();
        } else if let Some(h) = ALLOWED.split(' ').find(|h| v == h.as_bytes()) {
            let setting = format!("credential.helper={h}");
            if !settings.contains(&setting) {
                settings.push(setting);
            }
        }
    }
    let none_left = settings.iter().all(|setting| setting.ends_with('='));
    HostHelpers {
        failure: (refused || saw && none_left).then_some(Fail::NotAdmitted),
        settings,
    }
}

fn https_host(url: &[u8]) -> Option<&str> {
    let host = std::str::from_utf8(url).ok()?.strip_prefix("https://")?;
    let is_plain = |c: char| c.is_ascii_alphanumeric() || ".-:".contains(c);
    (!host.is_empty() && host.chars().all(is_plain)).then_some(host)
}

/// The program in exactly what `gh auth setup-git` writes: `!<gh> auth git-credential`.
fn gh_helper(value: &[u8]) -> Option<&Path> {
    let command = std::str::from_utf8(value).ok()?.strip_prefix('!')?;
    let program = command.strip_suffix(" auth git-credential")?;
    let quoted = program
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''));
    let needs_quotes = quoted.is_none() && program.contains([' ', '\\', '$']);
    let program = quoted.unwrap_or(program);
    (!needs_quotes && !program.contains('\'')).then_some(Path::new(program))
}

#[cfg(test)]
tokio::task_local! {
    pub(crate) static HOST_CONFIG_OVERRIDE: (Vec<u8>, Vec<u8>);
    pub(crate) static HOST_CONFIG_FILES: [(&'static str, std::path::PathBuf); 2];
}

pub(crate) async fn discover_host_helpers(root: &Path) -> HostHelpers {
    let same_gh = |configured: &Path| {
        same_gh(configured, root).filter(|gh| !gh.to_string_lossy().contains(['\'', '\u{fffd}']))
    };
    #[cfg(test)]
    if let Ok(r) = HOST_CONFIG_OVERRIDE.try_with(|(s, g)| parse_host_helpers(s, g, same_gh)) {
        return r;
    }
    let v = std::env::var("GIT_CONFIG_NOSYSTEM").unwrap_or_default();
    let nosys = ["1", "true", "yes", "on"]
        .iter()
        .any(|t| v.trim().eq_ignore_ascii_case(t));
    let read = async |scope: &str| super::read_host_config(&[scope, "--no-includes"], None).await;
    let sys = if nosys {
        Ok(Vec::new())
    } else {
        read("--system").await
    };
    match (sys, read("--global").await) {
        (Ok(sys), Ok(glob)) => parse_host_helpers(&sys, &glob, same_gh),
        (Err(failure), _) | (_, Err(failure)) => failure.into(),
    }
}

pub(crate) fn is_http_url(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u.starts_with("http://") || u.starts_with("https://")
}

pub(crate) fn is_auth_failure(stderr: &str) -> bool {
    const M: &str = "could not read username|could not read password|authentication failed|terminal prompts disabled|returned error: 401|returned error: 403|http 401|http 403|user interactivity has been disabled";
    stderr.lines().any(|l| {
        let low = l.trim_start().to_ascii_lowercase();
        !low.starts_with("remote:") && M.split('|').any(|m| low.contains(m))
    })
}

pub(crate) fn scrub_credentials(text: &str) -> String {
    let ci = |s: &str, p: &str| s.get(..p.len()).is_some_and(|x| x.eq_ignore_ascii_case(p));
    let (mut out, mut i) = (String::with_capacity(text.len()), 0);
    while i < text.len() {
        let r = &text[i..];
        if let Some(s) = ["https://", "http://", "ssh://", "git://"]
            .into_iter()
            .find(|s| ci(r, s))
        {
            let a = &r[s.len()..];
            let end = a
                .find(|c: char| c.is_whitespace() || "/?".contains(c))
                .unwrap_or(a.len());
            out.push_str(&r[..s.len()]);
            let at = a[..end].rfind('@');
            out.push_str(if at.is_some() { "<redacted>" } else { "" });
            out.push_str(&a[at.unwrap_or(0)..end]);
            i += s.len() + end;
        } else if ci(r, "authorization:") {
            out.push_str("Authorization: <redacted>");
            i += 14 + r[14..].find(['\r', '\n']).unwrap_or(r.len() - 14);
        } else {
            let ch = r.chars().next().expect("non-empty slice");
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}
