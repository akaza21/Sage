import {
  readActiveEditor,
  readActiveTabId,
  readWorkbenchTabs,
} from "../../app/workbenchReads";
import { useRef, useState } from "react";

import {
  dispatchCancelCloseTab,
  dispatchDiscardAndCloseTab,
  dispatchSaveAndCloseTab,
  usePendingCloseTab,
  readPendingCloseTabId,
} from "../state/editorSelectors";
import { sameResource } from "../../domain/resourceIdentity";
import { requestEditorFocus } from "../../shared/state/workbenchSlots";
import { ModalDialog } from "../../ui/ModalDialog";

type PendingCloseAction = "discard" | "save";

function DirtyTabConfirmation({
  tabId,
  title,
}: {
  tabId: string;
  title: string;
}) {
  const [pendingAction, setPendingAction] = useState<PendingCloseAction | null>(
    null,
  );
  const pendingActionRef = useRef<PendingCloseAction | null>(null);
  const pending = pendingAction !== null;

  const canAct = () =>
    !pendingActionRef.current && readPendingCloseTabId() === tabId;
  const dismiss = () => {
    if (!canAct()) return;
    dispatchCancelCloseTab();
    // Only an editor that is open can take the request, so a stale one never
    // steals the focus later.
    const editor = readActiveEditor();
    const activeTabId = readActiveTabId();
    const active = readWorkbenchTabs().find((tab) => tab.id === activeTabId);
    if (
      active?.kind === "file" &&
      active.resource &&
      editor?.phase === "ready" &&
      sameResource(editor.resource, active.resource)
    ) {
      requestEditorFocus(active.resource);
    }
  };
  const run = async (action: PendingCloseAction) => {
    if (!canAct()) return;
    pendingActionRef.current = action;
    setPendingAction(action);
    try {
      await (action === "save"
        ? dispatchSaveAndCloseTab()
        : dispatchDiscardAndCloseTab());
    } finally {
      if (readPendingCloseTabId() === tabId) {
        pendingActionRef.current = null;
        setPendingAction(null);
      }
    }
  };

  return (
    <ModalDialog
      className="dirty-dialog--editor"
      labelledBy="dirty-dialog-title"
      // The editor's own focus request runs after this restore, as React runs
      // every effect cleanup before the next effects.
      restoreFocus
      onDismiss={dismiss}
    >
      <h2 id="dirty-dialog-title">Save changes to {title}?</h2>
      <p>
        The buffer is restart-safe, but closing it requires an explicit
        decision.
      </p>
      <div className="dirty-dialog__actions">
        <button
          className="button"
          type="button"
          disabled={pending}
          onClick={dismiss}
        >
          Cancel
        </button>
        <button
          className="button button--danger"
          type="button"
          disabled={pending}
          onClick={() => void run("discard")}
        >
          {pendingAction === "discard" ? "Discarding…" : "Discard"}
        </button>
        <button
          className="button button--primary"
          type="button"
          disabled={pending}
          onClick={() => void run("save")}
        >
          {pendingAction === "save" ? "Saving…" : "Save"}
        </button>
      </div>
    </ModalDialog>
  );
}

export function DirtyTabDialog() {
  const tab = usePendingCloseTab();

  if (!tab) {
    return null;
  }

  return <DirtyTabConfirmation key={tab.id} tabId={tab.id} title={tab.title} />;
}

export default DirtyTabDialog;
