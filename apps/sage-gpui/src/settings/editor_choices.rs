pub(super) const FONT_SIZES: &[i64] = &[12, 13, 14, 16];
pub(super) const TERMINAL_FONT_SIZES: &[i64] = &[11, 12, 13, 14, 16];
pub(super) const TAB_SIZES: &[i64] = &[2, 4, 8];
pub(super) const LINE_HEIGHTS: &[(&str, &str)] = &[
    ("1.35", "1.35"),
    ("1.5", "1.5"),
    ("1.65", "1.65"),
    ("1.8", "1.8"),
];
pub(super) const FONT_FAMILIES: &[(&str, &str)] = &[
    ("system", "System"),
    ("cascadiaCode", "Cascadia"),
    ("consolas", "Consolas"),
    ("jetbrainsMono", "JetBrains"),
    ("firaCode", "Fira Code"),
];
pub(super) const AUTO_SAVE_MODES: &[(&str, &str)] =
    &[("off", "Off"), ("afterDelay", "After Delay")];

pub(super) const DISPLAY_BOOLS: &[(&str, &str, &str, bool)] = &[
    (
        "Word Wrap",
        "Wrap long lines to fit the editor viewport.",
        "editor.wordWrap",
        false,
    ),
    (
        "Line Numbers",
        "Display line numbers in the editor gutter.",
        "editor.lineNumbers",
        true,
    ),
    (
        "Highlight Active Line",
        "Highlight the current cursor line across the buffer.",
        "editor.highlightActiveLine",
        true,
    ),
    (
        "Render Whitespace",
        "Show subtle dots and arrows for spaces and tabs.",
        "editor.renderWhitespace",
        false,
    ),
];

pub(super) const EDITING_BOOLS: &[(&str, &str, &str, bool)] = &[
    (
        "Insert Spaces",
        "Insert spaces instead of tab characters on Tab.",
        "editor.insertSpaces",
        true,
    ),
    (
        "Indent Guides",
        "Display subtle vertical guides for indentation levels.",
        "editor.indentGuides",
        true,
    ),
    (
        "Match & Auto-Close Brackets",
        "Highlight matching brackets and auto-close pairs while typing.",
        "editor.autoClosingBrackets",
        true,
    ),
    (
        "Code Folding",
        "Enable collapsible fold regions in the gutter.",
        "editor.folding",
        true,
    ),
    (
        "Git Gutter",
        "Show added, modified, and deleted line markers in the gutter.",
        "editor.gitGutter",
        true,
    ),
];

pub(super) const FILE_BOOLS: &[(&str, &str, &str, bool)] = &[
    (
        "Trim Trailing Whitespace",
        "Cut trailing spaces when you save a file. Auto Save leaves them alone.",
        "files.trimTrailingWhitespace",
        false,
    ),
    (
        "Insert Final Newline",
        "End a file with a new line when you save it. Auto Save leaves it alone.",
        "files.insertFinalNewline",
        false,
    ),
];

pub(crate) const TERMINAL_SHELLS: &[(&str, &str)] = &[
    ("auto", "Auto"),
    ("powershell", "PowerShell"),
    ("pwsh", "PowerShell 7"),
    ("cmd", "Command Prompt"),
];
