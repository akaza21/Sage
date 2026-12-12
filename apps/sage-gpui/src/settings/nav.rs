//! Navigation sections and search filtering for the 10-page `SettingsView`.

use gpui_component::IconName;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsSection {
    Appearance,
    Editor,
    Shortcuts,
    Harnesses,
    Chats,
    Voice,
    Browser,
    Passwords,
    Resources,
    Data,
}

impl SettingsSection {
    pub(super) const ALL: [Self; 10] = [
        Self::Appearance,
        Self::Editor,
        Self::Shortcuts,
        Self::Harnesses,
        Self::Chats,
        Self::Voice,
        Self::Browser,
        Self::Passwords,
        Self::Resources,
        Self::Data,
    ];

    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Appearance => "settings-nav-appearance",
            Self::Editor => "settings-nav-editor",
            Self::Shortcuts => "settings-nav-shortcuts",
            Self::Harnesses => "settings-nav-harnesses",
            Self::Chats => "settings-nav-chats",
            Self::Voice => "settings-nav-voice",
            Self::Browser => "settings-nav-browser",
            Self::Passwords => "settings-nav-passwords",
            Self::Resources => "settings-nav-resources",
            Self::Data => "settings-nav-data",
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Editor => "Editor",
            Self::Shortcuts => "Keyboard Shortcuts",
            Self::Harnesses => "Harnesses",
            Self::Chats => "Chats",
            Self::Voice => "Voice",
            Self::Browser => "Browser",
            Self::Passwords => "Passwords",
            Self::Resources => "Resources",
            Self::Data => "Data",
        }
    }

    pub(super) const fn icon(self) -> IconName {
        match self {
            Self::Appearance => IconName::Palette,
            Self::Editor => IconName::File,
            Self::Shortcuts => IconName::SquareTerminal,
            Self::Harnesses => IconName::Bot,
            Self::Chats => IconName::Inbox,
            Self::Voice => IconName::Mic,
            Self::Browser => IconName::Globe,
            Self::Passwords => IconName::EyeOff,
            Self::Resources => IconName::Cpu,
            Self::Data => IconName::FolderOpen,
        }
    }

    const fn keywords(self) -> &'static str {
        match self {
            Self::Appearance => "appearance theme dark light palette surface colors",
            Self::Editor => {
                "editor font size tab spaces word wrap line numbers indent guides status bar"
            }
            Self::Shortcuts => "keyboard shortcuts keybindings hotkeys ctrl cmd alt escape",
            Self::Harnesses => {
                "harnesses claude codex pi antigravity opencode acp cli install version model \
                 default rediscover binary path override config dir custom agents"
            }
            Self::Chats => "chats titles auto generate sidebar timestamps badges auto pin",
            Self::Voice => "voice parakeet dictation microphone speech offline onnx idle unload",
            Self::Browser => "browser preview pinned web apps url chromium cdp idle",
            Self::Passwords => {
                "passwords vault autofill credentials csv import 1password op bitwarden bw rbw \
                 dpapi clipboard"
            }
            Self::Resources => {
                "resources cpu rss memory process telemetry monitor ram tabs chats terminals"
            }
            Self::Data => "data storage profile directory sqlite database reset layout",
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
