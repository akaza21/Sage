import { useRef } from "react";
import { createPortal } from "react-dom";
import { Folder } from "../../ui/leanIcons";
import { useNativePageLayer } from "../../ui/nativePageLayers";

const HOVER_CARD_WIDTH = 288;

// The owning row supplies the accessible text, so this hover card is
// aria-hidden.
export function ProjectChatHoverCard({
  row,
  age,
  title,
  project,
}: {
  row: DOMRect;
  age?: string;
  title: string;
  project?: string;
}) {
  const cardRef = useRef<HTMLDivElement>(null);
  useNativePageLayer(cardRef, { open: true });
  const left = Math.max(
    8,
    Math.min(row.right, window.innerWidth - HOVER_CARD_WIDTH - 8),
  );
  const top = Math.max(8, Math.min(row.top, window.innerHeight - 96));
  return createPortal(
    <div
      ref={cardRef}
      className="agent-rail-hover-card"
      aria-hidden="true"
      style={{ left, top, width: HOVER_CARD_WIDTH }}
    >
      <div className="agent-rail-hover-card__head">
        <strong>{title}</strong>
        {age ? <span>{age}</span> : null}
      </div>
      {project ? (
        <div className="agent-rail-hover-card__project">
          <Folder size={12} />
          <span>{project}</span>
        </div>
      ) : null}
    </div>,
    document.body,
  );
}
