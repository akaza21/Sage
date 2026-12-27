//! Grouped Settings navigation (`General` / `Agent` / `Editor`) with a search field.

use gpui::{
    InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ui::search_box;
pub(super) use crate::state::SettingsSection;
use crate::theme::ui_px;
use crate::ui::KeyboardStop as _;
use crate::ui::words;

const GROUPS: [(&str, &[SettingsSection]); 3] = [
    (
        "General",
        &[
            SettingsSection::Appearance,
            SettingsSection::Surface,
            SettingsSection::RemoteHosts,
            SettingsSection::Shortcuts,
            SettingsSection::Resources,
            SettingsSection::Data,
        ],
    ),
    (
        "Agent",
        &[
            SettingsSection::Harnesses,
            SettingsSection::Chats,
            SettingsSection::Voice,
            SettingsSection::Browser,
            SettingsSection::Passwords,
        ],
    ),
    ("Editor", &[SettingsSection::Editor]),
];

fn section_face(section: SettingsSection) -> (&'static str, &'static str, Icon) {
    use SettingsSection::*;
    let (id, label, icon) = match section {
        Surface => {
            let icon = Icon::new(AssetIcon::House);
            return ("settings-nav-surface", "Surface", icon);
        }
        RemoteHosts => {
            let icon = Icon::new(AssetIcon::Cpu);
            return ("settings-nav-remote-hosts", "Remote Hosts", icon);
        }
        Resources => {
            let icon = Icon::new(AssetIcon::Gauge);
            return ("settings-nav-resources", "Resources", icon);
        }
        Appearance => ("settings-nav-appearance", "Appearance", IconName::Palette),
        Editor => ("settings-nav-editor", "Editor", IconName::File),
        Shortcuts => (
            "settings-nav-shortcuts",
            "Keyboard Shortcuts",
            IconName::SquareTerminal,
        ),
        Harnesses => ("settings-nav-harnesses", "Harnesses", IconName::Bot),
        Chats => ("settings-nav-chats", "Chats", IconName::Inbox),
        Voice => ("settings-nav-voice", "Voice", IconName::Mic),
        Browser => ("settings-nav-browser", "Browser", IconName::Globe),
        Passwords => ("settings-nav-passwords", "Passwords", IconName::EyeOff),
        Data => ("settings-nav-data", "Data", IconName::FolderOpen),
    };
    (id, label, Icon::new(icon))
}

const fn section_keywords(section: SettingsSection) -> &'static str {
    match section {
        SettingsSection::Appearance => {
            "appearance theme linear charcoal obsidian warm slate light system palette font size \
             density compact comfortable surface colors device hostname laptop name thread \
             details project branch pull request harness diff hover overview motion width context tray background close quit minimize"
        }
        SettingsSection::Surface => {
            "surface sidebar labels names usage rings limits now recent results since you left new thread notifications notice request needs you"
        }
        SettingsSection::RemoteHosts => {
            "remote hosts ssh tailscale daemon server connect import route pairing"
        }
        SettingsSection::Editor => {
            "editor font size family line height tab spaces word wrap line numbers indent guides \
             whitespace brackets folding git gutter status bar autosave newline trim terminal"
        }
        SettingsSection::Shortcuts => "keyboard shortcuts keybindings hotkeys ctrl cmd alt escape",
        SettingsSection::Harnesses => {
            "harnesses agents local claude codex pi antigravity opencode acp cli install version \
             model default rediscover sign in login wizard binary path override config dir custom \
             enable disable visible"
        }
        SettingsSection::Chats => {
            "chats threads titles auto generate sidebar timestamps badges auto pin transcript \
             tool calls turns collapse grouped expanded thinking reasoning outline"
        }
        SettingsSection::Voice => {
            "voice parakeet dictation microphone speech offline onnx download delete idle unload"
        }
        SettingsSection::Browser => "browser preview pinned web apps url chromium cdp idle",
        SettingsSection::Passwords => {
            "passwords vault autofill credentials csv import 1password op bitwarden bw rbw \
             dpapi clipboard"
        }
        SettingsSection::Resources => {
            "resources cpu rss memory process telemetry monitor ram tabs chats terminals live poll"
        }
        SettingsSection::Data => "data storage profile directory sqlite database reset layout",
    }
}

fn matches_query(section: SettingsSection, query: &str) -> bool {
    let haystack = section_keywords(section);
    let query = query.to_ascii_lowercase();
    query
        .split_whitespace()
        .all(|token| haystack.contains(token))
}

pub(super) fn sections_matching(query: &str) -> Vec<SettingsSection> {
    let sections = GROUPS.into_iter().flat_map(|(_, sections)| sections);
    sections
        .copied()
        .filter(|section| matches_query(*section, query))
        .collect()
}

pub(super) fn render_settings_nav_rail(
    search_input: &gpui::Entity<gpui_component::input::InputState>,
    visible_sections: &[SettingsSection],
    display_section: Option<SettingsSection>,
    palette: crate::theme::SagePalette,
    cx: &mut gpui::Context<super::SettingsView>,
) -> impl IntoElement {
    let mut group_blocks = Vec::new();
    for (gidx, (name, sections)) in GROUPS.into_iter().enumerate() {
        let items: Vec<SettingsSection> = (sections.iter().copied())
            .filter(|section| visible_sections.contains(section))
            .collect();
        if items.is_empty() {
            continue;
        }
        group_blocks.push(
            v_flex()
                .when(gidx > 0, |el| el.pt(px(14.0)))
                .gap(px(2.0))
                .child(
                    words(11.5, palette.text_muted, name)
                        .px(px(8.0))
                        .pb(px(4.0))
                        .font_medium(),
                )
                .children(items.into_iter().map(|section| {
                    let selected = display_section == Some(section);
                    let (id, label, icon) = section_face(section);
                    h_flex()
                        .id(id)
                        .debug_selector(move || id.to_owned())
                        .h(px(28.0))
                        .px(px(8.0))
                        .gap(px(8.0))
                        .rounded(px(7.0))
                        .cursor_pointer()
                        .role(Role::Tab)
                        .aria_label(label)
                        .aria_selected(selected)
                        .keyboard_stop(&palette)
                        .when(selected, |el| {
                            el.bg(palette.row_selected).text_color(palette.text_primary)
                        })
                        .when(!selected, |el| {
                            el.text_color(palette.text_secondary).hover(move |s| {
                                s.bg(palette.row_hover).text_color(palette.text_primary)
                            })
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_section(section, cx);
                        }))
                        .child(icon.size(px(15.0)).flex_shrink_0().text_color(if selected {
                            palette.text_primary
                        } else {
                            palette.text_muted
                        }))
                        .child(
                            div()
                                .text_size(ui_px(13.0))
                                .font_medium()
                                .truncate()
                                .child(label),
                        )
                })),
        );
    }

    v_flex()
        .w(px(220.0))
        .h_full()
        .flex_shrink_0()
        .bg(palette.window)
        .border_r_1()
        .border_color(palette.hairline)
        .px(px(12.0))
        .py(px(14.0))
        .gap(px(10.0))
        .child(search_box(search_input, palette).debug_selector(|| "settings-search".to_owned()))
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .pt(px(8.0))
                .gap(px(2.0))
                .overflow_y_scrollbar()
                .children(group_blocks),
        )
}
