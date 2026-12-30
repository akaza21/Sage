use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui::{
    AnyElement, App, Entity, FontWeight, IntoElement, ParentElement as _, SharedString,
    Styled as _, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::artifacts::ArtifactMediaManifest;
use url::Url;

use super::ArtifactFile;
use super::media_load::{LoadedMediaImage, resolve_manifest_local_path};
use crate::editor::image_tab::format_byte_size;
use crate::file_actions::open_path_externally;
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::{tinted_icon, toast, words};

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
                    return open_path_externally(&path);
                }
                let ext = raw.format().extension();
                if !matches!(ext, "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp") {
                    return Err("Opening this format externally is blocked for safety.".into());
                }
                let mut h = DefaultHasher::new();
                raw.bytes().hash(&mut h);
                let dir = std::env::temp_dir().join("sage-media-open");
                let path = dir.join(format!("img-{:016x}.{ext}", h.finish()));
                std::fs::create_dir_all(&dir)
                    .and_then(|()| std::fs::write(&path, raw.bytes()))
                    .map_err(|e| e.to_string())?;
                prune_temp_open_dir(&dir);
                open_path_externally(&path)
            })
            .await;
        cx.update(|cx| match res {
            Ok(()) => toast(&state, "Opened image in default app.", false, cx),
            Err(err) => toast(&state, err, true, cx),
        });
    })
    .detach();
}

pub fn validate_safe_media_url(raw: &str) -> Result<String, String> {
    let url = Url::parse(raw.trim()).map_err(|_| "Invalid media URL.")?;
    if matches!(url.scheme(), "http" | "https") {
        Ok(url.into())
    } else {
        Err("Blocked non-HTTP(S) media URL.".to_owned())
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
            "Zero idle video decoding · Open externally to play",
        ))
        .into_any_element()
}

pub(super) fn render_media_card(file: &ArtifactFile, is_audio: bool) -> AnyElement {
    let p = file.palette;
    let (visual, note) = if is_audio {
        let bars = render_sound_bars(&file.title, p);
        (bars, "Audio artifact · Zero idle RAM")
    } else {
        (render_poster(p), "Video artifact · Zero idle RAM")
    };
    let source = Some(file.text.trim()).filter(|source| !source.is_empty());
    let manifest = source.and_then(ArtifactMediaManifest::parse);
    let open = if let Some(m) = manifest.clone() {
        let state = file.state.clone();
        Some(
            Button::new(SharedString::from(format!("{}-media-open", file.id)))
                .xsmall()
                .primary()
                .label("Open in Default app")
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
                                resolve_manifest_local_path(&rt, &pid, &manifest)
                                    .ok_or_else(|| {
                                        "Media file is not available locally.".to_owned()
                                    })
                                    .and_then(|p| open_path_externally(&p))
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
    } else {
        source
            .and_then(|source| validate_safe_media_url(source).ok())
            .map(|url| {
                let state = file.state.clone();
                Button::new(SharedString::from(format!("{}-media-open", file.id)))
                    .xsmall()
                    .primary()
                    .label("Play / Open")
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
    let row = || h_flex().justify_between().gap(px(8.0));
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
        .child(row().child(words(11.0, p.text_dim, note)).child(
            h_flex().gap(px(4.0)).children(open).child(file.copy_button(
                "media",
                "Copy reference",
                reference.into(),
                "Copied media reference",
            )),
        ))
        .into_any_element()
}
