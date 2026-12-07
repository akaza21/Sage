import { indentUnit } from "@codemirror/language";
import { EditorState, type Extension, type Text } from "@codemirror/state";
import {
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightWhitespace,
  lineNumbers,
} from "@codemirror/view";
import type { EditorAppearance } from "./editorAppearance";
import type { EditorContent } from "./editorContent";
import type * as EditingFeatures from "./editorEditing";
import type { CachedEditorDocumentBase } from "./editorStateCache";

export interface EditableExtensionProps {
  ariaLabel: string;
  disabled: boolean;
  maxContentLength: number;
}

export function baseFor(
  content: string,
  document: Text,
): CachedEditorDocumentBase | null {
  // CodeMirror reads a lone "\r" as a line break, so its document would not
  // round-trip to `content`; the controller then compares text instead.
  return content.includes("\r") ? null : { content, document };
}

/**
 * `sameContent`, restated: a value import of `editorContent` would make the
 * File surface load CodeMirror eagerly.
 */
export function sameText(left: EditorContent, right: EditorContent) {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  return typeof left !== "string" && typeof right !== "string"
    ? left.eq(right)
    : String(left) === String(right);
}

const LARGE_FILE_BYTES = 2 * 1024 * 1024;
const LARGE_FILE_LINES = 50_000;

/**
 * `isLargeFileContent`, restated: a value import of `largeFileMode` here would
 * pull `largeFileMode` into `codemirror-deps` and make FileSurface load
 * CodeMirror eagerly.
 */
export function isLargeFileContent(content: EditorContent): boolean {
  if (content.length > LARGE_FILE_BYTES) return true;
  if (typeof content !== "string") return content.lines > LARGE_FILE_LINES;
  if (content.length < LARGE_FILE_LINES) return false;
  let lines = 1;
  for (let index = content.indexOf("\n"); index !== -1;) {
    lines += 1;
    if (lines > LARGE_FILE_LINES) return true;
    index = content.indexOf("\n", index + 1);
  }
  return false;
}

const FONTS: Record<string, string> = {
  cascadiaCode: '"Cascadia Code"',
  consolas: "Consolas",
  jetbrainsMono: '"JetBrains Mono"',
  firaCode: '"Fira Code"',
};

export function appearanceExtensions(
  appearance: EditorAppearance,
  largeFile: boolean,
  editingModule: typeof EditingFeatures | null,
): Extension {
  const font = FONTS[appearance.fontFamily];
  return [
    EditorState.tabSize.of(appearance.tabSize),
    indentUnit.of(
      appearance.insertSpaces ? " ".repeat(appearance.tabSize) : "\t",
    ),
    appearance.wordWrap ? EditorView.lineWrapping : [],
    appearance.highlightActiveLine ? highlightActiveLine() : [],
    appearance.lineNumbers
      ? [
          lineNumbers(),
          appearance.highlightActiveLine ? highlightActiveLineGutter() : [],
        ]
      : [],
    !largeFile && appearance.indentGuides && editingModule
      ? editingModule.indentGuides(appearance.tabSize)
      : [],
    !largeFile && appearance.showWhitespace ? highlightWhitespace() : [],
    EditorView.theme({
      "&.cm-editor": { contain: "layout style" },
      "&.cm-editor .cm-scroller": {
        fontSize: `${appearance.fontSize}px`,
        ...(font && { fontFamily: `${font},var(--font-family-mono)` }),
        lineHeight: appearance.lineHeight,
      },
    }),
  ];
}

export function editableExtensions(props: EditableExtensionProps): Extension {
  return [
    // Read-only, not uneditable: the content stays focusable for keyboard users
    // and while a save briefly locks the editor.
    EditorState.readOnly.of(props.disabled),
    EditorView.contentAttributes.of({
      "aria-label": props.ariaLabel,
      "aria-multiline": "true",
      "aria-readonly": props.disabled ? "true" : "false",
      "data-max-content-bytes": String(props.maxContentLength),
      spellcheck: "false",
    }),
  ];
}

export function sameEditableConfiguration(
  left: EditableExtensionProps,
  right: EditableExtensionProps,
): boolean {
  return (
    left.ariaLabel === right.ariaLabel &&
    left.disabled === right.disabled &&
    left.maxContentLength === right.maxContentLength
  );
}
