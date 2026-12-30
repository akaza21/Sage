use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, FontWeight, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use url::Url;

use super::ArtifactFile;
use super::html_media::MediaBlob;
use super::html_sandbox::EphemeralHtmlServer;
use crate::browser::{BrowserPane, SandboxBridgeEvent};
use crate::editor::image_tab::format_byte_size;
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::{tinted_icon, toast, words};

pub fn validate_safe_media_url(raw: &str) -> Result<String, String> {
    let url = Url::parse(raw.trim()).map_err(|_| "Invalid media URL.")?;
    if matches!(url.scheme(), "http" | "https") {
        Ok(url.into())
    } else {
        Err("Blocked non-HTTP(S) media URL.".to_owned())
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
    ) -> Result<Self, String> {
        let dark = state.read(cx).palette().is_dark;
        let server = EphemeralHtmlServer::start_media(blob, title, dark)?;
        let (url, token) = (server.url.clone(), server.auth_token.clone());
        let media_url = server
            .media_url
            .clone()
            .ok_or_else(|| "Media route unavailable.".to_owned())?;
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

    pub fn codec_error(&self) -> Option<&str> {
        self.codec_error.as_deref()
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
    let row = h_flex().gap(px(3.0)).h(px(34.0));
    row.children(bars).into_any_element()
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

pub(crate) type MediaPlayToggle = Rc<dyn Fn(&mut Window, &mut App)>;

pub(crate) fn render_media_card_with_slot(
    file: &ArtifactFile,
    is_audio: bool,
    live: Option<&MediaLivePreview>,
    on_toggle_play: Option<MediaPlayToggle>,
) -> AnyElement {
    let p = file.palette;
    let source = Some(file.text.trim()).filter(|source| !source.is_empty());
    let is_data_media = source.is_some_and(|s| s.to_ascii_lowercase().starts_with("data:"));
    let open = source.and_then(|source| validate_safe_media_url(source).ok());
    let playing = live.is_some();
    let visual = if let Some(live) = live {
        live.render(&file.id, &p)
    } else if is_audio {
        render_sound_bars(&file.title, p)
    } else {
        render_poster(p)
    };
    let note = if playing {
        if is_audio {
            "Playing audio via loopback range stream"
        } else {
            "Playing video via loopback range stream"
        }
    } else if is_audio {
        "Audio artifact · Zero idle RAM"
    } else {
        "Video artifact · Zero idle RAM"
    };
    let play_btn = on_toggle_play
        .filter(|_| is_data_media || playing)
        .map(|cb| {
            Button::new(SharedString::from(format!("{}-media-play", file.id)))
                .debug_selector({
                    let id = file.id.clone();
                    move || format!("{id}-media-play")
                })
                .xsmall()
                .primary()
                .label(if playing { "Stop" } else { "Play" })
                .on_click(move |_, window, cx| cb(window, cx))
        });
    let open = open.map(|url| {
        let state = file.state.clone();
        let btn = Button::new(SharedString::from(format!("{}-media-open", file.id)))
            .xsmall()
            .label("Open in System Player")
            .on_click(move |_, _, cx| {
                cx.open_url(&url);
                toast(&state, "Opened media in system player.", false, cx);
            });
        if is_data_media { btn } else { btn.primary() }
    });
    let reference = source.unwrap_or(&file.title).to_owned();
    let title = h_flex()
        .gap(px(6.0))
        .min_w_0()
        .child(file.badge(file.language.trim().to_ascii_uppercase()))
        .child(
            words(12.5, p.text_primary, file.title.clone())
                .font_weight(FontWeight::SEMIBOLD)
                .truncate(),
        );
    let row = || h_flex().justify_between().gap(px(8.0));
    file.card()
        .p(px(12.0))
        .gap(px(10.0))
        .child(row().child(title).when(!file.text.is_empty(), |row| {
            row.child(
                words(11.0, p.text_muted, format_byte_size(file.text.len()))
                    .font_family(MONO_FONT_FAMILY)
                    .flex_shrink_0(),
            )
        }))
        .child(visual)
        .child(
            row().child(words(11.0, p.text_dim, note)).child(
                h_flex()
                    .gap(px(4.0))
                    .children(play_btn)
                    .children(open)
                    .child(file.copy_button(
                        "media",
                        "Copy reference",
                        reference.into(),
                        "Copied media reference",
                    )),
            ),
        )
        .into_any_element()
}

pub(super) fn render_media_card(file: &ArtifactFile, is_audio: bool) -> AnyElement {
    render_media_card_with_slot(file, is_audio, None, None)
}
