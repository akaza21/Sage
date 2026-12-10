import {
  dispatchCloseTab,
  dispatchRevealFile,
  dispatchSelectDirectory,
  dispatchSelectRoot,
  dispatchSetSidebarView,
} from "../../app/workbenchReads";
import { TracedFallback } from "../../ui/LazyModuleBoundary";
import type { EditorView } from "@codemirror/view";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useEffectEvent,
  useRef,
  useState,
} from "react";

import { useEditorCaretPublisher } from "./state/editorCaretStore";
import { watchEditorHistory } from "./state/editorHistory";
import {
  dispatchLoadEditor,
  dispatchSaveActiveEditor,
  dispatchUpdateEditorContent,
  useOpenProjectName,
} from "./state/fileEditorSelectors";
import {
  keymapBinding,
  matchesPlatformChord,
} from "../../domain/keymapRegistry";
import type { WorkbenchTab } from "../../domain/chat";
import { usesMetaModifier } from "../../ui/shortcutLabel";
import type { EditorAdapterHandle } from "./editor/EditorAdapter";
import { MAX_EDITABLE_CONTENT_MIB } from "./editor/editorContent";
import type { ReadyEditorState } from "./editor/fileEditorController";
import {
  isLargeFileContent,
  registerFileSurfaceCommands,
  type FileSurfaceCommands,
} from "./fileSurfaceCommandBus";
import {
  subscribeEditorFocusRequest,
  takeEditorFocusRequest,
} from "../../shared/state/workbenchSlots";
import { registerReplaceEditor } from "./editor/editorTextReplace";
import { handleFileSurfaceCommandKey } from "./fileSurfaceCommands";
import {
  FileSurfaceContent,
  FileSurfaceResourceState,
} from "./FileSurfaceContent";
import { canPreviewBinaryImage, canPreviewMarkdown } from "./filePreviewKind";
import { useFileSurfaceModel } from "./editor/useFileSurfaceModel";
import { useGitGutter, type GitGutterEditor } from "./editor/useGitGutter";

const MixedEolFileView = lazy(() =>
  import("./MixedEolFileView").then((module) => ({
    default: module.MixedEolFileView,
  })),
);

const ImageFileSurface = lazy(() =>
  import("./ImageFileSurface").then((module) => ({
    default: module.ImageFileSurface,
  })),
);

const noop = () => undefined;

const LIMIT_EXCEEDED_STATUS = `That edit was not applied: it would make this file larger than ${MAX_EDITABLE_CONTENT_MIB} MiB, the editor's limit.`;

function selectBreadcrumbFolder(rootId: string, dir: string) {
  dispatchSetSidebarView("explorer");
  if (!dir) return dispatchSelectRoot(rootId);
  dispatchSelectDirectory({ rootId, relativePath: dir });
  void dispatchRevealFile({ rootId, relativePath: `${dir}/_` });
}

export function FileSurface(props: {
  tab: WorkbenchTab;
  readOnly?: boolean;
  hostHeader?: boolean;
}) {
  const { tab, readOnly = false, hostHeader = false } = props;
  const resource = tab.resource;
  const path = resource?.relativePath ?? tab.title;
  if (!resource || !canPreviewBinaryImage(path)) {
    return <TextFileSurface {...props} />;
  }
  return (
    <Suspense fallback={<TracedFallback surface="image preview" />}>
      <ImageFileSurface
        key={`${resource.rootId}\0${resource.relativePath}`}
        resource={resource}
        path={path}
        hostHeader={hostHeader}
        onSelectBreadcrumbFolder={
          readOnly
            ? undefined
            : (dir) => selectBreadcrumbFolder(resource.rootId, dir)
        }
      />
    </Suspense>
  );
}

