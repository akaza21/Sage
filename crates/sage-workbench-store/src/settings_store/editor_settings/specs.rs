use sage_workspace::path_glob::DEFAULT_FILES_EXCLUDE;

use super::{SettingKind, SettingSpec, SettingValue};

pub(crate) const EDITOR_SETTINGS: &[SettingSpec] = &[
    SettingSpec {
        key: "editor.fontSize",
        kind: SettingKind::Int {
            min: 12,
            max: 16,
            choices: &[12, 13, 14, 16],
        },
        default: SettingValue::Int(13),
    },
    SettingSpec {
        key: "editor.fontFamily",
        kind: SettingKind::Choice {
            choices: &[
                "system",
                "cascadiaCode",
                "consolas",
                "jetbrainsMono",
                "firaCode",
            ],
        },
        default: SettingValue::Text("system"),
    },
    SettingSpec {
        key: "editor.lineHeight",
        kind: SettingKind::Choice {
            choices: &["1.35", "1.5", "1.65", "1.8"],
        },
        default: SettingValue::Text("1.5"),
    },
    SettingSpec {
        key: "editor.lineNumbers",
        kind: SettingKind::Choice {
            choices: &["off", "on", "relative"],
        },
        default: SettingValue::Text("on"),
    },
    SettingSpec {
        key: "editor.highlightActiveLine",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "editor.indentGuides",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "editor.wordWrap",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(false),
    },
    SettingSpec {
        key: "editor.renderWhitespace",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(false),
    },
    SettingSpec {
        key: "editor.tabSize",
        kind: SettingKind::Int {
            min: 2,
            max: 8,
            choices: &[2, 4, 8],
        },
        default: SettingValue::Int(2),
    },
    SettingSpec {
        key: "editor.insertSpaces",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "editor.matchBrackets",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "editor.autoClosingBrackets",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "editor.folding",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "editor.occurrencesHighlight",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "editor.multiCursorModifier",
        kind: SettingKind::Choice {
            choices: &["alt", "ctrlCmd"],
        },
        default: SettingValue::Text("alt"),
    },
    SettingSpec {
        key: "search.useIgnoreFiles",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "explorer.showIgnored",
        kind: SettingKind::Choice {
            choices: &["dimmed", "hidden"],
        },
        default: SettingValue::Text("dimmed"),
    },
    SettingSpec {
        key: "files.exclude",
        kind: SettingKind::Globs,
        default: SettingValue::Globs(DEFAULT_FILES_EXCLUDE),
    },
    SettingSpec {
        key: "files.trimTrailingWhitespace",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(false),
    },
    SettingSpec {
        key: "files.insertFinalNewline",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(false),
    },
    SettingSpec {
        key: "files.autoSave",
        kind: SettingKind::Choice {
            choices: &["off", "afterDelay"],
        },
        default: SettingValue::Text("off"),
    },
    SettingSpec {
        key: "git.autoRefresh",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "git.enableSmartCommit",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(false),
    },
    SettingSpec {
        key: "git.confirmSync",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(false),
    },
    SettingSpec {
        key: "git.decorations",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "editor.gitGutter",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "editor.statusBar",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "workbench.startupEditor",
        kind: SettingKind::Choice {
            choices: &["none", "welcomePage"],
        },
        default: SettingValue::Text("welcomePage"),
    },
    SettingSpec {
        key: "workbench.sideBar.location",
        kind: SettingKind::Choice {
            choices: &["left", "right"],
        },
        default: SettingValue::Text("left"),
    },
    SettingSpec {
        key: "workbench.activityBar.compact",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(false),
    },
    SettingSpec {
        key: "diffEditor.renderSideBySide",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(false),
    },
    SettingSpec {
        key: "breadcrumbs.enabled",
        kind: SettingKind::Bool,
        default: SettingValue::Bool(true),
    },
    SettingSpec {
        key: "scm.defaultViewMode",
        kind: SettingKind::Choice {
            choices: &["auto", "list", "tree"],
        },
        default: SettingValue::Text("auto"),
    },
    SettingSpec {
        key: "terminal.fontSize",
        kind: SettingKind::Int {
            min: 11,
            max: 18,
            choices: &[11, 12, 13, 14, 16, 18],
        },
        default: SettingValue::Int(12),
    },
    SettingSpec {
        key: "terminal.shell",
        kind: SettingKind::Choice {
            choices: &["auto", "powershell", "pwsh", "cmd"],
        },
        default: SettingValue::Text("auto"),
    },
];
