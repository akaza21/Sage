//! Friendly display-name resolution for persisted raw model slugs and harness-switch access
//! preservation rules for the composer pill.

use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_domain::harness::ModelOption;

use super::super::model_flyouts::cap_effort;
use crate::state::{access_mode_label, resolve_harness_access_mode};

/// Outcome of preserving or falling back the chat's access mode when switching harnesses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) struct HarnessAccessSwitchOutcome {
    pub resolved_mode: SessionAccessMode,
    pub changed: bool,
    pub notice: Option<String>,
}

/// Preserves `prev_mode` whenever `target_admitted` supports it (or has not reported modes yet).
/// When the target harness genuinely does not support `prev_mode`, resolves the cleanest supported
/// fallback and emits a concise inline composer notice explaining why the mode changed.
pub(in super::super) fn resolve_harness_switch_access_mode(
    prev_mode: SessionAccessMode,
    target_admitted: &[AccessModeCapability],
    target_harness_name: &str,
) -> HarnessAccessSwitchOutcome {
    if target_admitted.is_empty() || target_admitted.iter().any(|m| m.id == prev_mode) {
        return HarnessAccessSwitchOutcome {
            resolved_mode: prev_mode,
            changed: false,
            notice: None,
        };
    }
    let resolved_mode = resolve_harness_access_mode(target_admitted, Some(prev_mode), false);
    if resolved_mode == prev_mode {
        return HarnessAccessSwitchOutcome {
            resolved_mode,
            changed: false,
            notice: None,
        };
    }
    let next_label = target_admitted
        .iter()
        .find(|m| m.id == resolved_mode)
        .map(|m| m.label.as_str())
        .unwrap_or_else(|| access_mode_label(resolved_mode));
    let prev_label = access_mode_label(prev_mode);
    let harness = target_harness_name.trim();
    let notice = if harness.is_empty() {
        format!("Switched access to {next_label} ({prev_label} not supported)")
    } else {
        format!("Switched access to {next_label} ({prev_label} not supported by {harness})")
    };
    HarnessAccessSwitchOutcome {
        resolved_mode,
        changed: true,
        notice: Some(notice),
    }
}

pub(in super::super) fn format_model_parts(
    models: &[ModelOption],
    sel_model: Option<&str>,
    sel_effort: Option<&str>,
) -> (String, Option<String>) {
    let (raw_base, matched) = match (
        ModelOption::launched(models, sel_model),
        sel_model.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(m), _) => (m.name.clone(), Some(m)),
        (None, Some(slug)) => resolve_model_from_catalog(models, slug, sel_effort)
            .map_or_else(|| (humanize_model_slug(slug), None), |(n, m)| (n, Some(m))),
        (None, None) => ("Default model".into(), None),
    };
    let has_efforts = matched
        .and_then(|m| m.effort_levels.as_ref())
        .is_some_and(|v| !v.is_empty());
    let (base, embedded_effort) = if has_efforts {
        split_effort_parens(&raw_base)
    } else {
        (raw_base.as_str(), None)
    };
    let explicit_effort = sel_effort
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(cap_effort);
    let eff = if has_efforts {
        explicit_effort
            .or_else(|| embedded_effort.map(cap_effort))
            .or_else(|| Some("Default".to_owned()))
    } else if matched.is_none() && sel_model.is_some() {
        explicit_effort.filter(|e| !base.ends_with(&format!("({e})")))
    } else {
        None
    };
    (base.to_owned(), eff)
}

fn split_effort_parens(name: &str) -> (&str, Option<&str>) {
    let t = name.trim();
    t.strip_suffix(')')
        .and_then(|s| s.rsplit_once(" ("))
        .filter(|(_, inside)| is_effort_token(inside))
        .map_or((t, None), |(head, inside)| (head.trim_end(), Some(inside)))
}

fn is_effort_token(tok: &str) -> bool {
    matches!(
        tok.to_ascii_lowercase().as_str(),
        "none" | "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra"
    )
}

fn strip_effort_parens(name: &str) -> &str {
    let t = name.trim();
    t.strip_suffix(')')
        .and_then(|s| s.rsplit_once(" ("))
        .filter(|(_, inside)| is_effort_token(inside))
        .map_or(t, |(head, _)| head.trim_end())
}

