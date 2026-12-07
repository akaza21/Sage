import { SlidersHorizontal } from "../../ui/leanIcons";
import { useId, useRef, useState } from "react";
import { lazyParts } from "../../ui/lazyPartsFactory";
import type * as OptionsPopoverChunk from "./AgentRailOptionsPopover";

const OptionsPopoverPart = lazyParts<typeof OptionsPopoverChunk>(
  () => import("./AgentRailOptionsPopover"),
);

export function AgentRailOptionsMenu() {
  const [openingFocus, setOpeningFocus] = useState<"first" | "last" | null>(
    null,
  );
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const menuId = useId();
  const open = openingFocus !== null;

  return (
    <div className="agent-rail-options">
      <button
        ref={triggerRef}
        className="agent-rail-options__trigger"
        type="button"
        aria-label="Sidebar options"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        data-tooltip=""
        onClick={() => setOpeningFocus((v) => (v ? null : "first"))}
        onKeyDown={(event) => {
          if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
          event.preventDefault();
          setOpeningFocus(event.key === "ArrowUp" ? "last" : "first");
        }}
      >
        <SlidersHorizontal size={14} aria-hidden="true" />
      </button>
      {open ? (
        <OptionsPopoverPart
          part="AgentRailOptionsPopover"
          menuId={menuId}
          openingFocus={openingFocus}
          triggerRef={triggerRef}
          onDismiss={() => setOpeningFocus(null)}
        />
      ) : null}
    </div>
  );
}
