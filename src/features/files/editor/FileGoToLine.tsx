import {
  goToLineSelection,
  MAX_GOTO_LINE_INPUT_CHARS,
  parseGoToLineInput,
} from "./fileNavigation";
import { useState } from "react";
import { X } from "../../../ui/leanIcons";
import { contentText, type EditorContent } from "./editorContent";

export type FileGoToLineProps = {
  query: string;
  content: EditorContent;
  onQueryChange: (query: string) => void;
  onSubmit: (selection: { start: number; end: number }) => void;
  onClose: () => void;
};

function focusInput(input: HTMLInputElement | null) {
  if (!input) return;
  input.focus();
  input.select();
}

export function FileGoToLine({
  query,
  content,
  onQueryChange,
  onSubmit,
  onClose,
}: FileGoToLineProps) {
  const [invalidQuery, setInvalidQuery] = useState<string>();
  return (
    <div
      className="editor-find"
      role="search"
      aria-label="Go to line"
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
          onClose();
        }
      }}
    >
      <form
        className="editor-find__query"
        action={() => {
          const selection = parseGoToLineInput(query)
            ? goToLineSelection(contentText(content), query)
            : null;
          if (selection) onSubmit(selection);
          else setInvalidQuery(query);
        }}
      >
        <input
          ref={focusInput}
          aria-label="Go to line"
          maxLength={MAX_GOTO_LINE_INPUT_CHARS}
          value={query}
          onChange={(event) => {
            setInvalidQuery(undefined);
            onQueryChange(
              event.target.value.slice(0, MAX_GOTO_LINE_INPUT_CHARS),
            );
          }}
          onKeyDown={(event) => {
            if (event.key !== "Escape") return;
            event.preventDefault();
            event.stopPropagation();
            onClose();
          }}
        />
      </form>
      <span className="editor-find__status" role="status">
        {invalidQuery === query ? "Enter a line" : "Line or line:column"}
      </span>
      <button
        className="icon-button editor-find__button"
        type="button"
        aria-label="Close go to line"
        onClick={onClose}
      >
        <X size={14} aria-hidden="true" />
      </button>
    </div>
  );
}
