use std::rc::Rc;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, Task, Window, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::{Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_gpui_core::browser::SandboxBridgeEvent;
use sage_gpui_core::theme::{MONO_FONT_FAMILY, SagePalette};
use sage_gpui_core::ui::{toast, words};
use sage_gpui_diagrams::mermaid::viewers::{
    ArtifactFile, MediaLivePreview, load_media_blob_for_source, render_media_card_with_slot,
};

use super::AgentRightPane;
use super::artifact_diff::render_code_comment_gutter;
use super::artifact_sync::HtmlSlotKey;
use super::artifacts::ChatArtifact;

pub(crate) const MAX_STAGED_PROMPT_CHARS: usize = 1000;
const MAX_STAGED_PROMPT_LINES: usize = 24;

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

pub(super) enum MediaLiveSlot {
    Loading {
        key: MediaSlotKey,
        _task: Task<()>,
    },
    Playing {
        key: MediaSlotKey,
        live: MediaLivePreview,
    },
}

impl MediaLiveSlot {
    pub(super) fn key(&self) -> &MediaSlotKey {
        match self {
            Self::Loading { key, .. } | Self::Playing { key, .. } => key,
        }
    }

    pub(super) fn playing(&self) -> Option<&MediaLivePreview> {
        match self {
            Self::Playing { live, .. } => Some(live),
            Self::Loading { .. } => None,
        }
    }

    pub(super) fn playing_mut(&mut self) -> Option<&mut MediaLivePreview> {
        match self {
            Self::Playing { live, .. } => Some(live),
            Self::Loading { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingHtmlExport {
    pub owner: HtmlSlotKey,
    pub filename: String,
    pub mime: String,
    pub content: String,
}

pub(super) fn visible_staged_prompt(raw: &str) -> (String, Vec<String>) {
    let cleaned = sage_gpui_core::browser::strip_invisible_unicode(raw);
    let mut lines: Vec<String> = Vec::new();
    let (mut used, mut prev_empty, mut om_l, mut om_c) = (0usize, true, 0usize, 0usize);
    for raw_line in cleaned.lines() {
        let t = raw_line.trim_end();
        if lines.len() >= MAX_STAGED_PROMPT_LINES {
            om_l += usize::from(!t.is_empty());
            continue;
        }
        if t.is_empty() {
            if !prev_empty && used < MAX_STAGED_PROMPT_CHARS {
                (used, prev_empty) = (used + 1, true);
                lines.push(String::new());
            }
            continue;
        }
        let sep = usize::from(!lines.is_empty());
        let rem = MAX_STAGED_PROMPT_CHARS.saturating_sub(used + sep);
        if rem == 0 {
            om_l += 1;
            continue;
        }
        let clipped: String = t.chars().take(rem).collect();
        let kept = clipped.chars().count();
        om_c += t.chars().count().saturating_sub(kept);
        (used, prev_empty) = (used + sep + kept, false);
        lines.push(clipped);
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let payload = lines.join("\n");
    let mut details = lines;
    let lw = if om_l == 1 { "line" } else { "lines" };
    let cw = if om_c == 1 { "character" } else { "characters" };
    match (om_l, om_c) {
        (0, 0) => {}
        (0, c) => details.push(format!("{c} more {cw} were left out")),
        (l, 0) => details.push(format!("{l} more {lw} were left out")),
        (l, c) => details.push(format!("{l} more {lw} and {c} {cw} were left out")),
    }
    (payload, details)
}

impl AgentRightPane {
    pub(super) fn on_sandbox_bridge_event(
        &mut self,
        event: SandboxBridgeEvent,
        owner: HtmlSlotKey,
        window_title: String,
        cx: &mut Context<Self>,
    ) {
        match event {
            SandboxBridgeEvent::StagePrompt { text }
            | SandboxBridgeEvent::McpMessage { text, .. } => {
                let (payload, details) = visible_staged_prompt(&text);
                if payload.is_empty() {
                    return;
                }
                let chat_key = self.state.read(cx).active_chat_key();
                let artifact_id = owner.artifact_id;
                self.state.update(cx, |s, cx| {
                    s.upsert_deduped_context_chip(
                        &chat_key,
                        format!("html-bridge:{artifact_id}"),
                        format!("{window_title} draft"),
                        payload,
                        details,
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
                    owner,
                    filename,
                    mime,
                    content,
                });
            }
            SandboxBridgeEvent::MediaCodecError { message }
            | SandboxBridgeEvent::ExportRefused { message } => {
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
        if let Some(slot) = self.media_live.as_ref().filter(|slot| slot.key() == &key) {
            if matches!(slot, MediaLiveSlot::Loading { .. }) {
                return;
            }
            self.media_live = None;
            cx.notify();
            return;
        }
        let (pid, rt, state) = {
            let s = self.state.read(cx);
            (
                s.active_project
                    .as_ref()
                    .map(|p| p.id.clone())
                    .unwrap_or_default(),
                s.runtime.clone(),
                self.state.clone(),
            )
        };
        let load_key = key.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { load_media_blob_for_source(&rt, &pid, &source) })
                .await;
            let _ = this.update_in(cx, |pane, window, cx| {
                if !pane
                    .media_live
                    .as_ref()
                    .is_some_and(|slot| slot.key() == &load_key)
                {
                    return;
                }
                let blob = match res {
                    Ok(blob) => blob,
                    Err(err) => {
                        pane.media_live = None;
                        toast(&state, err.to_string(), true, cx);
                        cx.notify();
                        return;
                    }
                };
                let entity = cx.entity().downgrade();
                match MediaLivePreview::start(
                    blob,
                    &title,
                    state.clone(),
                    move |msg, cx| {
                        let _ = entity.update(cx, |pane, cx| {
                            if let Some(live) = pane
                                .media_live
                                .as_mut()
                                .and_then(MediaLiveSlot::playing_mut)
                            {
                                live.set_codec_error(msg);
                                cx.notify();
                            }
                        });
                    },
                    window,
                    cx,
                ) {
                    Ok(live) => {
                        pane.media_live = Some(MediaLiveSlot::Playing {
                            key: load_key,
                            live,
                        });
                    }
                    Err(err) => {
                        pane.media_live = None;
                        toast(&state, err.to_string(), true, cx);
                    }
                }
                cx.notify();
            });
        });
        self.media_live = Some(MediaLiveSlot::Loading { key, _task: task });
        cx.notify();
    }
}

pub(super) fn sync_html_ui_owner(
    html_ui: &mut HtmlTransientState,
    active: bool,
    owner: &HtmlSlotKey,
) {
    if !active {
        *html_ui = HtmlTransientState::default();
        return;
    }
    if html_ui.spatial_owner.as_ref() != Some(owner) {
        html_ui.spatial_comment_mode = false;
        html_ui.spatial_owner = Some(owner.clone());
    }
    if html_ui
        .pending_export
        .as_ref()
        .is_some_and(|e| &e.owner != owner)
    {
        html_ui.pending_export = None;
    }
}

impl AgentRightPane {
    pub(super) fn clear_html_transient_state(&mut self) {
        self.html_ui = HtmlTransientState::default();
    }
}

pub(super) fn render_code_mode(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    active_version: u32,
    current: &str,
    is_dirty: bool,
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
        render_code_comment_gutter(pane, sel, active_version, current, p, cx)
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
    version_and_hash: (u32, u64),
    is_audio: bool,
    current: &str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let (active_version, content_hash) = version_and_hash;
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
    let matching_slot = pane.media_live.as_ref().filter(|slot| slot.key() == &key);
    let is_loading = matches!(matching_slot, Some(MediaLiveSlot::Loading { .. }));
    let live = matching_slot.and_then(MediaLiveSlot::playing);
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
        media_ctx: None,
    };
    render_media_card_with_slot(
        &file,
        is_audio,
        live,
        is_loading,
        Some(Rc::new(move |window, cx| {
            let (key, title, source) = (key.clone(), title.clone(), source.clone());
            let _ = ent.update(cx, |pane, cx| {
                pane.toggle_media_live_preview(key, title, source, window, cx)
            });
        })),
    )
}
