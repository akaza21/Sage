import {
  useRef,
  type ComponentProps,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";

import {
  approvalFocusInReach,
  approvalHold,
} from "../../harness-controls/approvalDecisions";
import { ToolKindIcon } from "../activity/ToolKindIcon";
import "./permission-prompt.css";

/** A follow-up request this soon after a decision never takes focus. */
const QUEUED_FOCUS_HOLD_MS = 300;

function arrivalFocusAllowed(
  itemId: string,
  card: HTMLElement | null,
  focused: boolean,
  canTakeFocus: () => boolean,
) {
  const held =
    approvalHold.denies.has(itemId) ||
    Date.now() - approvalHold.at < QUEUED_FOCUS_HOLD_MS;
  const pane = card?.closest(".chat-surface") ?? null;
  const inCard = card?.contains(document.activeElement);
  return (
    focused &&
    !held &&
    canTakeFocus() &&
    Boolean(inCard || approvalFocusInReach(pane))
  );
}

let cardsByRequest: Map<string, string> | undefined;

export function logCardArrival(
  item: { id: string; payload: { requestId: string } },
  card: HTMLElement | null,
) {
  if (!import.meta.env.DEV) return;
  cardsByRequest ??= new Map();
  const { requestId } = item.payload;
  const previous = cardsByRequest.get(requestId);
  const arrival =
    previous === undefined
      ? "new request"
      : previous === item.id
        ? "remount of the same request"
        : `same request re-projected (was item ${previous})`;
  cardsByRequest.delete(requestId);
  cardsByRequest.set(requestId, item.id);
  if (cardsByRequest.size > 32)
    cardsByRequest.delete(cardsByRequest.keys().next().value!);
  const live = [
    ...(card?.ownerDocument ?? document).querySelectorAll<HTMLElement>(
      "section.acp-permission-prompt[data-acp-item-id]",
    ),
  ].map((section) => section.dataset.acpItemId);
  const detail = { itemId: item.id, requestId, arrival, live };
  if (live.length > 1)
    console.warn("approval card: more than one card", detail);
  else console.info(`approval card: ${arrival}`, detail);
}

// A focused control of the previous request must not answer this one.
function parkFocus(card: HTMLElement | null) {
  if (card?.contains(document.activeElement)) card.focus();
}

export function runCardArrival(
  item: { id: string; payload: { requestId: string } },
  card: HTMLElement | null,
  focused: boolean,
  canTakeFocus: () => boolean,
  onDenyFailed: () => void,
  onFocus: () => void,
  onPark: () => void,
  skipIfInside = false,
) {
  approvalHold.denies.get(item.id)?.catch(onDenyFailed);
  logCardArrival(item, card);
  const active = document.activeElement;
  if (skipIfInside && active !== card && card?.contains(active)) return;
  if (arrivalFocusAllowed(item.id, card, focused, canTakeFocus)) {
    onFocus();
  } else {
    parkFocus(card);
    onPark();
  }
}

// Keys that began outside the card (a held Enter from the composer, a stray
// keyup) must never answer a request. Every repeat is swallowed unless
// `ownRepeats` lets a key pressed inside the card repeat, for editing.
export function useCardKeyGuard({ ownRepeats = false } = {}) {
  const pressed = useRef(new Set<string>());
  return {
    onKeyDownCapture(event: KeyboardEvent) {
      if (event.repeat && !(ownRepeats && pressed.current.has(event.key))) {
        event.preventDefault();
        event.stopPropagation();
        return;
      }
      pressed.current.add(event.key);
    },
    onKeyUpCapture(event: KeyboardEvent) {
      // A keyup without its keydown here (Space from the composer) is inert.
      if (!pressed.current.delete(event.key)) {
        event.preventDefault();
        event.stopPropagation();
      }
    },
  };
}

export function ApprovalCard({
  cardRef,
  className,
  collapsed,
  ariaLabel,
  itemId,
  keyGuard,
  onKeyDown,
  kind,
  headerIcon,
  title,
  count,
  headerExtra,
  headerEnd,
  children,
  failed,
  failedNoun,
  announcement,
  canSkip,
  pending,
  onSkip,
  submitLabel,
  submitDisabled,
  onSubmit,
  form,
}: {
  cardRef: RefObject<HTMLElement | null>;
  className?: string;
  collapsed?: boolean;
  ariaLabel: string;
  itemId: string;
  keyGuard: ReturnType<typeof useCardKeyGuard>;
  onKeyDown: (event: KeyboardEvent<HTMLElement>) => void;
  kind: ComponentProps<typeof ToolKindIcon>["kind"];
  headerIcon?: ReactNode;
  title: ReactNode;
  count: number;
  headerExtra?: ReactNode;
  headerEnd?: ReactNode;
  children: ReactNode;
  failed: boolean;
  failedNoun: string;
  announcement: string | null;
  canSkip: boolean;
  pending: boolean;
  onSkip: () => void;
  submitLabel: ReactNode;
  submitDisabled: boolean;
  onSubmit?: () => void;
  form?: string;
}) {
  return (
    <section
      ref={cardRef}
      tabIndex={-1}
      className={
        className
          ? `acp-permission-prompt ${className}`
          : "acp-permission-prompt"
      }
      data-collapsed={collapsed || undefined}
      role="group"
      aria-label={ariaLabel}
      data-acp-item-id={itemId}
      {...keyGuard}
      onKeyDown={onKeyDown}
    >
      <header className="acp-permission-prompt__kind">
        {headerIcon ?? <ToolKindIcon kind={kind} />}
        <p className="acp-permission-prompt__question">{title}</p>
        {headerExtra}
        {count > 1 ? <span>1 of {count}</span> : null}
        {headerEnd}
      </header>
      {children}
      {failed ? (
        <p className="acp-permission__error" role="alert">
          {`This ${failedNoun} could not be sent. Try again, or cancel the turn.`}
        </p>
      ) : null}
      <p className="sr-only" role="status">
        {announcement}
      </p>
      <div className="acp-permission-prompt__actions">
        {canSkip ? (
          <button
            className="button--compact"
            type="button"
            disabled={pending}
            onClick={onSkip}
          >
            Skip
          </button>
        ) : null}
        <button
          className="button--compact acp-permission-prompt__submit"
          type={form ? "submit" : "button"}
          form={form}
          disabled={submitDisabled}
          onClick={onSubmit}
        >
          {submitLabel}
        </button>
      </div>
    </section>
  );
}

// eslint-disable-next-line react-refresh/only-export-components -- shared approval card copy helper
export function approvalCardCopy(
  plan: boolean,
  browser: boolean,
  execute: boolean,
  writeIn: boolean,
) {
  const approve = "Approve plan";
  const keep = "Keep planning";
  return {
    ariaLabel: plan
      ? "Plan approval"
      : browser
        ? "Browser permission"
        : "Permission request",
    allowOnce: plan ? approve : "Allow once",
    allowAlways: plan
      ? `${approve} and accept edits`
      : execute
        ? "Allow similar commands"
        : "Always allow",
    scope: (label: string) =>
      plan ? label.replace(/^yes,\s*(?:and\s+)?/i, `${approve} and `) : label,
    deny: plan ? keep : "Deny",
    denyOption: plan ? keep : writeIn ? "No" : "Deny",
    placeholder: `(tell the agent ${plan ? "how to revise the plan" : "what to do instead"})`,
  };
}
