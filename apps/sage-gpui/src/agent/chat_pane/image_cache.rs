//! Transcript image thumbnails decoded & downscaled off-thread under `UnifiedImageBudget` (`#1391`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{AppContext as _, Context, Image};
use sage_acp_protocol::contract::SageItemId;
use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;

use super::ChatPane;
use super::format::file_to_open;
use super::image_budget::{
    ImageCacheKey, ImageOwner, MAX_UNIFIED_IMAGE_DECODED_BYTES, UnifiedImageBudget,
    drop_budget_images, release_image_scope,
};
pub(super) use super::image_decode::format_of_file;
pub(crate) use super::image_decode::{
    decode_data_url_image, decode_data_url_thumbnail, decode_workspace_image,
    decode_workspace_thumbnail_for_host,
};
use crate::runtime::BackendRuntime;
use crate::state::LightboxImageItem;

const MAX_VIEWED_IMAGES: usize = 16;
const MAX_NAMES: usize = 256;
type WorkspaceImageCtx<'a> = (&'a BackendRuntime, HostId, Option<&'a str>, u64, u64);

pub(super) fn picture(
    label: String,
    caption: String,
    decoded: Option<Arc<Image>>,
) -> LightboxImageItem {
    LightboxImageItem {
        label,
        caption,
        decoded,
        data_url: None,
        resource: None,
        render_image: None,
        diagram_source: None,
        text_overlay: None,
        hit_index: None,
    }
}

pub(super) struct SentPicture {
    pub name: Option<String>,
    pub decoded: Option<Arc<Image>>,
}

#[derive(Default)]
pub(super) struct TurnImages {
    pub viewed: Vec<LightboxImageItem>,
    pub viewed_in_all: usize,
    pub sent: Vec<SentPicture>,
}

/// Lightweight per-pane handle tracking attachment display names and active chat ownership.
/// All decoded images live in the single GPUI global `UnifiedImageBudget` (`#1391`).
#[derive(Default)]
pub(super) struct ImageCache {
    active_chat_id: Option<String>,
    names: HashMap<String, Option<String>>,
    pub(super) revision: u64,
}

struct PendingDecodes {
    data_urls: Vec<(ImageCacheKey, String)>,
    workspace: Vec<(ImageCacheKey, ResourceRef)>,
}

impl ImageCache {
    fn lookup_or_queue_data_url(
        budget: &mut UnifiedImageBudget,
        owner: &ImageOwner,
        item_key: String,
        data_url: &str,
        pending: &mut PendingDecodes,
    ) -> Option<Arc<Image>> {
        let key = ImageCacheKey::for_data_url(item_key, data_url);
        if let Some(found) = budget.lookup(&key, owner) {
            return found;
        }
        if budget.mark_pending(key.clone(), owner.clone()) {
            pending.data_urls.push((key, data_url.to_owned()));
        }
        None
    }

    fn sent(
        &mut self,
        budget: &mut UnifiedImageBudget,
        owner: &ImageOwner,
        id: &SageItemId,
        data_url: &str,
        runtime: &BackendRuntime,
        pending: &mut PendingDecodes,
    ) -> SentPicture {
        let decoded = Self::lookup_or_queue_data_url(
            budget,
            owner,
            format!("att-img-{}", id.as_str()),
            data_url,
            pending,
        );
        if let Some(name) = self.names.get(id.as_str()) {
            return SentPicture {
                name: name.clone(),
                decoded,
            };
        }
        let name = match &decoded {
            Some(image) => runtime.attached_image_name(image.bytes()),
            None => runtime.attached_image_name_for_data_url(data_url),
        };
        if self.names.len() >= MAX_NAMES {
            self.names.clear();
        }
        self.names.insert(id.as_str().to_owned(), name.clone());
        SentPicture { name, decoded }
    }

