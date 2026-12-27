//! Bounded `~/.ssh/config` parser (`Include` depth <= 4, file size <= 1 MiB).

use std::collections::HashSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use sage_core::bounded_read::read_capped;
use sage_host_protocol::route::SshTarget;

use crate::TransportError;

pub const MAX_SSH_CONFIG_BYTES: u64 = 1_048_576;
pub const MAX_INCLUDE_DEPTH: usize = 4;
pub const MAX_DISCOVERED_HOSTS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredSshHost {
    pub alias: String,
    pub target: SshTarget,
}

#[derive(Default, Clone)]
struct HostBlock {
    aliases: Vec<String>,
    host_name: Option<String>,
    user: Option<String>,
    port: Option<u16>,
    identity_file: Option<String>,
    proxy_jump: Option<String>,
}

pub fn default_ssh_config_path() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".ssh").join("config"))
}

pub fn parse_default_ssh_config() -> Result<Vec<DiscoveredSshHost>, TransportError> {
    let Some(path) = default_ssh_config_path() else {
        return Ok(Vec::new());
    };
    if !path.is_file() {
        return Ok(Vec::new());
    }
    parse_ssh_config_hosts(&path)
}

pub fn parse_ssh_config_hosts(path: &Path) -> Result<Vec<DiscoveredSshHost>, TransportError> {
    let base_ssh_dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut visited = HashSet::new();
    let mut out = Vec::new();
    let mut seen_aliases = HashSet::new();
    parse_file_recursive(
        path,
        &base_ssh_dir,
        0,
        &mut visited,
        &mut seen_aliases,
        &mut out,
    )?;
    Ok(out)
}

fn parse_file_recursive(
    path: &Path,
    base_ssh_dir: &Path,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
    seen_aliases: &mut HashSet<String>,
    out: &mut Vec<DiscoveredSshHost>,
) -> Result<(), TransportError> {
    if depth > MAX_INCLUDE_DEPTH || out.len() >= MAX_DISCOVERED_HOSTS {
        return Ok(());
    }
    let Ok(canon) = path.canonicalize() else {
        return Ok(());
    };
    if !visited.insert(canon.clone()) {
        return Ok(());
    }
    let Ok(file) = File::open(&canon) else {
        return Ok(());
    };
    let Some(bytes) = read_capped(file, MAX_SSH_CONFIG_BYTES)? else {
        return Err(TransportError::CapacityExceeded {
            max: MAX_SSH_CONFIG_BYTES as usize,
        });
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(());
    };

    let mut current: Option<HostBlock> = None;
    for raw_line in text.lines() {
        if out.len() >= MAX_DISCOVERED_HOSTS {
            break;
        }
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let Some((keyword, rest)) = split_directive(line) else {
            continue;
        };
        if keyword.eq_ignore_ascii_case("include") {
            flush_block(current.take(), seen_aliases, out);
            for pattern in split_tokens(rest) {
                for inc_path in expand_include_paths(&pattern, base_ssh_dir) {
                    parse_file_recursive(
                        &inc_path,
                        base_ssh_dir,
                        depth + 1,
                        visited,
                        seen_aliases,
                        out,
                    )?;
                }
            }
            continue;
        }
        if keyword.eq_ignore_ascii_case("match") {
            flush_block(current.take(), seen_aliases, out);
            continue;
        }
        if keyword.eq_ignore_ascii_case("host") {
            flush_block(current.take(), seen_aliases, out);
            let aliases: Vec<String> = split_tokens(rest)
                .into_iter()
                .filter(|pat| !pat.contains('*') && !pat.contains('?') && !pat.starts_with('!'))
                .collect();
            current = (!aliases.is_empty()).then(|| HostBlock {
                aliases,
                ..Default::default()
            });
            continue;
        }
        let Some(block) = current.as_mut() else {
            continue;
        };
        let val = unquote(rest.trim());
        if val.is_empty() {
            continue;
        }
        if keyword.eq_ignore_ascii_case("hostname") {
            block.host_name.get_or_insert_with(|| val.to_owned());
        } else if keyword.eq_ignore_ascii_case("user") {
            block.user.get_or_insert_with(|| val.to_owned());
        } else if keyword.eq_ignore_ascii_case("port") {
            if block.port.is_none()
                && let Ok(p) = val.parse::<u16>()
                && p > 0
            {
                block.port = Some(p);
            }
        } else if keyword.eq_ignore_ascii_case("identityfile") {
            if block.identity_file.is_none() {
                block.identity_file = Some(expand_tilde(val));
            }
        } else if keyword.eq_ignore_ascii_case("proxyjump")
            && !val.eq_ignore_ascii_case("none")
            && block.proxy_jump.is_none()
        {
            block.proxy_jump = Some(val.to_owned());
        }
    }
    flush_block(current, seen_aliases, out);
    Ok(())
}

