import { useEffect, useState } from "react";
import { FileCode2 } from "../ui/leanIcons";
import { useWorkbenchStore } from "../app/store";
import { type WorkbenchTab } from "../domain/workbench";
import { resourceKey, sameResource } from "../domain/resourceIdentity";
import { LazyModuleBoundary } from "../ui/LazyModuleBoundary";
import { Notice } from "../ui/Notice";
import { EditorWelcome } from "./EditorWelcome";
import { renderFileOrDiffCanvas } from "./surfaceRegistry";
import { isAgentArtifactTabKind } from "./workbenchWindowMode";

const loadSettingsSurface = () =>
  import("./SettingsSurface").then(({ SettingsSurface }) => ({
    default: SettingsSurface,
  }));

const loadSaveAllNotice = () =>
  import("../features/files/SaveAllNotice").then(({ SaveAllNotice }) => ({
    default: SaveAllNotice,
  }));

const loadEditorReview = () => import("./editorReviewLazy");
const loadEditorDiffReview = () =>
  loadEditorReview().then(({ EditorDiffReviewCanvas }) => ({
    default: EditorDiffReviewCanvas,
  }));
const loadEditorChatPopover = () =>
  loadEditorReview().then(({ EditorChatPopover }) => ({
    default: EditorChatPopover,
  }));

export default ActiveEditorCanvas;

function PlaceholderSurface({ tab }: { tab: WorkbenchTab }) {
  return (
    <section className="placeholder-surface">
      <FileCode2 size={32} strokeWidth={1.4} aria-hidden="true" />
      <h1>{tab.title}</h1>
      <p>
        This legacy tab type is unavailable in this beta. Close it and use the
        current workbench controls.
      </p>
    </section>
  );
}

export function ActiveEditorCanvas({
  onOpenAgent,
}: {
  onOpenAgent: () => void;
}) {
  const tabs = useWorkbenchStore((state) => state.tabs);
  const activeTabId = useWorkbenchStore((state) => state.activeTabId);
  const repositoryMutationError = useWorkbenchStore(
    (state) => state.repositoryMutationError,
  );
  const sourceControlOpen = useWorkbenchStore(
    (state) => state.sidebarOpen && state.sidebarView === "sourceControl",
  );
  const saveAllFailed = useWorkbenchStore(
    (state) =>
      !!state.saveAllReport &&
      state.saveAllReport.projectId === state.project?.id,
  );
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
  const activeTab = tabs.find((tab) => tab.id === activeTabId) ?? null;
  const editorTab =
    activeTab && isAgentArtifactTabKind(activeTab.kind) ? activeTab : null;
  const contextualMutationError =
    editorTab?.resource &&
    repositoryMutationError &&
    !sourceControlOpen &&
    sameResource(editorTab.resource, repositoryMutationError.resource)
      ? repositoryMutationError
      : null;
  const rawCanvas = editorTab ? renderFileOrDiffCanvas(editorTab) : null;
  const canvas =
    reviewActive && editorTab?.kind === "diff" && rawCanvas ? (
      <LazyModuleBoundary
        label="Diff review"
        load={loadEditorDiffReview}
        fallback={rawCanvas}
        render={(EditorDiffReviewCanvas) => (
          <EditorDiffReviewCanvas tab={editorTab} onOpenAgent={onOpenAgent}>
            {rawCanvas}
          </EditorDiffReviewCanvas>
        )}
      />
    ) : (
      rawCanvas
    );
  const showEditorEmpty =
    !editorTab &&
    (!activeTab || activeTab.kind === "chat" || activeTab.kind === "browser");

  return (
    <div
      className={`active-canvas${contextualMutationError || saveAllFailed ? " active-canvas--noticed" : ""}`}
      role="tabpanel"
    >
      {contextualMutationError ? (
        // Source Control owns the explanation, even for a filtered-out
        // repository; the editor only points there.
        <Notice
          identity={`repository-mutation-link:${resourceKey(contextualMutationError.resource)}`}
          severity="warning"
          announce={false}
          message="Source Control has a problem with this file."
          action={{
            label: "Show in Source Control",
            onClick: () =>
              useWorkbenchStore.getState().setSidebarView("sourceControl"),
          }}
        />
      ) : null}
      {saveAllFailed ? (
        <LazyModuleBoundary
          label="Save All"
          load={loadSaveAllNotice}
          fallback={null}
          render={(SaveAllNotice) => <SaveAllNotice />}
        />
      ) : null}
      {canvas}
      {activeTab?.kind === "settings" ? (
        <LazyModuleBoundary
          label="Settings"
          load={loadSettingsSurface}
          render={(SettingsSurface) => <SettingsSurface />}
        />
      ) : null}
      {!showEditorEmpty &&
      !editorTab &&
      activeTab &&
      activeTab.kind !== "settings" ? (
        <PlaceholderSurface tab={activeTab} />
      ) : null}
      {showEditorEmpty ? <EditorWelcome onOpenAgent={onOpenAgent} /> : null}
      {reviewActive ? (
        <LazyModuleBoundary
          label="Agent chat"
          load={loadEditorChatPopover}
          fallback={null}
          render={(EditorChatPopover) => <EditorChatPopover />}
        />
      ) : null}
    </div>
  );
}
