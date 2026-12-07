import { useEffect, useRef, useState } from "react";
import { Pin } from "../../ui/leanIconNodesLazy";
import type { PopoverPoint } from "../../ui/pointerPopoverPosition";
import type { WorkbenchTab } from "../../domain/workbench";
import { usePinnedAppsStore } from "../../features/browser/state/pinnedAppsStore";
import { useWorkbenchStore } from "../../app/store";
import { BrowserTabContextMenu } from "./BrowserTabContextMenu";
import {
  canPinBrowserUrl,
  findSpaceForTab,
  toggleTabPinToSpaces,
} from "./spacesDrag";

export function BrowserTabPinButton({
  tab,
  projectId,
  onCloseTab,
}: {
  tab: WorkbenchTab;
  projectId: string | null;
  onCloseTab: (tabId: string) => void;
}) {
  const pinRef = useRef<HTMLButtonElement | null>(null);
  const tabElRef = useRef<HTMLElement | null>(null);
  const [menuPoint, setMenuPoint] = useState<PopoverPoint | null>(null);
  const apps = usePinnedAppsStore((s) => s.apps);
  const pinnedSpace = findSpaceForTab(apps, tab.id, tab.browserUrl);
  const pinnable = canPinBrowserUrl(tab.browserUrl);

  useEffect(() => {
    const tabEl = pinRef.current?.closest<HTMLElement>("[data-browser-tab-id]");
    if (!tabEl) return;
    tabElRef.current = tabEl;
    const onContextMenu = (event: MouseEvent) => {
      event.preventDefault();
      setMenuPoint({ x: event.clientX, y: event.clientY });
    };
    tabEl.addEventListener("contextmenu", onContextMenu);
    return () => tabEl.removeEventListener("contextmenu", onContextMenu);
  }, []);

  return (
    <>
      <button
        ref={pinRef}
        className={`tab__pin${pinnedSpace ? " tab__pin--pinned" : ""}`}
        type="button"
        aria-label={pinnedSpace ? "Unpin from Spaces" : "Pin to Spaces"}
        aria-pressed={Boolean(pinnedSpace)}
        title={pinnedSpace ? "Unpin from Spaces" : "Pin to Spaces"}
        disabled={!pinnedSpace && !pinnable}
        onClick={() =>
          void toggleTabPinToSpaces(
            { id: tab.id, url: tab.browserUrl, title: tab.title },
            projectId,
          )
        }
      >
        <Pin size={12} aria-hidden="true" />
      </button>
      {menuPoint ? (
        <BrowserTabContextMenu
          tab={tab}
          point={menuPoint}
          anchorRef={tabElRef}
          projectId={projectId}
          onCloseTab={onCloseTab}
          onDismiss={() => setMenuPoint(null)}
        />
      ) : null}
    </>
  );
}

export function BrowserMenuPinItem({
  tab,
  page,
  navigation,
  menuOpen,
  onRun,
}: {
  tab: { id: string; title: string; browserUrl?: string };
  page: { url: string } | null;
  navigation: { title?: string | null } | null;
  menuOpen: boolean;
  onRun: (action?: () => void) => void;
}) {
  const apps = usePinnedAppsStore((s) => s.apps);
  const refresh = usePinnedAppsStore((s) => s.refresh);
  const projectId = useWorkbenchStore((s) => s.project?.id ?? null);

  useEffect(() => {
    if (menuOpen) void refresh(projectId);
  }, [menuOpen, projectId, refresh]);

  const url = page?.url ?? tab.browserUrl;
  const title = navigation?.title ?? tab.title;
  const existing = findSpaceForTab(apps, tab.id, url);
  return (
    <button
      role="menuitem"
      type="button"
      disabled={!page && !existing}
      onClick={() =>
        onRun(
          () =>
            void toggleTabPinToSpaces({ id: tab.id, url, title }, projectId),
        )
      }
    >
      {existing ? "Unpin from Spaces" : "Pin to Spaces"}
    </button>
  );
}
