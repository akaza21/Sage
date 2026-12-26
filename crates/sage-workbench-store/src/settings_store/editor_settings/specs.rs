use sage_workspace::path_glob::DEFAULT_FILES_EXCLUDE;

use super::{SettingKind, SettingSpec, SettingValue};

pub(crate) const EDITOR_SETTINGS: &[SettingSpec] = &[
    number("editor.fontSize", 12, 16, &[12, 13, 14, 16], 13),
    choice(
        "editor.fontFamily",
        &[
            "system",
            "cascadiaCode",
            "consolas",
            "jetbrainsMono",
            "firaCode",
        ],
        "system",
    ),
    choice("editor.lineHeight", &["1.35", "1.5", "1.65", "1.8"], "1.5"),
    choice("editor.lineNumbers", &["off", "on", "relative"], "on"),
    flag("editor.highlightActiveLine", true),
    flag("editor.indentGuides", true),
    flag("editor.wordWrap", false),
    flag("editor.renderWhitespace", false),
    number("editor.tabSize", 2, 8, &[2, 4, 8], 2),
    flag("editor.insertSpaces", true),
    flag("editor.matchBrackets", true),
    flag("editor.autoClosingBrackets", true),
    flag("editor.folding", true),
    flag("editor.occurrencesHighlight", true),
    choice(
        "editor.lsp.mode",
        &["off", "lintOnly", "onDemand", "auto"],
        "onDemand",
    ),
    flag("search.useIgnoreFiles", true),
    choice("explorer.showIgnored", &["dimmed", "hidden"], "dimmed"),
    SettingSpec {
        key: "files.exclude",
        kind: SettingKind::Globs,
        default: SettingValue::Globs(DEFAULT_FILES_EXCLUDE),
    },
    flag("files.trimTrailingWhitespace", false),
    flag("files.insertFinalNewline", false),
    choice("files.autoSave", &["off", "afterDelay"], "off"),
    flag("git.autoRefresh", true),
    flag("git.enableSmartCommit", false),
    flag("git.confirmSync", false),
    flag("git.decorations", true),
    flag("editor.gitGutter", true),
    flag("editor.statusBar", true),
    choice(
        "workbench.startupEditor",
        &["none", "welcomePage"],
        "welcomePage",
    ),
    choice("workbench.sideBar.location", &["left", "right"], "left"),
    flag("workbench.activityBar.compact", false),
    flag("diffEditor.renderSideBySide", false),
    flag("breadcrumbs.enabled", true),
    choice("scm.defaultViewMode", &["auto", "list", "tree"], "auto"),
    number("terminal.fontSize", 11, 18, &[11, 12, 13, 14, 16, 18], 12),
    choice(
        "terminal.shell",
        &["auto", "powershell", "pwsh", "cmd"],
        "auto",
    ),
];

const fn flag(key: &'static str, default: bool) -> SettingSpec {
    SettingSpec {
        key,
        kind: SettingKind::Bool,
        default: SettingValue::Bool(default),
    }
}

const fn choice(
    key: &'static str,
    choices: &'static [&'static str],
    default: &'static str,
) -> SettingSpec {
    SettingSpec {
        key,
        kind: SettingKind::Choice { choices },
        default: SettingValue::Text(default),
    }
}

const fn number(
    key: &'static str,
    min: i64,
    max: i64,
    choices: &'static [i64],
    default: i64,
) -> SettingSpec {
    SettingSpec {
        key,
        kind: SettingKind::Int { min, max, choices },
        default: SettingValue::Int(default),
    }
}