    fn viewed(
        budget: &mut UnifiedImageBudget,
        owner: &ImageOwner,
        workspace_ctx: WorkspaceImageCtx<'_>,
        items: &[ItemProjection],
        sent: &[SageItemId],
        pending: &mut PendingDecodes,
    ) -> (Vec<LightboxImageItem>, usize) {
        let (runtime, host, project_id, git_rev, save_rev) = workspace_ctx;
        let mut viewed = Vec::new();
        let (mut pictures, mut files_seen) = (HashSet::new(), HashSet::new());
        let (mut copies_to_come, mut left_out) = (0_usize, 0);
        let mut is_new = |decoded: &Option<Arc<Image>>| {
            (decoded.as_ref()).is_none_or(|image| pictures.insert(image.id))
        };
        for item in items {
            match &item.content {
                ItemContent::Image {
                    media_type,
                    data_url,
                    ..
                } if !sent.contains(&item.id) => {
                    let is_copy = copies_to_come > 0;
                    copies_to_come = copies_to_come.saturating_sub(1);
                    if viewed.len() >= MAX_VIEWED_IMAGES {
                        left_out += usize::from(!is_copy);
                        continue;
                    }
                    let ending = media_type.as_str().rsplit('/').next().unwrap_or("img");
                    let label = format!("image-{}.{ending}", viewed.len() + 1);
                    let decoded = Self::lookup_or_queue_data_url(
                        budget,
                        owner,
                        format!("img-item-{}", item.id.as_str()),
                        data_url.as_str(),
                        pending,
                    );
                    if is_new(&decoded) {
                        viewed.push(LightboxImageItem {
                            data_url: Some(data_url.as_str().to_owned()),
                            ..picture(label, "Viewed image".to_owned(), decoded)
                        });
                    }
                }
                ItemContent::ToolCall {
                    presentation:
                        ToolPresentation::ImageView { label, resources }
                        | ToolPresentation::Read {
                            label, resources, ..
                        },
                    ..
                } => {
                    let files = resources.as_slice().iter().filter_map(file_to_open);
                    for file in files.filter(|f| format_of_file(&f.relative_path).is_some()) {
                        copies_to_come += 1;
                        let path = file.relative_path.as_str();
                        let dedupe_key = format!("img-res-{}:{path}", file.root_id);
                        if !files_seen.insert(dedupe_key) {
                            continue;
                        }
                        if viewed.len() >= MAX_VIEWED_IMAGES {
                            left_out += 1;
                            continue;
                        }
                        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
                        let decoded = project_id.and_then(|pid| {
                            let disk_version = runtime
                                .image_disk_version_for_host(host, pid, &file, git_rev, save_rev);
                            let cache_key =
                                ImageCacheKey::for_workspace(host, pid, file.clone(), disk_version);
                            if let Some(found) = budget.lookup(&cache_key, owner) {
                                return found;
                            }
                            if budget.mark_pending(cache_key.clone(), owner.clone()) {
                                pending.workspace.push((cache_key, file.clone()));
                            }
                            None
                        });
                        if is_new(&decoded) {
                            viewed.push(LightboxImageItem {
                                resource: Some(file),
                                ..picture(name, label.as_str().to_owned(), decoded)
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        let total = viewed.len() + left_out;
        (viewed, total)
    }
}

impl ChatPane {
    /// The pictures of every loaded turn, oldest turn first, backed by `UnifiedImageBudget`.
    pub(super) fn turn_images(
        &mut self,
        chat_id: Option<&str>,
        project_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Vec<TurnImages> {
        let scope = self.scope();
        if self.images.active_chat_id.as_deref() != chat_id {
            self.images.active_chat_id = chat_id.map(str::to_owned);
            self.images.names.clear();
            release_image_scope(scope, chat_id, cx);
        }
        let Some(chat_id) = chat_id else {
            return Vec::new();
        };
        let (runtime, host, git_rev, save_rev, turns_loaded) = {
            let state = self.state.read(cx);
            let Some(chat) = state.chat_pages.get(chat_id) else {
                return Vec::new();
            };
            let runtime = state.runtime.clone();
            let host = state.active_host_id();
            let chrono = self.earlier_turns.chronological_turns(chat);
            let extracted: Vec<_> = chrono
                .into_iter()
                .map(|(vm, turn, _)| (turn.items.clone(), vm.attachment_item_ids.clone()))
                .collect();
            (
                runtime,
                host,
                state.git_revision,
                state.editor_save_revision,
                extracted,
            )
        };
        let owner = ImageOwner {
            scope,
            chat_id: chat_id.to_owned(),
        };
        let mut pending = PendingDecodes {
            data_urls: Vec::new(),
            workspace: Vec::new(),
        };
        let turns = {
            let budget = cx.default_global::<UnifiedImageBudget>();
            let mut out = Vec::with_capacity(turns_loaded.len());
            for (items_box, sent_ids) in &turns_loaded {
                let items = items_box.as_slice();
                let (viewed, viewed_in_all) = ImageCache::viewed(
                    budget,
                    &owner,
                    (&runtime, host, project_id, git_rev, save_rev),
                    items,
                    sent_ids.as_slice(),
                    &mut pending,
                );
                let sent = sent_ids
                    .iter()
                    .filter_map(|id| {
                        let item = items.iter().find(|item| &item.id == id)?;
                        let ItemContent::Image { data_url, .. } = &item.content else {
                            return None;
                        };
                        Some(self.images.sent(
                            budget,
                            &owner,
                            id,
                            data_url.as_str(),
                            &runtime,
                            &mut pending,
                        ))
                    })
                    .collect();
                out.push(TurnImages {
                    sent,
                    viewed,
                    viewed_in_all,
                });
            }
            out
        };
        for (key, data_url) in pending.data_urls {
            let owner = owner.clone();
            let read = cx.background_spawn(async move { decode_data_url_thumbnail(&data_url) });
            cx.spawn(async move |pane, cx| {
                let image = read.await;
                cx.update(|cx| {
                    let still_same_chat = pane.upgrade().is_some_and(|p| {
                        p.read(cx).images.active_chat_id.as_deref() == Some(owner.chat_id.as_str())
                    });
                    if !still_same_chat {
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
                    let dropped = {
                        let budget = cx.default_global::<UnifiedImageBudget>();
                        budget.finish_job();
                        budget.insert_decoded(key, owner, image, MAX_UNIFIED_IMAGE_DECODED_BYTES)
                    };
                    drop_budget_images(dropped, cx);
                    let _ = pane.update(cx, |pane, cx| {
                        pane.images.revision = pane.images.revision.wrapping_add(1);
                        cx.notify();
                    });
                });
            })
            .detach();
        }
        if let Some(project_id) = project_id {
            for (key, file) in pending.workspace {
                let (runtime, project_id, owner) =
                    (runtime.clone(), project_id.to_owned(), owner.clone());
                let read = cx.background_spawn(async move {
                    decode_workspace_thumbnail_for_host(&runtime, host, &project_id, &file)
                });
                cx.spawn(async move |pane, cx| {
                    let (image, stat_ver) = read.await;
                    cx.update(|cx| {
                        let still_same_chat = pane.upgrade().is_some_and(|p| {
                            p.read(cx).images.active_chat_id.as_deref()
                                == Some(owner.chat_id.as_str())
                        });
                        if !still_same_chat {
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
                            budget.insert_decoded(
                                final_key,
                                owner,
                                image,
                                MAX_UNIFIED_IMAGE_DECODED_BYTES,
                            )
                        };
                        drop_budget_images(dropped, cx);
                        let _ = pane.update(cx, |pane, cx| {
                            pane.images.revision = pane.images.revision.wrapping_add(1);
                            cx.notify();
                        });
                    });
                })
                .detach();
            }
        }
        turns
    }
}
