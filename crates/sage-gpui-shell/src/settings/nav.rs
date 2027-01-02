//! Grouped Settings navigation (`General` / `Agent` / `Editor`) with a search field.

use gpui::{
    InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ui::search_box;
pub(super) use sage_gpui_core::state::SettingsSection;
use sage_gpui_core::theme::ui_px;
use sage_gpui_core::ui::KeyboardStop as _;
use sage_gpui_core::ui::words;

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
        Surface => ("settings-nav-surface", "Surface", AssetIcon::House),
        RemoteHosts => ("settings-nav-remote-hosts", "Remote Hosts", AssetIcon::Cpu),
        Resources => ("settings-nav-resources", "Resources", AssetIcon::Gauge),
        Appearance => ("settings-nav-appearance", "Appearance", AssetIcon::Palette),
        Editor => ("settings-nav-editor", "Editor", AssetIcon::CodeXml),
        Shortcuts => (
            "settings-nav-shortcuts",
            "Keyboard Shortcuts",
            AssetIcon::Keyboard,
        ),
        Harnesses => ("settings-nav-harnesses", "Harnesses", AssetIcon::Bot),
        Chats => ("settings-nav-chats", "Chats", AssetIcon::Inbox),
        Voice => ("settings-nav-voice", "Voice", AssetIcon::Mic),
        Browser => ("settings-nav-browser", "Browser", AssetIcon::Globe),
        Passwords => ("settings-nav-passwords", "Passwords", AssetIcon::EyeOff),
        Data => ("settings-nav-data", "Data", AssetIcon::Database),
    };
    (id, label, Icon::new(icon))
}

const fn section_keywords(section: SettingsSection) -> &'static str {
    match section {
        SettingsSection::Appearance => {
            "appearance theme linear charcoal obsidian warm slate light system palette font size \
             density compact comfortable surface colors device computer hostname laptop name thread \
             details project branch pull request harness diff hover overview motion width context tray background close quit minimize \
             conversation reading reduce reduced motion activation mode context quota indicator diff stats follow scope \
             update updates upgrade version release restart download build folder"
        }
        SettingsSection::Surface => {
            "surface sidebar labels names usage rings limits now recent results since you left new thread notifications notice request needs you \
             show after sending a stay in open agent when getting started quick tour replay setup wizard walkthrough"
        }
        SettingsSection::RemoteHosts => {
            "remote hosts computers ssh tailscale daemon server connect import route pairing \
             add client label address jump host key file display auto-connect on launch timeout discover peers defaults share code max access keep running idle"
        }
        SettingsSection::Editor => {
            "editor font size family line height tab spaces word wrap line numbers indent guides \
             whitespace brackets folding git gutter status bar autosave newline trim terminal \
             source control language server tools linter startup auto closing brackets smart commit decorations view shell format on save"
        }
        SettingsSection::Shortcuts => {
            "keyboard shortcuts keybindings hotkeys ctrl cmd alt escape \
             add change clear reset default command"
        }
        SettingsSection::Harnesses => {
            "harnesses agents local claude codex pi antigravity opencode acp cli install version \
             model default rediscover sign in login binary path override config dir custom \
             enable disable visible \
             needs custom acp agent access for new chats mcp servers check updates executable versions switch account"
        }
        SettingsSection::Chats => {
            "chats threads titles auto generate sidebar timestamps badges auto pin transcript \
             tool calls turns collapse grouped expanded thinking reasoning outline \
             completed runs hide blocks open artifacts active message marks new defaults harness effort keep overview launch background notifications subagents in right pane status thread lists title generation model per display"
        }
        SettingsSection::Voice => {
            "voice cohere nano parakeet nvidia languages model folder dictation microphone speech offline onnx download delete idle unload \
             allow access input device preferences refresh shortcut assign hotkey"
        }
        SettingsSection::Browser => {
            "browser preview pinned web apps url chromium cdp idle \
             address bar & search engine show full agent access ask where to save each file browsing history clear data downloads folder location cookies site cached images privacy keep alive"
        }
        SettingsSection::Passwords => {
            "passwords vault autofill credentials csv import 1password op bitwarden bw rbw \
             dpapi clipboard \
             provider local encrypted delete all saved"
        }
        SettingsSection::Resources => {
            "resources cpu rss memory process telemetry monitor ram tabs chats terminals live poll \
             browser preview open editor cached child harnesses category breakdown runtime total"
        }
        SettingsSection::Data => {
            "data storage profile directory sqlite database reset layout \
             archived chats without a project stale cleanup delete old unarchive workbench"
        }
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
    palette: sage_gpui_core::theme::SagePalette,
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

    let back_label = crate::shell::with_keys("Back", &crate::shell::DismissOverlay, cx);
    let back_button = h_flex()
        .id("settings-nav-back")
        .debug_selector(|| "settings-nav-back".to_owned())
        .h(px(28.0))
        .px(px(8.0))
        .gap(px(6.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .button_stop(back_label.clone(), &palette)
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(back_label.clone()).build(window, cx)
        })
        .text_color(palette.text_secondary)
        .hover(move |s| s.bg(palette.row_hover).text_color(palette.text_primary))
        .on_click(cx.listener(|this, _, _, cx| {
            this.state.update(cx, |s, cx| {
                s.return_from_settings(cx);
            });
        }))
        .child(
            Icon::new(IconName::ArrowLeft)
                .size(px(14.0))
                .flex_shrink_0(),
        )
        .child(div().text_size(ui_px(13.0)).font_medium().child("Back"));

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
        .child(back_button)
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
