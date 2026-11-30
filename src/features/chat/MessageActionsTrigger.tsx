import { useContext, useId, useState, type ComponentProps } from "react";
import { Ellipsis } from "../../ui/leanIcons";
import { isSideChatId } from "../../workbench/sideChatState";
import { AnswerActionButton, AnswerActions } from "./AnswerActions";
import { ComposerMenuLoading } from "./ComposerMenuLoading";
import { lazyParts } from "./lazyParts";
import type { AnswerMoreActions } from "./ForkChat";
import type * as ConversationChunk from "./ConversationActions";
import type { AcpChatPage, AcpItem, TurnProjection } from "../../domain/acp";
import { pageConversationActions } from "./conversationActionAvailability";
import { PromptPageContext } from "./acp/TurnPrompts";

const ConversationPart = lazyParts<typeof ConversationChunk>(
  () => import("./ConversationActions"),
);

type ConversationViewProps = {
  [K in keyof typeof ConversationChunk]: { view: K } & ComponentProps<
    (typeof ConversationChunk)[K]
  >;
}[keyof typeof ConversationChunk];

export function ConversationView({ view, ...props }: ConversationViewProps) {
  return (
    <ConversationPart
      part={view}
      {...props}
      onLoadFailed={(props as { onClose?: () => void }).onClose}
    />
  );
}

// Every prompt re-renders on each page update; the page is folded once into
// its offered turns, so each prompt is a lookup. Weak keys retain nothing
// after a page is replaced.
const folded = new WeakMap<
  AcpChatPage,
  ReturnType<typeof pageConversationActions>
>();
const offeredTurns = (page: AcpChatPage) => {
  let offered = folded.get(page);
  if (!offered) folded.set(page, (offered = pageConversationActions(page)));
  return offered;
};

/** Time and copy on hover beneath the prompt; the menu trigger shows only
 * when it would offer rewind or fork. */
export function PromptActions({
  item,
  turn,
}: {
  item: AcpItem;
  turn: TurnProjection;
}) {
  const page = useContext(PromptPageContext);
  return page && item.kind === "text" && item.payload.role === "user" ? (
    <AnswerActions text={item.payload.text} createdAt={item.createdAt} prompt>
      {offeredTurns(page).has(turn.id) ? (
        <MessageActionsTrigger
          page={page}
          turn={turn}
          text={item.payload.text}
        />
      ) : null}
    </AnswerActions>
  ) : null;
}

function canForkAnswer(page: AcpChatPage, forkable?: boolean) {
  const turn =
    forkable && !isSideChatId(page.chatId) ? page.turns.at(-1) : undefined;
  const s =
    turn?.state === "completed" && turn.sessionId === page.currentSessionId
      ? page.sessions.find((x) => x.id === turn.sessionId)
      : undefined;
  const r = s?.residency === "hot" ? s.capabilities?.rewind : undefined;
  return !!(r?.forkAt && (r.targets === "latestTurn" || r.forkLatest));
}

/** Row chrome shares the already visible transcript controls; details load on open. */
export function MessageActionsTrigger(
  props: Omit<
    ComponentProps<typeof AnswerMoreActions>,
    "trigger" | "onDismiss" | "menuId"
  >,
) {
  const menuId = useId();
  const [trigger, setTrigger] = useState<HTMLButtonElement | null>(null);
  const close = () => setTrigger(null);
  const ref = { current: trigger };
  const showMore = Boolean(
    props.turn || canForkAnswer(props.page, props.forkable),
  );
  const showUndo = Boolean(
    !props.turn && props.forkable && props.page.sessionSurface,
  );
  if (!showMore && !showUndo) return null;
  return (
    <>
      {showMore ? (
        <AnswerActionButton
          label={props.turn ? "Message actions" : "More actions"}
          aria-haspopup="menu"
          aria-expanded={!!trigger}
          aria-controls={trigger ? menuId : undefined}
          data-fork-trigger={props.forkable || undefined}
          onClick={(e) => setTrigger(trigger ? null : e.currentTarget)}
        >
          <Ellipsis size={14} aria-hidden="true" />
        </AnswerActionButton>
      ) : null}
      {showUndo ? (
        <ConversationView
          view="InlineUndoTurnAction"
          surface={props.page.sessionSurface}
          chatId={props.page.chatId}
        />
      ) : null}
      {trigger && showMore && (
        <ConversationPart
          part="AnswerMoreActions"
          {...props}
          trigger={ref}
          menuId={menuId}
          onDismiss={close}
          onLoadFailed={close}
          fallback={<ComposerMenuLoading triggerRef={ref} onDismiss={close} />}
        />
      )}
    </>
  );
}
