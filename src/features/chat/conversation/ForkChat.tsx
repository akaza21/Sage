import { conversationActions } from "./conversationActionAvailability";
import {
  useCallback,
  useContext,
  useEffect,
  useId,
  useRef,
  useState,
  type RefObject,
} from "react";

import { acpProjectionStoreFor } from "../../../app/acp/acpProjectionRegistry";
import { useAcpPageSelect } from "../../../app/acp/acpPageSelectors";
import {
  commitIdentityChatResult,
  createChatTransitionContext,
} from "../../../app/chat/chatTransitions";
import { currentProjectLayout } from "../../../app/project/projectProjection";
import { chatTransitionStore } from "../state/selectors";
import type {
  AcpChatPage,
  SageTurnId,
  TurnProjection,
} from "../../../domain/acp";
import { getWorkbenchPorts } from "../../../ports/workbenchRuntime";
import { Copy, GitBranch } from "../../../ui/leanIcons";
import { MenuPopover } from "../../../ui/MenuPopover";
import { ModalDialog } from "../../../ui/ModalDialog";
import { isSideChatId } from "../../../shared/state/sideChatState";
import "./fork-chat.css";
import { inheritComposerModel } from "../harness-controls/inheritedComposerModel";
import { ConversationRequestContext } from "../home/newProjectChat";

export interface ForkTarget {
  chatId: string;
  turnId: string;
}

// Resolves to null on success or to the reason the fork did not commit.
// eslint-disable-next-line react-refresh/only-export-components -- the chunk's fork action, shared by its parts and tests
export async function forkChat({
  chatId,
  turnId,
}: ForkTarget): Promise<string | null> {
  const { setState: set, getState: get } = chatTransitionStore;
  const layout = currentProjectLayout(get());
  if (!layout || get().projectTransitioning)
    return "Wait for the current project operation.";
  const context = createChatTransitionContext(set, get);
  const parentPage = acpProjectionStoreFor(chatId).getState().page;
  const parentConfig = parentPage?.sessionConfig;
  const sourceTurn = parentPage?.turns.find((turn) => turn.id === turnId);
  const offer = parentPage?.sessions.find(
    (session) => session.id === sourceTurn?.sessionId,
  )?.capabilities?.rewind;
  const before = !!offer && offer.targets !== "latestTurn" && !offer.forkLatest;
  const prompt = before
    ? sourceTurn?.items.find(
        (item) => item.kind === "text" && item.payload.role === "user",
      )
    : undefined;
  set({ projectTransitioning: true, error: null });
  const committed = await commitIdentityChatResult({
    set,
    get,
    applyProjection: context.applyProjection,
    loadAuthoritativeProjection: context.loadAuthoritativeProjection,
    failedMessage: "The fork did not commit.",
    invoke: () => {
      const fork = getWorkbenchPorts().chat.forkChat;
      if (!fork) throw new Error("Forking needs the desktop app.");
      return fork({
        currentLayout: layout,
        chatId,
        turnId,
        expectedTransitionEpoch: get().nativeTransitionEpoch,
      });
    },
  });
  if (committed) {
    const fork = get().activeTabId;
    if (fork && fork !== chatId) {
      inheritComposerModel(fork, parentConfig);
      const owner = get().captureChatOwnership(fork);
      if (owner && prompt?.kind === "text")
        get().setChatComposer(owner, prompt.payload.text);
    }
    return null;
  }
  const reason = get().error;
  set({ error: null });
  return reason || "Try again.";
}

export function AnswerMoreActions({
  page: passedPage,
  onCopy,
  forkable,
  turn: prompt,
  trigger,
  menuId,
  onDismiss,
}: {
  page: AcpChatPage;
  onCopy?: () => void;
  forkable?: boolean;
  turn?: TurnProjection;
  trigger: RefObject<HTMLButtonElement | null>;
  menuId: string;
  onDismiss: () => void;
}) {
  const keyed = useRef(false);
  const requestFork = useContext(ConversationRequestContext);
  const page = passedPage;
  // Only the forkable latest turn's id is selected: a streamed delta that
  // leaves it unchanged does not re-render the open menu.
  const forkTurnId = useAcpPageSelect(page.chatId, (live) =>
    forkableLatestTurnId(live ?? page),
  );
  const canFork = !!(requestFork && forkable && forkTurnId);
  const [Icon, label] = canFork
    ? [GitBranch, "Branch in new chat"]
    : [Copy, "Copy"];
  return (
    <MenuPopover
      id={menuId}
      open
      ariaLabel={prompt ? "Prompt actions" : "Answer actions"}
      className="answer-more-menu"
      gap={2}
      placement={prompt ? "above-end" : "above-start"}
      triggerRef={trigger}
      onDismiss={onDismiss}
    >
      {prompt ? (
        <UserMessageActions
          page={page}
          turn={prompt}
          onDismiss={() => {
            trigger.current?.focus();
            onDismiss();
          }}
        />
      ) : (
        <button
          type="button"
          role="menuitem"
          className="button--compact answer-more-menu__item"
          onKeyDown={(event) => {
            keyed.current = event.key === "Enter" || event.key === " ";
          }}
          onClick={() => {
            onDismiss();
            if (canFork && forkTurnId)
              requestFork({
                chatId: page.chatId,
                turnId: forkTurnId,
                keyboard: keyed.current,
              });
            else {
              trigger.current?.focus();
              onCopy?.();
            }
          }}
        >
          <Icon size={14} aria-hidden="true" />
          <span>{label}</span>
        </button>
      )}
    </MenuPopover>
  );
}

