import { useCallback, useEffect, useRef, useState } from "react";

import type { WorkbenchTab } from "../../domain/chat";
import { commitReopenedBrowserTab } from "./state/selectors";
import { closeBrowser, openBrowser } from "../../ports/nativeBrowserPort";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import {
  dispatchCloseTab,
  readOpenProject,
  readProjectGeneration,
  readProjectTransitioning,
  useOpenProjectId,
  useProjectTransitioning,
} from "../../app/workbenchReads";

function sameProject(generation: number, projectId: string) {
  return (
    readProjectGeneration() === generation &&
    readOpenProject()?.id === projectId
  );
}

async function reopenClosedBrowserTab(
  closedTabId: string,
  url?: string | null,
): Promise<string | undefined> {
  const projectId = readOpenProject()?.id;
  if (!projectId || readProjectTransitioning()) return undefined;
  if (!isTauriRuntime()) return "Requires the desktop app.";
  const generation = readProjectGeneration();
  try {
    const target = url?.trim() || undefined;
    const id = await openBrowser(target);
    if (!sameProject(generation, projectId)) {
      await closeBrowser(id);
      return undefined;
    }
    commitReopenedBrowserTab(closedTabId, id, target);
    return undefined;
  } catch {
    if (sameProject(generation, projectId))
      return "Could not restore the browser tab. Try again.";
    return undefined;
  }
}

export default function ClosedBrowserSurface({ tab }: { tab: WorkbenchTab }) {
  const closeTab = dispatchCloseTab;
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
