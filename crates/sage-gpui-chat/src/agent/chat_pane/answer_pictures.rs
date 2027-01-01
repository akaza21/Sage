//! The pictures an answer names. Only files of the project are read, never the web.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, BorrowAppContext as _, Entity, Global, Image, ImageSource, SharedString,
};
use sage_domain::resource::ResourceRef;

use super::image_cache::decode_workspace_image;
use super::md_links::{MarkdownLinkTarget, resolve_cached_link};
use sage_gpui_core::state::WorkbenchState;

const MAX_PICTURES: usize = 64;
const MAX_KEPT_BYTES: usize = 128 * 1024 * 1024;

type PictureKey = (SharedString, ResourceRef);

/// The pictures of the open chat. One that can't be shown stays as `None`, so it is tried once.
#[derive(Default)]
struct AnswerPictures {
    chat_id: Option<String>,
    kept: HashMap<PictureKey, Option<Arc<Image>>>,
}

impl Global for AnswerPictures {}

pub(super) fn answer_picture(
    url: SharedString,
    item_id: SharedString,
    state: Entity<WorkbenchState>,
) -> ImageSource {
    ImageSource::Custom(Arc::new(move |window, cx| {
        let MarkdownLinkTarget::WorkspaceFile {
            root_id, rel_path, ..
        } = resolve_cached_link(&url, &state, cx)
        else {
            return None;
        };
        let file = ResourceRef {
            root_id,
            relative_path: rel_path,
        };
        let picture = kept_picture((item_id.clone(), file), &state, cx)?;
        picture.use_render_image(window, cx).map(Ok)
    }))
}

fn kept_picture(
    key: PictureKey,
    state: &Entity<WorkbenchState>,
    cx: &mut App,
) -> Option<Arc<Image>> {
    let chat_id = state.read(cx).active_chat_id.clone();
    let pictures = cx.default_global::<AnswerPictures>();
    if pictures.chat_id != chat_id {
        let left = std::mem::take(&mut pictures.kept);
        pictures.chat_id = chat_id;
        for picture in left.into_values().flatten() {
            picture.remove_asset(cx);
        }
    }
    let kept = &mut cx.default_global::<AnswerPictures>().kept;
    if let Some(picture) = kept.get(&key) {
        return picture.clone();
    }
    if kept.len() < MAX_PICTURES {
        kept.insert(key.clone(), None);
        read_picture(key, state, cx);
    }
    None
}

fn read_picture(key: PictureKey, state: &Entity<WorkbenchState>, cx: &mut App) {
    let opened = state.read(cx);
    let Some(project_id) = opened.active_project.as_ref().map(|it| it.id.clone()) else {
        return;
    };
    let (runtime, file) = (opened.runtime.clone(), key.1.clone());
    let read =
        cx.background_spawn(async move { decode_workspace_image(&runtime, &project_id, &file) });
    let state = state.downgrade();
    cx.spawn(async move |cx| {
        let Some(picture) = read.await else { return };
        let _ = state.update(cx, |_, cx| {
            cx.update_default_global(|pictures: &mut AnswerPictures, _| {
                let bytes = |picture: &Arc<Image>| picture.bytes().len();
                let kept: usize = pictures.kept.values().flatten().map(bytes).sum();
                if kept + bytes(&picture) <= MAX_KEPT_BYTES
                    && let Some(slot) = pictures.kept.get_mut(&key)
                {
                    *slot = Some(picture);
                }
            });
            cx.notify();
        });
    })
    .detach();
}
