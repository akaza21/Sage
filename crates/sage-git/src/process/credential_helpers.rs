use tokio::process::Command;

const ALLOWED_HELPERS: &str =
    "manager manager-core wincred osxkeychain libsecret gnome-keyring cache";
pub(super) const HOST_CONFIG_ENV: &str = "HOME USERPROFILE HOMEDRIVE HOMEPATH XDG_CONFIG_HOME \
    GIT_CONFIG_GLOBAL GIT_CONFIG_SYSTEM PATH SystemRoot";

#[cfg(windows)]
const REMOTE_CREDENTIAL_ENV: &str =
    "LOCALAPPDATA APPDATA USERPROFILE HOMEDRIVE HOMEPATH PATH TEMP TMP";
#[cfg(not(windows))]
const REMOTE_CREDENTIAL_ENV: &str =
    "HOME PATH XDG_CONFIG_HOME XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS";

pub(super) fn env_pairs(
    keys: &'static str,
) -> impl Iterator<Item = (&'static str, std::ffi::OsString)> {
    keys.split_ascii_whitespace()
        .filter_map(|k| std::env::var_os(k).map(|v| (k, v)))
}

pub fn parse_host_credential_helpers(system_z: &[u8], global_z: &[u8]) -> Vec<&'static str> {
    let mut admitted = Vec::new();
    for listing in [system_z, global_z] {
        for record in listing.split(|b| *b == 0) {
            let Some(split) = record.iter().position(|b| *b == b'\n') else {
                continue;
            };
            if !record[..split].eq_ignore_ascii_case(b"credential.helper") {
                continue;
            }
            let value = &record[split + 1..];
            if value.is_empty() {
                admitted.clear();
            } else if let Some(h) = ALLOWED_HELPERS
                .split_ascii_whitespace()
                .find(|h| value == h.as_bytes())
                && !admitted.contains(&h)
            {
                admitted.push(h);
            }
        }
    }
    admitted
}

pub async fn discover_host_credential_helpers() -> Vec<&'static str> {
    let nosystem = std::env::var("GIT_CONFIG_NOSYSTEM").ok().is_some_and(|v| {
        ["1", "true", "yes", "on"].contains(&v.trim().to_ascii_lowercase().as_str())
    });
    let system = if nosystem {
        Vec::new()
    } else if let Some(b) = super::read_host_config_scope("--system").await {
        b
    } else {
        return Vec::new();
    };
    let Some(global) = super::read_host_config_scope("--global").await else {
        return Vec::new();
    };
    parse_host_credential_helpers(&system, &global)
}

pub(super) fn apply_remote_config_args(cmd: &mut Command, helpers: &[&'static str]) {
    if !helpers.is_empty() {
        cmd.args(["-c", "credential.helper="]);
        for h in helpers {
            cmd.args(["-c", &format!("credential.helper={h}")]);
        }
    }
}

pub(super) fn apply_remote_env(cmd: &mut Command, helpers: &[&'static str]) {
    cmd.env("GCM_INTERACTIVE", "never");
    if !helpers.is_empty() {
        cmd.envs(env_pairs(REMOTE_CREDENTIAL_ENV));
    }
}

fn starts_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

pub fn scrub_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let scheme = ["https://", "http://", "ssh://", "git://"]
            .into_iter()
            .find(|s| starts_ci(rest, s));
        if let Some(s) = scheme {
            let auth = &rest[s.len()..];
            let end = auth
                .find(|c: char| c.is_whitespace() || "/?#'\">)".contains(c))
                .unwrap_or(auth.len());
            out.push_str(&rest[..s.len()]);
            if let Some(at) = auth[..end].rfind('@') {
                out.push_str("<redacted>");
                out.push_str(&auth[at..end]);
            } else {
                out.push_str(&auth[..end]);
            }
            i += s.len() + end;
        } else if starts_ci(rest, "authorization:") {
            out.push_str("Authorization: <redacted>");
            i += 14 + rest[14..].find(['\r', '\n']).unwrap_or(rest.len() - 14);
        } else {
            let ch = rest.chars().next().expect("non-empty slice");
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}
