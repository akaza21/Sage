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
    description: "Controls the text size inside code files and diff viewers.",
  },
  "editor.fontFamily": {
    group: "Text",
    label: "Font family",
    description: "Monospace typeface used for code buffers and diff hunks.",
  },
  "editor.lineHeight": {
    group: "Text",
    label: "Line height",
    description: "Vertical spacing between lines, as a multiple of font size.",
  },
  "editor.lineNumbers": {
    group: "Text",
    label: "Line numbers",
    description: "Shows the numbered gutter along the leading edge of code.",
  },
  "editor.highlightActiveLine": {
    group: "Text",
    label: "Highlight active line",
    description:
      "Adds a subtle background tint to the line containing the cursor.",
  },
  "editor.indentGuides": {
    group: "Text",
    label: "Indent guides",
    description: "Draws subtle vertical guides at each indentation level.",
  },
  "editor.wordWrap": {
    group: "Text",
    label: "Word wrap",
    description:
      "Wraps long lines to fit the editor width instead of scrolling horizontally.",
  },
  "editor.renderWhitespace": {
    group: "Text",
    label: "Show whitespace",
    description: "Reveals spaces and tabs when indentation is unclear.",
  },
  "editor.tabSize": {
    group: "Editing",
    label: "Tab size",
    description: "Number of spaces equivalent to one indentation level.",
  },
  "editor.insertSpaces": {
    group: "Editing",
    label: "Insert spaces",
    description:
      "Uses space characters instead of literal tab characters when indenting.",
  },
  "editor.matchBrackets": {
    group: "Text",
    label: "Match brackets",
    description:
      "Highlights the paired delimiter when the cursor is next to a bracket.",
  },
  "editor.autoClosingBrackets": {
    group: "Editing",
    label: "Auto-close brackets",
    description:
      "Automatically inserts matching brackets and quotes while typing.",
  },
  "editor.folding": {
    group: "Text",
    label: "Code folding",
    description:
      "Shows gutter controls to collapse and expand indented code blocks.",
  },
  "editor.occurrencesHighlight": {
    group: "Text",
    label: "Highlight occurrences",
    description:
      "Marks other instances of the symbol under the cursor in the active file.",
  },
  "editor.multiCursorModifier": {
    group: "Editing",
    label: "Multi-cursor modifier",
    description:
      "Modifier key held while clicking to place additional cursors.",
  },
  "search.useIgnoreFiles": {
    group: "Search",
    label: "Use ignore files",
    description:
      "Respects .gitignore and .ignore rules when searching project files.",
  },
  "explorer.showIgnored": {
    group: "Files",
    label: "Ignored files in Explorer",
    description:
      "Controls whether Git-ignored files appear dimmed or hidden in the file tree.",
  },
  "files.exclude": {
    group: "Files",
    label: "Exclude",
    description:
      "Glob patterns hidden from Explorer trees and workspace search.",
  },
  "files.trimTrailingWhitespace": {
    group: "Files",
    label: "Trim trailing whitespace",
    description:
      "Removes trailing spaces and tabs from lines when saving a file.",
  },
  "files.insertFinalNewline": {
    group: "Files",
    label: "Insert final newline",
    description: "Ensures saved text files end with a single trailing newline.",
  },
  "files.autoSave": {
    group: "Files",
    label: "Auto save",
    description:
      "Automatically writes modified buffers to disk after a brief idle pause.",
  },
  "git.autoRefresh": {
    group: "Git",
    label: "Auto refresh",
    description:
      "Polls repository status automatically when files change on disk.",
  },
  "git.decorations": {
    group: "Git",
    label: "Decorations",
    description:
      "Shows modified, added, and untracked Git badges in Explorer and tabs.",
  },
  "editor.gitGutter": {
    group: "Git",
    label: "Change markers",
    description:
      "Displays added, modified, and removed line markers in the editor gutter.",
  },
  "terminal.fontSize": {
    group: "Terminal",
    label: "Terminal font size",
    description: "Controls the text size inside the integrated terminal dock.",
  },
};
