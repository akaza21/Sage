//! The pictures an answer names, bounded under `UnifiedImageBudget` across split panes (`#1391`).
//! Only files of the project are read, never the web.

use std::sync::Arc;

use gpui::{App, AppContext as _, Entity, Image, ImageSource, SharedString};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;

use super::image_budget::{
    ImageCacheKey, ImageOwner, MAX_UNIFIED_IMAGE_DECODED_BYTES, UnifiedImageBudget,
    drop_budget_images,
};
use super::image_cache::decode_workspace_thumbnail_for_host;
use super::md_links::{MarkdownLinkTarget, resolve_cached_link};
use super::selectable_md::{ChatScopeSlot, SelectionScope};
use crate::agent::{ChatSlot, resolve_slot_chat_id};
use sage_gpui_core::state::WorkbenchState;

pub(super) fn answer_picture(
    url: SharedString,
    scope: SelectionScope,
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
        let picture = kept_picture(scope, file, &state, cx)?;
        picture.use_render_image(window, cx).map(Ok)
    }))
}

fn chat_id_for_scope(state: &WorkbenchState, scope: SelectionScope) -> Option<String> {
    match scope {
        SelectionScope::ChatPane(ChatScopeSlot::Primary) => {
            resolve_slot_chat_id(state, ChatSlot::Primary)
        }
        SelectionScope::ChatPane(ChatScopeSlot::Secondary) => {
            resolve_slot_chat_id(state, ChatSlot::Secondary)
        }
        SelectionScope::ChatPane(ChatScopeSlot::Editor) => {
            resolve_slot_chat_id(state, ChatSlot::Editor)
        }
        _ => state.active_chat_id.clone(),
    }
}

fn kept_picture(
    scope: SelectionScope,
    file: ResourceRef,
    state: &Entity<WorkbenchState>,
    cx: &mut App,
) -> Option<Arc<Image>> {
    let (host, project_id, chat_id, disk_version) = {
        let opened = state.read(cx);
        let project_id = opened.active_project.as_ref()?.id.clone();
        let chat_id = chat_id_for_scope(opened, scope)?;
        let host = opened.active_host_id();
        let ver = opened.runtime.image_disk_version_for_host(
            host,
            &project_id,
            &file,
            opened.git_revision,
            opened.editor_save_revision,
        );
        (host, project_id, chat_id, ver)
    };
    let owner = ImageOwner { scope, chat_id };
    let key = ImageCacheKey::for_workspace(host, project_id.clone(), file.clone(), disk_version);
    let budget = cx.default_global::<UnifiedImageBudget>();
    if let Some(picture) = budget.lookup(&key, &owner) {
        return picture;
    }
    if budget.mark_pending(key.clone(), owner.clone()) {
        read_picture(host, project_id, file, key, owner, state, cx);
    }
    None
}

fn read_picture(
    host: HostId,
    project_id: String,
    file: ResourceRef,
    key: ImageCacheKey,
    owner: ImageOwner,
    state: &Entity<WorkbenchState>,
    cx: &mut App,
) {
    let runtime = state.read(cx).runtime.clone();
    let read = cx.background_spawn(async move {
        decode_workspace_thumbnail_for_host(&runtime, host, &project_id, &file)
    });
    let state = state.downgrade();
    cx.spawn(async move |cx| {
        let (image, stat_ver) = read.await;
        cx.update(|cx| {
            let still_active = state.upgrade().is_some_and(|st| {
                chat_id_for_scope(st.read(cx), owner.scope).as_deref()
                    == Some(owner.chat_id.as_str())
            });
            if !still_active {
                let mut dropped = Vec::new();
                if let Some(old) = cx
                    .default_global::<UnifiedImageBudget>()
                    .cancel_pending_job(&key, &owner)
                {
                    dropped.push(old);
                }
                dropped.extend(image);
                drop_budget_images(dropped, cx);
                return;
            }
            let final_key = key.with_disk_version(stat_ver);
            let dropped = {
                let budget = cx.default_global::<UnifiedImageBudget>();
                budget.finish_job();
                budget.insert_decoded(final_key, owner, image, MAX_UNIFIED_IMAGE_DECODED_BYTES)
            };
            drop_budget_images(dropped, cx);
            let _ = state.update(cx, |_, cx| cx.notify());
        });
    })
    .detach();
}
