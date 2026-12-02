import { useEffect } from "react";
import { Pin } from "../ui/leanIconNodesLazy";
import { usePinnedAppsStore } from "../app/pinnedAppsStore";
import { useWorkbenchStore } from "../app/store";
import {
  canPinBrowserUrl,
  findSpaceForTab,
  toggleTabPinToSpaces,
} from "./spacesDrag";

export function BrowserTabPinButton({
  tabId,
  url,
  title,
  projectId,
}: {
  tabId: string;
  url?: string | null;
  title: string;
  projectId: string | null;
}) {
  const apps = usePinnedAppsStore((s) => s.apps);
  const pinnedSpace = findSpaceForTab(apps, tabId, url);
  const pinnable = canPinBrowserUrl(url);
  return (
    <button
      className={`tab__pin${pinnedSpace ? " tab__pin--pinned" : ""}`}
      type="button"
      aria-label={pinnedSpace ? "Unpin from Spaces" : "Pin to Spaces"}
      aria-pressed={Boolean(pinnedSpace)}
      title={pinnedSpace ? "Unpin from Spaces" : "Pin to Spaces"}
      disabled={!pinnedSpace && !pinnable}
      onClick={() =>
        void toggleTabPinToSpaces({ id: tabId, url, title }, projectId)
      }
    >
      <Pin size={12} aria-hidden="true" />
    </button>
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
