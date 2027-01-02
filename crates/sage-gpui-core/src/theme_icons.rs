//! Embedded harness brand marks (including full-color multi-gradient Antigravity PNG),
//! chrome SVGs, and monochrome alpha-mask SVG layers for clockwise-draining split-arc
//! dual-limit quota rings and composer context rings (each layer tinted via `.text_color`).

use crate::ui::words;
use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

use gpui::{
    AnyElement, AssetSource, FontWeight, Hsla, Image, ImageFormat, ImageSource, Img,
    IntoElement as _, ObjectFit, SharedString, Styled as _, StyledImage as _, hsla, img, px, svg,
};
use sage_domain::harness::HarnessBrand;
use sage_ui_model::HarnessMark;

gpui_kit_assets::icon_assets!(
    SageExtraIcons,
    [
        Archive,
        ArchiveRestore,
        ArrowLeftRight,
        ArrowUpRight,
        Bell,
        BellDot,
        Bot,
        Box,
        Braces,
        Brain,
        ChevronsDownUp,
        Circle,
        CircleAlert,
        CircleDot,
        CirclePause,
        CircleQuestionMark,
        Clock3,
        CodeXml,
        CloudDownload,
        CloudUpload,
        Columns2,
        CornerDownLeft,
        CornerDownRight,
        CornerUpLeft,
        Cpu,
        Database,
        Download,
        Eraser,
        Eye,
        FileDiff,
        FilePlus,
        FileText,
        Files,
        Folder,
        FolderGit2,
        FolderInput,
        FolderOpen,
        FolderPlus,
        Gauge,
        GitBranch,
        GitCommitHorizontal,
        GitMerge,
        GitPullRequest,
        GitPullRequestClosed,
        GitPullRequestDraft,
        Globe,
        Hand,
        House,
        Images,
        ListFilter,
        Laptop,
        Layers,
        LayoutGrid,
        Keyboard,
        LayoutPanelLeft,
        Lightbulb,
        List,
        ListChecks,
        ListTree,
        ListX,
        Lock,
        MessageSquare,
        MessageSquareText,
        Mic,
        Pencil,
        Pin,
        Quote,
        PinOff,
        Plug,
        RefreshCw,
        Regex,
        ReplaceAll,
        RotateCcw,
        RotateCw,
        Search,
        Settings,
        Shield,
        ShieldAlert,
        ShieldCheck,
        Slash,
        Sparkles,
        SquarePen,
        SquareSplitHorizontal,
        Tag,
        Terminal,
        Trash,
        Undo2,
        UnfoldVertical,
        Volume2,
        VolumeX,
        WholeWord,
        WifiOff,
        Wrench,
        X
    ]
);

pub struct SageAssets;

impl AssetSource for SageAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = load_embedded_asset(path) {
            return Ok(Some(bytes));
        }
        if let Some(bytes) = SageExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        gpui_kit_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let mut paths = gpui_kit_assets::Assets.list(path)?;
        paths.extend(SageExtraIcons.list(path)?);
        paths.extend(list_embedded_assets(path));
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

const ANTIGRAVITY_OFFICIAL_PNG: &[u8] =
    include_bytes!("../assets/harnesses/antigravity-official.png");

macro_rules! embedded_assets {
    ($($key:literal => $file:literal),* $(,)?) => {
        &[$(($key, include_bytes!(concat!("../assets/", $file)) as &[u8])),*]
    };
}

const EMBEDDED_ASSETS: &[(&str, &[u8])] = embedded_assets![
    "harnesses/claude.svg" => "harnesses/harness-claude.svg",
    "harnesses/codex.svg" => "harnesses/harness-codex.svg",
    "harnesses/pi.svg" => "harnesses/harness-pi.svg",
    "harnesses/opencode.svg" => "harnesses/harness-opencode.svg",
    "icons/sage-36.png" => "icons/sage-36.png",
    "icons/sage-56.png" => "icons/sage-56.png",
    "icons/sage-88.png" => "icons/sage-88.png",
    "icons/sage-224.png" => "icons/sage-224.png",
    "chrome/history.svg" => "chrome/history.svg",
    "chrome/panel-left.svg" => "chrome/panel-left.svg",
    "chrome/panel-left-open-filled.svg" => "chrome/panel-left-open-filled.svg",
    "chrome/panel-right-close.svg" => "chrome/panel-right-close.svg",
    "chrome/panel-right-open-filled.svg" => "chrome/panel-right-open-filled.svg",
    "chrome/panel-bottom.svg" => "chrome/panel-bottom.svg",
    "brands/google.svg" => "brands/google.svg",
    "brands/duckduckgo.svg" => "brands/duckduckgo.svg",
    "brands/bing.svg" => "brands/bing.svg",
    "brands/cohere.svg" => "brands/cohere.svg",
    "brands/nvidia.svg" => "brands/nvidia.svg",
];

