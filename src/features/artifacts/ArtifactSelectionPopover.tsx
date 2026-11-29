import { useCallback, useState, type FormEvent, type RefObject } from "react";
import { utf8ByteLength } from "../../domain/text";
import { Check, Copy, MessageSquarePlus } from "../../ui/leanIcons";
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

  const handleCopy = useCallback(async () => {
    try {
      await navigator.clipboard?.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      // Clipboard unavailable in constrained webview contexts.
    }
  }, [text]);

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

export function ArtifactSelectionPopover({
  popoverRef,
  selection,
  version,
  onCancel,
  onSave,
}: {
  popoverRef: RefObject<HTMLDivElement | null>;
  selection: PendingSelection;
  version: number;
  onCancel: () => void;
  onSave: (input: {
    quote: string;
    anchor: string;
    comment: string;
    version: number;
  }) => Promise<boolean>;
}) {
  const [composerOpen, setComposerOpen] = useState(false);
  const [commentText, setCommentText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (saving) return;
    const trimmed = commentText.trim();
    if (!trimmed) {
      setError("Enter a comment before saving.");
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
      const ok = await onSave({
        quote: selection.quote,
        anchor: selection.anchor,
        comment: trimmed,
        version,
      });
      if (ok) {
        window.getSelection()?.removeAllRanges();
        onCancel();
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
      {!composerOpen ? (
        <button
          type="button"
          className="artifact-surface__btn artifact-surface__btn--primary"
          onClick={() => setComposerOpen(true)}
        >
          <MessageSquarePlus size={14} aria-hidden="true" />
          Comment
        </button>
      ) : (
        <form
          className="artifact-comment-form"
          aria-label="Add annotation comment"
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
            aria-label="Annotation comment"
            className="artifact-comment-form__input"
            placeholder="Write feedback about this section…"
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
              {saving ? "Saving…" : "Save comment"}
            </button>
          </div>
        </form>
      )}
    </div>
  );
}
