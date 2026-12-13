//! Grouped navigation rail (`General` / `Agent` / `Editor`) and search filtering for `SettingsView`.

use gpui::{
    InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};

use super::ui::search_box;
pub(super) use crate::state::SettingsSection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsGroup {
    General,
    Agent,
    Editor,
}

impl SettingsGroup {
    pub(super) const ALL: [Self; 3] = [Self::General, Self::Agent, Self::Editor];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::General => "GENERAL",
            Self::Agent => "AGENT",
            Self::Editor => "EDITOR",
        }
    }
}

pub(super) const ALL_SECTIONS: [SettingsSection; 10] = [
    SettingsSection::Appearance,
    SettingsSection::Shortcuts,
    SettingsSection::Resources,
    SettingsSection::Data,
    SettingsSection::Harnesses,
    SettingsSection::Chats,
    SettingsSection::Voice,
    SettingsSection::Browser,
    SettingsSection::Passwords,
    SettingsSection::Editor,
];

pub(super) const fn section_group(section: SettingsSection) -> SettingsGroup {
    match section {
        SettingsSection::Appearance
        | SettingsSection::Shortcuts
        | SettingsSection::Resources
        | SettingsSection::Data => SettingsGroup::General,
        SettingsSection::Harnesses
        | SettingsSection::Chats
        | SettingsSection::Voice
        | SettingsSection::Browser
        | SettingsSection::Passwords => SettingsGroup::Agent,
        SettingsSection::Editor => SettingsGroup::Editor,
    }
}

pub(super) const fn section_id(section: SettingsSection) -> &'static str {
    match section {
        SettingsSection::Appearance => "settings-nav-appearance",
        SettingsSection::Editor => "settings-nav-editor",
        SettingsSection::Shortcuts => "settings-nav-shortcuts",
        SettingsSection::Harnesses => "settings-nav-harnesses",
        SettingsSection::Chats => "settings-nav-chats",
        SettingsSection::Voice => "settings-nav-voice",
        SettingsSection::Browser => "settings-nav-browser",
        SettingsSection::Passwords => "settings-nav-passwords",
        SettingsSection::Resources => "settings-nav-resources",
        SettingsSection::Data => "settings-nav-data",
    }
}

pub(super) const fn section_label(section: SettingsSection) -> &'static str {
    match section {
        SettingsSection::Appearance => "Appearance",
        SettingsSection::Editor => "Editor",
        SettingsSection::Shortcuts => "Keyboard Shortcuts",
        SettingsSection::Harnesses => "Harnesses",
        SettingsSection::Chats => "Chats",
        SettingsSection::Voice => "Voice",
        SettingsSection::Browser => "Browser",
        SettingsSection::Passwords => "Passwords",
        SettingsSection::Resources => "Resources",
        SettingsSection::Data => "Data",
    }
}

pub(super) const fn section_icon(section: SettingsSection) -> IconName {
    match section {
        SettingsSection::Appearance => IconName::Palette,
        SettingsSection::Editor => IconName::File,
        SettingsSection::Shortcuts => IconName::SquareTerminal,
        SettingsSection::Harnesses => IconName::Bot,
        SettingsSection::Chats => IconName::Inbox,
        SettingsSection::Voice => IconName::Mic,
        SettingsSection::Browser => IconName::Globe,
        SettingsSection::Passwords => IconName::EyeOff,
        SettingsSection::Resources => IconName::Cpu,
        SettingsSection::Data => IconName::FolderOpen,
    }
}

const fn section_keywords(section: SettingsSection) -> &'static str {
    match section {
        SettingsSection::Appearance => {
            "appearance theme dark light warm original palette accent color swatch font size \
             density compact comfortable surface colors device hostname laptop name sidebar \
             enrichment hover overview motion width context"
        }
        SettingsSection::Editor => {
            "editor font size family line height tab spaces word wrap line numbers indent guides \
             whitespace brackets folding git gutter status bar autosave newline trim terminal"
        }
        SettingsSection::Shortcuts => "keyboard shortcuts keybindings hotkeys ctrl cmd alt escape",
        SettingsSection::Harnesses => {
            "harnesses claude codex pi antigravity opencode acp cli install version model \
             default rediscover sign in login wizard binary path override config dir custom agents \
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
            "resources cpu rss memory process telemetry monitor ram tabs chats terminals"
        }
        SettingsSection::Data => "data storage profile directory sqlite database reset layout",
    }
}

pub(super) fn section_matches_query(section: SettingsSection, query: &str) -> bool {
    let trimmed = query.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return true;
    }
    let haystack = section_keywords(section);
    trimmed
        .split_whitespace()
        .all(|token| haystack.contains(token))
}

pub(super) fn render_settings_nav_rail(
    search_input: &gpui::Entity<gpui_component::input::InputState>,
    visible_sections: &[SettingsSection],
    display_section: Option<SettingsSection>,
    palette: crate::theme::SagePalette,
    cx: &mut gpui::Context<super::SettingsView>,
) -> impl IntoElement {
    let mut group_blocks = Vec::new();
    for (gidx, group) in SettingsGroup::ALL.into_iter().enumerate() {
        let items: Vec<SettingsSection> = visible_sections
            .iter()
            .copied()
            .filter(|s| section_group(*s) == group)
            .collect();
        if items.is_empty() {
            continue;
        }
        group_blocks.push(
            v_flex()
                .when(gidx > 0, |el| el.pt_3())
                .gap(px(2.0))
                .child(
                    div()
                        .px_2()
                        .pb(px(4.0))
                        .text_size(px(10.5))
                        .font_semibold()
                        .text_color(palette.text_dim)
                        .child(group.label()),
                )
                .children(items.into_iter().map(|section| {
                    let selected = display_section == Some(section);
                    h_flex()
                        .id(section_id(section))
                        .items_center()
                        .gap_2()
                        .px_2p5()
                        .py(px(6.5))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .when(selected, |el| {
                            el.bg(palette.row_selected)
                                .text_color(palette.text_primary)
                                .font_medium()
                        })
                        .when(!selected, |el| {
                            el.text_color(palette.text_secondary)
                                .hover(move |s| s.bg(palette.row_hover))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_section(section, cx);
                        }))
                        .child(
                            Icon::new(section_icon(section))
                                .small()
                                .text_color(if selected {
                                    palette.accent_text
                                } else {
                                    palette.text_muted
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .truncate()
                                .child(section_label(section)),
                        )
                })),
        );
    }

    v_flex()
        .w(px(216.0))
        .h_full()
        .flex_shrink_0()
        .p_3()
        .gap_3()
        .border_r_1()
        .border_color(palette.hairline)
        .child(search_box(search_input, palette))
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .gap(px(2.0))
                .overflow_y_scrollbar()
                .children(group_blocks),
        )
}
