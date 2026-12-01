import { useRef, useState, type FormEvent, type RefObject } from "react";
import { MAX_CHAT_COMPOSER_BYTES } from "../../domain/chatOwnership";
import { utf8ByteLength } from "../../domain/text";
import { Check, Copy, MessageSquarePlus } from "../../ui/leanIcons";
import { LazyFieldMic } from "../chat/voice/LazyFieldMic";
import { copyArtifactText } from "./artifactActions";
import { MAX_ARTIFACT_ANNOTATION_COMMENT_BYTES } from "./types";

export interface PendingSelection {
  quote: string;
  anchor: string;
  top: number;
  left: number;
}

export function ArtifactCodeBlock({
  language,
  text,
}: {
  language: string;
  text: string;
}) {
  const [copied, setCopied] = useState(false);

  const handleCopy = () => void copyArtifactText(text, setCopied);

  return (
    <div className="artifact-code-block">
      <div className="artifact-code-block__bar">
        <span className="artifact-code-block__lang">
          {language.trim() || "text"}
        </span>
        <button
          type="button"
          className="artifact-surface__btn"
          onClick={() => void handleCopy()}
          aria-label="Copy code block"
        >
          {copied ? (
            <Check size={12} aria-hidden="true" />
          ) : (
            <Copy size={12} aria-hidden="true" />
          )}
          {copied ? "Copied" : "Copy"}
        </button>
      </div>
      <pre className="artifact-code-block__pre">
        <code>{text}</code>
      </pre>
    </div>
  );
}

const PRESETS = [
  ["Polish", "Polish and clarify"],
  ["Shorter", "Make more concise:"],
  ["Longer", "Expand with more detail on"],
  ["Explain", "Explain clearly:"],
] as const;

export function ArtifactSelectionPopover({
  popoverRef,
  selection,
  version,
  artifactTitle,
  onCancel,
  onSave,
  onQuickAction,
}: {
  popoverRef: RefObject<HTMLDivElement | null>;
  selection: PendingSelection;
  version: number;
  artifactTitle?: string;
  onCancel: () => void;
  onSave: (input: {
    quote: string;
    anchor: string;
    comment: string;
    version: number;
  }) => Promise<boolean>;
  onQuickAction?: (prompt: string) => void;
}) {
  const [panel, setPanel] = useState<"bar" | "comment" | "ask">("bar");
  const [commentText, setCommentText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const ask = panel === "ask";

  const closeWithClear = () => {
    window.getSelection()?.removeAllRanges();
    onCancel();
  };

  const sendToChat = (instruction: string) => {
    const label = artifactTitle
      ? `"${artifactTitle}" (v${version})`
      : `v${version}`;
    onQuickAction?.(
      `${instruction} this excerpt from ${label}:\n> ${selection.quote}`,
    );
    closeWithClear();
  };

  const openPanel = (next: "comment" | "ask") => {
    setCommentText("");
    setError(null);
    setPanel(next);
  };

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (saving) return;
    const trimmed = commentText.trim();
    if (!trimmed) {
      setError(
        ask ? "Enter an instruction." : "Enter a comment before saving.",
      );
      return;
    }
    if (ask) {
      sendToChat(trimmed);
      return;
    }
    if (utf8ByteLength(trimmed) > MAX_ARTIFACT_ANNOTATION_COMMENT_BYTES) {
      setError(
        `Comment cannot exceed ${MAX_ARTIFACT_ANNOTATION_COMMENT_BYTES} bytes.`,
      );
      return;
    }
    setSaving(true);
    setError(null);
    try {
      if (
        await onSave({
          quote: selection.quote,
          anchor: selection.anchor,
          comment: trimmed,
          version,
        })
      ) {
        closeWithClear();
      }
    } finally {
      setSaving(false);
    }
  };

  return (
    <div
      ref={popoverRef}
      className="artifact-selection-popover"
      role="dialog"
      aria-label="Selection actions"
      style={{ top: selection.top, left: selection.left }}
    >
      {panel === "bar" ? (
        <div
          className="artifact-surface__controls"
          role="group"
          aria-label="Selection quick actions"
        >
          {onQuickAction ? (
            <>
              {PRESETS.map(([label, prompt]) => (
                <button
                  key={label}
                  type="button"
                  className="artifact-surface__btn"
                  onClick={() => sendToChat(prompt)}
                >
                  {label}
                </button>
              ))}
              <button
                type="button"
                className="artifact-surface__btn"
                onClick={() => openPanel("ask")}
              >
                Ask AI
              </button>
            </>
          ) : null}
          <button
            type="button"
            className="artifact-surface__btn artifact-surface__btn--primary"
            onClick={() => openPanel("comment")}
          >
            <MessageSquarePlus size={14} aria-hidden="true" />
            Comment
          </button>
        </div>
      ) : (
        <form
          className="artifact-comment-form"
          aria-label={ask ? "Ask AI about selection" : "Add annotation comment"}
          onSubmit={(event) => void handleSubmit(event)}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              event.preventDefault();
              onCancel();
            }
          }}
        >
          <blockquote className="artifact-comment-form__quote">
            {selection.quote}
          </blockquote>
          <textarea
            ref={inputRef}
            aria-label={ask ? "Ask AI instruction" : "Annotation comment"}
            className="artifact-comment-form__input"
            placeholder={
              ask
                ? "Tell AI how to revise or explain this selection…"
                : "Write feedback about this section…"
            }
            rows={3}
            autoFocus
            value={commentText}
            onChange={(event) => {
              setCommentText(event.target.value);
              if (error) setError(null);
            }}
          />
          {error ? (
            <p role="alert" className="artifact-comment-form__error">
              {error}
            </p>
          ) : null}
          <div className="artifact-comment-form__actions">
            <LazyFieldMic
              text={commentText}
              onTextChange={(next) => {
                setCommentText(next);
                if (error) setError(null);
              }}
              scope={`artifact-${panel}`}
              suspended={saving}
              inputRef={inputRef}
              maxBytes={
                ask
                  ? MAX_CHAT_COMPOSER_BYTES
                  : MAX_ARTIFACT_ANNOTATION_COMMENT_BYTES
              }
            />
            <button
              type="button"
              className="artifact-surface__btn"
              onClick={onCancel}
              disabled={saving}
            >
              Cancel
            </button>
            <button
              type="submit"
              className="artifact-surface__btn artifact-surface__btn--primary"
              disabled={saving}
            >
              {ask ? "Send to chat" : saving ? "Saving…" : "Save comment"}
            </button>
          </div>
        </form>
      )}
    </div>
  );
}
