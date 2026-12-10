import { type Text } from "@codemirror/state";
import {
  useEffect,
  type KeyboardEventHandler,
  type ReactNode,
  type RefObject,
} from "react";
import type { EditorView } from "@codemirror/view";

import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import { Notice } from "../../ui/Notice";
import { ResourceStateNotice } from "../../ui/ResourceStateNotice";
import {
  EditorAdapter,
  type EditorAdapterHandle,
} from "./editor/EditorAdapter";
import { ABSENT_FINGERPRINT } from "../../domain/editor";
import {
  MAX_EDITABLE_CONTENT_BYTES,
  contentText,
  type EditorContent,
  type EditorContentBase,
} from "./editor/editorContent";
import { type ActiveEditorState } from "./editor/fileEditorController";
import { useOpenProjectName } from "./state/fileEditorSelectors";
import { FileEditorHeader } from "./editor/FileEditorHeader";
import { FileEditorNotices } from "./editor/FileEditorNotices";
import { type FindControl, type FindOpenRequest } from "./editor/FileFindBar";
import { FileGoToLine, type FileGoToLineProps } from "./editor/FileGoToLine";
import { canPreviewDiagram, canPreviewMarkdown } from "./filePreviewKind";

const loadMarkdownPreview = () => import("./markdown/FileMarkdownPreview");

type ReadyEditorState = Extract<ActiveEditorState, { phase: "ready" }>;

export function FileSurfaceResourceState({
  error,
  path,
  identity,
  notFound,
  children,
}: {
  error?: string;
  path: string;
  identity: string;
  notFound?: boolean;
  children?: ReactNode;
}) {
  const isBinary =
    !!error && /binary files cannot be opened in the editor/i.test(error);
  return (
    <section
      className="file-surface resource-document"
      aria-label={`File editor ${path}`}
    >
      {notFound ? (
        <ResourceStateNotice
          state="idle"
          title={`${path} was not found on disk`}
          detail="This file was removed, renamed, or moved outside Sage."
        >
          {children}
        </ResourceStateNotice>
      ) : error === undefined ? (
        <ResourceStateNotice state="loading" title={`Loading ${path}…`} />
      ) : isBinary ? (
        <ResourceStateNotice
          state="idle"
          title={`${path} is a binary file`}
          detail="Binary files cannot be displayed in the text editor."
        />
      ) : (
        <Notice
          identity={`file-load:${identity}`}
          severity="blocking"
          message={`Could not open ${path}.`}
          details={error}
        />
      )}
    </section>
  );
}

interface FileSurfaceFindView {
  request: FindOpenRequest;
  inputRef: RefObject<HTMLInputElement | null>;
  controlRef: RefObject<FindControl | null>;
  content: EditorContent;
  onClose: () => void;
}

const loadFindBar = () =>
  import("./editor/FileFindBar").then((module) => ({
    default: module.FileFindBar,
  }));

type FileSurfaceGoToView = Omit<FileGoToLineProps, "content">;

export function FileSurfaceContent(p: {
  dirty: boolean;
  editor: ReadyEditorState;
  loading?: boolean;
  editorRef: RefObject<EditorAdapterHandle | null>;
  find: FileSurfaceFindView | null;
  goTo: FileSurfaceGoToView | null;
  status: string;
  previewing: boolean;
  transitioning: boolean;
  readOnly?: boolean;
  hostHeader?: boolean;
  agentMarkdown?: boolean;
  onCaret: (offset: number, document: Text) => void;
  onLimit: () => void;
  onView?: (view: EditorView | null, text: string | null) => void;
  onChange: (content: EditorContent, base?: EditorContentBase | null) => void;
  onFolder?: (folderRelativePath: string) => void;
  onKeyDown: KeyboardEventHandler<HTMLElement>;
  onPreview: () => void;
}) {
  // Loads the Find bar while idle, so the first Ctrl+F types straight into it.
  useEffect(() => {
    const timer = setTimeout(() => void loadFindBar(), 1000);
    return () => clearTimeout(timer);
  }, []);
  const projectName = useOpenProjectName();
  const { editor, editorRef, previewing } = p;
  const path = editor.resource.relativePath;
  const key = `${editor.resource.rootId}:${path}`;
  const doc = editor.document;
  const reviewReadOnly = !!p.readOnly && !p.transitioning;
  const isMd = canPreviewMarkdown(path);
  const canPreview = isMd || canPreviewDiagram(path);
  return (
    <section
      className="file-surface resource-document"
      aria-label={`File editor ${path}`}
      aria-keyshortcuts="F12"
      onKeyDownCapture={p.onKeyDown}
    >
      {!p.hostHeader ? (
        <FileEditorHeader
          path={path}
          projectName={p.readOnly ? projectName : undefined}
          lineEnding={doc.lineEnding}
          diskByteLen={doc.disk.byteLen}
          deleted={
            doc.conflict
              ? doc.conflict.kind === "deleted"
              : doc.base.fingerprint === ABSENT_FINGERPRINT
          }
          unwatched={editor.unwatched}
          persisting={editor.persisting}
          dirty={p.dirty}
          saving={editor.saving}
          transitioning={p.transitioning}
          canPreview={canPreview}
          previewing={previewing}
          agentMarkdown={p.agentMarkdown}
          onSelectBreadcrumbFolder={p.onFolder}
          onTogglePreview={p.onPreview}
        />
      ) : canPreview ? (
        <div className="file-surface__peek-mode">
          <button
            type="button"
            className="button button--compact"
            aria-pressed={previewing}
            onClick={p.onPreview}
          >
            {previewing ? "Source" : "Preview"}
          </button>
        </div>
      ) : null}
      <FileEditorNotices editor={editor} editable={!reviewReadOnly} />
      {p.status ? (
        <p role="status" className="file-language-navigation-status">
          {p.status}
        </p>
      ) : null}
      {p.goTo && !previewing ? (
        <FileGoToLine {...p.goTo} content={editor.content} />
      ) : null}
      {previewing ? (
        <LazyModuleBoundary
          load={loadMarkdownPreview}
          label="Markdown preview"
          render={(FileMarkdownPreview) => (
            <FileMarkdownPreview
              source={contentText(editor.content)}
              asDiagram={!isMd}
            />
          )}
        />
      ) : (
        <div className="file-editor-stage">
          <EditorAdapter
            key={reviewReadOnly ? "read-only" : "editable"}
            ref={editorRef}
            stateKey={key}
            ariaLabel={`Edit ${path}`}
            documentIdentity={`${key}\0${editor.revision}\0${doc.buffer.fingerprint}`}
            path={path}
            content={editor.content}
            disabled={
              !!(editor.saving || p.transitioning || p.readOnly || p.loading)
            }
            loading={p.loading}
            readOnly={!!p.readOnly}
            maxContentLength={MAX_EDITABLE_CONTENT_BYTES}
            onChange={p.onChange}
            onCaretOffset={p.onCaret}
            onLimitExceeded={p.onLimit}
            onView={p.onView}
          />
          {p.find ? (
            <LazyModuleBoundary
              load={loadFindBar}
              label="Find"
              fallback={null}
              render={(FileFindBar) => (
                <FileFindBar
                  key={key}
                  {...p.find!}
                  editorRef={editorRef}
                  canReplace={!(p.readOnly || p.transitioning || editor.saving)}
                />
              )}
            />
          ) : null}
          {p.loading ? (
            <div className="file-surface__loading" role="status">
              Loading…
            </div>
          ) : null}
        </div>
      )}
    </section>
  );
}
