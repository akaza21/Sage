use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, AppContext as _, ClipboardItem, Entity, Image, ImageFormat, RenderImage, Window};

use super::finished::render_diagram;
use super::svg_safe::ensure_svg_xmlns;
use super::{MermaidError, rasterize_diagram_for_export, sanitize_svg};
pub use sage_gpui_core::native_dialog::ensure_save_extension;
use sage_gpui_core::native_dialog::{
    ALL_FILES_SAVE_FILTER, PNG_SAVE_FILTER, SVG_SAVE_FILTER, extract_win32_hwnd,
    prompt_save_path_with_filter,
};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::ui::toast;

const LONGEST_FILE_NAME: usize = 48;

#[derive(Clone)]
pub enum SavedPicture {
    Drawing {
        source: String,
        is_raw_svg: bool,
        shown: Option<Arc<RenderImage>>,
    },
    File(Arc<Image>),
}

impl SavedPicture {
    pub(crate) fn save(
        &self,
        stem: &str,
        dark: bool,
        state: &Entity<WorkbenchState>,
        window: &Window,
        cx: &mut App,
    ) {
        let stem = sanitize_filename_stem(stem);
        match self.clone() {
            Self::File(image) => {
                let name = format!("{stem}.{}", image.format().extension());
                let bytes = move || Ok(image.bytes().to_vec());
                save_as(name, "image", bytes, state.clone(), window, cx);
            }
            Self::Drawing {
                source,
                is_raw_svg,
                shown,
            } => {
                let (scale, renderer) = (window.scale_factor(), cx.svg_renderer());
                let bytes = move || {
                    let drawn = shown.map_or_else(
                        || {
                            rasterize_diagram_for_export(
                                &source, is_raw_svg, dark, scale, &renderer,
                            )
                            .map_err(|e| e.to_string())
                        },
                        Ok,
                    )?;
                    png_of(&drawn)
                };
                save_as(
                    format!("{stem}.png"),
                    "PNG",
                    bytes,
                    state.clone(),
                    window,
                    cx,
                );
            }
        }
    }

    /// Copies the rendered diagram or image as a real bitmap (`ClipboardItem::new_image`) to the
    /// OS clipboard without blocking the foreground thread.
    pub(crate) fn copy_image(
        &self,
        dark: bool,
        state: &Entity<WorkbenchState>,
        window: &Window,
        cx: &mut App,
    ) {
        match self.clone() {
            Self::File(image) => {
                cx.write_to_clipboard(ClipboardItem::new_image(&image));
                toast(state, "Copied image to clipboard.", false, cx);
            }
            Self::Drawing {
                source,
                is_raw_svg,
                shown,
            } => {
                let (scale, renderer, wb) =
                    (window.scale_factor(), cx.svg_renderer(), state.clone());
                cx.spawn(async move |cx| {
                    let encoded = cx
                        .background_spawn(async move {
                            let drawn = shown.map_or_else(
                                || {
                                    rasterize_diagram_for_export(
                                        &source, is_raw_svg, dark, scale, &renderer,
                                    )
                                    .map_err(|e| e.to_string())
                                },
                                Ok,
                            )?;
                            png_of(&drawn)
                        })
                        .await;
                    cx.update(|cx| match encoded {
                        Ok(bytes) => {
                            let img = Image::from_bytes(ImageFormat::Png, bytes);
                            cx.write_to_clipboard(ClipboardItem::new_image(&img));
                            toast(&wb, "Copied diagram as image.", false, cx);
                        }
                        Err(err) => {
                            toast(
                                &wb,
                                format!("Could not copy diagram image: {err}"),
                                true,
                                cx,
                            );
                        }
                    });
                })
                .detach();
            }
        }
    }
}

fn png_of(image: &RenderImage) -> Result<Vec<u8>, String> {
    let size = image.size(0);
    let pixels = image
        .as_bytes(0)
        .ok_or("Rendered image has no pixel buffer.")?;
    sage_workbench_store::encode_bgra_png(size.width.0 as u32, size.height.0 as u32, pixels)
        .map_err(|error| error.to_string())
}

pub fn prepare_export_svg(
    source: &str,
    is_raw_svg: bool,
    dark: bool,
) -> Result<Vec<u8>, MermaidError> {
    let drawn = render_diagram(source, is_raw_svg, dark)?;
    let text = std::str::from_utf8(&drawn.svg)
        .map_err(|_| MermaidError::Raster("Rendered SVG is not valid UTF-8.".into()))?;
    let svg = if is_raw_svg {
        sanitize_svg(text)?
    } else {
        ensure_svg_xmlns(text)
    };
    Ok(svg.into_bytes())
}

pub(super) fn export_diagram_svg(
    (source, is_raw_svg, dark): (&str, bool, bool),
    stem: &str,
    state: &Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let (name, source) = (
        format!("{}.svg", sanitize_filename_stem(stem)),
        source.to_owned(),
    );
    let bytes = move || prepare_export_svg(&source, is_raw_svg, dark).map_err(|e| e.to_string());
    save_as(name, "SVG", bytes, state.clone(), window, cx);
}

pub fn export_raw_bytes(
    bytes: Vec<u8>,
    suggested_name: &str,
    label: &str,
    state: Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let name = suggested_name.to_owned();
    save_as(name, label, move || Ok(bytes), state, window, cx);
}

fn save_as(
    name: String,
    label: &str,
    bytes: impl FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
    state: Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let lower = name.to_ascii_lowercase();
    let filter = [SVG_SAVE_FILTER, PNG_SAVE_FILTER]
        .into_iter()
        .find(|filter| lower.ends_with(&format!(".{}", filter.default_ext)))
        .unwrap_or(ALL_FILES_SAVE_FILTER);
    let (folder, owner) = (default_export_dir(&state, cx), extract_win32_hwnd(window));
    let shown = label.to_owned();
    cx.spawn(async move |cx| {
        let Some(path) = prompt_save_path_with_filter(owner, folder, name, filter, cx).await else {
            return;
        };
        let written = cx.background_spawn(async move {
            std::fs::write(&path, bytes()?).map_err(|error| format!("Write failed: {error}"))?;
            Ok::<_, String>(path)
        });
        let (message, failed) = match written.await {
            Ok(path) => (format!("Exported {shown} to {}", path.display()), false),
            Err(error) => (format!("Could not export {shown}: {error}"), true),
        };
        cx.update(|cx| toast(&state, message, failed, cx));
    })
    .detach();
}

pub(crate) fn sanitize_filename_stem(raw: &str) -> String {
    let words = raw.split(|c: char| !c.is_ascii_alphanumeric());
    let words = words.filter(|word| !word.is_empty()).collect::<Vec<_>>();
    let mut stem = words.join("-").to_ascii_lowercase();
    stem.truncate(LONGEST_FILE_NAME);
    match stem.trim_end_matches('-') {
        "" => "diagram".to_owned(),
        stem => stem.to_owned(),
    }
}

fn default_export_dir(state: &Entity<WorkbenchState>, cx: &App) -> PathBuf {
    let state = state.read(cx);
    let project = state.active_project.as_ref();
    project
        .and_then(|project| state.runtime.primary_workspace(&project.id).ok())
        .map(|workspace| workspace.root().to_path_buf())
        .or_else(|| {
            let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
            home.map(PathBuf::from)
        })
        .unwrap_or_else(|| PathBuf::from("."))
}
