import type { FormEvent } from "react";

import { ModalDialog } from "../../../ui/ModalDialog";
import { Notice } from "../../../ui/Notice";

export function previewParentPath(
  parent: { relativePath: string } | null,
  rootName: string | null,
) {
  return parent?.relativePath
    ? `${rootName ?? "Root"}/${parent.relativePath}`
    : (rootName ?? "Root");
}

export function ResourceInlineForm({
  id,
  title,
  description,
  label,
  value,
  onChange,
  preview,
  error,
  alert,
  inFlight,
  submit,
  disabled,
  autoFocus,
  onDismiss,
  onSubmit,
}: {
  id: string;
  title: string;
  description: string;
  label?: string;
  value?: string;
  onChange?: (next: string) => void;
  preview: string;
  error: string | null;
  alert?: boolean;
  inFlight: boolean;
  submit: string;
  disabled: boolean;
  autoFocus?: boolean;
  onDismiss: () => void;
  onSubmit: (event: FormEvent) => void;
}) {
  const titleId = `${id}-title`;
  return (
    <ModalDialog
      className="new-file-dialog new-file-dialog--editor"
      labelledBy={titleId}
      onDismiss={onDismiss}
    >
      <form className="new-file-dialog__form" onSubmit={onSubmit}>
        <h2 id={titleId}>{title}</h2>
        <p>{description}</p>
        {label && onChange ? (
          <label className="new-file-dialog__field">
            <span>{label}</span>
            <input
              autoFocus
              aria-describedby={`${id}-preview ${id}-error`}
              aria-invalid={error ? true : undefined}
              disabled={inFlight}
              maxLength={255}
              value={value ?? ""}
              onChange={(event) => onChange(event.target.value)}
            />
          </label>
        ) : null}
        {!alert && error ? (
          <div id={`${id}-error`}>
            <Notice identity={id} severity="warning" message={error} />
          </div>
        ) : null}
        <p id={`${id}-preview`} className="new-file-dialog__preview">
          Path: {preview}
        </p>
        {alert ? (
          <p className="new-file-dialog__error" role="alert">
            {error ?? ""}
          </p>
        ) : null}
        <div className="dirty-dialog__actions">
          <button
            className="button"
            type="button"
            disabled={inFlight}
            onClick={onDismiss}
          >
            Cancel
          </button>
          <button
            autoFocus={autoFocus}
            className="button button--primary"
            type="submit"
            disabled={disabled}
          >
            {submit}
          </button>
        </div>
      </form>
    </ModalDialog>
  );
}