function TextFileSurface({
  tab,
  readOnly = false,
  hostHeader = false,
}: {
  tab: WorkbenchTab;
  readOnly?: boolean;
  hostHeader?: boolean;
}) {
  const editorInputRef = useRef<EditorAdapterHandle>(null);
  const projectName = useOpenProjectName();
  const findInputRef = useRef<HTMLInputElement>(null);
  const {
    resource,
    path,
    activeResourceKey,
    editor,
    projectTransitioning,
    openFind,
    closeFind,
    hideFind,
    findControlRef,
    find,
  } = useFileSurfaceModel(tab, editorInputRef, findInputRef, readOnly);
  const findOpen = find !== null;
  const [toggledPreviewKey, setToggledPreviewKey] = useState("");
  const [goToSessionKey, setGoToSessionKey] = useState("");
  const [goToQuery, setGoToQuery] = useState("");
  const agentMarkdown = readOnly && canPreviewMarkdown(path);
  const previewToken = `${agentMarkdown ? "s" : "p"}:${activeResourceKey}`;
  const previewing = agentMarkdown
    ? toggledPreviewKey !== previewToken
    : toggledPreviewKey === previewToken;
  const goToOpen = goToSessionKey === activeResourceKey;

  const [status, setStatus] = useState({ key: "", text: "" });
  const languageNavigationStatus =
    status.key === activeResourceKey ? status.text : "";
  const setStatusText = (text: string) =>
    setStatus({ key: activeResourceKey, text });
  const onCaretOffset = useEditorCaretPublisher(
    !previewing && editor?.phase === "ready",
    !readOnly,
  );
  const reportLimitExceeded = () => setStatusText(LIMIT_EXCEEDED_STATUS);
  const editorChanged: typeof dispatchUpdateEditorContent = (...change) => {
    setStatus((cur) =>
      cur.text === LIMIT_EXCEEDED_STATUS ? { key: "", text: "" } : cur,
    );
    return dispatchUpdateEditorContent(...change);
  };

  // A pending "focus the opened File" request (New File > Create) is taken
  // once this File's editor is on screen, after the render that shows it.
  const editorShown =
    !readOnly && !previewing && editor?.phase === "ready" && !!resource;
  const largeFile =
    editor?.phase === "ready" && isLargeFileContent(editor.content);
  const [gutterEditor, setGutterEditor] = useState<
    (GitGutterEditor & { key: string }) | null
  >(null);
  const onEditorView = useCallback(
    (view: EditorView | null, text: string | null) =>
      setGutterEditor(
        view && { view, text, doc: view.state.doc, key: activeResourceKey },
      ),
    [activeResourceKey],
  );
  const activeGutter =
    gutterEditor?.key === activeResourceKey ? gutterEditor : null;
  useGitGutter(activeGutter, resource ?? null, editorShown && !largeFile);
  useEffect(() => {
    if (!readOnly && activeGutter)
      return registerReplaceEditor(activeGutter.key, activeGutter.view);
  }, [activeGutter, readOnly]);
  const [focusRequests, setFocusRequests] = useState(0);
  useEffect(
    () => subscribeEditorFocusRequest(() => setFocusRequests((n) => n + 1)),
    [],
  );
  useEffect(() => {
    if (editorShown && takeEditorFocusRequest(resource)) {
      editorInputRef.current?.focus();
    }
  }, [resource, editorShown, focusRequests]);

  const openGoToLine = () => {
    hideFind();
    setGoToSessionKey(activeResourceKey);
  };
  const openFindFromSurface = (replace = false) => {
    setGoToSessionKey("");
    openFind(replace);
  };
  const moveFind = (dir: 1 | -1) =>
    findOpen && findControlRef.current
      ? findControlRef.current.move(dir)
      : openFindFromSurface();
  const closeGoToLine = () => {
    setGoToSessionKey("");
    editorInputRef.current?.focus();
  };

  const onReadOnlyKey = useEffectEvent((event: KeyboardEvent) => {
    const apple = usesMetaModifier();
    const hit = (id: string) =>
      matchesPlatformChord(keymapBinding(id), event, apple);
    const dir = hit("findNext") ? 1 : hit("findPrevious") ? -1 : 0;
    if (!dir && !hit("find")) return;
    event.preventDefault();
    setGoToSessionKey("");
    if (dir) moveFind(dir);
    else openFind();
  });
  useEffect(() => {
    if (!readOnly || previewing) return;
    window.addEventListener("keydown", onReadOnlyKey, true);
    return () => window.removeEventListener("keydown", onReadOnlyKey, true);
  }, [previewing, readOnly]);

  useEffect(() => {
    if (!readOnly) watchEditorHistory();
  }, [readOnly]);

  const availableCommand = useRef<FileSurfaceCommands["available"]>(
    () => false,
  );
  useEffect(() => {
    // Availability is queried during command-palette rendering, so it reads
    // the last committed editor state rather than invoking an Effect Event.
    availableCommand.current = (command) =>
      editor?.phase === "ready" && (command === "save" || !previewing);
  });
  const runCommand = useEffectEvent<FileSurfaceCommands["run"]>((command) => {
    ({
      save: () => void dispatchSaveActiveEditor(),
      find: openFindFromSurface,
      replace: () => openFindFromSurface(true),
      goToLine: openGoToLine,
      goToSymbol: () => void goToLocalSymbol(),
    })[command]();
  });
  useEffect(() => {
    if (readOnly) return;
    return registerFileSurfaceCommands({
      available: (cmd) => availableCommand.current(cmd),
      run: (cmd) => runCommand(cmd),
    });
  }, [readOnly]);

  async function goToLocalSymbol() {
    const input = editorInputRef.current;
    const selection = input?.selection();
    const { navigateFileSymbol } =
      await import("./editor/fileSymbolNavigation");
    const message = await navigateFileSymbol(
      input,
      resource,
      editor,
      selection,
    );
    if (message) setStatusText(message);
  }

  const [lastReady, setLastReady] = useState<ReadyEditorState | null>(null);
  const ready = resource && editor?.phase === "ready" ? editor : null;
  if (ready && lastReady !== ready) setLastReady(ready);
  else if ((!resource || editor?.phase === "error") && lastReady)
    setLastReady(null);
  const shown = ready ?? (resource ? lastReady : null);
  if (!shown) {
    if (!resource || editor?.phase !== "error")
      return (
        <FileSurfaceResourceState path={path} identity={activeResourceKey} />
      );
    if (editor.kind === "mixedLineEndings")
      return (
        <Suspense
          fallback={
            <p role="status" className="load-delay">
              Loading file viewer...
            </p>
          }
        >
          <MixedEolFileView key={activeResourceKey} resource={resource} />
        </Suspense>
      );
    if (editor.kind === "notFound")
      return (
        <FileSurfaceResourceState
          path={path}
          identity={activeResourceKey}
          notFound
        >
          {!readOnly && (
            <button
              type="button"
              className="button button--primary button--compact"
              onClick={() => dispatchCloseTab(tab.id)}
            >
              Close tab
            </button>
          )}
          <button
            type="button"
            className="button button--compact"
            onClick={() => void dispatchLoadEditor(resource)}
          >
            Retry
          </button>
        </FileSurfaceResourceState>
      );
    return (
      <FileSurfaceResourceState
        path={path}
        identity={activeResourceKey}
        error={editor.message}
      />
    );
  }

  const closeOverlays = () => {
    hideFind();
    setGoToSessionKey("");
  };
  return (
    <FileSurfaceContent
      dirty={tab.dirty}
      editor={shown}
      loading={!ready}
      editorRef={editorInputRef}
      find={ready ? find : null}
      goTo={
        goToOpen
          ? {
              query: goToQuery,
              onQueryChange: setGoToQuery,
              onSubmit: (sel) => {
                editorInputRef.current?.setSelection(sel.start, sel.end);
                closeGoToLine();
              },
              onClose: closeGoToLine,
            }
          : null
      }
      status={languageNavigationStatus}
      projectName={readOnly ? projectName : undefined}
      previewing={previewing}
      transitioning={projectTransitioning}
      readOnly={readOnly}
      hostHeader={hostHeader}
      agentMarkdown={agentMarkdown}
      onCaret={onCaretOffset}
      onLimit={reportLimitExceeded}
      onView={onEditorView}
      onChange={readOnly ? noop : editorChanged}
      onFolder={
        readOnly
          ? undefined
          : (dir) => selectBreadcrumbFolder(resource!.rootId, dir)
      }
      onKeyDown={(event) => {
        handleFileSurfaceCommandKey(event, {
          previewing,
          findOpen,
          goToOpen,
          closePreview: () => {
            setToggledPreviewKey(agentMarkdown ? previewToken : "");
            closeOverlays();
          },
          closeFind,
          closeGoToLine,
          openFind: openFindFromSurface,
          openReplace: () => openFindFromSurface(true),
          moveFind,
          openGoToLine,
          goToLocalSymbol,
          save: readOnly ? noop : dispatchSaveActiveEditor,
        });
      }}
      onPreview={() => {
        closeOverlays();
        setToggledPreviewKey((cur) =>
          cur === previewToken ? "" : previewToken,
        );
      }}
    />
  );
}

export default FileSurface;