/// Cached official full-color multi-gradient Antigravity PNG image (never flattened monochrome).
pub fn antigravity_logo_image() -> Arc<Image> {
    static IMAGE: OnceLock<Arc<Image>> = OnceLock::new();
    Arc::clone(IMAGE.get_or_init(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            ANTIGRAVITY_OFFICIAL_PNG.to_vec(),
        ))
    }))
}

/// Resolves embedded Sage assets AND monochrome dynamic ring layer SVGs
/// (`ring/track.svg`, `ring/fill-{pct}.svg`, `split-ring/track.svg`,
/// `split-ring/top-{used}.svg`, `split-ring/bot-{used}.svg`) for GPUI's `AssetSource`.
pub fn load_embedded_asset(path: &str) -> Option<Cow<'static, [u8]>> {
    if path == "ring/track.svg" {
        return Some(Cow::Owned(build_context_ring_track_svg()));
    }
    if path == "split-ring/track.svg" {
        return Some(Cow::Owned(build_split_ring_track_svg()));
    }
    type Drawing = fn(u8) -> Vec<u8>;
    let filled_rings: [(&str, Drawing); 3] = [
        ("ring/fill-", build_context_ring_fill_svg),
        ("split-ring/top-", build_split_ring_top_svg),
        ("split-ring/bot-", build_split_ring_bot_svg),
    ];
    for (prefix, build) in filled_rings {
        let percent = path.strip_prefix(prefix);
        if let Some(percent) = percent.and_then(|it| it.strip_suffix(".svg")) {
            return Some(Cow::Owned(build(percent.parse::<u8>().ok()?.min(100))));
        }
    }
    EMBEDDED_ASSETS
        .iter()
        .find(|(asset_path, _)| *asset_path == path)
        .map(|(_, bytes)| Cow::Borrowed(*bytes))
}

/// Lists all static embedded Sage asset paths under `prefix`.
pub fn list_embedded_assets(prefix: &str) -> Vec<SharedString> {
    EMBEDDED_ASSETS
        .iter()
        .filter(|(asset_path, _)| asset_path.starts_with(prefix))
        .map(|(asset_path, _)| SharedString::from(*asset_path))
        .collect()
}

pub fn context_ring_track_svg_path() -> &'static str {
    "ring/track.svg"
}

pub fn context_ring_fill_svg_path(pct: u8) -> SharedString {
    SharedString::from(format!("ring/fill-{}.svg", pct.min(100)))
}

pub fn split_ring_track_svg_path() -> &'static str {
    "split-ring/track.svg"
}

pub fn split_ring_top_svg_path(five_hr_used: u8) -> SharedString {
    SharedString::from(format!("split-ring/top-{}.svg", five_hr_used.min(100)))
}

pub fn split_ring_bot_svg_path(weekly_used: u8) -> SharedString {
    SharedString::from(format!("split-ring/bot-{}.svg", weekly_used.min(100)))
}

fn curated_svg_path(brand: HarnessBrand) -> Option<&'static str> {
    match brand {
        HarnessBrand::Claude => Some("harnesses/claude.svg"),
        HarnessBrand::Codex => Some("harnesses/codex.svg"),
        HarnessBrand::Pi => Some("harnesses/pi.svg"),
        HarnessBrand::OpenCode => Some("harnesses/opencode.svg"),
        HarnessBrand::Antigravity => None,
    }
}

