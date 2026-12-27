//! Every code-editing option, in the order the settings screen shows them.

pub(super) enum OptionControl {
    Toggle,
    Number(&'static [(i64, &'static str)]),
    Choice(&'static [(&'static str, &'static str)]),
    Patterns,
}

pub(super) struct EditorOption {
    pub(super) key: &'static str,
    pub(super) title: &'static str,
    pub(super) detail: &'static str,
    pub(super) control: OptionControl,
}

impl EditorOption {
    pub(super) fn matches(&self, group: &str, words: &str) -> bool {
        let text = [self.key, group, self.title, self.detail]
            .join(" ")
            .to_lowercase();
        words.split_whitespace().all(|word| text.contains(word))
    }

    pub(super) fn choices(&self) -> Vec<(serde_json::Value, &'static str)> {
        match self.control {
            OptionControl::Number(choices) => choices
                .iter()
                .map(|(value, label)| ((*value).into(), *label))
                .collect(),
            OptionControl::Choice(choices) => choices
                .iter()
                .map(|(value, label)| ((*value).into(), *label))
                .collect(),
            OptionControl::Toggle | OptionControl::Patterns => Vec::new(),
        }
    }
}

pub(super) const GROUPS: [&str; 6] = [
    "Text Editor",
    "Workbench",
    "Files",
    "Source Control",
    "Terminal",
    "Languages",
];

const fn option(
    key: &'static str,
    title: &'static str,
    detail: &'static str,
    control: OptionControl,
) -> EditorOption {
    EditorOption {
        key,
        title,
        detail,
        control,
    }
}

pub(crate) const CODE_SIZES: &[(i64, &str)] = &[(12, "12"), (13, "13"), (14, "14"), (16, "16")];

const TOGGLE: OptionControl = OptionControl::Toggle;

const TEXT_EDITOR: &[EditorOption] = &[
    option(
        "editor.fontSize",
        "Font Size",
        "The size of code in pixels, in files and diffs.",
        OptionControl::Number(CODE_SIZES),
    ),
    option(
        "editor.fontFamily",
        "Font Family",
        "The font of code. System is used when the font is not installed.",
        OptionControl::Choice(&[
            ("system", "System"),
            ("cascadiaCode", "Cascadia Code"),
            ("consolas", "Consolas"),
            ("jetbrainsMono", "JetBrains Mono"),
            ("firaCode", "Fira Code"),
        ]),
    ),
    option(
        "editor.lineHeight",
        "Line Height",
        "The height of a line, as a multiple of the font size.",
        OptionControl::Choice(&[
            ("1.35", "1.35"),
            ("1.5", "1.5"),
            ("1.65", "1.65"),
            ("1.8", "1.8"),
        ]),
    ),
    option(
        "editor.wordWrap",
        "Word Wrap",
        "Wrap long lines to the width of the editor.",
        TOGGLE,
    ),
    option(
        "editor.lineNumbers",
        "Line Numbers",
        "Show line numbers. Relative counts the lines up and down from the cursor.",
        OptionControl::Choice(&[("off", "Off"), ("on", "On"), ("relative", "Relative")]),
    ),
    option(
        "editor.highlightActiveLine",
        "Highlight Active Line",
        "Highlight the line of the cursor.",
        TOGGLE,
    ),
    option(
        "editor.renderWhitespace",
        "Render Whitespace",
        "Show spaces as dots and tabs as arrows.",
        TOGGLE,
    ),
    option(
        "editor.indentGuides",
        "Indent Guides",
        "Show a vertical line for each indentation level.",
        TOGGLE,
    ),
    option(
        "editor.tabSize",
        "Tab Size",
        "The number of spaces in one indentation level.",
        OptionControl::Number(&[(2, "2"), (4, "4"), (8, "8")]),
    ),
    option(
        "editor.insertSpaces",
        "Insert Spaces",
        "Insert spaces when you press Tab.",
        TOGGLE,
    ),
    option(
        "editor.autoClosingBrackets",
        "Auto Closing Brackets",
        "Add the closing bracket or quote when you type the opening one.",
        TOGGLE,
    ),
    option(
        "editor.matchBrackets",
        "Match Brackets",
        "Frame the bracket at the cursor and its partner.",
        TOGGLE,
    ),
    option(
        "editor.occurrencesHighlight",
        "Occurrences Highlight",
        "Mark every use of the word at the cursor.",
        TOGGLE,
    ),
    option(
        "editor.folding",
        "Folding",
        "Fold code from the arrows beside the line numbers.",
        TOGGLE,
    ),
    option(
        "diffEditor.renderSideBySide",
        "Diff: Render Side By Side",
        "Show the old and the new text side by side instead of inline.",
        TOGGLE,
    ),
];

