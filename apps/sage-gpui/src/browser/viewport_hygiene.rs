//! Pure viewport sizing, CDP `prefers-color-scheme` emulation, and prompt URL hygiene helpers.

use serde_json::{Value, json};
use url::Url;

pub const DEFAULT_DESKTOP_VIEWPORT: (u32, u32) = (1024, 720);
const MIN_VIEWPORT_PX: f64 = 240.0;
const MAX_VIEWPORT_PX: f64 = 2560.0;
const RESIZE_SYNC_THRESHOLD_PX: u32 = 4;

/// Computes the CDP viewport `(width, height, device_scale)` for the live browser preview.
///
/// In `Desktop` mode, dynamically tracks the rendered right-pane container bounds so the page
/// fills the preview canvas without top/bottom letterboxing. In emulated device modes, preserves
/// the selected device preset dimensions.
pub fn compute_browser_viewport(
    is_desktop: bool,
    preset_dims: (u32, u32),
    container_px: Option<(f32, f32)>,
    zoom_pct: u32,
) -> (u32, u32, f64) {
    let (base_w, base_h) = if is_desktop
        && let Some((cw, ch)) = container_px
        && cw.is_finite()
        && ch.is_finite()
        && cw >= 160.0
        && ch >= 160.0
    {
        (
            f64::from(cw)
                .round()
                .clamp(MIN_VIEWPORT_PX, MAX_VIEWPORT_PX) as u32,
            f64::from(ch)
                .round()
                .clamp(MIN_VIEWPORT_PX, MAX_VIEWPORT_PX) as u32,
        )
    } else {
        preset_dims
    };
    let scale = (f64::from(zoom_pct) / 100.0).clamp(0.5, 2.0);
    let w = (f64::from(base_w) / scale)
        .round()
        .clamp(MIN_VIEWPORT_PX, MAX_VIEWPORT_PX) as u32;
    let h = (f64::from(base_h) / scale)
        .round()
        .clamp(MIN_VIEWPORT_PX, MAX_VIEWPORT_PX) as u32;
    (w, h, scale)
}

/// Returns `true` when the desktop preview viewport changed enough to warrant a CDP resize.
pub fn desktop_viewport_needs_sync(last: Option<(u32, u32)>, next: (u32, u32)) -> bool {
    match last {
        None => true,
        Some((lw, lh)) => {
            lw.abs_diff(next.0) >= RESIZE_SYNC_THRESHOLD_PX
                || lh.abs_diff(next.1) >= RESIZE_SYNC_THRESHOLD_PX
        }
    }
}

/// Returns the CSS `prefers-color-scheme` media feature value matching Sage's active theme.
pub const fn prefers_color_scheme_value(dark: bool) -> &'static str {
    if dark { "dark" } else { "light" }
}

/// Builds the exact CDP `Emulation.setEmulatedMedia` parameter payload for Light/Dark sync.
pub fn emulated_color_scheme_params(dark: bool) -> Value {
    json!({
        "features": [{
            "name": "prefers-color-scheme",
            "value": prefers_color_scheme_value(dark),
        }]
    })
}

/// Strips userinfo and sensitive query/fragment parameters (`token`, `key`, `secret`, `auth`,
/// `code`, passwords, sessions, signatures) before interpolating a browser URL into agent prompts.
pub fn sanitize_url_for_prompt(raw: &str) -> String {
    let trimmed = raw.trim();
    let Ok(mut parsed) = Url::parse(trimmed) else {
        return trimmed
            .split(['?', '#'])
            .next()
            .unwrap_or(trimmed)
            .to_owned();
    };
    let _ = parsed.set_username("");
    let _ = parsed.set_password(None);

    let kept_query: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| !is_sensitive_param_key(k))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if kept_query.is_empty() {
        parsed.set_query(None);
    } else {
        let mut pairs = parsed.query_pairs_mut();
        pairs.clear();
        for (k, v) in kept_query {
            pairs.append_pair(&k, &v);
        }
    }

    if let Some(frag) = parsed.fragment()
        && fragment_has_sensitive_param(frag)
    {
        parsed.set_fragment(None);
    }
    parsed.to_string()
}

fn is_sensitive_param_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if matches!(
        lower.as_str(),
        "token"
            | "key"
            | "apikey"
            | "secret"
            | "auth"
            | "authorization"
            | "code"
            | "password"
            | "passwd"
            | "pwd"
            | "jwt"
            | "session"
            | "sid"
            | "sig"
            | "signature"
            | "credential"
            | "credentials"
            | "bearer"
            | "cookie"
            | "oauth"
            | "ticket"
    ) {
        return true;
    }
    lower.split(['_', '-', '.', '[', ']']).any(|seg| {
        matches!(
            seg,
            "token"
                | "key"
                | "apikey"
                | "secret"
                | "auth"
                | "code"
                | "password"
                | "passwd"
                | "pwd"
                | "jwt"
                | "session"
                | "sig"
                | "signature"
                | "credential"
                | "credentials"
                | "bearer"
                | "cookie"
                | "oauth"
        )
    })
}

fn fragment_has_sensitive_param(fragment: &str) -> bool {
    let trimmed = fragment.trim_start_matches('?');
    trimmed.split('&').any(|part| {
        part.split_once('=')
            .is_some_and(|(k, _)| is_sensitive_param_key(k))
    })
}