/// Returns `(bg, border, fg)` for a custom-harness monogram tile derived strictly from Sage's
/// cool Blue/Indigo accent ramp (no green/teal/orange/pink chrome) with verified WCAG AA+
/// contrast (>= 4.5:1) in both Dark and Light themes (`M1`, `H1`).
pub fn monogram_tile_colors(hue_seed: u32, is_dark: bool) -> (Hsla, Hsla, Hsla) {
    const ACCENT_BLUE_HUES: [f32; 6] = [0.57, 0.59, 0.61, 0.63, 0.65, 0.67];
    let hue = ACCENT_BLUE_HUES[(hue_seed as usize) % ACCENT_BLUE_HUES.len()];
    if is_dark {
        (
            hsla(hue, 0.46, 0.22, 1.0),
            hsla(hue, 0.50, 0.36, 0.85),
            hsla(hue, 0.82, 0.88, 1.0),
        )
    } else {
        (
            hsla(hue, 0.54, 0.88, 1.0),
            hsla(hue, 0.44, 0.72, 0.90),
            hsla(hue, 0.64, 0.22, 1.0),
        )
    }
}

fn render_monogram_tile(letter: char, hue_seed: u32, size_px: f32, is_dark: bool) -> AnyElement {
    let (bg, border, fg) = monogram_tile_colors(hue_seed, is_dark);
    let radius = (size_px * 0.28).max(3.0);
    let font_px = (size_px * 0.62).max(7.5);
    words(font_px, fg, letter.to_string())
        .size(px(size_px))
        .rounded(px(radius))
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .line_height(px(size_px))
        .font_weight(FontWeight::SEMIBOLD)
        .into_any_element()
}

/// Canonical low-level harness mark renderer (`CROSS-HARNESS-MCP-SPEC` §3.3 R0): renders official
/// brand logos (preserving full-color Antigravity PNG) or an AA-contrast monogram tile for custom
/// bindings — never a robot glyph.
pub fn render_harness_mark(
    mark: &HarnessMark,
    size_px: f32,
    brand_color: Hsla,
    is_dark: bool,
) -> AnyElement {
    match *mark {
        HarnessMark::Brand(brand) => harness_logo(brand, size_px, brand_color),
        HarnessMark::Monogram { letter, hue_seed } => {
            render_monogram_tile(letter, hue_seed, size_px, is_dark)
        }
    }
}

/// Renders an official harness brand mark at `size_px`, or an AA-contrast monogram tile when
/// unbranded (never a robot glyph). Preserved for non-subagent chrome callers.
pub fn harness_brand_icon(brand: Option<HarnessBrand>, size_px: f32, color: Hsla) -> AnyElement {
    match brand {
        Some(brand) => harness_logo(brand, size_px, color),
        None => render_monogram_tile('A', 0, size_px, color.l > 0.5),
    }
}

fn harness_logo(brand: HarnessBrand, size_px: f32, color: Hsla) -> AnyElement {
    match curated_svg_path(brand) {
        Some(path) => svg()
            .path(path)
            .size(px(size_px))
            .text_color(color)
            .flex_shrink_0()
            .into_any_element(),
        None => img(ImageSource::Image(antigravity_logo_image()))
            .size(px(size_px))
            .object_fit(ObjectFit::Contain)
            .flex_shrink_0()
            .into_any_element(),
    }
}

/// Renders the Sage app icon at `size_px` from the picture closest to twice that size.
pub fn sage_icon(size_px: f32) -> Img {
    let picture = match size_px {
        ..=18.0 => "icons/sage-36.png",
        ..=28.0 => "icons/sage-56.png",
        ..=44.0 => "icons/sage-88.png",
        _ => "icons/sage-224.png",
    };
    img(picture).size(px(size_px)).flex_shrink_0()
}

/// Renders an embedded monochrome brand SVG tinted with `color`.
fn brand_svg(path: &'static str, size_px: f32, color: Hsla) -> AnyElement {
    svg()
        .path(path)
        .size(px(size_px))
        .text_color(color)
        .flex_shrink_0()
        .into_any_element()
}

/// Brand mark for Browser search engine selector tiles (`google`, `duckduckgo`, `bing`).
pub fn search_engine_brand_icon(engine_id: &str, size_px: f32, is_dark: bool) -> AnyElement {
    let (path, hex) = match engine_id {
        "duckduckgo" => (
            "brands/duckduckgo.svg",
            if is_dark { 0xE86A42 } else { 0xC94725 },
        ),
        "bing" => ("brands/bing.svg", if is_dark { 0x60A5FA } else { 0x1D4ED8 }),
        _ => (
            "brands/google.svg",
            if is_dark { 0x4B8CE6 } else { 0x2563EB },
        ),
    };
    brand_svg(path, size_px, gpui::rgb(hex).into())
}

