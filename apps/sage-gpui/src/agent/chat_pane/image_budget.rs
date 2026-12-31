//! Unified 2-pane CPU + GPU decoded image & thumbnail budget (`#1391`, `#1385`).
//!
//! Tracks decoded RGBA8 memory (not compressed payload length) across both visible split panes
//! and answer pictures under a single `MAX_UNIFIED_IMAGE_DECODED_BYTES` cap, keyed by host,
//! project, resource, and disk version so cross-host paths never collide and split panes never
//! evict each other on unrelated chat switches.

use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::Arc;

use gpui::{App, Global, Image, ImageFormat};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_resource_monitor::{OwnerMemoryStat, OwnerRetentionClass};

use super::selectable_md::SelectionScope;

/// Strict total CPU + decoded RGBA8 GPU budget across both visible chat panes and answer pictures.
pub const MAX_UNIFIED_IMAGE_DECODED_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_UNIFIED_IMAGE_ENTRIES: usize = 128;
pub const THUMB_MAX_EDGE_PX: u32 = 384;
const MAX_SINGLE_IMAGE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ImageCacheKey {
    DataUrl {
        item_id: String,
        content_hash: u64,
    },
    Workspace {
        host: HostId,
        project_id: String,
        resource: ResourceRef,
        disk_version: Option<(u64, Option<i64>)>,
    },
}

impl ImageCacheKey {
    pub fn for_data_url(item_id: impl Into<String>, data_url: &str) -> Self {
        let mut h = DefaultHasher::new();
        data_url.hash(&mut h);
        Self::DataUrl {
            item_id: item_id.into(),
            content_hash: h.finish(),
        }
    }

    pub fn for_workspace(
        host: HostId,
        project_id: impl Into<String>,
        resource: ResourceRef,
        disk_version: Option<(u64, Option<i64>)>,
    ) -> Self {
        Self::Workspace {
            host,
            project_id: project_id.into(),
            resource,
            disk_version,
        }
    }

