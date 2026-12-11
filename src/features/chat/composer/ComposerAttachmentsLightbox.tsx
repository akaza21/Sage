import { useId, useRef, useState } from "react";
import type { ImageAttachedContext } from "../../../domain/attachedContext";
import { X } from "../../../ui/leanIcons";
import { ModalDialog } from "../../../ui/ModalDialog";

/** Full-size modal preview for an attached composer image. */
export default function ComposerAttachmentsLightbox({
  image,
  src,
  disabled,
  onClose,
  onRemove,
}: {
  image: ImageAttachedContext;
  src: string;
  disabled: boolean;
  onClose: () => void;
  onRemove: () => void;
}) {
  const titleId = useId();
  const closeRef = useRef<HTMLButtonElement>(null);
  const [natural, setNatural] = useState<string | null>(null);
  const dimensions =
    image.width > 0 && image.height > 0
      ? `${image.width} × ${image.height}`
      : natural;

  return (
    <ModalDialog
      className="composer-lightbox__dialog"
      labelledBy={titleId}
      initialFocusRef={closeRef}
      restoreFocus
      onPointerDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
      onDismiss={onClose}
    >
      <section className="composer-lightbox">
        <header className="composer-lightbox__header">
          <div className="composer-lightbox__meta">
            <h2 id={titleId} className="composer-lightbox__title">
              {image.label}
            </h2>
            {dimensions && (
              <span className="composer-lightbox__dimensions">
                {dimensions}
              </span>
            )}
          </div>
          <button
            ref={closeRef}
            type="button"
            className="pill-button pill-button--inline"
            aria-label="Close image preview"
            onClick={onClose}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </header>
        <div className="composer-lightbox__stage">
          <img
            className="composer-lightbox__image"
            src={src}
            alt={image.label}
            onLoad={({
              currentTarget: { naturalWidth: w, naturalHeight: h },
            }) => w > 0 && h > 0 && setNatural(`${w} × ${h}`)}
          />
        </div>
        <footer className="composer-lightbox__footer">
          <button
            type="button"
            className="button button--danger"
            disabled={disabled}
            onClick={onRemove}
          >
            Remove
          </button>
          <button type="button" className="button" onClick={onClose}>
            Close
          </button>
        </footer>
      </section>
    </ModalDialog>
  );
}