/// Brand mark for offline Voice models (Cohere Nano, NVIDIA Parakeet).
/// Uses neutral theme-adaptive ink for NVIDIA so green remains reserved for ready/connected/diff+.
pub fn voice_model_brand_icon(model_id: &str, size_px: f32, is_dark: bool) -> AnyElement {
    let (path, hex) = if model_id.contains("parakeet") {
        (
            "brands/nvidia.svg",
            if is_dark { 0xD4D4D8 } else { 0x3F3F46 },
        )
    } else {
        (
            "brands/cohere.svg",
            if is_dark { 0x93C5FD } else { 0x2563EB },
        )
    };
    brand_svg(path, size_px, gpui::rgb(hex).into())
}

fn build_context_ring_track_svg() -> Vec<u8> {
    "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\">\
     <circle cx=\"12\" cy=\"12\" r=\"8.5\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2.2\"/></svg>"
        .as_bytes()
        .to_vec()
}

fn build_context_ring_fill_svg(pct: u8) -> Vec<u8> {
    let r = 8.5_f32;
    let cx = 12.0_f32;
    let cy = 12.0_f32;
    let arc = if pct == 0 {
        String::new()
    } else if pct >= 100 {
        format!(
            "<circle cx=\"{cx}\" cy=\"{cy}\" r=\"{r}\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2.2\"/>"
        )
    } else {
        let deg = (f32::from(pct) / 100.0) * 360.0;
        let d = arc_path(cx, cy, r, 0.0, deg);
        format!(
            "<path d=\"{d}\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"2.2\" stroke-linecap=\"round\"/>"
        )
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" width=\"24\" height=\"24\">{arc}</svg>"
    )
    .into_bytes()
}

/// Monochrome track layer for the 26x26 split dual-limit quota ring (top 90 deg + bottom 210 deg).
fn build_split_ring_track_svg() -> Vec<u8> {
    let top = arc_path(13.0, 13.0, 11.5, -45.0, 45.0);
    let bot = arc_path(13.0, 13.0, 11.5, 75.0, 285.0);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 26 26\" width=\"26\" height=\"26\">\
         <path d=\"{top}\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"1.9\" stroke-linecap=\"round\"/>\
         <path d=\"{bot}\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"1.9\" stroke-linecap=\"round\"/></svg>"
    )
    .into_bytes()
}

/// Monochrome top 90-degree 5-hour remaining quota arc (drains clockwise from -45 deg toward +45 deg).
fn build_split_ring_top_svg(five_hr_used: u8) -> Vec<u8> {
    let rem = 100u8.saturating_sub(five_hr_used);
    let inner = if rem > 0 {
        let start = -45.0 + (f32::from(five_hr_used) / 100.0) * 90.0;
        let d = arc_path(13.0, 13.0, 11.5, start, 45.0);
        format!(
            "<path d=\"{d}\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"1.9\" stroke-linecap=\"round\"/>"
        )
    } else {
        String::new()
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 26 26\" width=\"26\" height=\"26\">{inner}</svg>"
    )
    .into_bytes()
}

/// Monochrome bottom 210-degree weekly remaining quota arc (drains clockwise from +75 deg toward +285 deg).
fn build_split_ring_bot_svg(weekly_used: u8) -> Vec<u8> {
    let rem = 100u8.saturating_sub(weekly_used);
    let inner = if rem > 0 {
        let start = 75.0 + (f32::from(weekly_used) / 100.0) * 210.0;
        let d = arc_path(13.0, 13.0, 11.5, start, 285.0);
        format!(
            "<path d=\"{d}\" fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"1.9\" stroke-linecap=\"round\"/>"
        )
    } else {
        String::new()
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 26 26\" width=\"26\" height=\"26\">{inner}</svg>"
    )
    .into_bytes()
}

fn arc_path(cx: f32, cy: f32, r: f32, start_deg: f32, end_deg: f32) -> String {
    let sweep = (end_deg - start_deg).clamp(0.0, 359.9);
    let rad = |deg: f32| (deg - 90.0).to_radians();
    let x1 = cx + r * rad(start_deg).cos();
    let y1 = cy + r * rad(start_deg).sin();
    let x2 = cx + r * rad(end_deg).cos();
    let y2 = cy + r * rad(end_deg).sin();
    let large = i32::from(sweep > 180.0);
    format!("M {x1:.2} {y1:.2} A {r:.2} {r:.2} 0 {large} 1 {x2:.2} {y2:.2}")
}
