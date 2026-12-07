import { useEffect, useId, useRef, useState } from "react";
import { useStore } from "zustand";
import { acpProjectionStoreFor } from "../../app/acp/acpProjectionRegistry";
import { useChatWorkbench } from "./state/selectors";
import { ModalDialog } from "../../ui/ModalDialog";
import { lucideIcon } from "../../ui/leanIconCore";
import { X } from "../../ui/leanIcons";
import { acpDesktop } from "../../services/acpDesktop";
import {
  cancelCloseSideChat,
  closeSideChat,
  requestCloseSideChat,
} from "./sideChatActions";
import {
  MAX_SIDE_CHATS,
  useSideChatState,
} from "../../shared/state/sideChatState";
import { useAcpChatLiveSnapshot } from "./acp/projection/useAcpChatLiveSnapshot";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import { listSideChats } from "./api/chatApi";
import "./transcript/transcript-interactions.css";
import { useNativeTransitionEpoch } from "../../app/workbenchReads";

const MessageCirclePlus = lucideIcon("message-circle-plus", [
  "M2.992 16.342a2 2 0 0 1 .094 1.167l-1.065 3.29a1 1 0 0 0 1.236 1.168l3.413-.998a2 2 0 0 1 1.099.092 10 10 0 1 0-4.777-4.719",
  "M8 12h8",
  "M12 8v8",
]);

const FOCUS_WAIT_MS = 5000;
const PROJECTION_REFRESH_COALESCE_MS = 50;

export function SideChatHeader({
  chatId,
  running,
}: {
  chatId: string;
  running: boolean;
}) {
  const [error, setError] = useState("");
  const prompt = useStore(acpProjectionStoreFor(chatId), (state) => {
    const item = state.page?.turns[0]?.items.find(
      (candidate) =>
        candidate.kind === "text" && candidate.payload.role === "user",
    );
    return item?.kind === "text" ? item.payload.text.slice(0, 128) : null;
  });
  useEffect(() => {
    const pane = document.querySelector(
      `.agent-chat-pane[data-chat-id="${CSS.escape(chatId)}"]`,
    );
    if (!pane) return;
    const focus = () => {
      const composer = pane.querySelector<HTMLTextAreaElement>("textarea");
      if (!composer || composer.disabled) return false;
      composer.focus();
      return true;
    };
    if (focus()) return;
    const observer = new MutationObserver(() => {
      if (focus()) observer.disconnect();
    });
    observer.observe(pane, {
      subtree: true,
      childList: true,
      attributes: true,
      attributeFilter: ["disabled"],
    });
    const timer = setTimeout(() => observer.disconnect(), FOCUS_WAIT_MS);
    return () => {
      clearTimeout(timer);
      observer.disconnect();
    };
  }, [chatId]);
  const title = prompt?.trim() || "Selection question";
  return (
    <div className="agent-chat-pane__identity side-chat-tab">
      <span className="side-chat-tab__icon" aria-hidden="true">
        {running ? (
          // Use the shared 12px spinner; .spinner alone is unstyled.
          <span className="spinner agent-chat-chip__spinner" />
        ) : (
          <MessageCirclePlus size={14} />
        )}
      </span>
      <strong className="agent-chat-pane__title" title={title}>
        {title}
      </strong>
      <span className="side-chat-tab__badge">Temporary</span>
      <button
        type="button"
        className="side-chat-tab__close"
        aria-label="Close temporary question"
        onClick={() => {
          setError("");
          requestCloseSideChat(chatId).catch((reason: unknown) =>
            setError(
              reason instanceof Error
                ? reason.message
                : "Temporary question could not be closed",
            ),
          );
        }}
      >
        <X size={12} strokeWidth={2.625} aria-hidden="true" />
      </button>
      {error ? (
        <span className="side-chat-tab__error" role="alert">
          {error}
        </span>
      ) : null}
    </div>
  );
}

