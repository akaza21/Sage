import { useCallback, useEffect, useRef, useState } from "react";

import { useBrowserWorkbench } from "./state/selectors";
import type { WorkbenchTab } from "../../domain/workbench";
import { closeBrowser, openBrowser } from "../../ports/nativeBrowserPort";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import {
  useProjectTransitioning,
  useOpenProjectId,
} from "../../app/workbenchReads";

function sameProject(generation: number, projectId: string) {
  const state = useBrowserWorkbench.getState();
  return (
    state.projectGeneration === generation && state.project?.id === projectId
  );
}

async function reopenClosedBrowserTab(
  closedTabId: string,
  url?: string | null,
): Promise<string | undefined> {
  const initial = useBrowserWorkbench.getState();
  const projectId = initial.project?.id;
  if (!projectId || initial.projectTransitioning) return undefined;
  if (!isTauriRuntime()) return "Requires the desktop app.";
  const generation = initial.projectGeneration;
  try {
    const target = url?.trim() || undefined;
    const id = await openBrowser(target);
    if (!sameProject(generation, projectId)) {
      await closeBrowser(id);
      return undefined;
    }
    useBrowserWorkbench.setState((state) => {
      const existing = state.tabs.find(
        (tab) => tab.id === closedTabId && tab.kind === "browser",
      );
      if (!existing) return {};
      const nextTab: WorkbenchTab = {
        ...existing,
        id,
        ...(target && target.length <= 2048 ? { browserUrl: target } : {}),
      };
      delete nextTab.status;
      return {
        tabs: state.tabs.map((tab, index) => {
          if (tab.id === closedTabId) return nextTab;
          if (
            tab.id === id &&
            tab.kind === "browser" &&
            tab.status === "closed"
          )
            return { ...tab, id: `${tab.id}-closed-${index}` };
          return tab;
        }),
        activeTabId: state.activeTabId === closedTabId ? id : state.activeTabId,
        userOpenedBrowserTabId: id,
        activeEditor: null,
      };
    });
    return undefined;
  } catch {
    if (sameProject(generation, projectId))
      return "Could not restore the browser tab. Try again.";
    return undefined;
  }
}

export default function ClosedBrowserSurface({ tab }: { tab: WorkbenchTab }) {
  const closeTab = useBrowserWorkbench((state) => state.closeTab);
  const projectId = useOpenProjectId();
  const projectTransitioning = useProjectTransitioning();
  const [error, setError] = useState<string | null>(null);
  const [restoring, setRestoring] = useState(true);
  const startedFor = useRef<string | null>(null);

  const restore = useCallback(() => {
    setError(null);
    setRestoring(true);
    void reopenClosedBrowserTab(tab.id, tab.browserUrl).then((message) => {
      if (message) {
        setError(message);
        setRestoring(false);
      }
    });
  }, [tab.browserUrl, tab.id]);

  useEffect(() => {
    if (!projectId || projectTransitioning) return;
    const key = `${projectId}:${tab.id}`;
    if (startedFor.current === key) return;
    startedFor.current = key;
    let active = true;
    void reopenClosedBrowserTab(tab.id, tab.browserUrl).then((message) => {
      if (!active) return;
      if (message) {
        setError(message);
        setRestoring(false);
      }
    });
    return () => {
      active = false;
    };
  }, [projectId, projectTransitioning, tab.browserUrl, tab.id]);

  return (
    <section
      aria-label="Browser page"
      className="browser-surface browser-surface--closed"
    >
      {restoring && !error ? (
        <p role="status">Restoring browser tab…</p>
      ) : (
        <>
          <p>This browser tab could not be restored automatically.</p>
          {error && <p role="alert">{error}</p>}
          <button type="button" onClick={restore}>
            Restore browser tab
          </button>
          <button type="button" onClick={() => closeTab(tab.id)}>
            Close tab
          </button>
        </>
      )}
    </section>
  );
}
