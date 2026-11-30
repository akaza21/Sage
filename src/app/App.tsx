import { SageMark } from "../ui/leanIconCore";
import { useEffect, useState } from "react";

import { LazyModuleBoundary } from "../ui/LazyModuleBoundary";
import type { HarnessDefinition } from "../domain/workbench";
import { isTauriRuntime, listenNative } from "../ports/desktopRuntime";
import { invokeNative } from "../ports/nativeInvoke";
import { desktop } from "../services/desktop";
import { useWorkbenchStore } from "./store";
import { traceCloseStage } from "./workbenchClose";
import { errorMessage } from "../domain/errors";
import {
  closeProjectCreation,
  useProjectCreationState,
} from "./projectCreationState";

const loadWorkbench = () => import("../workbench/Workbench");
const loadProjectCreation = () =>
  import("../workbench/CreateProjectDialog").then((module) => ({
    default: module.CreateProjectDialog,
  }));

const markStartup = (name: string) => {
  const full = `sage-startup:${name}`;
  if (performance.getEntriesByName(full).length === 0) {
    performance.mark(full);
  }
};

const reportedMilestones = new Set<string>();
const reportLaunchMilestone = (
  milestone: "first_paint" | "first_interactive",
) => {
  if (!isTauriRuntime() || reportedMilestones.has(milestone)) return;
  reportedMilestones.add(milestone);
  requestAnimationFrame(() => {
    void invokeNative("mark_frontend_launch_milestone", { milestone }).catch(
      () => {},
    );
  });
};

const markHarnessPresence = (harnesses: HarnessDefinition[]) => {
  if (harnesses.some((harness) => harness.installState === "available"))
    markStartup("harness-presence");
};

function listenEffect(subscribe: () => Promise<() => void>) {
  if (!isTauriRuntime()) return;
  let disposed = false;
  let unlisten: (() => void) | undefined;
  void subscribe().then((removeListener) => {
    if (disposed) removeListener();
    else unlisten = removeListener;
  });
  return () => {
    disposed = true;
    unlisten?.();
  };
}

export function App() {
  const creating = useProjectCreationState((state) => state.open);
  const [closeFailure, setCloseFailure] = useState<string | null>(null);
  const phase = useWorkbenchStore((state) => state.phase);
  const error = useWorkbenchStore((state) => state.error);
  const initialize = useWorkbenchStore((state) => state.initialize);

  useEffect(() => {
    markStartup("bootstrap-dispatch");
    reportLaunchMilestone("first_paint");
    void initialize().then(() => {
      markStartup("bootstrap-resolved");
      return useWorkbenchStore.getState().refreshRepository();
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
            void useWorkbenchStore
              .getState()
              .applyHarnessDiscovery(event.payload);
          },
        );
        markStartup("harness-subscription-ready");
        const harnesses = await desktop.listHarnesses();
        markHarnessPresence(harnesses);
        await useWorkbenchStore.getState().applyHarnessDiscovery(harnesses);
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
            await invokeNative("plugin:window|destroy", { label });
            return;
          }
          traceCloseStage("closeRequested", "start");
          let status: "end" | "error" = "end";
          try {
            closing = true;
            setCloseFailure(null);
            await useWorkbenchStore.getState().closeWorkbench();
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
  if (phase === "booting") {
    content = (
      <main className="launch-screen" aria-live="polite">
        <SageMark className="brand-mark" />
        <p>Opening Sage...</p>
      </main>
    );
  } else if (phase === "error") {
    content = (
      <main className="launch-screen">
        <SageMark className="brand-mark" />
        <h1>Sage could not open</h1>
        <p>{error ?? "An unknown startup error occurred."}</p>
        <button
          className="button"
          type="button"
          onClick={() => void initialize()}
        >
          Try again
        </button>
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