export function SideChatDialogs() {
  useSideChatRegistry();
  const pending = useSideChatState((state) => state.pendingClose);
  const projectId = useChatWorkbench((state) => state.project?.id);
  const side = useSideChatState((state) =>
    state.sides.find((entry) => entry.id === pending),
  );
  const current = useSideChatState((state) =>
    state.sides.find((entry) => entry.projectId === projectId),
  );
  const snapshot = useAcpChatLiveSnapshot(current?.id ?? "", Boolean(current));
  useEffect(() => {
    // Trust Rust's running flag; fixtures derive it.
    if (isTauriRuntime() || !current || current.running === snapshot.working)
      return;
    useSideChatState.setState((state) => ({
      sides: state.sides.map((entry) =>
        entry.id === current.id
          ? { ...entry, running: snapshot.working }
          : entry,
      ),
    }));
  }, [current, snapshot.working]);
  return pending && side?.projectId === projectId ? (
    <CloseSideChatDialog
      key={pending}
      onCancel={cancelCloseSideChat}
      onClose={(checked) => closeSideChat(pending, checked)}
    />
  ) : null;
}

export function SideChatHome() {
  return (
    <div className="side-chat-home">
      <MessageCirclePlus size={24} aria-hidden="true" />
      <strong>Selection question</strong>
      <p>
        Temporary Q&amp;A tied to your selected text. Disappears when closed.
      </p>
    </div>
  );
}

export function CloseSideChatDialog({
  onCancel,
  onClose,
}: {
  onCancel: () => void;
  onClose: (dontAskAgain: boolean) => Promise<void>;
}) {
  const title = useId();
  const danger = useRef<HTMLButtonElement>(null);
  const busyRef = useRef(false);
  const [checked, setChecked] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    const previous =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    danger.current?.focus();
    return () => {
      if (previous?.isConnected) previous.focus();
    };
  }, []);
  const dismiss = () => {
    if (!busyRef.current) onCancel();
  };
  return (
    <ModalDialog
      className="close-side-chat-dialog dialog--scrim"
      labelledBy={title}
      onDismiss={dismiss}
    >
      <h2 id={title}>Close temporary question?</h2>
      <p>
        This temporary question will be gone and can&apos;t be recovered. Are
        you sure?
      </p>
      <label>
        <input
          type="checkbox"
          checked={checked}
          disabled={busy}
          onChange={(event) => setChecked(event.target.checked)}
        />{" "}
        Don&apos;t ask again
      </label>
      {error ? <p role="alert">{error}</p> : null}
      <div className="dirty-dialog__actions">
        <button
          type="button"
          className="button"
          disabled={busy}
          onClick={dismiss}
        >
          Cancel
        </button>
        <button
          ref={danger}
          type="button"
          className="button button--danger"
          disabled={busy}
          onClick={() => {
            if (busyRef.current) return;
            busyRef.current = true;
            setBusy(true);
            setError("");
            void onClose(checked)
              .catch((error: unknown) => {
                setError(
                  error instanceof Error
                    ? error.message
                    : "Temporary question could not be closed",
                );
              })
              .finally(() => {
                busyRef.current = false;
                setBusy(false);
              });
          }}
        >
          Close temporary question
        </button>
      </div>
    </ModalDialog>
  );
}

function useSideChatRegistry() {
  const epoch = useNativeTransitionEpoch();
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    let pending = false;
    let dirty = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let unlisten: (() => void) | undefined;
    const refresh = async () => {
      if (disposed) return;
      if (pending) {
        dirty = true;
        return;
      }
      pending = true;
      try {
        const rows = await listSideChats();
        if (
          !disposed &&
          Array.isArray(rows) &&
          rows.length <= MAX_SIDE_CHATS &&
          rows.every(
            (row) =>
              [row.id, row.projectId, row.parentChatId].every(
                (id) => typeof id === "string" && id.length <= 512,
              ) &&
              row.id.startsWith("side-") &&
              typeof row.running === "boolean",
          )
        )
          useSideChatState.setState({ sides: rows });
      } finally {
        pending = false;
        if (!disposed && dirty) {
          dirty = false;
          schedule();
        }
      }
    };
    const schedule = () => {
      if (!timer)
        timer = setTimeout(() => {
          timer = null;
          void refresh().catch(() => undefined);
        }, PROJECTION_REFRESH_COALESCE_MS);
    };
    void acpDesktop
      .subscribeProjectionChanges((event) => {
        if (
          useSideChatState
            .getState()
            .sides.some((side) => side.id === event.chatId)
        )
          schedule();
      })
      .then((dispose) => {
        if (disposed) dispose();
        else {
          unlisten = dispose;
          schedule();
        }
      })
      .catch(schedule);
    return () => {
      disposed = true;
      if (timer) clearTimeout(timer);
      unlisten?.();
    };
  }, [epoch]);
}
