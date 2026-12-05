import { MessageSquarePlus } from "../../ui/leanIcons";
import { useId, useRef, useState } from "react";

import type { AgentDiffRef } from "../../domain/agentDiffIdentity";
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

function LineCommentComposer({
  side,
  line,
  scopePrefix,
  placeholder,
  submitOnEnter = false,
  onSubmit,
}: {
  side: DiffLineSide;
  line: number;
  scopePrefix: string;
  placeholder?: string;
  submitOnEnter?: boolean;
  onSubmit: (note: string) => boolean;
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
    if (!note.trim()) return;
    if (onSubmit(note)) close();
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
        placeholder={placeholder}
        onKeyDown={
          submitOnEnter
            ? (event) => {
                if (event.key === "Enter" && !event.shiftKey) {
                  event.preventDefault();
                  submit();
                }
              }
            : undefined
        }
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
          scope={`${scopePrefix}-${side}-${line}`}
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

export function DiffLineCommentComposer({
  diffRef,
  side,
  line,
  onAdd,
}: {
  diffRef: AgentDiffRef;
  side: DiffLineSide;
  line: number;
  onAdd: (context: DiffLineCommentContext) => boolean;
}) {
  return (
    <LineCommentComposer
      side={side}
      line={line}
      scopePrefix="diff"
      onSubmit={(note) => {
        try {
          return onAdd(diffLineCommentContext(diffRef, side, line, line, note));
        } catch {
          // A stale/forged ref fails closed and remains unsent.
          return false;
        }
      }}
    />
  );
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
  return (
    <LineCommentComposer
      side={side}
      line={line}
      scopePrefix="changes-diff"
      placeholder="Add review feedback for the agent…"
      submitOnEnter
      onSubmit={(note) => {
        const trimmed = note.trim();
        if (diffRef && onAddDiffComment) {
          try {
            return onAddDiffComment(
              diffLineCommentContext(diffRef, side, line, line, trimmed),
            );
          } catch {
            // Stale or invalid snapshot ref fails closed without crashing.
            return false;
          }
        }
        return Boolean(
          onAddWorkingTreeNote?.({ resource, side, line, note: trimmed }),
        );
      }}
    />
  );
}
