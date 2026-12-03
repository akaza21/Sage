import { useEffect, useId, useRef, useState } from "react";
import { List } from "../../ui/leanIconNodesLazy";
import type { ArtifactHeadingEntry } from "./artifactEditorialHelpers";

export function ArtifactTocPopover({
  headings,
  onSelectHeading,
}: {
  headings: readonly ArtifactHeadingEntry[];
  onSelectHeading: (headingId: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const popoverId = useId();

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) {
        setOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        setOpen(false);
        triggerRef.current?.focus();
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  if (headings.length === 0) return null;

  const moveFocus = (delta: number, edge?: "start" | "end") => {
    const items = Array.from(
      listRef.current?.querySelectorAll<HTMLButtonElement>(
        ".artifact-toc__item",
      ) ?? [],
    );
    if (items.length === 0) return;
    if (edge === "start") {
      items[0].focus();
      return;
    }
    if (edge === "end") {
      items[items.length - 1].focus();
      return;
    }
    const activeIndex = items.findIndex(
      (item) => item === document.activeElement,
    );
    const nextIndex =
      activeIndex < 0 ? 0 : (activeIndex + delta + items.length) % items.length;
    items[nextIndex].focus();
  };

  return (
    <div ref={rootRef} className="artifact-toc">
      <button
        ref={triggerRef}
        type="button"
        className="artifact-surface__btn artifact-surface__btn--icon"
        aria-label="Table of contents"
        aria-expanded={open}
        aria-controls={popoverId}
        title="Table of contents"
        onClick={() => setOpen((prev) => !prev)}
      >
        <List size={13} aria-hidden="true" />
      </button>

      {open ? (
        <div
          id={popoverId}
          ref={listRef}
          role="dialog"
          aria-label="Document outline"
          className="artifact-toc__popover"
          onKeyDown={(event) => {
            if (event.key === "ArrowDown") {
              event.preventDefault();
              moveFocus(1);
            } else if (event.key === "ArrowUp") {
              event.preventDefault();
              moveFocus(-1);
            } else if (event.key === "Home") {
              event.preventDefault();
              moveFocus(0, "start");
            } else if (event.key === "End") {
              event.preventDefault();
              moveFocus(0, "end");
            }
          }}
        >
          <div className="artifact-toc__heading">Outline</div>
          <nav aria-label="Document headings" className="artifact-toc__list">
            {headings.map((entry) => (
              <button
                key={entry.id}
                type="button"
                className="artifact-toc__item"
                data-level={Math.min(4, Math.max(1, entry.level))}
                onClick={() => {
                  onSelectHeading(entry.id);
                  setOpen(false);
                }}
              >
                {entry.text}
              </button>
            ))}
          </nav>
        </div>
      ) : null}
    </div>
  );
}