fn resolve_model_from_catalog<'a>(
    models: &'a [ModelOption],
    slug: &str,
    sel_effort: Option<&str>,
) -> Option<(String, &'a ModelOption)> {
    let bare = slug.rsplit('/').next().unwrap_or(slug);
    let tail = |m: &'a ModelOption| m.id.rsplit('/').next().unwrap_or(&m.id);
    if let Some(m) = models
        .iter()
        .find(|m| m.id.eq_ignore_ascii_case(slug) || tail(m).eq_ignore_ascii_case(bare))
    {
        return Some((m.name.clone(), m));
    }
    if let Some(eff) = sel_effort.map(str::trim).filter(|e| !e.is_empty())
        && let Some(m) = models
            .iter()
            .find(|m| tail(m).eq_ignore_ascii_case(&format!("{bare}-{eff}")))
    {
        return Some((strip_effort_parens(&m.name).to_owned(), m));
    }
    let prefix = format!("{bare}-");
    let m = models.iter().find(|m| {
        let id = tail(m);
        id.len() > prefix.len()
            && id[..prefix.len()].eq_ignore_ascii_case(&prefix)
            && is_effort_token(&id[prefix.len()..])
    })?;
    Some((strip_effort_parens(&m.name).to_owned(), m))
}

pub(super) fn humanize_model_slug(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Default model".into();
    }
    if trimmed.contains(' ') {
        return trimmed.to_owned();
    }
    let bare = trimmed
        .rsplit('/')
        .next()
        .unwrap_or(trimmed)
        .split(':')
        .next()
        .unwrap_or(trimmed);
    let mut tok: Vec<&str> = bare.split(['-', '_']).filter(|t| !t.is_empty()).collect();
    if tok.len() <= 1 {
        return fmt_tok(bare);
    }
    if tok
        .last()
        .is_some_and(|t| t.len() == 8 && t.bytes().all(|b| b.is_ascii_digit()))
    {
        tok.pop();
    }
    let effort = (tok.len() >= 2 && tok.last().is_some_and(|t| is_effort_token(t)))
        .then(|| tok.pop().map(cap_effort))
        .flatten();
    let is_gpt = tok.first().is_some_and(|t| t.eq_ignore_ascii_case("gpt"));
    let is_num = |s: &str| s.len() <= 2 && s.bytes().all(|b| b.is_ascii_digit());
    let (mut out, mut i) = (Vec::with_capacity(tok.len()), 0);
    while i < tok.len() {
        if is_gpt && i == 0 && i + 1 < tok.len() {
            out.push(format!("GPT-{}", tok[1]));
            i += 2;
        } else if i + 1 < tok.len() && is_num(tok[i]) && is_num(tok[i + 1]) {
            out.push(format!("{}.{}", tok[i], tok[i + 1]));
            i += 2;
        } else {
            out.push(fmt_tok(tok[i]));
            i += 1;
        }
    }
    match effort {
        Some(eff) => format!("{} ({eff})", out.join(" ")),
        None => out.join(" "),
    }
}

fn fmt_tok(tok: &str) -> String {
    match tok.to_ascii_lowercase().as_str() {
        "gpt" => "GPT".into(),
        "o1" | "o3" | "o4" => tok.to_ascii_lowercase(),
        "xhigh" => "XHigh".into(),
        "ai" => "AI".into(),
        _ => {
            let mut ch = tok.chars();
            ch.next().map_or_else(String::new, |c| {
                c.to_uppercase().collect::<String>() + ch.as_str()
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode as M};

    use super::resolve_harness_switch_access_mode;

    #[test]
    fn harness_switch_preserves_supported_access_mode_and_notifies_on_fallback() {
        let cap = |id: M, label: &str, fallback: bool| AccessModeCapability {
            id,
            label: label.to_owned(),
            description: String::new(),
            session_mode_id: None,
            fallback,
        };
        let claude_modes = vec![
            cap(M::ReadOnly, "Read-only", true),
            cap(M::Auto, "Auto", false),
            cap(M::FullAccess, "Full access", false),
        ];
        let pi_modes = vec![
            cap(M::ReadOnly, "Read-only", true),
            cap(M::Ask, "Ask each time", false),
        ];
        let codex_modes = vec![
            cap(M::ReadOnly, "Read-only", true),
            cap(M::WorkspaceWrite, "Workspace edits", false),
        ];

        let keep = resolve_harness_switch_access_mode(M::Auto, &claude_modes, "Claude Code");
        assert_eq!(keep.resolved_mode, M::Auto);
        assert!(!keep.changed);
        assert_eq!(keep.notice, None);

        let unprobed = resolve_harness_switch_access_mode(M::Auto, &[], "Claude Code");
        assert_eq!(unprobed.resolved_mode, M::Auto);
        assert!(!unprobed.changed);
        assert_eq!(unprobed.notice, None);

        let fallback_pi = resolve_harness_switch_access_mode(M::Auto, &pi_modes, "Pi");
        assert_eq!(fallback_pi.resolved_mode, M::Ask);
        assert!(fallback_pi.changed);
        assert!(
            fallback_pi
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("Ask each time") && n.contains("Pi"))
        );

        let fallback_codex = resolve_harness_switch_access_mode(M::Auto, &codex_modes, "Codex");
        assert_eq!(fallback_codex.resolved_mode, M::WorkspaceWrite);
        assert!(fallback_codex.changed);
        assert!(
            fallback_codex
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("Workspace edits") && n.contains("Codex"))
        );
    }
}
