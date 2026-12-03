import { useId, useRef, useState } from "react";
import { MessageSquarePlus } from "../../ui/leanIcons";

import type { AgentDiffRef } from "../../domain/agentDiff";
import {
  diffLineCommentContext,
  MAX_ATTACHED_CONTEXT_NOTE_BYTES,
  type DiffLineCommentContext,
  type DiffLineSide,
} from "../../domain/attachedContext";
import { utf8ByteLength } from "../../domain/text";
import type { ResourceRef } from "../../domain/workbench";
import { LazyFieldMic } from "../chat/voice/LazyFieldMic";

export interface WorkingTreeLineNote {
  resource: ResourceRef;
  side: DiffLineSide;
  line: number;
  note: string;
}

export function ChangesLineCommentComposer({
  diffRef,
  resource,
  side,
  line,
  onAddDiffComment,
  onAddWorkingTreeNote,
}: {
  diffRef?: AgentDiffRef;
  resource: ResourceRef;
  side: DiffLineSide;
  line: number;
  onAddDiffComment?: (context: DiffLineCommentContext) => boolean;
  onAddWorkingTreeNote?: (note: WorkingTreeLineNote) => boolean;
}) {
  const [open, setOpen] = useState(false);
  const [note, setNote] = useState("");
  const triggerRef = useRef<HTMLButtonElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const labelId = useId();
  const lineLabel = `${side === "old" ? "old" : "new"} line ${line}`;

  if (!open) {
    return (
      <button
        ref={(node) => {
          if (node) triggerRef.current = node;
        }}
        className="diff-line__comment-trigger"
        type="button"
        aria-label={`Comment on ${lineLabel}`}
        onClick={() => setOpen(true)}
      >
        <MessageSquarePlus size={14} aria-hidden="true" />
      </button>
    );
  }

  const close = () => {
    setNote("");
    setOpen(false);
    requestAnimationFrame(() => triggerRef.current?.focus());
  };

  const submit = () => {
    const trimmed = note.trim();
    if (!trimmed) return;
    if (diffRef && onAddDiffComment) {
      try {
        const context = diffLineCommentContext(
          diffRef,
          side,
          line,
          line,
          trimmed,
        );
        if (onAddDiffComment(context)) close();
      } catch {
        // Stale or invalid snapshot ref fails closed without crashing.
      }
      return;
    }
    if (onAddWorkingTreeNote?.({ resource, side, line, note: trimmed })) {
      close();
    }
  };

  return (
    <div
      className="diff-comment-composer"
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          close();
        }
      }}
    >
      <label id={labelId} htmlFor={`${labelId}-input`}>
        Comment on {lineLabel}
      </label>
      <input
        ref={inputRef}
        id={`${labelId}-input`}
        aria-labelledby={labelId}
        value={note}
        autoFocus
        placeholder="Add review feedback for the agent…"
        onKeyDown={(event) => {
          if (event.key === "Enter" && !event.shiftKey) {
            event.preventDefault();
            submit();
          }
        }}
        onChange={(event) => {
          if (
            utf8ByteLength(event.target.value) <=
            MAX_ATTACHED_CONTEXT_NOTE_BYTES
          ) {
            setNote(event.target.value);
          }
        }}
      />
      <div className="diff-comment-composer__actions">
        <LazyFieldMic
          text={note}
          onTextChange={setNote}
          scope={`changes-diff-${side}-${line}`}
          inputRef={inputRef}
          maxBytes={MAX_ATTACHED_CONTEXT_NOTE_BYTES}
          singleLine
        />
        <button
          className="button button--compact"
          type="button"
          onClick={close}
        >
          Cancel
        </button>
        <button
          className="button button--compact button--primary"
          type="button"
          disabled={!note.trim()}
          onClick={submit}
        >
          Add to prompt
        </button>
      </div>
    </div>
  );
}
