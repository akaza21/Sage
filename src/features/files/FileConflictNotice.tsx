import {
  dispatchLoadDirectory,
  dispatchRefreshRepository,
  readActiveTabId,
  setWorkbenchError,
  useActiveEditor,
} from "../../app/workbenchReads";
import { useEffect, useState } from "react";

import {
  setEditorCompareKey,
  useEditorCompareKey,
  useEditorConflictBusy,
} from "./state/selectors";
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
import { requestEditorFocus } from "../../shared/state/workbenchSlots";
import "./editor-conflict-notice.css";

// Prefetched once the banner is up, so a press rarely waits for it.
const loadActions = () => import("./state/editorConflictActions");
type ConflictAction = (
  actions: Awaited<ReturnType<typeof loadActions>>,
) => Promise<unknown>;

function useConflictAction() {
  const [pending, setPending] = useState(false);
  useEffect(() => {
    // A failed fetch is reported when a button is pressed.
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
        (error: unknown) => setWorkbenchError(errorMessage(error)),
      )
      .finally(() => setPending(false));
  };
  return { pending, run };
}

const CHANGED_FILE = "This file changed outside Sage.";
const DELETED_FILE = "This file was deleted outside Sage.";
const KEPT_DELETED_FILE =
  "This file was deleted outside Sage; saving creates it again.";

/**
 * Keyed by the File as it is on disk, so Compare ends by itself once disk
 * changes again or the File is resolved.
 */
function conflictCompareKey(editor: {
  resource: ResourceRef;
  document: Pick<EditorDocument, "disk">;
}): string {
  return `${resourceKey(editor.resource)}\0${editor.document.disk.fingerprint}`;
}

const loadConflictCompare = () => import("./FileConflictCompare");

/** Reads the store itself rather than add to the File surface's bundle. */
export default function FileConflictNotice({
  document,
  editable,
}: {
  document: EditorDocument;
  editable: boolean;
}) {
  const editor = useActiveEditor();
  const busy = useEditorConflictBusy();
  const compareKey = useEditorCompareKey();
  const { pending, run } = useConflictAction();
  const off = busy || pending;
  const { conflict } = document;
  const key = resourceKey(document.resource);
  const deletedKey = conflict?.kind === "deleted" ? key : null;
  useEffect(() => {
    if (!deletedKey) return;
    void dispatchLoadDirectory(parentResource(document.resource), true);
    void dispatchRefreshRepository();
    // Once per deletion of this File.
    // eslint-disable-next-line react-hooks/exhaustive-deps -- refreshes directory and repo once per deleted resource key
  }, [deletedKey]);
  if (!conflict) {
    if (document.base.fingerprint !== ABSENT_FINGERPRINT) return null;
    return (
      <div className="file-conflict" role="group" aria-label="Kept version">
        <Notice
          identity={`file-kept:${key}`}
          severity="info"
          message={KEPT_DELETED_FILE}
        />
        {editable ? (
          <span className="file-conflict__actions">
            <CloseButton busy={off} run={run} />
          </span>
        ) : null}
      </div>
    );
  }
  const ready =
    editor?.phase === "ready" &&
    sameResource(editor.resource, document.resource)
      ? editor
      : null;
  const compare = ready && conflictCompareKey(ready);
  const comparing =
    editable && conflict.kind === "external-change" && compareKey === compare;
  const deleted = conflict.kind === "deleted";
  const button = "button button--compact";
  return (
    <>
      <div
        className="file-conflict"
        role="group"
        aria-label={deleted ? "Deleted file" : "External change"}
      >
        {/* A lost recovery copy is its own alert beside this warning. */}
        <Notice
          identity={`file-conflict:${key}:${conflict.kind}`}
          severity="warning"
          announce={false}
          message={deleted ? DELETED_FILE : CHANGED_FILE}
        />
        {editable && ready ? (
          <span className="file-conflict__actions">
            {deleted ? null : (
              <button
                className={button}
                type="button"
                disabled={off}
                title="Revert file: drop your changes and load the file from disk"
                onClick={() => {
                  setEditorCompareKey(null);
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
              className={`${button} button--primary`}
              type="button"
              disabled={off}
              title={
                deleted
                  ? "Keep your version; saving creates the file again"
                  : "Keep your version; saving writes it over the file on disk"
              }
              onClick={() => {
                setEditorCompareKey(null);
                run(
                  (a) => a.keepActiveEditorBuffer(ready.resource),
                  ready.resource,
                );
              }}
            >
              Keep mine
            </button>
            {deleted ? (
              <CloseButton busy={off} run={run} />
            ) : (
              <button
                className={button}
                type="button"
                aria-pressed={comparing}
                title="Compare the file on disk with your version"
                onClick={() => setEditorCompareKey(comparing ? null : compare)}
              >
                Compare
              </button>
            )}
          </span>
        ) : null}
      </div>
      {comparing && ready ? (
        <LazyModuleBoundary
          load={loadConflictCompare}
          label="Compare"
          render={(FileConflictCompare) => (
            <FileConflictCompare
              key={compare}
              resource={ready.resource}
              text={contentText(ready.content)}
            />
          )}
        />
      ) : null}
    </>
  );
}

function CloseButton({
  busy,
  run,
}: {
  busy: boolean;
  run: (action: ConflictAction) => void;
}) {
  return (
    <button
      className="button button--compact"
      type="button"
      disabled={busy}
      title="Close the file without saving"
      onClick={() => {
        const tabId = readActiveTabId();
        if (tabId) {
          run((a) => a.closeEditorWithoutSaving(tabId));
        }
      }}
    >
      Close
    </button>
  );
}
