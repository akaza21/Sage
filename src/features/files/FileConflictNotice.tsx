import { useEffect, useState } from "react";

import { useFilesSlice } from "../../app/store";
import { useFilesWorkbench } from "./state/selectors";
import { errorMessage } from "../../domain/errors";
import {
  parentResource,
  resourceKey,
  sameResource,
} from "../../domain/resourceIdentity";
import { ABSENT_FINGERPRINT, type EditorDocument } from "../../domain/editor";
import type { ResourceRef } from "../../domain/resource";
import { Notice } from "../../ui/Notice";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import { contentText } from "./editor/editorContent";
import { requestEditorFocus } from "./editor/editorFocusRequest";
import "./editor-conflict-notice.css";

const loadActions = () => import("./state/editorConflictActions");
const loadCompare = () => import("./FileConflictCompare");
type ConflictAction = (
  actions: Awaited<ReturnType<typeof loadActions>>,
) => Promise<unknown>;

const BTN = "button button--compact";

export default function FileConflictNotice({
  document,
  editable,
}: {
  document: EditorDocument;
  editable: boolean;
}) {
  const editor = useFilesSlice((s) => s.activeEditor);
  const busy = useFilesWorkbench(
    (s) =>
      s.projectTransitioning ||
      (s.activeEditor?.phase === "ready" && s.activeEditor.saving),
  );
  const compareKey = useFilesSlice((s) => s.editorCompareKey);
  const [pending, setPending] = useState(false);

  useEffect(() => {
    loadActions().catch(() => undefined);
  }, []);

  const run = (action: ConflictAction, focus?: ResourceRef) => {
    setPending(true);
    void loadActions()
      .then(action)
      .then(
        (resolved) => {
          if (resolved === true && focus) requestEditorFocus(focus);
        },
        (err: unknown) =>
          useFilesWorkbench.setState({ error: errorMessage(err) }),
      )
      .finally(() => setPending(false));
  };

  const off = busy || pending;
  const { conflict } = document;
  const key = resourceKey(document.resource);
  const deletedKey = conflict?.kind === "deleted" ? key : null;
  useEffect(() => {
    if (!deletedKey) return;
    const s = useFilesWorkbench.getState();
    void s.loadDirectory(parentResource(document.resource), true);
    void s.refreshRepository();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- refreshes directory and repo once per deleted resource key
  }, [deletedKey]);

  const closeBtn = (
    <button
      className={BTN}
      type="button"
      disabled={off}
      title="Close the file without saving"
      onClick={() => {
        const id = useFilesWorkbench.getState().activeTabId;
        if (id) run((a) => a.closeEditorWithoutSaving(id));
      }}
    >
      Close
    </button>
  );

  if (!conflict) {
    if (document.base.fingerprint !== ABSENT_FINGERPRINT) return null;
    return (
      <div className="file-conflict" role="group" aria-label="Kept version">
        <Notice
          identity={`file-kept:${key}`}
          severity="info"
          message="This file was deleted outside Sage; saving creates it again."
        />
        {editable && <span className="file-conflict__actions">{closeBtn}</span>}
      </div>
    );
  }

  const ready =
    editor?.phase === "ready" &&
    sameResource(editor.resource, document.resource)
      ? editor
      : null;
  const compare =
    ready &&
    `${resourceKey(ready.resource)}\0${ready.document.disk.fingerprint}`;
  const deleted = conflict.kind === "deleted";
  const comparing =
    editable && conflict.kind === "external-change" && compareKey === compare;

  return (
    <>
      <div
        className="file-conflict"
        role="group"
        aria-label={deleted ? "Deleted file" : "External change"}
      >
        <Notice
          identity={`file-conflict:${key}:${conflict.kind}`}
          severity="warning"
          announce={false}
          message={`This file ${deleted ? "was deleted" : "changed"} outside Sage.`}
        />
        {editable && ready && (
          <span className="file-conflict__actions">
            {!deleted && (
              <button
                className={BTN}
                type="button"
                disabled={off}
                title="Revert file: drop your changes and load the file from disk"
                onClick={() => {
                  useFilesWorkbench.setState({ editorCompareKey: null });
                  run(
                    (a) => a.reloadActiveEditor(ready.resource),
                    ready.resource,
                  );
                }}
              >
                Reload
              </button>
            )}
            <button
              className={`${BTN} button--primary`}
              type="button"
              disabled={off}
              title={`Keep your version; saving ${deleted ? "creates the file again" : "writes it over the file on disk"}`}
              onClick={() => {
                useFilesWorkbench.setState({ editorCompareKey: null });
                run(
                  (a) => a.keepActiveEditorBuffer(ready.resource),
                  ready.resource,
                );
              }}
            >
              Keep mine
            </button>
            {deleted ? (
              closeBtn
            ) : (
              <button
                className={BTN}
                type="button"
                aria-pressed={comparing}
                title="Compare the file on disk with your version"
                onClick={() =>
                  useFilesWorkbench.setState({
                    editorCompareKey: comparing ? null : compare,
                  })
                }
              >
                Compare
              </button>
            )}
          </span>
        )}
      </div>
      {comparing && ready && (
        <LazyModuleBoundary
          load={loadCompare}
          label="Compare"
          render={(Compare) => (
            <Compare
              key={compare}
              resource={ready.resource}
              text={contentText(ready.content)}
            />
          )}
        />
      )}
    </>
  );
}
