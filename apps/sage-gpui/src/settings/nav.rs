//! Navigation sections and search filtering for `SettingsView`.

use gpui_component::IconName;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsSection {
    Appearance,
    Harnesses,
    Resources,
    Browser,
    Voice,
    Shortcuts,
}

impl SettingsSection {
    pub(super) const ALL: [Self; 6] = [
        Self::Appearance,
        Self::Harnesses,
        Self::Resources,
        Self::Browser,
        Self::Voice,
        Self::Shortcuts,
    ];

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Appearance => "settings-nav-appearance",
            Self::Harnesses => "settings-nav-harnesses",
            Self::Resources => "settings-nav-resources",
            Self::Browser => "settings-nav-browser",
            Self::Voice => "settings-nav-voice",
            Self::Shortcuts => "settings-nav-shortcuts",
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Harnesses => "Harnesses",
            Self::Resources => "Resources",
            Self::Browser => "Browser & CEF",
            Self::Voice => "Voice",
            Self::Shortcuts => "Shortcuts",
        }
    }

    pub(super) const fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Harnesses => IconName::Bot,
            Self::Resources => IconName::Cpu,
            Self::Browser => IconName::Globe,
            Self::Voice => IconName::Mic,
            Self::Shortcuts => IconName::SquareTerminal,
        }
    }

    const fn keywords(self) -> &'static str {
        match self {
            Self::Appearance => {
                "appearance theme dark light status bar editor sidebar timestamps badges auto pin"
            }
            Self::Harnesses => {
                "harnesses claude codex pi antigravity opencode acp cli install version model \
                 default rediscover"
            }
            Self::Resources => {
                "resources cpu rss memory process telemetry monitor ram tabs chats terminals"
            }
            Self::Browser => "browser cef preview pinned web apps url osr chromium idle",
            Self::Voice => "voice parakeet dictation microphone speech offline onnx idle unload",
            Self::Shortcuts => {
                "shortcuts keybindings hotkeys ctrl cmd alt escape terminal copy paste profile \
                 directory"
            }
        }
    }

    pub(super) fn matches_query(self, query: &str) -> bool {
        let trimmed = query.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            return true;
        }
        let haystack = self.keywords();
        trimmed
            .split_whitespace()
            .all(|token| haystack.contains(token))
    }
}
