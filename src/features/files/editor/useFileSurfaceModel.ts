import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type RefObject,
} from "react";

import {
  dispatchFlushActiveEditor,
  useNativeTransitionEpoch,
  useProjectGeneration,
  useProjectTransitioning,
} from "../../../app/workbenchReads";
import {
  dispatchConsumeFileNavigationTarget,
  dispatchLoadEditor,
  dispatchSaveActiveEditor,
  filesEditorBridge,
  useActiveFileDocument,
  useFileNavigationTarget,
} from "../state/fileEditorSelectors";
import { resourceKey, sameResource } from "../../../domain/resourceIdentity";
import type { WorkbenchTab } from "../../../domain/chat";
import { MAX_FIND_QUERY_LENGTH, contentText } from "./editorContent";
import { isLargeFileContent } from "../fileSurfaceCommandBus";
import { useEditorExternalWatch } from "./editorExternalWatch";
import type { EditorAdapterHandle } from "./EditorAdapter";
import type { FindControl, FindOpenRequest } from "./FileFindBar";
import { fileNavigationSelection } from "./fileNavigation";
import { getFileEditorController } from "./fileEditorController";
import {
  registerSaveFormatting,
  useFileEditorLifecycle,
} from "./useFileEditorLifecycle";

registerSaveFormatting();

export function useFileSurfaceModel(
  tab: WorkbenchTab,
  editorInputRef: RefObject<EditorAdapterHandle | null>,
  findInputRef: RefObject<HTMLInputElement | null>,
  readOnly = false,
) {
  const resource = tab.resource;
  const path = resource?.relativePath ?? tab.title;
  const activeResourceKey = resource ? resourceKey(resource) : "";
  const editor = useActiveFileDocument();
  const projectTransitioning = useProjectTransitioning();
  const fileNavigationTarget = useFileNavigationTarget();
  const projectGeneration = useProjectGeneration();
  const nativeTransitionEpoch = useNativeTransitionEpoch();
  const currentEditor =
    editor?.phase === "ready" && sameResource(editor.resource, resource)
      ? editor
      : null;
  const content = currentEditor?.content ?? "";
  useFileEditorLifecycle(getFileEditorController(), {
    resource,
    editor,
    dirty: tab.dirty,
    readOnly,
    skipPeriodicSnapshot: currentEditor ? isLargeFileContent(content) : false,
    loadEditor: dispatchLoadEditor,
    flushActiveEditor: dispatchFlushActiveEditor,
    saveActiveEditor: dispatchSaveActiveEditor,
  });
  const editorFocusBoundary = useCallback(
    () => editorInputRef.current?.view()?.dom ?? null,
    [editorInputRef],
  );
  const unwatchedMessage = useEditorExternalWatch(
    currentEditor ? resource : undefined,
    filesEditorBridge,
    editorFocusBoundary,
  );
  // Not being watched is a compact header warning, never an editor notice.
  const shownEditor = useMemo(
    () =>
      editor?.phase !== "ready" || !unwatchedMessage
        ? editor
        : { ...editor, unwatched: unwatchedMessage },
    [editor, unwatchedMessage],
  );
  const [findRequest, setFindRequest] = useState<FindOpenRequest | null>(null);
  const findControlRef = useRef<FindControl | null>(null);
  useEffect(() => {
    const input = editorInputRef.current;
    if (
      !input ||
      !fileNavigationTarget ||
      projectTransitioning ||
      fileNavigationTarget.transitionEpoch !== nativeTransitionEpoch ||
      fileNavigationTarget.projectGeneration !== projectGeneration ||
      editor?.phase !== "ready" ||
      !sameResource(editor.resource, fileNavigationTarget.resource) ||
      !sameResource(resource, fileNavigationTarget.resource)
    ) {
      return;
    }
    const selection = fileNavigationSelection(
      contentText(editor.content),
      fileNavigationTarget,
    );
    input.focus();
    input.setSelection(selection.start, selection.end);
    dispatchConsumeFileNavigationTarget(fileNavigationTarget);
  }, [
    editor,
    editorInputRef,
    fileNavigationTarget,
    nativeTransitionEpoch,
    projectGeneration,
    projectTransitioning,
    resource,
  ]);
  const closeFind = () => {
    setFindRequest(null);
    editorInputRef.current?.focus();
  };
  const openFind = (replace = false) => {
    const view = editorInputRef.current?.view();
    const typing = findInputRef.current
      ?.closest(".editor-find")
      ?.contains(document.activeElement);
    const { from, to } = view?.state.selection.main ?? { from: 0, to: 0 };
    let raw = typing ? "" : (view?.state.sliceDoc(from, to) ?? "");
    const sel = !typing && !raw && view ? getSelection() : null;
    if (
      sel &&
      !sel.isCollapsed &&
      view!.contentDOM.contains(sel.anchorNode) &&
      view!.contentDOM.contains(sel.focusNode)
    )
      raw = sel.toString();
    const selected = raw.replace(/\r?\n$/, "");
    setFindRequest({
      replace,
      seed:
        selected &&
        selected.length <= MAX_FIND_QUERY_LENGTH &&
        !selected.includes("\n")
          ? selected
          : null,
    });
  };
  return {
    resource,
    path,
    activeResourceKey,
    // A File surface only receives state for its own resource.
    editor: sameResource(shownEditor?.resource, resource) ? shownEditor : null,
    projectTransitioning,
    openFind,
    closeFind,
    hideFind: () => setFindRequest(null),
    findControlRef,
    find: findRequest
      ? {
          request: findRequest,
          inputRef: findInputRef,
          controlRef: findControlRef,
          content,
          onClose: closeFind,
        }
      : null,
  };
}