    pub(super) fn matches_workspace_resource(
        &self,
        host: HostId,
        project_id: &str,
        resource: &ResourceRef,
    ) -> bool {
        matches!(
            self,
            Self::Workspace {
                host: h,
                project_id: pid,
                resource: res,
                ..
            } if *h == host && pid == project_id && res == resource
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImageOwner {
    pub scope: SelectionScope,
    pub chat_id: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImageBudgetSnapshot {
    pub entry_count: usize,
    pub cpu_encoded_bytes: usize,
    pub decoded_rgba_bytes: usize,
    pub total_bytes: usize,
    pub cap_bytes: usize,
    pub in_flight_jobs: usize,
    pub evictions: u64,
    pub gpu_removals: u64,
}

struct BudgetEntry {
    image: Option<Arc<Image>>,
    encoded_bytes: usize,
    decoded_rgba_bytes: usize,
    owners: Vec<ImageOwner>,
}

impl BudgetEntry {
    fn total_bytes(&self) -> usize {
        self.encoded_bytes.saturating_add(self.decoded_rgba_bytes)
    }
}

/// Estimates decoded RGBA8 texture footprint from image headers without full pixel decode.
pub fn estimate_decoded_rgba_bytes(encoded: &[u8]) -> usize {
    super::image_cache::probe_header_dimensions(encoded)
        .and_then(|(w, h)| {
            usize::try_from(u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4)).ok()
        })
        .unwrap_or_else(|| encoded.len().saturating_mul(4))
}

/// Downscales an image off the UI thread to thumbnail dimensions when larger than `THUMB_MAX_EDGE_PX`.
pub fn downscale_thumbnail_image(format: ImageFormat, bytes: Vec<u8>) -> Option<Arc<Image>> {
    if bytes.is_empty() || bytes.len() > MAX_SINGLE_IMAGE_BYTES {
        return None;
    }
    let needs_downscale = super::image_cache::probe_header_dimensions(&bytes)
        .map(|(w, h)| w > THUMB_MAX_EDGE_PX || h > THUMB_MAX_EDGE_PX)
        .unwrap_or(bytes.len() > 256 * 1024);
    if needs_downscale
        && let Some((is_png, thumb)) =
            sage_workbench_store::encode_image_thumbnail(&bytes, THUMB_MAX_EDGE_PX)
    {
        let thumb_fmt = if is_png {
            ImageFormat::Png
        } else {
            ImageFormat::Jpeg
        };
        return Some(Arc::new(Image::from_bytes(thumb_fmt, thumb)));
    }
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

#[derive(Default)]
pub struct UnifiedImageBudget {
    entries: HashMap<ImageCacheKey, BudgetEntry>,
    order: VecDeque<ImageCacheKey>,
    cpu_encoded_bytes: usize,
    decoded_rgba_bytes: usize,
    in_flight_jobs: usize,
    evictions: u64,
    gpu_removals: u64,
}

impl Global for UnifiedImageBudget {}

impl UnifiedImageBudget {
    fn touch_lru(&mut self, key: &ImageCacheKey) {
        self.order.retain(|k| k != key);
        self.order.push_back(key.clone());
    }

    pub fn lookup(
        &mut self,
        key: &ImageCacheKey,
        owner: &ImageOwner,
    ) -> Option<Option<Arc<Image>>> {
        let entry = self.entries.get_mut(key)?;
        if !entry.owners.contains(owner) {
            entry.owners.push(owner.clone());
        }
        let image = entry.image.clone();
        self.touch_lru(key);
        Some(image)
    }

    /// Marks `key` as pending so duplicate background decodes are coalesced.
    /// Returns `true` if the caller should spawn a decode job.
    pub fn mark_pending(&mut self, key: ImageCacheKey, owner: ImageOwner) -> bool {
        if let Some(entry) = self.entries.get_mut(&key) {
            if !entry.owners.contains(&owner) {
                entry.owners.push(owner);
            }
            return false;
        }
        self.entries.insert(
            key.clone(),
            BudgetEntry {
                image: None,
                encoded_bytes: 0,
                decoded_rgba_bytes: 0,
                owners: vec![owner],
            },
        );
        self.order.push_back(key);
        self.in_flight_jobs = self.in_flight_jobs.saturating_add(1);
        true
    }

    pub fn finish_job(&mut self) {
        self.in_flight_jobs = self.in_flight_jobs.saturating_sub(1);
    }

    /// Stores a decoded image under the unified CPU + decoded RGBA8 budget, evicting LRU entries
    /// and returning any evicted `Arc<Image>` handles so the caller drops their GPU textures.
    pub fn insert_decoded(
        &mut self,
        key: ImageCacheKey,
        owner: ImageOwner,
        image: Option<Arc<Image>>,
        cap_bytes: usize,
    ) -> Vec<Arc<Image>> {
        let mut dropped = Vec::new();
        // Supersede older disk versions of the same (host, project, resource).
        if let ImageCacheKey::Workspace {
            host,
            ref project_id,
            ref resource,
            ..
        } = key
        {
            let stale: Vec<ImageCacheKey> = self
                .entries
                .keys()
                .filter(|k| *k != &key && k.matches_workspace_resource(host, project_id, resource))
                .cloned()
                .collect();
            for old_key in stale {
                if let Some(img) = self.remove_entry(&old_key) {
                    dropped.push(img);
                }
            }
        }
        let (enc, dec) = image.as_ref().map_or((0, 0), |img| {
            let b = img.bytes();
            (b.len(), estimate_decoded_rgba_bytes(b))
        });
        let incoming = enc.saturating_add(dec);
        let fits = incoming <= cap_bytes;
        let stored_image = if fits {
            image
        } else {
            if let Some(img) = image {
                dropped.push(img);
            }
            None
        };
        let (enc, dec) = if stored_image.is_some() {
            (enc, dec)
        } else {
            (0, 0)
        };
        if let Some(existing) = self.entries.get_mut(&key) {
            self.cpu_encoded_bytes = self
                .cpu_encoded_bytes
                .saturating_sub(existing.encoded_bytes);
            self.decoded_rgba_bytes = self
                .decoded_rgba_bytes
                .saturating_sub(existing.decoded_rgba_bytes);
            if let Some(old) = existing.image.take() {
                dropped.push(old);
            }
            existing.image = stored_image;
            existing.encoded_bytes = enc;
            existing.decoded_rgba_bytes = dec;
            if !existing.owners.contains(&owner) {
                existing.owners.push(owner);
            }
        } else {
            self.entries.insert(
                key.clone(),
                BudgetEntry {
                    image: stored_image,
                    encoded_bytes: enc,
                    decoded_rgba_bytes: dec,
                    owners: vec![owner],
                },
            );
        }
        self.cpu_encoded_bytes = self.cpu_encoded_bytes.saturating_add(enc);
        self.decoded_rgba_bytes = self.decoded_rgba_bytes.saturating_add(dec);
        self.touch_lru(&key);
        dropped.extend(self.evict_over_budget(Some(&key), cap_bytes));
        dropped
    }

    /// Releases one pane scope's ownership without evicting entries still owned by another split pane.
    pub fn release_scope(
        &mut self,
        scope: SelectionScope,
        keep_chat_id: Option<&str>,
    ) -> Vec<Arc<Image>> {
        let mut unowned = Vec::new();
        for (key, entry) in &mut self.entries {
            entry
                .owners
                .retain(|o| o.scope != scope || keep_chat_id.is_some_and(|keep| o.chat_id == keep));
            if entry.owners.is_empty() {
                unowned.push(key.clone());
            }
        }
        let mut dropped = Vec::new();
        for key in unowned {
            if let Some(img) = self.remove_entry(&key) {
                dropped.push(img);
            }
        }
        dropped
    }

    pub fn evict_over_budget(
        &mut self,
        protect: Option<&ImageCacheKey>,
        cap_bytes: usize,
    ) -> Vec<Arc<Image>> {
        let mut dropped = Vec::new();
        while self.entries.len() > MAX_UNIFIED_IMAGE_ENTRIES || self.total_bytes() > cap_bytes {
            let candidate = self
                .order
                .iter()
                .find(|k| {
                    protect != Some(*k) && self.entries.get(*k).is_some_and(|e| e.owners.is_empty())
                })
                .or_else(|| self.order.iter().find(|k| protect != Some(*k)))
                .cloned();
            let Some(victim) = candidate else {
                break;
            };
            if let Some(img) = self.remove_entry(&victim) {
                dropped.push(img);
            }
        }
        dropped
    }

    fn remove_entry(&mut self, key: &ImageCacheKey) -> Option<Arc<Image>> {
        self.order.retain(|k| k != key);
        let removed = self.entries.remove(key)?;
        self.cpu_encoded_bytes = self.cpu_encoded_bytes.saturating_sub(removed.encoded_bytes);
        self.decoded_rgba_bytes = self
            .decoded_rgba_bytes
            .saturating_sub(removed.decoded_rgba_bytes);
        if removed.total_bytes() > 0 {
            self.evictions = self.evictions.saturating_add(1);
        }
        removed.image
    }

    pub fn total_bytes(&self) -> usize {
        self.cpu_encoded_bytes
            .saturating_add(self.decoded_rgba_bytes)
    }

    pub fn snapshot(&self) -> ImageBudgetSnapshot {
        ImageBudgetSnapshot {
            entry_count: self.entries.len(),
            cpu_encoded_bytes: self.cpu_encoded_bytes,
            decoded_rgba_bytes: self.decoded_rgba_bytes,
            total_bytes: self.total_bytes(),
            cap_bytes: MAX_UNIFIED_IMAGE_DECODED_BYTES,
            in_flight_jobs: self.in_flight_jobs,
            evictions: self.evictions,
            gpu_removals: self.gpu_removals,
        }
    }

    pub fn record_gpu_removals(&mut self, count: u64) {
        self.gpu_removals = self.gpu_removals.saturating_add(count);
    }
}

pub fn drop_budget_images(images: Vec<Arc<Image>>, cx: &mut App) {
    if images.is_empty() {
        return;
    }
    let count = images.len() as u64;
    for image in images {
        image.remove_asset(cx);
    }
    if cx.has_global::<UnifiedImageBudget>() {
        cx.global_mut::<UnifiedImageBudget>()
            .record_gpu_removals(count);
    }
}

pub fn release_image_scope(scope: SelectionScope, keep_chat_id: Option<&str>, cx: &mut App) {
    let dropped = if cx.has_global::<UnifiedImageBudget>() {
        cx.global_mut::<UnifiedImageBudget>()
            .release_scope(scope, keep_chat_id)
    } else {
        Vec::new()
    };
    drop_budget_images(dropped, cx);
}

pub fn clear_unified_image_budget(cx: &mut App) {
    let dropped: Vec<Arc<Image>> = if cx.has_global::<UnifiedImageBudget>() {
        let budget = cx.global_mut::<UnifiedImageBudget>();
        let keys: Vec<_> = budget.entries.keys().cloned().collect();
        keys.into_iter()
            .filter_map(|k| budget.remove_entry(&k))
            .collect()
    } else {
        Vec::new()
    };
    drop_budget_images(dropped, cx);
}

pub fn image_cache_memory_snapshot(cx: &App) -> ImageBudgetSnapshot {
    cx.try_global::<UnifiedImageBudget>()
        .map(UnifiedImageBudget::snapshot)
        .unwrap_or_else(|| ImageBudgetSnapshot {
            cap_bytes: MAX_UNIFIED_IMAGE_DECODED_BYTES,
            ..ImageBudgetSnapshot::default()
        })
}

pub fn image_cache_memory_stat(cx: &App) -> OwnerMemoryStat {
    let snap = image_cache_memory_snapshot(cx);
    OwnerMemoryStat {
        owner_key: "agent.image_cache".to_owned(),
        class: OwnerRetentionClass::IntentionalWarmCache,
        live_bytes: snap.total_bytes as u64,
        live_count: snap.entry_count,
        cap_bytes: Some(snap.cap_bytes as u64),
        cap_count: Some(MAX_UNIFIED_IMAGE_ENTRIES),
        active_jobs: snap.in_flight_jobs,
        active_subscriptions: 0,
    }
}
