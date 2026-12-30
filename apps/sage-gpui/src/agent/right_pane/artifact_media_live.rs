use std::rc::Rc;

use gpui::{
    AnyElement, Context, IntoElement as _, ParentElement as _, Styled as _, Window, div, px,
    relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::{Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::browser::SandboxBridgeEvent;
use crate::mermaid::viewers::html_media::MediaBlob;
use crate::mermaid::viewers::{ArtifactFile, MediaLivePreview, render_media_card_with_slot};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::{toast, words};

use super::AgentRightPane;
use super::artifact_diff::render_code_comment_gutter;
use super::artifact_model::ArtifactComment;
use super::artifact_sync::HtmlSlotKey;
use super::artifacts::ChatArtifact;

#[derive(Default)]
pub(super) struct HtmlTransientState {
    pub(super) spatial_comment_mode: bool,
    pub(super) spatial_owner: Option<HtmlSlotKey>,
    pub(super) pending_export: Option<PendingHtmlExport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct MediaSlotKey {
    pub chat_id: String,
    pub artifact_id: String,
    pub version: u32,
    pub content_hash: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingHtmlExport {
    pub artifact_id: String,
    pub filename: String,
    pub mime: String,
    pub content: String,
}

impl AgentRightPane {
    pub(super) fn on_sandbox_bridge_event(
        &mut self,
        event: SandboxBridgeEvent,
        artifact_id: String,
        window_title: String,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, Ok(preview))) = self.html_live.as_mut() {
            preview.handle_bridge_event(&event);
        }
        match event {
            SandboxBridgeEvent::StagePrompt { text }
            | SandboxBridgeEvent::McpMessage { text, .. } => {
                let chat_key = self.state.read(cx).active_chat_key();
                let details: Vec<String> = text.lines().take(24).map(str::to_owned).collect();
                let preview = if details.is_empty() {
                    vec![text.clone()]
                } else {
                    details
                };
                self.state.update(cx, |s, cx| {
                    s.upsert_deduped_context_chip(
                        &chat_key,
                        format!("html-bridge:{artifact_id}"),
                        format!("{window_title} draft"),
                        text,
                        preview,
                        cx,
                    );
                    cx.notify();
                });
            }
            SandboxBridgeEvent::ExportData {
                filename,
                mime,
                content,
            } => {
                self.html_ui.pending_export = Some(PendingHtmlExport {
                    artifact_id,
                    filename,
                    mime,
                    content,
                });
            }
            SandboxBridgeEvent::MediaCodecError { message } => {
                toast(&self.state, message, true, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn toggle_media_live_preview(
        &mut self,
        key: MediaSlotKey,
        title: String,
        source: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.media_live.as_ref().is_some_and(|(k, _)| k == &key) {
            self.media_live = None;
            cx.notify();
            return;
        }
        let blob = match MediaBlob::from_data_url(&source) {
            Ok(blob) => blob,
            Err(err) => {
                toast(&self.state, err, true, cx);
                return;
            }
        };
        let entity = cx.entity().downgrade();
        match MediaLivePreview::start(
            blob,
            &title,
            self.state.clone(),
            move |msg, cx| {
                let _ = entity.update(cx, |pane, cx| {
                    if let Some((_, live)) = pane.media_live.as_mut() {
                        live.set_codec_error(msg);
                        cx.notify();
                    }
                });
            },
            window,
            cx,
        ) {
            Ok(live) => self.media_live = Some((key, live)),
            Err(err) => toast(&self.state, err, true, cx),
        }
        cx.notify();
    }

    pub(super) fn reset_html_transient_state_for(&mut self, slot: &HtmlSlotKey) {
        if self.html_ui.spatial_owner.as_ref() != Some(slot) {
            self.html_ui.spatial_comment_mode = false;
            self.html_ui.spatial_owner = Some(slot.clone());
        }
        if self
            .html_ui
            .pending_export
            .as_ref()
            .is_some_and(|e| e.artifact_id != slot.artifact_id)
        {
            self.html_ui.pending_export = None;
        }
    }

    pub(super) fn clear_html_transient_state(&mut self) {
        self.html_ui = HtmlTransientState::default();
    }
}

pub(super) fn render_code_mode(
    pane: &AgentRightPane,
    current: &str,
    is_dirty: bool,
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let (lines, chars) = (current.lines().count().max(1), current.chars().count());
    let gutter_open = pane.artifact_editor.code_gutter_open;
    let (source, color) = if is_dirty {
        ("Modified", p.accent_text)
    } else {
        ("Source", p.text_muted)
    };
    let toggle_btn = Button::new("rp-art-code-gutter-toggle")
        .debug_selector(|| "rp-art-code-gutter-toggle".into())
        .xsmall()
        .ghost()
        .icon(AssetIcon::MessageSquare)
        .label(if gutter_open {
            "Edit source"
        } else {
            "Line comments"
        })
        .on_click(cx.listener(|t, _, _, cx| {
            t.artifact_editor.code_gutter_open = !t.artifact_editor.code_gutter_open;
            cx.notify();
        }));
    let stats = words(11.0, p.text_dim, format!("{lines} lines · {chars} chars"))
        .font_family(MONO_FONT_FAMILY);
    let status = h_flex()
        .flex_shrink_0()
        .justify_between()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(5.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(
            h_flex()
                .gap(px(8.0))
                .child(words(11.0, color, source))
                .child(toggle_btn),
        )
        .child(stats);
    let body = if gutter_open {
        render_code_comment_gutter(pane, current, comments, p, cx)
    } else {
        let ta = Textarea::new(&pane.artifact_editor.editor_input)
            .h(relative(1.0))
            .bordered(true)
            .font_family(MONO_FONT_FAMILY)
            .text_xs();
        div()
            .flex_1()
            .min_h_0()
            .p(px(10.0))
            .child(ta)
            .into_any_element()
    };
    v_flex()
        .flex_1()
        .min_h_0()
        .child(status)
        .child(body)
        .into_any_element()
}

pub(super) fn render_av_media_body(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    active_version: u32,
    content_hash: u64,
    is_audio: bool,
    current: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let chat_id = pane
        .state
        .read(cx)
        .active_chat_id
        .clone()
        .unwrap_or_default();
    let key = MediaSlotKey {
        chat_id,
        artifact_id: sel.id.clone(),
        version: active_version,
        content_hash,
    };
    let live = pane
        .media_live
        .as_ref()
        .filter(|(k, _)| k == &key)
        .map(|(_, live)| live);
    let ent = cx.entity().downgrade();
    let title = sel.title.clone();
    let source = current.to_owned();
    let file = ArtifactFile {
        id: format!("rp-art-v-{}", sel.id),
        title: sel.title.clone(),
        text: current.to_owned().into(),
        language: sel.lang.clone(),
        state: pane.state.clone(),
        palette: *p,
    };
    render_media_card_with_slot(
        &file,
        is_audio,
        live,
        Some(Rc::new(move |window, cx| {
            let (key, title, source) = (key.clone(), title.clone(), source.clone());
            let _ = ent.update(cx, |pane, cx| {
                pane.toggle_media_live_preview(key, title, source, window, cx)
            });
        })),
    )
}