fn flush_block(
    block: Option<HostBlock>,
    seen_aliases: &mut HashSet<String>,
    out: &mut Vec<DiscoveredSshHost>,
) {
    let Some(block) = block else {
        return;
    };
    for alias in block.aliases {
        if out.len() >= MAX_DISCOVERED_HOSTS {
            break;
        }
        if seen_aliases.contains(&alias) {
            continue;
        }
        let connect_host = block.host_name.as_deref().unwrap_or(&alias);
        if connect_host.eq_ignore_ascii_case(&alias)
            && crate::ssh_argv::validate_ssh_target(&SshTarget {
                user: None,
                host: alias.clone(),
                port: None,
                identity_file: None,
                proxy_jump: None,
            })
            .is_err()
        {
            continue;
        }
        let Ok(target) = SshTarget::new(
            block.user.clone(),
            alias.clone(),
            block.port,
            block.identity_file.clone(),
            block.proxy_jump.clone(),
        ) else {
            continue;
        };
        if crate::ssh_argv::validate_ssh_target(&target).is_err() {
            continue;
        }
        seen_aliases.insert(alias.clone());
        out.push(DiscoveredSshHost { alias, target });
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_quote = false;
    for (idx, ch) in line.char_indices() {
        if ch == '"' {
            in_quote = !in_quote;
        } else if ch == '#' && !in_quote {
            return &line[..idx];
        }
    }
    line
}

fn split_directive(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    let sep = trimmed.find(|c: char| c.is_whitespace() || c == '=')?;
    let key = &trimmed[..sep];
    let mut rest = trimmed[sep..].trim_start();
    if let Some(after_eq) = rest.strip_prefix('=') {
        rest = after_eq.trim_start();
    }
    Some((key, rest))
}

fn split_tokens(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    for ch in input.chars() {
        if ch == '"' {
            in_quote = !in_quote;
        } else if ch.is_whitespace() && !in_quote {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn unquote(val: &str) -> &str {
    val.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(val)
}

fn expand_tilde(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = home_dir()
    {
        return home.join(rest).to_string_lossy().into_owned();
    }
    raw.to_owned()
}

fn expand_include_paths(pattern: &str, base_ssh_dir: &Path) -> Vec<PathBuf> {
    let expanded = expand_tilde(pattern);
    let candidate = if Path::new(&expanded).is_absolute() {
        PathBuf::from(&expanded)
    } else {
        base_ssh_dir.join(&expanded)
    };
    if !expanded.contains('*') {
        return vec![candidate];
    }
    let Some(parent) = candidate.parent() else {
        return Vec::new();
    };
    let Some(file_pat) = candidate.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut matched: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| wildcard_match(file_pat, name))
        })
        .collect();
    matched.sort();
    matched
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let Some((prefix, suffix)) = pattern.split_once('*') else {
        return pattern == text;
    };
    text.len() >= prefix.len() + suffix.len() && text.starts_with(prefix) && text.ends_with(suffix)
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    if let Some(v) = std::env::var_os("USERPROFILE") {
        return Some(PathBuf::from(v));
    }
    std::env::var_os("HOME").map(PathBuf::from)
}
