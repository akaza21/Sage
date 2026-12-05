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

import { useEditorCaretPublisher } from "../../app/editorCaretStore";
import { watchEditorHistory } from "../../app/editorHistory";
import { useWorkbenchStore } from "../../app/store";
import {
  keymapBinding,
  matchesPlatformChord,
} from "../../domain/keymapRegistry";
import type { WorkbenchTab } from "../../domain/workbench";
import { usesMetaModifier } from "../../ui/shortcutLabel";
import { ResourceStateNotice } from "../../ui/ResourceStateNotice";
import type { EditorAdapterHandle } from "./EditorAdapter";
import { MAX_EDITABLE_CONTENT_MIB } from "./editorContent";
import { isLargeFileContent } from "./largeFileMode";
import {
  subscribeEditorFocusRequest,
  takeEditorFocusRequest,
} from "./editorFocusRequest";
import { registerReplaceEditor } from "./editorTextReplace";
import {
  registerFileSurfaceCommands,
  type FileSurfaceCommands,
} from "./fileSurfaceCommandBus";
import { handleFileSurfaceCommandKey } from "./fileSurfaceCommands";
import {
  FileSurfaceContent,
  FileSurfaceResourceState,
} from "./FileSurfaceContent";
import { canPreviewBinaryImage, canPreviewMarkdown } from "./filePreviewKind";
import { useFileSurfaceModel } from "./useFileSurfaceModel";
import { useGitGutter, type GitGutterEditor } from "./useGitGutter";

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

const LIMIT_EXCEEDED_STATUS = `That edit was not applied: it would make this file larger than ${MAX_EDITABLE_CONTENT_MIB} MiB, the editor's limit.`;

function selectBreadcrumbFolder(rootId: string, dir: string) {
  const s = useWorkbenchStore.getState();
  s.setSidebarView("explorer");
  if (!dir) return s.selectRoot(rootId);
  s.selectDirectory({ rootId, relativePath: dir });
  void s.revealFile({ rootId, relativePath: `${dir}/_` });
}

