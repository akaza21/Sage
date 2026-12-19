const ALLOWED_HELPERS: &str =
    "manager manager-core wincred osxkeychain libsecret gnome-keyring cache";
pub(super) const HOME_ENV: &str = "HOME USERPROFILE XDG_CONFIG_HOME GIT_CONFIG_GLOBAL";
pub(super) const HOST_CONFIG_ENV: &str = "HOME USERPROFILE HOMEDRIVE HOMEPATH XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_SYSTEM PATH SystemRoot";

#[cfg(windows)]
pub(super) const REMOTE_ENV: &str =
    "LOCALAPPDATA APPDATA USERPROFILE HOMEDRIVE HOMEPATH PATH TEMP TMP";
#[cfg(not(windows))]
pub(super) const REMOTE_ENV: &str =
    "HOME PATH XDG_CONFIG_HOME XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS";

pub(super) fn env_pairs(
    k: &'static str,
) -> impl Iterator<Item = (&'static str, std::ffi::OsString)> {
    k.split_ascii_whitespace()
        .filter_map(|n| std::env::var_os(n).map(|v| (n, v)))
}

pub(crate) fn parse_host_credential_helpers(system_z: &[u8], global_z: &[u8]) -> Vec<&'static str> {
    let mut admitted = Vec::new();
    for rec in [system_z, global_z]
        .into_iter()
        .flat_map(|b| b.split(|c| *c == 0))
    {
        let Some(split) = rec.iter().position(|b| *b == b'\n') else {
            continue;
        };
        let (key, val) = (&rec[..split], &rec[split + 1..]);
        let is_helper = key.len() >= 17
            && key.len() != 18
            && key[..11].eq_ignore_ascii_case(b"credential.")
            && key[key.len() - 7..].eq_ignore_ascii_case(b".helper");
        if !is_helper {
            continue;
        }
        if val.is_empty() {
            admitted.clear();
        } else if key.len() == 17
            && let Some(h) = ALLOWED_HELPERS
                .split_ascii_whitespace()
                .find(|h| val == h.as_bytes())
            && !admitted.contains(&h)
        {
            admitted.push(h);
        }
    }
    admitted
}

pub(crate) async fn discover_host_credential_helpers() -> Result<Vec<&'static str>, &'static str> {
    let nosys = std::env::var("GIT_CONFIG_NOSYSTEM").is_ok_and(|v| {
        "1 true yes on"
            .split(' ')
            .any(|t| v.trim().eq_ignore_ascii_case(t))
    });
    let sys = if nosys {
        Vec::new()
    } else {
        super::read_host_config_scope("--system").await?
    };
    let glob = super::read_host_config_scope("--global").await?;
    Ok(parse_host_credential_helpers(&sys, &glob))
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
            let auth = &r[s.len()..];
            let end = auth
                .find(|c: char| c.is_whitespace() || "/?".contains(c))
                .unwrap_or(auth.len());
            out.push_str(&r[..s.len()]);
            let (pre, tail) = auth[..end]
                .rfind('@')
                .map_or(("", &auth[..end]), |at| ("<redacted>", &auth[at..end]));
            out.push_str(pre);
            out.push_str(tail);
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

#[cfg(test)]
mod tests {
    use super::{parse_host_credential_helpers, scrub_credentials};

    fn z(pairs: &[(&str, Option<&str>)]) -> Vec<u8> {
        pairs.iter().fold(Vec::new(), |mut b, (k, v)| {
            b.extend_from_slice(k.as_bytes());
            if let Some(val) = v {
                b.push(b'\n');
                b.extend_from_slice(val.as_bytes());
            }
            b.push(0);
            b
        })
    }

    #[test]
    fn host_helper_parser_and_credential_scrubber_contracts() {
        type Entry<'a> = (&'a str, Option<&'a str>);
        type Case<'a> = (&'a str, &'a [Entry<'a>], &'a [Entry<'a>], &'a [&'a str]);
        let cases: &[Case<'_>] = &[
            (
                "allow-dedup",
                &[
                    ("credential.helper", Some("manager")),
                    ("credential.helper", Some("wincred")),
                ],
                &[
                    ("credential.helper", Some("manager")),
                    ("credential.helper", Some("cache")),
                ],
                &["manager", "wincred", "cache"],
            ),
            (
                "empty-reset",
                &[("credential.helper", Some("manager"))],
                &[
                    ("credential.helper", Some("")),
                    ("credential.helper", Some("osxkeychain")),
                ],
                &["osxkeychain"],
            ),
            (
                "url-empty-reset",
                &[("credential.helper", Some("manager"))],
                &[
                    ("credential.https://github.com.helper", Some("")),
                    (
                        "credential.https://github.com.helper",
                        Some("!/usr/bin/gh auth git-credential"),
                    ),
                ],
                &[],
            ),
            (
                "url-nonempty-shell",
                &[("credential.helper", Some("manager"))],
                &[(
                    "credential.https://github.com.helper",
                    Some("!f() { wsl.exe; }; f"),
                )],
                &["manager"],
            ),
            (
                "reject-unsafe",
                &[
                    ("credential.helper", Some("!sh -c x")),
                    ("credential.helper", Some("/bin/h")),
                    ("credential.helper", Some("store")),
                    ("credential.helper", Some("netrc")),
                    ("credential.helper", Some("cache --timeout=9")),
                    ("credential.helper", None),
                    ("credential.https://x.helper", Some("manager")),
                ],
                &[],
                &[],
            ),
        ];
        for (label, sys, glob, exp) in cases {
            assert_eq!(
                parse_host_credential_helpers(&z(sys), &z(glob)),
                *exp,
                "{label}"
            );
        }
        assert_eq!(
            scrub_credentials(
                "fatal: 'https://u:ab)cd@host/x' 'https://u:a'b\"c#d@h/p@1'\nAuthorization: Bearer t1"
            ),
            "fatal: 'https://<redacted>@host/x' 'https://<redacted>@h/p@1'\nAuthorization: <redacted>"
        );
    }
}