const WORKBENCH: &[EditorOption] = &[
    option(
        "workbench.startupEditor",
        "Startup Editor",
        "What Editor shows when Sage starts and no file was left open.",
        OptionControl::Choice(&[("none", "Nothing"), ("welcomePage", "Welcome Page")]),
    ),
    option(
        "workbench.sideBar.location",
        "Side Bar: Location",
        "The side of the window that holds the side bar and the activity bar.",
        OptionControl::Choice(&[("left", "Left"), ("right", "Right")]),
    ),
    option(
        "workbench.activityBar.compact",
        "Activity Bar: Compact",
        "Make the activity bar narrower.",
        TOGGLE,
    ),
    option(
        "breadcrumbs.enabled",
        "Breadcrumbs: Enabled",
        "Show the path of the open file above it.",
        TOGGLE,
    ),
    option(
        "editor.statusBar",
        "Status Bar: Visible",
        "Show the branch, the cursor position and the encoding below the editor.",
        TOGGLE,
    ),
    option(
        "explorer.showIgnored",
        "Explorer: Ignored Files",
        "How the Explorer shows files that Git ignores.",
        OptionControl::Choice(&[("dimmed", "Dimmed"), ("hidden", "Hidden")]),
    ),
];

const FILES: &[EditorOption] = &[
    option(
        "files.autoSave",
        "Auto Save",
        "Save a changed file one second after you stop typing. A file that also changed on disk is never overwritten without asking.",
        OptionControl::Choice(&[("off", "Off"), ("afterDelay", "After Delay")]),
    ),
    option(
        "files.trimTrailingWhitespace",
        "Trim Trailing Whitespace",
        "Cut spaces at the end of lines when you save a file. Auto Save leaves them alone.",
        TOGGLE,
    ),
    option(
        "files.insertFinalNewline",
        "Insert Final Newline",
        "End a file with a new line when you save it. Auto Save leaves it alone.",
        TOGGLE,
    ),
    option(
        "files.exclude",
        "Exclude",
        "Files and folders to leave out of the Explorer and search, separated by commas. Press Enter to apply.",
        OptionControl::Patterns,
    ),
    option(
        "search.useIgnoreFiles",
        "Search: Use Ignore Files",
        "Leave out what .gitignore and .ignore files list when you search.",
        TOGGLE,
    ),
];

const SOURCE_CONTROL: &[EditorOption] = &[
    option(
        "git.enableSmartCommit",
        "Enable Smart Commit",
        "Commit all changes when there are no staged changes, without asking.",
        TOGGLE,
    ),
    option(
        "git.confirmSync",
        "Confirm Sync",
        "Ask before Sage pulls and pushes commits.",
        TOGGLE,
    ),
    option(
        "scm.defaultViewMode",
        "Default View Mode",
        "How changed files are listed. Auto picks a tree when there are many.",
        OptionControl::Choice(&[("auto", "Auto"), ("list", "List"), ("tree", "Tree")]),
    ),
    option(
        "editor.gitGutter",
        "Change Bars",
        "Mark added, changed and removed lines beside the line numbers.",
        TOGGLE,
    ),
    option(
        "git.decorations",
        "Decorations",
        "Show the color and letter of a change in the Explorer.",
        TOGGLE,
    ),
    option(
        "git.autoRefresh",
        "Auto Refresh",
        "Read the Git status again when files change. Open files follow the disk either way.",
        TOGGLE,
    ),
];