export function FileSurface({
  tab,
  readOnly = false,
  hostHeader = false,
}: {
  tab: WorkbenchTab;
  readOnly?: boolean;
  hostHeader?: boolean;
}) {
  const resource = tab.resource;
  const path = resource?.relativePath ?? tab.title;
  if (resource && canPreviewBinaryImage(path)) {
    return (
      <Suspense fallback={<p role="status">Loading image preview...</p>}>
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
  return (
    <TextFileSurface tab={tab} readOnly={readOnly} hostHeader={hostHeader} />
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
  const projectName = useWorkbenchStore((state) => state.project?.name);
  const findInputRef = useRef<HTMLInputElement>(null);
  const {
    resource,
    path,
    activeResourceKey,
    editor,
    projectTransitioning,
    updateEditorContent,
    saveActiveEditor,
    findOpen,
    openFind,
    closeFind,
    hideFind,
    findControlRef,
    find,
  } = useFileSurfaceModel(tab, editorInputRef, findInputRef, readOnly);
  const [previewSessionKey, setPreviewSessionKey] = useState("");
  const [sourceSessionKey, setSourceSessionKey] = useState("");
  const [goToSessionKey, setGoToSessionKey] = useState("");
  const [goToQuery, setGoToQuery] = useState("");
  const agentMarkdown = readOnly && canPreviewMarkdown(path);
  const previewing = agentMarkdown
    ? sourceSessionKey !== activeResourceKey
    : previewSessionKey === activeResourceKey;
  const goToOpen = goToSessionKey === activeResourceKey;

  const [status, setStatus] = useState({ key: "", text: "" });
  const languageNavigationStatus =
    status.key === activeResourceKey ? status.text : "";
  const setLanguageNavigationStatus = useCallback(
    (text: string) => setStatus({ key: activeResourceKey, text }),
    [activeResourceKey],
  );
  const reviewReadOnly = readOnly && !projectTransitioning;
  const onCaretOffset = useEditorCaretPublisher(
    !previewing && editor?.phase === "ready",
    !readOnly,
  );

  const reportLimitExceeded = useCallback(
    () => setLanguageNavigationStatus(LIMIT_EXCEEDED_STATUS),
    [setLanguageNavigationStatus],
  );
  const editorChanged = useCallback<typeof updateEditorContent>(
    (...change) => {
      setStatus((current) =>
        current.text === LIMIT_EXCEEDED_STATUS
          ? { key: "", text: "" }
          : current,
      );
      return updateEditorContent(...change);
    },
    [updateEditorContent],
  );

  // A pending "focus the opened File" request (New File > Create) is taken
  // once this File's editor is on screen, after the render that shows it.
  const editorShown =
    !readOnly && !previewing && editor?.phase === "ready" && !!resource;
  const largeFile =
    editor?.phase === "ready" && isLargeFileContent(editor.content);
  // The editor, with the File it was made for, so markers never cross Files.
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
  useGitGutter(
    gutterEditor?.key === activeResourceKey ? gutterEditor : null,
    resource ?? null,
    editorShown && !largeFile,
  );
  const replaceView =
    !readOnly && gutterEditor?.key === activeResourceKey ? gutterEditor : null;
  useEffect(() => {
    if (replaceView)
      return registerReplaceEditor(replaceView.key, replaceView.view);
  }, [replaceView]);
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

  function openGoToLine() {
    hideFind();
    setGoToSessionKey(activeResourceKey);
  }

  function openFindFromSurface(replace = false) {
    setGoToSessionKey("");
    openFind(replace);
  }

  function moveFind(direction: 1 | -1) {
    if (findOpen && findControlRef.current) {
      findControlRef.current.move(direction);
    } else {
      openFindFromSurface();
    }
  }

  function closeGoToLine() {
    setGoToSessionKey("");
    editorInputRef.current?.focus();
  }

  useEffect(() => {
    if (!readOnly || previewing) return;
    const onKeyDown = (event: KeyboardEvent) => {
      const apple = usesMetaModifier();
      const matches = (id: string) =>
        matchesPlatformChord(keymapBinding(id), event, apple);
      const direction = matches("findNext")
        ? 1
        : matches("findPrevious")
          ? -1
          : 0;
      if (!direction && !matches("find")) return;
      event.preventDefault();
      setGoToSessionKey("");
      if (direction && findOpen && findControlRef.current) {
        findControlRef.current.move(direction);
      } else {
        openFind();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [findControlRef, findOpen, openFind, previewing, readOnly]);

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
      save: () => void saveActiveEditor(),
      find: openFindFromSurface,
      replace: () => openFindFromSurface(true),
      goToLine: openGoToLine,
      goToSymbol: () => void goToLocalSymbol(),
    })[command]();
  });
  useEffect(() => {
    if (readOnly) return;
    return registerFileSurfaceCommands({
      available: (command) => availableCommand.current(command),
      run: (command) => runCommand(command),
    });
  }, [readOnly]);

  function submitGoToLine(selection: { start: number; end: number }) {
    editorInputRef.current?.setSelection(selection.start, selection.end);
    closeGoToLine();
  }

  async function goToLocalSymbol() {
    const input = editorInputRef.current;
    const selection = input?.selection();
    const { navigateFileSymbol } = await import("./fileSymbolNavigation");
    const message = await navigateFileSymbol(
      input,
      resource,
      editor,
      selection,
    );
    if (message) setLanguageNavigationStatus(message);
  }

  if (!resource || !editor || editor.phase === "loading") {
    return (
      <FileSurfaceResourceState path={path} identity={activeResourceKey} />
    );
  }
  if (editor.phase === "error") {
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
        <section
          className="file-surface resource-document"
          aria-label={`File editor ${path}`}
        >
          <ResourceStateNotice
            state="idle"
            title={`${path} was not found on disk`}
            detail="This file was removed, renamed, or moved outside Sage."
          >
            {!readOnly && (
              <button
                type="button"
                className="button button--primary button--compact"
                onClick={() => useWorkbenchStore.getState().closeTab(tab.id)}
              >
                Close tab
              </button>
            )}
            <button
              type="button"
              className="button button--compact"
              onClick={() =>
                void useWorkbenchStore.getState().loadEditor(resource)
              }
            >
              Retry
            </button>
          </ResourceStateNotice>
        </section>
      );
    return (
      <FileSurfaceResourceState
        path={path}
        identity={activeResourceKey}
        error={editor.message}
      />
    );
  }

  return (
    <FileSurfaceContent
      activeResourceKey={activeResourceKey}
      dirty={tab.dirty}
      editor={editor}
      editorInputRef={editorInputRef}
      find={find}
      goTo={
        goToOpen && !previewing
          ? {
              query: goToQuery,
              onQueryChange: setGoToQuery,
              onSubmit: submitGoToLine,
              onClose: closeGoToLine,
            }
          : null
      }
      languageNavigationStatus={languageNavigationStatus}
      path={path}
      projectName={readOnly ? projectName : undefined}
      previewing={previewing}
      transitioning={projectTransitioning}
      readOnly={reviewReadOnly}
      reviewOnly={readOnly}
      hostHeader={hostHeader}
      agentMarkdown={agentMarkdown}
      onCaretOffset={onCaretOffset}
      onLimitExceeded={reportLimitExceeded}
      onEditorView={onEditorView}
      onEditorChange={readOnly ? () => undefined : editorChanged}
      onSelectBreadcrumbFolder={
        readOnly || !resource
          ? undefined
          : (dir) => selectBreadcrumbFolder(resource.rootId, dir)
      }
      onSurfaceKeyDown={(event) => {
        handleFileSurfaceCommandKey(event, {
          previewing,
          findOpen,
          goToOpen,
          closePreview: () => {
            if (agentMarkdown) setSourceSessionKey(activeResourceKey);
            else setPreviewSessionKey("");
            hideFind();
            setGoToSessionKey("");
          },
          closeFind,
          closeGoToLine,
          openFind: openFindFromSurface,
          openReplace: () => openFindFromSurface(true),
          moveFind,
          openGoToLine,
          goToLocalSymbol,
          save: readOnly ? () => undefined : saveActiveEditor,
        });
      }}
      onTogglePreview={() => {
        hideFind();
        setGoToSessionKey("");
        if (agentMarkdown) {
          setSourceSessionKey((current) =>
            current === activeResourceKey ? "" : activeResourceKey,
          );
        } else {
          setPreviewSessionKey((current) =>
            current === activeResourceKey ? "" : activeResourceKey,
          );
        }
      }}
    />
  );
}

export default FileSurface;
