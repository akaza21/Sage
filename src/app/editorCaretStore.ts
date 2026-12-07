import type { Text } from "@codemirror/state";
import { useEffect } from "react";
import { create } from "zustand";

interface EditorCaretStore {
  caret: EditorCaret | null;
  editable: boolean;
  publish: (document: Text, offset: number, editable?: boolean) => void;
  clear: () => void;
}

export const useEditorCaretStore = create<EditorCaretStore>((set) => ({
  caret: null,
  editable: true,
  publish: (document, offset, editable = true) =>
    set({ caret: admitCaretStatus(document, offset), editable }),
  clear: () => set({ caret: null }),
}));

/**
 * The editor passes its own document with each offset, so the caret never pairs
 * a new offset with the text of an earlier render.
 */
export function useEditorCaretPublisher(active: boolean, editable = true) {
  useEffect(() => {
    if (!active) {
      useEditorCaretStore.getState().clear();
    }
  }, [active]);

  useEffect(
    () => () => {
      useEditorCaretStore.getState().clear();
    },
    [],
  );

  return (offset: number, document: Text) => {
    if (!active) {
      useEditorCaretStore.getState().clear();
      return;
    }
    useEditorCaretStore.getState().publish(document, offset, editable);
  };
}

export const MAX_GOTO_LINE_POSITION = 0xffff_ffff;

interface EditorCaret {
  line: number;
  column: number;
}

function admitCaretStatus(document: Text, offset: number): EditorCaret | null {
  if (!Number.isSafeInteger(offset) || offset < 0 || offset > document.length) {
    return null;
  }
  const line = document.lineAt(offset);
  const column = offset - line.from + 1;
  if (line.number > MAX_GOTO_LINE_POSITION || column > MAX_GOTO_LINE_POSITION) {
    return null;
  }
  return { line: line.number, column };
}

export function caretStatusLabel(caret: EditorCaret | null): string | null {
  if (
    caret === null ||
    !Number.isSafeInteger(caret.line) ||
    !Number.isSafeInteger(caret.column) ||
    caret.line < 1 ||
    caret.column < 1 ||
    caret.line > MAX_GOTO_LINE_POSITION ||
    caret.column > MAX_GOTO_LINE_POSITION
  ) {
    return null;
  }
  return `Ln ${caret.line}, Col ${caret.column}`;
}
