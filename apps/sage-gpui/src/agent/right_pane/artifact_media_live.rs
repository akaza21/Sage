use std::rc::Rc;

use gpui::{AnyElement, Context, Window};

use crate::browser::SandboxBridgeEvent;
use crate::mermaid::viewers::html_media::MediaBlob;
use crate::mermaid::viewers::{ArtifactFile, MediaLivePreview, render_media_card_with_slot};
use crate::theme::SagePalette;
use crate::ui::{copy_and_toast, toast};

use super::AgentRightPane;
use super::artifact_sync::HtmlSlotKey;
use super::artifacts::ChatArtifact;

impl AgentRightPane {
    pub(super) fn on_sandbox_bridge_event(
        &mut self,
        event: SandboxBridgeEvent,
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
                self.state.update(cx, |s, cx| {
                    s.upsert_deduped_context_chip(
                        &chat_key,
                        format!("html-bridge:{window_title}"),
                        window_title,
                        text,
                        Vec::new(),
                        cx,
                    );
                    s.request_composer_focus();
                    cx.notify();
                });
            }
            SandboxBridgeEvent::ExportData {
                filename,
                mime,
                content,
            } => {
                let label = format!("Copied {filename} ({mime})");
                copy_and_toast(&self.state, content, &label, cx);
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
        key: HtmlSlotKey,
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
}

pub(super) fn render_av_media_body(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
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
    let key = HtmlSlotKey {
        chat_id,
        artifact_id: sel.id.clone(),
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
