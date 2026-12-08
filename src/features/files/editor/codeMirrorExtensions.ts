import { indentUnit } from "@codemirror/language";
import {
  EditorSelection,
  EditorState,
  type Extension,
  type Text,
} from "@codemirror/state";
import {
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  highlightWhitespace,
  keymap,
  lineNumbers,
} from "@codemirror/view";
import type { EditorAppearance } from "../../../domain/editorAppearance";
import type { EditorContent } from "./editorContent";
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
  editingModule: { indentGuides(tabSize: number): Extension } | null,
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
      "&.cm-editor .cm-scroller": {
        contain: "layout style",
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

const CLOSE_PAIRS: Readonly<Record<string, string>> = {
  "(": ")",
  "[": "]",
  "{": "}",
  '"': '"',
  "'": "'",
  "`": "`",
};

export function closeBracketsExtension(): Extension {
  return [
    EditorView.inputHandler.of((view, from, to, text) => {
      if (view.composing || view.state.readOnly || text.length !== 1)
        return false;
      const close = CLOSE_PAIRS[text];
      const isClose = ")]}".includes(text);
      if (!close && !isClose) return false;
      const { state } = view;
      const sel = state.selection;
      if (
        sel.ranges.length !== 1 ||
        sel.main.from !== from ||
        sel.main.to !== to
      )
        return false;
      const next = state.sliceDoc(to, to + 1);
      if (from === to && (isClose || close === text) && next === text) {
        view.dispatch({
          selection: EditorSelection.cursor(to + 1),
          userEvent: "input.type",
          scrollIntoView: true,
        });
        return true;
      }
      if (!close) return false;
      if (from !== to) {
        view.dispatch({
          changes: [
            { from, insert: text },
            { from: to, insert: close },
          ],
          selection: EditorSelection.range(from + 1, to + 1),
          userEvent: "input.type",
          scrollIntoView: true,
        });
        return true;
      }
      if (
        !/^[\s)\]},;:.>]?$/u.test(next) ||
        (close === text &&
          from > 0 &&
          /[\w$]/u.test(state.sliceDoc(from - 1, from)))
      )
        return false;
      view.dispatch({
        changes: { from, to, insert: text + close },
        selection: EditorSelection.cursor(from + 1),
        userEvent: "input.type",
        scrollIntoView: true,
      });
      return true;
    }),
    keymap.of([
      {
        key: "Backspace",
        run(view) {
          if (view.state.readOnly) return false;
          const { state } = view;
          let matched = false;
          const tr = state.changeByRange((r) => {
            if (
              r.empty &&
              r.from > 0 &&
              CLOSE_PAIRS[state.sliceDoc(r.from - 1, r.from)] ===
                state.sliceDoc(r.from, r.from + 1)
            ) {
              matched = true;
              return {
                changes: { from: r.from - 1, to: r.from + 1 },
                range: EditorSelection.cursor(r.from - 1),
              };
            }
            return { range: r };
          });
          if (!matched) return false;
          view.dispatch(
            state.update(tr, {
              userEvent: "delete.backward",
              scrollIntoView: true,
            }),
          );
          return true;
        },
      },
    ]),
  ];
}
