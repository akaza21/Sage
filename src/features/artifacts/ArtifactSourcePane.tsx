import { useState, type FormEvent } from "react";
import type { ArtifactKind } from "./types";

/** Renders raw artifact source code or the inline Markdown canvas editor. */
export function ArtifactSourcePane({
  mode,
  kind,
  content,
  saving,
  error,
  onSaveMarkdown,
  onCancelEdit,
}: {
  mode: "code" | "edit";
  kind: ArtifactKind;
  content: string;
  saving: boolean;
  error: string | null;
  onSaveMarkdown: (nextContent: string) => Promise<boolean>;
  onCancelEdit: () => void;
}) {
  const [draft, setDraft] = useState(content);
  const [localError, setLocalError] = useState<string | null>(null);
  const dirty = draft !== content;
  const shownError = localError || error;

  if (mode === "code") {
    return (
      <div className="artifact-markdown">
        <div className="artifact-code-block">
          <div className="artifact-code-block__bar">
            <span className="artifact-code-block__lang">{kind}</span>
            <span className="artifact-surface__status">
              {content ? content.split(/\r?\n/).length : 0} lines
            </span>
          </div>
          <pre
            className="artifact-code-block__pre"
            aria-label="Artifact source code"
            tabIndex={0}
          >
            <code>{content}</code>
          </pre>
        </div>
      </div>
    );
  }

  return (
    <form
      className="artifact-markdown artifact-markdown--editor"
      aria-label="Edit Markdown artifact"
      onSubmit={(event: FormEvent) => {
        event.preventDefault();
        if (saving || !dirty) return;
        if (!draft.trim()) {
          setLocalError("Artifact content cannot be empty.");
          return;
        }
        setLocalError(null);
        void onSaveMarkdown(draft);
      }}
    >
      <div className="artifact-annotations__header">
        <div className="artifact-surface__identity">
          <span className="artifact-surface__badge">markdown</span>
          {dirty ? (
            <span className="artifact-surface__badge" role="status">
              Unsaved changes
            </span>
          ) : (
            <span className="artifact-surface__status">Up to date</span>
          )}
        </div>
        <div className="artifact-surface__controls">
          <button
            type="button"
            className="artifact-surface__btn"
            disabled={saving}
            onClick={onCancelEdit}
          >
            Cancel
          </button>
          <button
            type="submit"
            className="artifact-surface__btn artifact-surface__btn--primary"
            disabled={!dirty || saving}
          >
            {saving ? "Saving…" : "Save"}
          </button>
        </div>
      </div>
      {shownError ? (
        <p role="alert" className="artifact-comment-form__error">
          {shownError}
        </p>
      ) : null}
      <textarea
        aria-label="Edit artifact Markdown"
        className="artifact-comment-form__input artifact-canvas__editor"
        rows={16}
        spellCheck={false}
        value={draft}
        onChange={(event) => {
          setDraft(event.target.value);
          setLocalError(null);
        }}
      />
    </form>
  );
}
