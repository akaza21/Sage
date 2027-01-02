use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

use gpui::{
    AnyElement, App, Entity, FontWeight, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::artifacts::ArtifactMediaManifest;
use url::Url;

use super::html_media::{
    MediaBlob, extension_for_media_mime, is_data_url_prefix, is_playable_media_source,
};
use super::html_sandbox::EphemeralHtmlServer;
use super::media_load::{LoadedMediaImage, resolve_manifest_local_path};
use super::{ArtifactFile, DiagramViewerError};
use sage_gpui_core::browser::{BrowserPane, SandboxBridgeEvent};
use sage_gpui_core::file_actions::open_path_externally;
use sage_gpui_core::image_helpers::format_byte_size;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{MONO_FONT_FAMILY, SagePalette};
use sage_gpui_core::ui::{tinted_icon, toast, words};

const MAX_TEMP_OPEN_FILES: usize = 16;

fn prune_temp_open_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            meta.is_file()
                .then(|| (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), e.path()))
        })
        .collect();
    if files.len() <= MAX_TEMP_OPEN_FILES {
        return;
    }
    files.sort_by_key(|(t, _)| *t);
    for (_, path) in files.iter().take(files.len() - MAX_TEMP_OPEN_FILES) {
        let _ = std::fs::remove_file(path);
    }
}

fn write_temp_media(prefix: &str, ext: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    let dir = std::env::temp_dir().join("sage-media-open");
    let path = dir.join(format!("{prefix}-{:016x}.{ext}", h.finish()));
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::write(&path, bytes))
        .map_err(|e| e.to_string())?;
    prune_temp_open_dir(&dir);
    Ok(path)
}

fn open_data_media_externally(data_url: String, st: &Entity<WorkbenchState>, cx: &mut App) {
    let state = st.clone();
    cx.spawn(async move |cx| {
        let res = cx
            .background_executor()
            .spawn(async move {
                let blob = MediaBlob::from_data_url(&data_url).map_err(|e| e.to_string())?;
                let ext = extension_for_media_mime(blob.mime)
                    .ok_or_else(|| "Unsupported media format for system player.".to_owned())?;
                let path = write_temp_media("media", ext, &blob.bytes)?;
                open_path_externally(&path).map_err(|e| e.to_string())
            })
            .await;
        cx.update(|cx| match res {
            Ok(()) => toast(&state, "Opened media in system player.", false, cx),
            Err(err) => toast(&state, err, true, cx),
        });
    })
    .detach();
}

pub(super) fn open_media_in_default_app(
    d: &LoadedMediaImage,
    st: &Entity<WorkbenchState>,
    cx: &mut App,
) {
    let (local_path, raw, state) = (d.local_path.clone(), d.raw.clone(), st.clone());
    cx.spawn(async move |cx| {
        let res = cx
            .background_executor()
            .spawn(async move {
                if let Some(path) = local_path {
                    return open_path_externally(&path).map_err(|e| e.to_string());
                }
                let ext = raw.format().extension();
                if !matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp") {
                    return Err("Opening this format externally is blocked for safety.".into());
                }
                let path = write_temp_media("img", ext, raw.bytes())?;
                open_path_externally(&path).map_err(|e| e.to_string())
            })
            .await;
        cx.update(|cx| match res {
            Ok(()) => toast(&state, "Opened image in default app.", false, cx),
            Err(err) => toast(&state, err, true, cx),
        });
    })
    .detach();
}

pub fn validate_safe_media_url(raw: &str) -> Result<String, DiagramViewerError> {
    let url = Url::parse(raw.trim())
        .map_err(|_| DiagramViewerError::InvalidInput("Invalid media URL.".into()))?;
    match url.scheme() {
        "http" | "https" => Ok(url.into()),
        _ => Err(DiagramViewerError::UnsafeSource(
            "Blocked non-HTTP(S) media URL.".into(),
        )),
    }
}

pub struct MediaLivePreview {
    browser: Entity<BrowserPane>,
    _server: EphemeralHtmlServer,
    codec_error: Option<String>,
}

