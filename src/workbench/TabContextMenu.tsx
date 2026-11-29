import type { RefObject } from "react";
import { useWorkbenchStore } from "../app/store";
import type { WorkbenchTab } from "../domain/workbench";
import { MenuPopover } from "../ui/MenuPopover";
import {
  pointerPopoverPosition,
  type PopoverPoint,
} from "../ui/pointerPopoverPosition";

function closableTabs(
  candidates: readonly WorkbenchTab[],
  allTabs: readonly WorkbenchTab[],
): WorkbenchTab[] {
  let remainingChats = allTabs.filter((item) => item.kind === "chat").length;
  return candidates.filter((candidate) => {
    if (candidate.pinned) return false;
    if (candidate.kind === "chat") {
      if (remainingChats <= 1) return false;
      remainingChats -= 1;
    }
    return true;
  });
}

function closeBatch(
  candidates: readonly WorkbenchTab[],
  closeTab: (tabId: string) => void,
) {
  let firstDirty: WorkbenchTab | null = null;
  for (const candidate of candidates) {
    if (candidate.dirty) {
      firstDirty ??= candidate;
      continue;
    }
    closeTab(candidate.id);
  }
  if (firstDirty) closeTab(firstDirty.id);
}

/** Lazy right-click / Shift+F10 context menu for workbench tabs. */
export default function TabContextMenu({
  tab,
  visibleTabs,
  point,
  anchorRef,
  closeDisabled,
  onClose,
}: {
  tab: WorkbenchTab;
  visibleTabs: readonly WorkbenchTab[];
  point: PopoverPoint;
  anchorRef: RefObject<HTMLElement | null>;
  closeDisabled: boolean;
  onClose: () => void;
}) {
  const allTabs = useWorkbenchStore((state) => state.tabs);
  const closeTab = useWorkbenchStore((state) => state.closeTab);

  const tabIndex = visibleTabs.findIndex((item) => item.id === tab.id);
  const otherClosable = closableTabs(
    visibleTabs.filter((item) => item.id !== tab.id),
    allTabs,
  );
  const rightClosable =
    tabIndex === -1
      ? []
      : closableTabs(visibleTabs.slice(tabIndex + 1), allTabs);
  const savedClosable = closableTabs(
    visibleTabs.filter((item) => !item.dirty),
    allTabs,
  );
  const relativePath = tab.resource?.relativePath ?? null;
  const canCloseSelf = !tab.pinned && !closeDisabled;

  const invoke = (action: () => void) => {
    onClose();
    action();
  };

  return (
    <MenuPopover
      id="tab-context-menu"
      open
      ariaLabel={`Tab actions for ${tab.title}`}
      className="menu-popover--editor editor-menu popup-material"
      positionAt={(popover) => pointerPopoverPosition(point, popover)}
      triggerRef={anchorRef}
      onDismiss={onClose}
    >
      <button
        className="menu-item"
        type="button"
        role="menuitem"
        disabled={!canCloseSelf}
        onClick={() => invoke(() => closeTab(tab.id))}
      >
        Close
      </button>
      <button
        className="menu-item"
        type="button"
        role="menuitem"
        disabled={otherClosable.length === 0}
        onClick={() => invoke(() => closeBatch(otherClosable, closeTab))}
      >
        Close Others
      </button>
      <button
        className="menu-item"
        type="button"
        role="menuitem"
        disabled={rightClosable.length === 0}
        onClick={() => invoke(() => closeBatch(rightClosable, closeTab))}
      >
        Close to the Right
      </button>
      <button
        className="menu-item"
        type="button"
        role="menuitem"
        disabled={savedClosable.length === 0}
        onClick={() => invoke(() => closeBatch(savedClosable, closeTab))}
      >
        Close Saved
      </button>
      <button
        className="menu-item"
        type="button"
        role="menuitem"
        disabled={!relativePath}
        onClick={() =>
          invoke(() => {
            if (relativePath) {
              void navigator.clipboard?.writeText(relativePath);
            }
          })
        }
      >
        Copy Relative Path
      </button>
    </MenuPopover>
  );
}