const TERMINAL: &[EditorOption] = &[
    option(
        "terminal.fontSize",
        "Font Size",
        "The size of terminal text in pixels.",
        OptionControl::Number(&[
            (11, "11"),
            (12, "12"),
            (13, "13"),
            (14, "14"),
            (16, "16"),
            (18, "18"),
        ]),
    ),
    option(
        "terminal.shell",
        "Shell",
        "The shell of new terminals.",
        OptionControl::Choice(TERMINAL_SHELLS),
    ),
];

const LANGUAGES: &[EditorOption] = &[option(
    "editor.lsp.mode",
    "Language Server Activation",
    "Control when native LSP servers and on-save linters run.",
    OptionControl::Choice(&[
        ("off", "Off"),
        ("lintOnly", "Lint only"),
        ("onDemand", "On demand"),
        ("auto", "Auto"),
    ]),
)];

pub(super) const OPTIONS: [&[EditorOption]; 6] = [
    TEXT_EDITOR,
    WORKBENCH,
    FILES,
    SOURCE_CONTROL,
    TERMINAL,
    LANGUAGES,
];

pub(crate) const TERMINAL_SHELLS: &[(&str, &str)] = &[
    ("auto", "Auto"),
    ("powershell", "PowerShell"),
    ("pwsh", "PowerShell 7"),
    ("cmd", "Command Prompt"),
];

pub(super) const LSP_MODES: [(&str, &str, &str); 4] = [
    ("lsp-mode-off", "Off", "off"),
    ("lsp-mode-lint", "Lint only", "lintOnly"),
    ("lsp-mode-demand", "On demand", "onDemand"),
    ("lsp-mode-auto", "Auto", "auto"),
];

pub(super) fn format_lsp_rss(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

pub(super) fn lsp_install_cmd(install: &sage_lsp::InstallMethod) -> Option<String> {
    match install {
        sage_lsp::InstallMethod::NpmPackage { package, .. } => {
            Some(format!("npm install -g {package}"))
        }
        sage_lsp::InstallMethod::GoInstall { module } => Some(format!("go install {module}")),
        sage_lsp::InstallMethod::PipPackage { package } => Some(format!("pip install {package}")),
        sage_lsp::InstallMethod::CargoBuiltin => Some("rustup component add clippy".to_owned()),
        sage_lsp::InstallMethod::GithubReleaseArchive { .. } => None,
    }
}

pub(super) fn lsp_badge_meta(
    entry: &crate::runtime::LspCatalogEntry,
    palette: crate::theme::SagePalette,
) -> (String, gpui::Hsla, gpui::Hsla) {
    if entry.download.as_ref().is_some_and(|d| d.downloading) {
        (
            "Downloading…".into(),
            palette.accent_surface,
            palette.accent_text,
        )
    } else if entry.starting {
        (
            "Starting…".into(),
            palette.accent_surface,
            palette.accent_text,
        )
    } else if entry.running {
        let rss = entry
            .rss_bytes
            .map(format_lsp_rss)
            .unwrap_or_else(|| "active".into());
        (
            format!("Running · {rss}"),
            palette.accent_surface,
            palette.accent_text,
        )
    } else if !entry.enabled {
        ("Disabled".into(), palette.row_selected, palette.text_muted)
    } else if entry.spec.kind == sage_lsp::ToolKind::Linter && entry.project_opted_in {
        (
            "Enabled".into(),
            palette.accent_surface,
            palette.accent_text,
        )
    } else if entry.spec.kind == sage_lsp::ToolKind::Linter
        && entry.spec.requires_project_opt_in
        && entry.installed_path.is_some()
    {
        (
            "Opt-in required".into(),
            palette.row_selected,
            palette.text_secondary,
        )
    } else if entry.start_error.is_some() {
        ("Won't start".into(), palette.row_selected, palette.danger)
    } else if entry.installed_path.is_some() {
        (
            "Installed".into(),
            palette.accent_surface,
            palette.accent_text,
        )
    } else {
        (
            "Not installed".into(),
            palette.row_selected,
            palette.text_secondary,
        )
    }
}
