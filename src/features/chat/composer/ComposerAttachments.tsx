import { useState } from "react";
import { X } from "../../../ui/leanIcons";

import {
  attachedContextKey,
  type AttachedContext,
  type ImageAttachedContext,
  isBrowserElement,
  parseDiffLineCommentContext,
} from "../../../domain/attachedContext";
import { WorkbenchBrowserElementChips as BrowserElementChipsSlot } from "../../../shared/state/workbenchSlots";
import ComposerAttachmentsLightbox from "./ComposerAttachmentsLightbox";

// eslint-disable-next-line react-refresh/only-export-components -- pure label helper exported for unit tests without adding a module
export function attachmentLabel(context: AttachedContext): string {
  if (context.kind === "transcriptQuote")
    return `Annotation ${context.ordinal}`;
  if (context.kind === "artifactAnnotation")
    return `Review · ${context.title} (v${context.version})`;
  if (context.kind === "browserPage")
    return `Page · ${context.title || new URL(context.url).host}`;
  if (context.kind === "image") return `Image · ${context.label}`;
  if (context.kind === "browserElement") return `Element ${context.ordinal}`;
  const path = context.diffRef.relativePath;
  const file = parseDiffLineCommentContext(context) ? path : "Unavailable file";
  const range =
    context.startLine === context.endLine
      ? context.startLine
      : `${context.startLine}-${context.endLine}`;
  return `Comment · ${file}:${range}`;
}

export function ComposerAttachments({
  contexts,
  disabled,
  onRemove,
  imagePreviews = {},
}: {
  contexts: readonly AttachedContext[];
  disabled: boolean;
  onRemove: (context: AttachedContext) => void;
  imagePreviews?: Readonly<Record<string, string>>;
}) {
  const [previewId, setPreviewId] = useState<string | null>(null);
  if (contexts.length === 0) return null;
  const elements = contexts.filter(isBrowserElement);
  const others = contexts.filter((context) => !isBrowserElement(context));
  const preview = previewId
    ? others.find(
        (context): context is ImageAttachedContext =>
          context.kind === "image" && context.artifactId === previewId,
      )
    : undefined;
  const previewSrc = preview ? imagePreviews[preview.artifactId] : undefined;

  return (
    <>
      <ul className="composer__attachments" aria-label="Attached context">
        {elements.length ? (
          <BrowserElementChipsSlot
            {...{ contexts: elements, disabled, onRemove }}
          />
        ) : null}
        {others.map((context) => {
          const label = attachmentLabel(context);
          const isImage = context.kind === "image";
          const src = isImage ? imagePreviews[context.artifactId] : undefined;
          return (
            <li
              className={`composer__attachment${isImage ? " composer__attachment--image" : ""}`}
              key={attachedContextKey(context)}
            >
              {isImage ? (
                <button
                  type="button"
                  className="composer__image-trigger"
                  aria-label={`Preview ${context.label}`}
                  title={
                    context.width > 0 && context.height > 0
                      ? `${context.label} (${context.width} × ${context.height})`
                      : context.label
                  }
                  disabled={!src}
                  onClick={() => src && setPreviewId(context.artifactId)}
                >
                  {src ? (
                    <img className="composer__image-preview" src={src} alt="" />
                  ) : (
                    <span className="composer__image-fallback">
                      {context.label}
                    </span>
                  )}
                  <span className="composer__image-caption">
                    {context.label}
                  </span>
                </button>
              ) : (
                <span
                  title={
                    context.kind === "browserPage"
                      ? context.url
                      : context.kind === "transcriptQuote" ||
                          context.kind === "artifactAnnotation"
                        ? context.comment
                        : context.note
                  }
                >
                  {label}
                </span>
              )}
              <button
                className="composer__attachment-remove"
                type="button"
                aria-label={`Remove ${label} context`}
                disabled={disabled}
                onClick={() => onRemove(context)}
              >
                <X size={12} aria-hidden="true" />
              </button>
            </li>
          );
        })}
      </ul>
      {preview && previewSrc ? (
        <ComposerAttachmentsLightbox
          image={preview}
          src={previewSrc}
          disabled={disabled}
          onClose={() => setPreviewId(null)}
          onRemove={() => {
            setPreviewId(null);
            onRemove(preview);
          }}
        />
      ) : null}
    </>
  );
}
