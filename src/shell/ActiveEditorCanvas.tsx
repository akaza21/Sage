import {
  dispatchSetSidebarView,
  useActiveTabId,
  useWorkbenchTabs,
} from "../app/workbenchReads";
import { useEffect, useState } from "react";
import { FileCode2 } from "../ui/leanIcons";
import {
  useRepositoryMutationError,
  useSaveAllFailedForCurrentProject,
  useSourceControlSidebarOpen,
} from "./state/editorSelectors";
import { resourceKey, sameResource } from "../domain/resourceIdentity";
import { LazyModuleBoundary } from "../ui/LazyModuleBoundary";
import { Notice } from "../ui/Notice";
import { EditorWelcome } from "./EditorWelcome";
import { renderFileOrDiffCanvas } from "./surfaceRegistry";
import { isAgentArtifactTabKind } from "../shared/state/workbenchWindowMode";
import { loadSaveAllNotice as loadSaveAllNoticeModule } from "../features/files";

const loadSettingsSurface = () =>
  import("./SettingsSurface").then((m) => ({ default: m.SettingsSurface }));
const loadSaveAllNotice = () =>
  loadSaveAllNoticeModule().then((m) => ({
    default: m.SaveAllNotice,
  }));
const loadEditorReview = () => import("./chrome/editorReviewLazy");
const loadEditorDiffReview = () =>
  loadEditorReview().then((m) => ({ default: m.EditorDiffReviewCanvas }));
const loadEditorChatPopover = () =>
  loadEditorReview().then((m) => ({ default: m.EditorChatPopover }));

export default ActiveEditorCanvas;

export function ActiveEditorCanvas({
  onOpenAgent,
}: {
  onOpenAgent: () => void;
}) {
  const tabs = useWorkbenchTabs();
  const activeTabId = useActiveTabId();
  const repoErr = useRepositoryMutationError();
  const scOpen = useSourceControlSidebarOpen();
  const saveAllFailed = useSaveAllFailedForCurrentProject();
  const [reviewActive, setReviewActive] = useState(
    () =>
      typeof document !== "undefined" &&
      Boolean(document.documentElement.dataset.editorReview),
  );
  useEffect(() => {
    const sync = () =>
      setReviewActive(Boolean(document.documentElement.dataset.editorReview));
    window.addEventListener("sage:editor-review-change", sync);
    return () => window.removeEventListener("sage:editor-review-change", sync);
  }, []);
  const activeTab = tabs.find((t) => t.id === activeTabId) ?? null;
  const editorTab =
    activeTab && isAgentArtifactTabKind(activeTab.kind) ? activeTab : null;
  const mutErr =
    editorTab?.resource &&
    repoErr &&
    !scOpen &&
    sameResource(editorTab.resource, repoErr.resource)
      ? repoErr
      : null;
  const showEmpty =
    !editorTab &&
    (!activeTab || activeTab.kind === "chat" || activeTab.kind === "browser");
  const inner = (
    <>
      {editorTab ? renderFileOrDiffCanvas(editorTab) : null}
      {activeTab?.kind === "settings" ? (
        <LazyModuleBoundary
          label="Settings"
          load={loadSettingsSurface}
          render={(S) => <S />}
        />
      ) : null}
      {!showEmpty &&
      !editorTab &&
      activeTab &&
      activeTab.kind !== "settings" ? (
        <section className="placeholder-surface">
          <FileCode2 size={32} strokeWidth={1.4} aria-hidden="true" />
          <h1>{activeTab.title}</h1>
          <p>
            This legacy tab type is unavailable in this beta. Close it and use
            the current workbench controls.
          </p>
        </section>
      ) : null}
      {showEmpty ? <EditorWelcome onOpenAgent={onOpenAgent} /> : null}
    </>
  );
  return (
    <div
      className={`active-canvas${mutErr || saveAllFailed ? " active-canvas--noticed" : ""}`}
      role="tabpanel"
    >
      {mutErr ? (
        <Notice
          identity={`repository-mutation-link:${resourceKey(mutErr.resource)}`}
          severity="warning"
          announce={false}
          message="Source Control has a problem with this file."
          action={{
            label: "Show in Source Control",
            onClick: () => dispatchSetSidebarView("sourceControl"),
          }}
        />
      ) : null}
      {saveAllFailed ? (
        <LazyModuleBoundary
          label="Save All"
          load={loadSaveAllNotice}
          fallback={null}
          render={(N) => <N />}
        />
      ) : null}
      {reviewActive ? (
        <>
          <LazyModuleBoundary
            label="Diff review"
            load={loadEditorDiffReview}
            fallback={inner}
            render={(D) => (
              <D tab={activeTab} onOpenAgent={onOpenAgent}>
                {inner}
              </D>
            )}
          />
          <LazyModuleBoundary
            label="Agent chat"
            load={loadEditorChatPopover}
            fallback={null}
            render={(P) => <P />}
          />
        </>
      ) : (
        inner
      )}
    </div>
  );
}
