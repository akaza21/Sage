import { SageMark } from "../ui/leanIconCore";
import { useEffect, useState } from "react";

import {
  LazyModuleBoundary,
  preloadLazyModule,
  useLoadingTrace,
} from "../ui/LazyModuleBoundary";
import type { HarnessDefinition } from "../domain/harness";
import { isTauriRuntime, listenNative } from "../ports/desktopRuntime";
import {
  destroyCurrentWindow,
  markFrontendLaunchMilestone,
} from "../ports/workbenchNativePort";
import { desktop } from "../services/desktop";
import {
  dispatchApplyHarnessDiscovery,
  dispatchCloseWorkbench,
  dispatchRefreshRepository,
  useWorkbenchInitialize,
  useWorkbenchError,
  useWorkbenchPhase,
} from "./workbenchReads";
import { loadCreateProjectDialog } from "../features/chat";
import { traceCloseStage } from "../features/project";
import { errorMessage } from "../domain/errors";
import {
  closeProjectCreation,
  useProjectCreationState,
} from "../shared/state/workbenchSlots";

const loadWorkbench = () => import("../shell/Workbench");
const loadProjectCreation = () =>
  loadCreateProjectDialog().then((module) => ({
    default: module.CreateProjectDialog,
  }));

const markStartup = (name: string) => {
  const full = `sage-startup:${name}`;
  if (!performance.getEntriesByName(full).length) performance.mark(full);
};

const reportedMilestones = new Set<string>();
const reportLaunchMilestone = (
  milestone: "first_paint" | "first_interactive",
) => {
  if (!isTauriRuntime() || reportedMilestones.has(milestone)) return;
  reportedMilestones.add(milestone);
  requestAnimationFrame(
    () => void markFrontendLaunchMilestone(milestone).catch(() => {}),
  );
};

const markHarnessPresence = (harnesses: HarnessDefinition[]) => {
  if (harnesses.some((h) => h.installState === "available"))
    markStartup("harness-presence");
};

function listenEffect(subscribe: () => Promise<() => void>) {
  if (!isTauriRuntime()) return;
  let disposed = false;
  let unlisten: (() => void) | undefined;
  void subscribe().then((stop) => (disposed ? stop() : (unlisten = stop)));
  return () => {
    disposed = true;
    unlisten?.();
  };
}

export function App() {
  const creating = useProjectCreationState((state) => state.open);
  const [closeFailure, setCloseFailure] = useState<string | null>(null);
  const phase = useWorkbenchPhase();
  const error = useWorkbenchError();
  const initialize = useWorkbenchInitialize();
  useLoadingTrace(phase === "booting", "LaunchScreen", "boot");

  useEffect(() => {
    preloadLazyModule(loadWorkbench);
    markStartup("bootstrap-dispatch");
    reportLaunchMilestone("first_paint");
    void initialize().then(() => {
      markStartup("bootstrap-resolved");
      return dispatchRefreshRepository();
    });
  }, [initialize]);

  useEffect(() => {
    if (phase === "ready") {
      markStartup("first-ready-render");
      reportLaunchMilestone("first_interactive");
    }
  }, [phase]);

  useEffect(
    () =>
      listenEffect(async () => {
        markStartup("harness-subscription-start");
        const removeListener = await listenNative<HarnessDefinition[]>(
          "harness-discovery-changed-v1",
          (event) => {
            markHarnessPresence(event.payload);
            void dispatchApplyHarnessDiscovery(event.payload);
          },
        );
        markStartup("harness-subscription-ready");
        const harnesses = await desktop.listHarnesses();
        markHarnessPresence(harnesses);
        await dispatchApplyHarnessDiscovery(harnesses);
        return removeListener;
      }),
    [],
  );

  useEffect(() => {
    const label = isTauriRuntime()
      ? (
          window as unknown as {
            __TAURI_INTERNALS__: {
              metadata: { currentWindow: { label: string } };
            };
          }
        ).__TAURI_INTERNALS__.metadata.currentWindow.label
      : "";
    let closing = false;
    return listenEffect(() =>
      listenNative(
        "tauri://close-requested",
        async () => {
          if (closing) {
            await destroyCurrentWindow(label);
            return;
          }
          void traceCloseStage("closeRequested", "start");
          let status: "end" | "error" = "end";
          try {
            closing = true;
            setCloseFailure(null);
            await dispatchCloseWorkbench();
          } catch (error) {
            status = "error";
            setCloseFailure(errorMessage(error));
          } finally {
            closing = false;
            await traceCloseStage("closeRequested", status);
          }
        },
        { target: { kind: "Window", label } },
      ),
    );
  }, []);

  let content;
  if (phase !== "ready") {
    content = (
      <main
        className="launch-screen"
        aria-live={phase === "booting" ? "polite" : undefined}
      >
        <SageMark className="brand-mark" />
        {phase === "booting" ? (
          <p>Opening Sage...</p>
        ) : (
          <>
            <h1>Sage could not open</h1>
            <p>{error ?? "An unknown startup error occurred."}</p>
            <button
              className="button"
              type="button"
              onClick={() => void initialize()}
            >
              Try again
            </button>
          </>
        )}
      </main>
    );
  } else {
    content = (
      <LazyModuleBoundary
        label="Workbench"
        load={loadWorkbench}
        render={(Workbench) => <Workbench />}
      />
    );
  }

  return (
    <>
      {closeFailure && (
        <div className="close-failure" role="alert">
          Sage could not close: {closeFailure}
        </div>
      )}
      {content}
      {creating ? (
        <LazyModuleBoundary
          label="Create project"
          load={loadProjectCreation}
          render={(CreateProjectDialog) => (
            <CreateProjectDialog onClose={closeProjectCreation} />
          )}
        />
      ) : null}
    </>
  );
}
