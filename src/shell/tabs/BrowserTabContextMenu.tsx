import { useEffect, type RefObject } from "react";
import type { WorkbenchTab } from "../../domain/workbench";
import { MenuPopover } from "../../ui/MenuPopover";
import {
  pointerPopoverPosition,
  type PopoverPoint,
} from "../../ui/pointerPopoverPosition";
import { usePinnedAppsStore } from "../../features/browser/state/pinnedAppsStore";
import { useWorkbenchStore } from "../../app/store";
import { canPinBrowserUrl, findSpaceForTab } from "./spacesDrag";
import "../navigation/pinned-apps.css";

export function BrowserTabContextMenu({
  tab,
  point,
  anchorRef,
  projectId,
  onCloseTab,
  onDismiss,
}: {
  tab: WorkbenchTab;
  point: PopoverPoint;
  anchorRef: RefObject<HTMLElement | null>;
  projectId: string | null;
  onCloseTab: (tabId: string) => void;
  onDismiss: () => void;
}) {
  const apps = usePinnedAppsStore((s) => s.apps);
  const refresh = usePinnedAppsStore((s) => s.refresh);
  const pin = usePinnedAppsStore((s) => s.pin);
  const unpin = usePinnedAppsStore((s) => s.unpin);
  const workbenchProjectId = useWorkbenchStore((s) => s.project?.id ?? null);
  const effectiveProjectId = projectId ?? workbenchProjectId;

  useEffect(() => {
    void refresh(effectiveProjectId);
  }, [effectiveProjectId, refresh]);

  const existing = findSpaceForTab(apps, tab.id, tab.browserUrl);
  const pinnable = canPinBrowserUrl(tab.browserUrl);

  return (
    <MenuPopover
      id="browser-tab-context-menu"
      open
      ariaLabel={`Tab actions for ${tab.title}`}
      className="sp-menu"
      triggerRef={anchorRef}
      positionAt={(popover) => pointerPopoverPosition(point, popover)}
      onDismiss={onDismiss}
    >
      <button
        type="button"
        className="menu-item"
        role="menuitem"
        disabled={!existing && !pinnable}
        onClick={() => {
          onDismiss();
          if (existing) {
            void unpin(existing.id, effectiveProjectId);
          } else if (tab.browserUrl) {
            void pin(
              {
                tabId: tab.id,
                url: tab.browserUrl,
                title: tab.title,
                scope: "global",
              },
              effectiveProjectId,
            );
          }
        }}
      >
        {existing ? "Unpin from Spaces" : "Pin to Spaces"}
      </button>
      {!existing && effectiveProjectId && pinnable ? (
        <button
          type="button"
          className="menu-item"
          role="menuitem"
          onClick={() => {
            onDismiss();
            if (tab.browserUrl) {
              void pin(
                {
                  tabId: tab.id,
                  url: tab.browserUrl,
                  title: tab.title,
                  scope: "project",
                  projectId: effectiveProjectId,
                },
                effectiveProjectId,
              );
            }
          }}
        >
          Pin to this project only
        </button>
      ) : null}
      <hr className="sp-sep" />
      <button
        type="button"
        className="menu-item"
        role="menuitem"
        onClick={() => {
          onDismiss();
          onCloseTab(tab.id);
        }}
      >
        Close tab
      </button>
    </MenuPopover>
  );
}
