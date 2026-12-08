import {
  readWorkbenchNavigationSnapshot as readChatWorkbenchSnapshot,
  subscribeWorkbenchStore as subscribeChatTerminalHandoff,
} from "../../../app/workbenchReads";
import {
  clearTerminalHandoffIfMatches,
  setTerminalHandoffState,
} from "../state/lazySelectors";
import { useContext, useEffect, useRef, useState, type RefObject } from "react";
import { Notice } from "../../../ui/Notice";
import { type TerminalHandoff } from "../../../app/store";
import { useChatProjectReady } from "../state/selectors";
import { useTerminalDockStore } from "../../../shared/state/terminalDockStore";
import { AgentToolsContext } from "../../../shared/state/chatArtifactsStore";
import {
  registerTerminalCommandCatcher,
  type CaughtTerminalCommand,
} from "./insertSlashCommand";

// A refused, timed-out or failed prefill: the user can still Copy.
const failed = "The terminal did not take the command.";
// The dock opens at most 4 tabs per chat.
const tabsFull = "4 terminals are already open.";
const switched = "Open in terminal was cancelled when you left this chat.";
// A choice whose request a chat switch cancelled, kept for when its chat's
// field mounts again to say why; one per chat, at most 8.
const cancelled = new Map<string, CaughtTerminalCommand>();

/**
 * Owns the one pending choice for a typed terminal-only command. Nothing is
 * sent until the user picks; editing the text releases the choice.
 */
export function ComposerTerminalCatch({
  chatId,
  fieldRef,
  onAnnounce,
  text,
}: {
  chatId: string;
  fieldRef: RefObject<HTMLTextAreaElement | null>;
  /** Posts to the field's status region, mounted before any catch. */
  onAnnounce: (message: string) => void;
  text: string;
}) {
  // A choice a chat switch cancelled comes back with its reason, once.
  const [caught, setCaught] = useState(() => cancelled.get(chatId) ?? null);
  const [opening, setOpening] = useState(false);
  const [error, setError] = useState(() =>
    cancelled.has(chatId) ? switched : "",
  );
  // Nor does it after any change of choice: a released one (edited text,
  // "Send as text anyway") or a new catch.
  useEffect(() => void cancelled.delete(chatId), [caught, chatId]);
  const tools = useContext(AgentToolsContext);
  const unavailable = !useChatProjectReady()
    ? "Open a project first."
    : !tools.terminalAvailable
      ? "No terminal here."
      : undefined;
  const message =
    caught &&
    `/${caught.name} only runs in the terminal. Copy the command to resume this chat there, then type /${caught.name}.`;
  useEffect(() => onAnnounce(message || ""), [message, onAnnounce]);
  useEffect(() => () => onAnnounce(""), [onAnnounce]);
  // An open request ends with its field: the slot and timer go with it.
  const cancel = useRef<() => void>(undefined);
  useEffect(() => () => cancel.current?.(), []);
  // "Send as text anyway" consents to the next send of exactly this input.
  const consent = useRef("");
  if (caught && text.trim() !== caught.input) setCaught(null);
  // Any edit disarms a consent a queued or refused send left unused.
  useEffect(() => {
    if (consent.current !== text.trim()) consent.current = "";
  }, [text]);
  useEffect(
    () =>
      registerTerminalCommandCatcher(chatId, (next) => {
        const consented = consent.current === next.input;
        consent.current = "";
        // Only the prompt this field still shows; a queued send keeps its route.
        if (consented || fieldRef.current?.value.trim() !== next.input)
          return false;
        setCaught(next);
        setError("");
        return true;
      }),
    [chatId, fieldRef],
  );
  if (!caught) return null;
  const { input, name, command } = caught;
  // Hands the Copy text to the lazy dock as typed, unrun input: one line, no
  // control character, so nothing presses Enter. A request that has not
  // settled in time fails here, whether or not the dock took it.
  const openInTerminal = () => {
    // A new request supersedes any kept cancelled choice for this chat.
    cancelled.delete(chatId);
    if (/\p{Cc}/u.test(command)) {
      setError(failed);
      return;
    }
    const {
      project,
      nativeTransitionEpoch,
      activeTabId: from,
    } = readChatWorkbenchSnapshot();
    const leave = () => {
      clearTerminalHandoffIfMatches(handoff);
    };
    let settled = false;
    const settle = (failure?: string) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      unwatch();
      leave();
      setOpening(false);
      if (failure) setError(failure);
      else setCaught((current) => (current === caught ? null : current));
    };
    // Only this chat's dock takes it. A request that already timed out or
    // ended types nothing, however late its tab opens.
    const handoff: TerminalHandoff = {
      projectId: project!.id,
      projectGeneration: String(nativeTransitionEpoch),
      chatId,
      run: (type) => {
        if (settled) return;
        // The dock took it: leaving the chat now never closes the dock.
        close = undefined;
        unwatch();
        leave();
        if (!type) return settle(tabsFull);
        void type(command).then(
          () => settle(),
          () => settle(failed),
        );
      },
    };
    const timer = setTimeout(() => settle(failed), 10_000);
    // Closes the dock this request opened, once it has opened it.
    let close: (() => void) | undefined;
    // Another chat taking the dock closes it, and it never reopens on its
    // own: until the dock takes it, leaving the chat (its field unmounting
    // or another chat becoming active) ends the request, and the choice
    // waits for this chat's field to say why.
    const leaveChat = () => {
      if (settled) return;
      if (cancelled.size >= 8) cancelled.delete(cancelled.keys().next().value!);
      cancelled.set(chatId, caught);
      settle(switched);
      // The dock this request opened ends with it: a lazy dock that has not
      // mounted yet would otherwise open for the chat the user went to.
      close?.();
    };
    const unwatch = subscribeChatTerminalHandoff(() => {
      const { activeTabId, tabs } = readChatWorkbenchSnapshot();
      if (
        activeTabId !== from &&
        activeTabId !== chatId &&
        tabs.some((tab) => tab.kind === "chat" && tab.id === activeTabId)
      )
        leaveChat();
    });
    cancel.current = leaveChat;
    setOpening(true);
    setError("");
    setTerminalHandoffState(handoff);
    // The Agent tools seam opens the dock; the dock takes the request.
    const { visible, setVisible } = useTerminalDockStore.getState();
    if (!visible) close = () => setVisible(false);
    tools.launch("terminal", chatId);
  };
  return (
    // The shared Notice explains; its resolutions sit beside it, as for a
    // file conflict. The field's status region announces it.
    <div
      className="composer__terminal-command"
      role="group"
      aria-label="Terminal-only command"
    >
      <Notice
        identity={`terminal-command:${name}`}
        severity="info"
        message={message}
      />
      <span>
        <button
          type="button"
          className="button button--compact"
          disabled={opening || !!unavailable}
          title={unavailable}
          onClick={openInTerminal}
        >
          Open in terminal
        </button>
        <button
          type="button"
          className="button button--compact"
          onClick={() =>
            void navigator.clipboard.writeText(command).catch(() => {})
          }
        >
          Copy terminal command
        </button>
        <button
          type="button"
          className="button button--compact"
          onClick={() => {
            const field = fieldRef.current;
            consent.current = input;
            setCaught(null);
            // This choice unmounts itself, so focus returns to the field.
            field?.focus();
            field?.form?.requestSubmit();
          }}
        >
          Send as text anyway
        </button>
      </span>
      {error ? <span role="alert">{error}</span> : null}
    </div>
  );
}
