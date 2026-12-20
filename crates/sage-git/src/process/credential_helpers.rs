const ALLOWED: &str = "manager manager-core wincred osxkeychain libsecret gnome-keyring cache";
pub(super) const HOME_ENV: &str = "HOME USERPROFILE XDG_CONFIG_HOME GIT_CONFIG_GLOBAL";
pub(super) const HOST_ENV: &str = "HOME USERPROFILE HOMEDRIVE HOMEPATH XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_SYSTEM PATH SystemRoot";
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

pub(crate) fn parse_host_helpers(
    sys: &[u8],
    glob: &[u8],
) -> Result<Vec<&'static str>, &'static str> {
    let has = |k: &[u8], p: &[u8], s: &[u8]| {
        k.len() >= p.len() + s.len() - 1
            && k[..p.len()].eq_ignore_ascii_case(p)
            && k[k.len() - s.len()..].eq_ignore_ascii_case(s)
    };
    let (mut out, mut saw) = (Vec::new(), false);
    for rec in [sys, glob].into_iter().flat_map(|b| b.split(|c| *c == 0)) {
        let Some(sp) = rec.iter().position(|b| *b == b'\n') else {
            continue;
        };
        let (k, v) = (&rec[..sp], &rec[sp + 1..]);
        if k.eq_ignore_ascii_case(b"include.path")
            || (k.len() > 15 && has(k, b"includeif.", b".path"))
        {
            return Err("not_admitted");
        }
        if k.len() == 18 || !has(k, b"credential.", b".helper") {
            continue;
        }
        saw = true;
        if v.is_empty() {
            out.clear();
        } else if k.len() == 17
            && let Some(h) = ALLOWED.split(' ').find(|h| v == h.as_bytes())
            && !out.contains(&h)
        {
            out.push(h);
        }
    }
    (!saw || !out.is_empty())
        .then_some(out)
        .ok_or("not_admitted")
}

#[cfg(test)]
tokio::task_local! {
    pub(crate) static HOST_CONFIG_OVERRIDE: (Vec<u8>, Vec<u8>);
}

pub(crate) async fn discover_host_helpers() -> Result<Vec<&'static str>, &'static str> {
    #[cfg(test)]
    if let Ok(r) = HOST_CONFIG_OVERRIDE.try_with(|(s, g)| parse_host_helpers(s, g)) {
        return r;
    }
    let v = std::env::var("GIT_CONFIG_NOSYSTEM").unwrap_or_default();
    let nosys = ["1", "true", "yes", "on"]
        .iter()
        .any(|t| v.trim().eq_ignore_ascii_case(t));
    let sys = if nosys {
        vec![]
    } else {
        super::read_host_config_scope("--system").await?
    };
    parse_host_helpers(&sys, &super::read_host_config_scope("--global").await?)
}

pub(crate) fn scrub_credentials(text: &str) -> String {
    const SCHEMES: [&str; 4] = ["https://", "http://", "ssh://", "git://"];
    let ci = |s: &str, p: &str| s.get(..p.len()).is_some_and(|x| x.eq_ignore_ascii_case(p));
    let (mut out, mut i) = (String::with_capacity(text.len()), 0);
    while i < text.len() {
        let r = &text[i..];
        if let Some(s) = SCHEMES.into_iter().find(|s| ci(r, s)) {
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