impl MediaLivePreview {
    pub fn start(
        blob: MediaBlob,
        title: &str,
        state: Entity<WorkbenchState>,
        on_codec_error: impl Fn(String, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self, DiagramViewerError> {
        let dark = state.read(cx).palette().is_dark;
        let server = EphemeralHtmlServer::start_media(blob, title, dark)?;
        let (url, token) = (server.url.clone(), server.auth_token.clone());
        let media_url = server
            .media_url
            .clone()
            .ok_or_else(|| DiagramViewerError::Media("Media route unavailable.".into()))?;
        let browser = cx.new(|cx| {
            BrowserPane::new_media_sandbox(state, url.clone(), media_url, token, window, cx)
        });
        browser.update(cx, |b, cx| {
            b.set_sandbox_bridge_handler(Rc::new(move |ev, cx| {
                if let SandboxBridgeEvent::MediaCodecError { message } = ev {
                    on_codec_error(message, cx);
                }
            }));
            b.load_url(url, window, cx);
        });
        Ok(Self {
            browser,
            _server: server,
            codec_error: None,
        })
    }

    pub fn set_codec_error(&mut self, msg: String) {
        self.codec_error = Some(msg);
    }

    pub fn render(&self, id: &str, p: &SagePalette) -> AnyElement {
        v_flex()
            .debug_selector(|| format!("{id}-media-live"))
            .w_full()
            .h(px(260.0))
            .rounded(px(8.0))
            .overflow_hidden()
            .border_1()
            .border_color(p.hairline)
            .bg(p.window)
            .child(self.browser.clone())
            .when_some(self.codec_error.clone(), |el, msg| {
                el.child(
                    h_flex()
                        .px(px(10.0))
                        .py(px(6.0))
                        .bg(p.subcard)
                        .border_t_1()
                        .border_color(p.hairline)
                        .child(words(11.0, p.danger, msg)),
                )
            })
            .into_any_element()
    }
}

fn render_sound_bars(title: &str, p: SagePalette) -> AnyElement {
    let mut hasher = DefaultHasher::new();
    title.hash(&mut hasher);
    let seed = hasher.finish().wrapping_mul(31);
    let bars = (0..32u64).map(|i| {
        let height = (seed.wrapping_add(i * 17) ^ (i * 13)) % 24;
        let is_bright = i % 3 == 0;
        div()
            .w(px(3.0))
            .h(px(8.0 + height as f32))
            .rounded(px(2.0))
            .bg(if is_bright {
                p.accent
            } else {
                p.hairline_strong
            })
    });
    h_flex()
        .gap(px(3.0))
        .h(px(34.0))
        .children(bars)
        .into_any_element()
}

fn render_poster(p: SagePalette) -> AnyElement {
    v_flex()
        .w_full()
        .h(px(160.0))
        .rounded(px(8.0))
        .bg(p.window)
        .border_1()
        .border_color(p.hairline)
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(
            h_flex()
                .size(px(40.0))
                .rounded_full()
                .bg(p.row_selected)
                .justify_center()
                .child(tinted_icon(AssetIcon::Images, 18.0, p.accent_text)),
        )
        .child(words(
            11.0,
            p.text_muted,
            "Zero idle video decoding · Play lazily or open in system player",
        ))
        .into_any_element()
}

pub type MediaPlayToggle = Rc<dyn Fn(&mut Window, &mut App)>;

pub fn render_media_card_with_slot(
    file: &ArtifactFile,
    is_audio: bool,
    live: Option<&MediaLivePreview>,
    is_loading: bool,
    on_toggle_play: Option<MediaPlayToggle>,
) -> AnyElement {
    let p = file.palette;
    let source = Some(file.text.trim()).filter(|source| !source.is_empty());
    let manifest = source.and_then(ArtifactMediaManifest::parse);
    let is_data_media = manifest.is_none() && source.is_some_and(is_data_url_prefix);
    let is_playable = source.is_some_and(is_playable_media_source);
    let playing = live.is_some();
    let visual = if let Some(live) = live {
        live.render(&file.id, &p)
    } else if is_audio {
        render_sound_bars(&file.title, p)
    } else {
        render_poster(p)
    };
    let note = match (playing, is_audio) {
        (true, true) => "Playing audio via loopback range stream",
        (true, false) => "Playing video via loopback range stream",
        (false, true) => "Audio artifact · Zero idle RAM",
        (false, false) => "Video artifact · Zero idle RAM",
    };
    let play_btn = on_toggle_play
        .filter(|_| is_playable || playing || is_loading)
        .map(|cb| {
            let label = if playing {
                "Stop"
            } else if is_loading {
                "Loading\u{2026}"
            } else {
                "Play"
            };
            Button::new(SharedString::from(format!("{}-media-play", file.id)))
                .debug_selector({
                    let id = file.id.clone();
                    move || format!("{id}-media-play")
                })
                .xsmall()
                .primary()
                .disabled(is_loading)
                .label(label)
                .on_click(move |_, window, cx| cb(window, cx))
        });
    let open = if let Some(m) = manifest.clone() {
        let state = file.state.clone();
        Some(
            Button::new(SharedString::from(format!("{}-media-open", file.id)))
                .xsmall()
                .primary()
                .label("Open in System Player")
                .on_click(move |_, _, cx| {
                    let (pid, rt) = {
                        let s = state.read(cx);
                        (
                            s.active_project
                                .as_ref()
                                .map(|p| p.id.clone())
                                .unwrap_or_default(),
                            s.runtime.clone(),
                        )
                    };
                    let (manifest, st) = (m.clone(), state.clone());
                    cx.spawn(async move |cx| {
                        let res = cx
                            .background_executor()
                            .spawn(async move {
                                let path = resolve_manifest_local_path(&rt, &pid, &manifest)
                                    .ok_or_else(|| {
                                        "Media file is not available locally.".to_owned()
                                    })?;
                                open_path_externally(&path).map_err(|e| e.public_message())
                            })
                            .await;
                        cx.update(|cx| match res {
                            Ok(()) => toast(&st, "Opened media in system player.", false, cx),
                            Err(err) => toast(&st, err, true, cx),
                        });
                    })
                    .detach();
                }),
        )
    } else if is_data_media && let Some(raw) = source {
        let (raw, state) = (raw.to_owned(), file.state.clone());
        Some(
            Button::new(SharedString::from(format!("{}-media-open", file.id)))
                .debug_selector({
                    let id = file.id.clone();
                    move || format!("{id}-media-open")
                })
                .xsmall()
                .label("Open in System Player")
                .on_click(move |_, _, cx| open_data_media_externally(raw.clone(), &state, cx)),
        )
    } else {
        source
            .and_then(|source| validate_safe_media_url(source).ok())
            .map(|url| {
                let state = file.state.clone();
                Button::new(SharedString::from(format!("{}-media-open", file.id)))
                    .xsmall()
                    .primary()
                    .label("Open in System Player")
                    .on_click(move |_, _, cx| {
                        cx.open_url(&url);
                        toast(&state, "Opened media in system player.", false, cx);
                    })
            })
    };
    let size_bytes = manifest
        .as_ref()
        .map(|m| m.bytes as usize)
        .unwrap_or(file.text.len());
    let reference = manifest
        .as_ref()
        .and_then(|m| m.relative_path.as_deref().or(m.sha256.as_deref()))
        .or(source)
        .unwrap_or(&file.title)
        .to_owned();
    let title = h_flex()
        .gap(px(6.0))
        .min_w_0()
        .child(file.badge(file.language.trim().to_ascii_uppercase()))
        .child(
            words(12.5, p.text_primary, file.title.clone())
                .font_weight(FontWeight::SEMIBOLD)
                .truncate(),
        );
    let row = || h_flex().w_full().min_w_0().justify_between().gap(px(8.0));
    let footer = h_flex()
        .w_full()
        .min_w_0()
        .flex_wrap()
        .justify_between()
        .gap(px(6.0))
        .child(words(11.0, p.text_dim, note).min_w_0().truncate())
        .child(
            h_flex()
                .flex_shrink_0()
                .max_w_full()
                .flex_wrap()
                .gap(px(4.0))
                .children(play_btn)
                .children(open)
                .child(file.copy_button(
                    "media",
                    "Copy reference",
                    reference.into(),
                    "Copied media reference",
                )),
        );
    file.card()
        .p(px(12.0))
        .gap(px(10.0))
        .child(row().child(title).when(size_bytes > 0, |row| {
            row.child(
                words(11.0, p.text_muted, format_byte_size(size_bytes))
                    .font_family(MONO_FONT_FAMILY)
                    .flex_shrink_0(),
            )
        }))
        .child(visual)
        .child(footer)
        .into_any_element()
}

pub(super) fn render_media_card(file: &ArtifactFile, is_audio: bool) -> AnyElement {
    render_media_card_with_slot(file, is_audio, None, false, None)
}
