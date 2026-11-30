import type { EditorSettingKey } from "./editorSettingsCatalogue";

/**
 * Kept out of the catalogue, which loads at startup, so these load with the
 * Settings page.
 */

export type EditorSettingGroup =
  "Text" | "Editing" | "Files" | "Search" | "Git" | "Languages" | "Terminal";

export interface EditorSettingCopy {
  group: EditorSettingGroup;
  label: string;
  description: string;
}

export const EDITOR_SETTING_COPY: Readonly<
  Record<EditorSettingKey, EditorSettingCopy>
> = {
  "editor.fontSize": {
    group: "Text",
    label: "Font size",
    description: "Controls the size of text in the code editor.",
  },
  "editor.fontFamily": {
    group: "Text",
    label: "Font family",
    description: "Code font.",
  },
  "editor.lineHeight": {
    group: "Text",
    label: "Line height",
    description: "Line height.",
  },
  "editor.lineNumbers": {
    group: "Text",
    label: "Line numbers",
    description: "Numbered gutter.",
  },
  "editor.highlightActiveLine": {
    group: "Text",
    label: "Highlight active line",
    description: "Highlight active line.",
  },
  "editor.indentGuides": {
    group: "Text",
    label: "Indent guides",
    description: "Indent guides.",
  },
  "editor.wordWrap": {
    group: "Text",
    label: "Word wrap",
    description: "Wrap lines.",
  },
  "editor.renderWhitespace": {
    group: "Text",
    label: "Show whitespace",
    description: "Reveals spaces and tabs when indentation is unclear.",
  },
  "editor.tabSize": {
    group: "Editing",
    label: "Tab size",
    description: "Spaces per tab indentation.",
  },
  "editor.insertSpaces": {
    group: "Editing",
    label: "Insert spaces",
    description: "Spaces on Tab.",
  },
  "editor.matchBrackets": {
    group: "Text",
    label: "Match brackets",
    description: "Highlight matching bracket.",
  },
  "editor.autoClosingBrackets": {
    group: "Editing",
    label: "Auto-close brackets",
    description: "Auto-close brackets.",
  },
  "editor.folding": {
    group: "Text",
    label: "Code folding",
    description: "Fold arrows.",
  },
  "editor.occurrencesHighlight": {
    group: "Text",
    label: "Highlight occurrences",
    description: "Highlight matching words.",
  },
  "editor.multiCursorModifier": {
    group: "Editing",
    label: "Multi-cursor modifier",
    description: "Key to add cursor.",
  },
  "search.useIgnoreFiles": {
    group: "Search",
    label: "Use ignore files",
    description: "Use .gitignore.",
  },
  "explorer.showIgnored": {
    group: "Files",
    label: "Ignored files in Explorer",
    description: "Dim or hide ignored.",
  },
  "files.exclude": {
    group: "Files",
    label: "Exclude",
    description: "Excluded globs.",
  },
  "files.trimTrailingWhitespace": {
    group: "Files",
    label: "Trim trailing whitespace",
    description: "Trim trailing whitespace.",
  },
  "files.insertFinalNewline": {
    group: "Files",
    label: "Insert final newline",
    description: "Append final newline.",
  },
  "files.autoSave": {
    group: "Files",
    label: "Auto save",
    description: "Auto-save changed files.",
  },
  "git.autoRefresh": {
    group: "Git",
    label: "Auto refresh",
    description: "Refresh Source Control.",
  },
  "git.decorations": {
    group: "Git",
    label: "Decorations",
    description: "Git status colors.",
  },
  "editor.gitGutter": {
    group: "Git",
    label: "Change markers",
    description: "Gutter diff marks.",
  },
  "terminal.fontSize": {
    group: "Terminal",
    label: "Terminal font size",
    description: "Terminal text size.",
  },
};
