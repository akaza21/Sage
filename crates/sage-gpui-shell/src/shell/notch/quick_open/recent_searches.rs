use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::{IconName, StyledExt as _, h_flex, v_flex};
use sage_core::sync::lock;

use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{first_click, tinted_icon, words};

pub(super) const MAX_RECENT_SEARCHES: usize = 5;
const MAX_QUERY_CHARS: usize = 128;
const MAX_FILE_BYTES: u64 = 16 * 1024;
const RECENT_SEARCHES_FILE: &str = "recent-searches.json";

static SAVE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

#[derive(Default)]
pub(super) struct RecentSearches {
    items: Vec<String>,
    loaded: bool,
    save_seq: Arc<AtomicU64>,
}

impl RecentSearches {
    pub(super) fn items(&self) -> &[String] {
        &self.items
    }

    pub(super) fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub(super) fn load_once(&mut self, profile_dir: &Path) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        self.items = load_recent_searches(profile_dir);
    }

    pub(super) fn persist(&self, profile: PathBuf) {
        let items = self.items.clone();
        let counter = Arc::clone(&self.save_seq);
        let seq = counter.fetch_add(1, Ordering::AcqRel) + 1;
        sage_core::rt::spawn_blocking(move || {
            save_recent_searches(&profile, &items, seq, &counter)
        });
    }

    pub(super) fn record_and_persist(&mut self, raw: &str, profile: PathBuf) {
        if self.record(raw) {
            self.persist(profile);
        }
    }

    pub(super) fn remove_and_persist(&mut self, query: &str, profile: PathBuf) -> bool {
        if self.remove(query) {
            self.persist(profile);
            true
        } else {
            false
        }
    }

    pub(super) fn clear_and_persist(&mut self, profile: PathBuf) -> bool {
        if self.clear() {
            self.persist(profile);
            true
        } else {
            false
        }
    }

    pub(super) fn record(&mut self, raw: &str) -> bool {
        let Some(clean) = sanitize_query(raw) else {
            return false;
        };
        let lower = clean.to_lowercase();
        if self.items.first().is_some_and(|first| first == &clean) {
            return false;
        }
        self.items.retain(|it| it.to_lowercase() != lower);
        self.items.insert(0, clean);
        self.items.truncate(MAX_RECENT_SEARCHES);
        true
    }

    pub(super) fn remove(&mut self, query: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|it| it != query);
        self.items.len() != before
    }

    pub(super) fn clear(&mut self) -> bool {
        if self.items.is_empty() {
            return false;
        }
        self.items.clear();
        true
    }
}

fn sanitize_query(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean: String = trimmed.chars().take(MAX_QUERY_CHARS).collect();
    (!clean.is_empty()).then_some(clean)
}

fn load_recent_searches(profile_dir: &Path) -> Vec<String> {
    let path = profile_dir.join(RECENT_SEARCHES_FILE);
    let Ok(file) = File::open(&path) else {
        return Vec::new();
    };
    let mut raw = Vec::new();
    if file.take(MAX_FILE_BYTES + 1).read_to_end(&mut raw).is_err()
        || raw.len() as u64 > MAX_FILE_BYTES
    {
        return Vec::new();
    }
    let Ok(parsed) = serde_json::from_slice::<Vec<String>>(&raw) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(MAX_RECENT_SEARCHES);
    let mut seen_lower = Vec::with_capacity(MAX_RECENT_SEARCHES);
    for entry in parsed {
        if let Some(clean) = sanitize_query(&entry) {
            let lower = clean.to_lowercase();
            if !seen_lower.contains(&lower) {
                seen_lower.push(lower);
                out.push(clean);
                if out.len() >= MAX_RECENT_SEARCHES {
                    break;
                }
            }
        }
    }
    out
}

fn save_recent_searches(profile_dir: &Path, items: &[String], seq: u64, counter: &AtomicU64) {
    let _guard = lock(&SAVE_LOCK);
    if counter.load(Ordering::Acquire) > seq {
        return;
    }
    let Ok(json) = serde_json::to_vec(items) else {
        return;
    };
    let _ = fs::create_dir_all(profile_dir);
    let path = profile_dir.join(RECENT_SEARCHES_FILE);
    let tmp = profile_dir.join(format!(
        ".{RECENT_SEARCHES_FILE}.{}.{seq}.tmp",
        std::process::id()
    ));
    if fs::write(&tmp, &json).is_err() {
        let _ = fs::remove_file(&tmp);
        return;
    }
    if fs::rename(&tmp, &path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

pub(super) fn render_recent_searches(
    items: &[String],
    palette: &SagePalette,
    on_pick: impl Fn(String, &mut Window, &mut gpui::App) + Clone + 'static,
    on_remove: impl Fn(String, &mut Window, &mut gpui::App) + Clone + 'static,
    on_clear: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let (hover_bg, hover_fg) = (palette.fill_soft, palette.text_primary);
    let header = h_flex()
        .justify_between()
        .items_center()
        .px(px(4.0))
        .child(words(11.5, palette.text_muted, "Recent searches").font_medium())
        .child(
            div()
                .id("quick-open-recent-searches-clear")
                .debug_selector(|| "quick-open-recent-searches-clear".to_owned())
                .role(Role::Button)
                .aria_label("Clear recent searches")
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .text_size(ui_px(11.0))
                .text_color(palette.text_muted)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
                .on_click(first_click(move |_, window, cx| on_clear(window, cx)))
                .child("Clear"),
        );

    let chips =
        h_flex()
            .flex_wrap()
            .gap(px(5.0))
            .px(px(4.0))
            .children(items.iter().enumerate().map(|(idx, query)| {
                let pick_q = query.clone();
                let remove_q = query.clone();
                let on_pick = on_pick.clone();
                let on_remove = on_remove.clone();
                let chip_id = SharedString::from(format!("quick-open-recent-search-{idx}"));
                let rm_id = SharedString::from(format!("quick-open-recent-search-rm-{idx}"));
                h_flex()
                    .h(px(24.0))
                    .max_w(px(180.0))
                    .pl(px(7.0))
                    .pr(px(3.0))
                    .gap(px(4.0))
                    .items_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(palette.hairline)
                    .bg(palette.fill_soft.opacity(0.65))
                    .child(
                        h_flex()
                            .id(chip_id.clone())
                            .debug_selector(move || chip_id.to_string())
                            .role(Role::Button)
                            .aria_label(format!("Search {query}"))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .gap(px(5.0))
                            .items_center()
                            .cursor_pointer()
                            .text_size(ui_px(12.0))
                            .text_color(palette.text_secondary)
                            .hover(move |s| s.text_color(hover_fg))
                            .on_click(first_click(move |_, window, cx| {
                                on_pick(pick_q.clone(), window, cx);
                            }))
                            .child(tinted_icon(IconName::Search, 11.0, palette.text_muted))
                            .child(div().min_w_0().truncate().child(query.clone())),
                    )
                    .child(
                        h_flex()
                            .id(rm_id.clone())
                            .debug_selector(move || rm_id.to_string())
                            .role(Role::Button)
                            .aria_label(format!("Remove recent search {query}"))
                            .size(px(18.0))
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(first_click(move |_, window, cx| {
                                on_remove(remove_q.clone(), window, cx);
                            }))
                            .child(tinted_icon(IconName::Close, 10.0, palette.text_muted)),
                    )
            }));

    v_flex()
        .debug_selector(|| "quick-open-recent-searches".to_owned())
        .px(px(6.0))
        .py(px(6.0))
        .gap(px(5.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(header)
        .child(chips)
        .into_any_element()
}