function forkableLatestTurnId(page: AcpChatPage): SageTurnId | null {
  const turn = page.turns.at(-1);
  const session = page.sessions.find(
    (session) => session.id === turn?.sessionId,
  );
  const offer = session?.capabilities?.rewind;
  return turn?.state === "completed" &&
    turn.sessionId === page.currentSessionId &&
    !!offer &&
    (offer.targets === "latestTurn" || offer.forkLatest) &&
    !isSideChatId(page.chatId) &&
    session?.residency === "hot" &&
    offer.forkAt
    ? turn.id
    : null;
}

function restoreForkFocus(focusRoot?: RefObject<HTMLDivElement | null>) {
  // A project transition recreates the answer. Look up its live button.
  queueMicrotask(() => {
    focusRoot?.current
      ?.querySelector<HTMLButtonElement>("[data-fork-trigger]")
      ?.focus();
  });
}

/** No worktree fork: Chats lack worktree support; worktrees aren't Projects. */
export function ForkChatDialog({
  chatId,
  turnId,
  onClose,
  keyboard = false,
  fork = forkChat,
  focusRoot,
}: ForkTarget & {
  onClose: () => void;
  keyboard?: boolean;
  fork?: (target: ForkTarget) => Promise<string | null>;
  focusRoot?: RefObject<HTMLDivElement | null>;
}) {
  const title = useId();
  const option = useRef<HTMLButtonElement>(null);
  const busyRef = useRef(false);
  const [result, setResult] = useState<string | null | undefined>(null);
  const busy = result === undefined;
  const [fresh, setFresh] = useState(!keyboard);
  const close = useCallback(() => {
    onClose();
    restoreForkFocus(focusRoot);
  }, [onClose, focusRoot]);
  const dismiss = () => {
    if (!busyRef.current) close();
  };
  const runFork = async () => {
    if (busyRef.current) return;
    busyRef.current = true;
    setResult(undefined);
    let reason: string | null;
    try {
      reason = await fork({ chatId, turnId });
    } catch {
      reason = "Try again.";
    }
    busyRef.current = false;
    setResult(reason);
    if (reason === null) close();
  };
  useEffect(() => {
    const dialog = option.current?.closest("dialog");
    if (!dialog) return;
    const backdrop = (event: MouseEvent) => {
      if (event.target !== dialog || busyRef.current) return;
      const box = dialog.getBoundingClientRect();
      if (
        event.clientX < box.left ||
        event.clientX > box.right ||
        event.clientY < box.top ||
        event.clientY > box.bottom
      )
        close();
    };
    dialog.addEventListener("click", backdrop);
    return () => dialog.removeEventListener("click", backdrop);
  }, [close]);
  return (
    <ModalDialog
      className="fork-chat-dialog dialog--scrim"
      labelledBy={title}
      onDismiss={dismiss}
    >
      <h2 id={title}>Fork chat from here</h2>
      <p>This chat shares the project folder.</p>
      <div
        role="group"
        aria-labelledby={title}
        aria-busy={busy}
        onKeyDown={() => setFresh(false)}
      >
        <button
          ref={option}
          autoFocus
          className="button--compact"
          type="button"
          data-fresh={fresh || undefined}
          disabled={busy}
          onClick={() => void runFork()}
        >
          <GitBranch size={14} />
          <span>
            <strong>Fork in this workspace</strong>
            <small>Fork from this message in the current workspace</small>
          </span>
        </button>
      </div>
      {result && (
        <p role="alert">
          Couldn&apos;t fork this chat. {result}{" "}
          <button type="button" onClick={() => void runFork()}>
            Retry
          </button>
        </p>
      )}
    </ModalDialog>
  );
}

function UserMessageActions({
  page,
  turn,
  onDismiss,
}: {
  page: AcpChatPage;
  turn: TurnProjection;
  onDismiss: () => void;
}) {
  const requestFork = useContext(ConversationRequestContext);
  const fork = useAcpPageSelect(
    page.chatId,
    (live) => conversationActions(live ?? page, turn).fork,
  );
  if (!fork) return <p role="status">No actions available.</p>;
  return (
    <>
      {requestFork ? (
        <button
          type="button"
          role="menuitem"
          className="button--compact answer-more-menu__item"
          onClick={() => {
            onDismiss();
            requestFork({
              chatId: page.chatId,
              turnId: turn.id,
              keyboard: false,
            });
          }}
        >
          Fork from here
        </button>
      ) : null}
    </>
  );
}
