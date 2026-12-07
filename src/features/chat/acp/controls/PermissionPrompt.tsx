import { useEffect, useRef, useState } from "react";

import type { AcpItem, PermissionDecision } from "../../../../domain/acp";
import {
  approvalHold,
  resolveApproval,
} from "../../harness-controls/approvalDecisions";
import { LazyFieldMic } from "../../../../ui/LazyFieldMic";
import {
  ApprovalCard,
  approvalCardCopy,
  runCardArrival,
  useCardKeyGuard,
} from "./approvalCard";
import { renderMarkdown } from "../turns/lazyMarkdown";
import { leavePlanAccess } from "../../harness-controls/usePlanAccess";

type PermissionProjectionItem = Extract<AcpItem, { kind: "permissionRequest" }>;

interface Choice {
  decision: PermissionDecision;
  label: string;
  scope?: string;
}

/** Options 1 to 4 answer to their digit keys. */
const DIGIT_KEYS = 4;

/**
 * The approval card above the composer: the request, then the harness's own
 * decisions as numbered options (the first preselected), Skip and Submit.
 * A reason with a refusal and "always allow" scopes appear only where the
 * request reports them.
 */
export function PermissionPrompt({
  items,
  focused = true,
  canTakeFocus = () => true,
}: {
  items: readonly PermissionProjectionItem[];
  focused?: boolean;
  canTakeFocus?: () => boolean;
  onCancelTurn?: () => void;
}) {
  const item = items[0];
  const optionsRef = useRef<HTMLDivElement>(null);
  const reasonRef = useRef<HTMLTextAreaElement>(null);
  // Held keys repeat only into the refusal's write-in, for editing.
  const keyGuard = useCardKeyGuard({
    ownRepeats: !!item?.payload.acceptsDenyReason,
  });
  const sectionRef = useRef<HTMLElement>(null);
  const [picked, setPicked] = useState(0);
  const [focusState, setFocusState] = useState<[string, boolean] | null>(null);
  /** The request in flight, or the one whose decision failed (negated). */
  const [sent, setSent] = useState<[string, boolean] | null>(null);
  const execute = item?.payload.category === "execute";
  /** A developer-mode card: CDP for this tab and site. */
  const developer = item?.payload.source === "browserDeveloper";
  /** A mode switch asks its own question; the text after it (a plan) is
   * what the person approves. */
  const switchMode = item?.payload.category === "switchMode";
  const [asked, ...rest] = switchMode
    ? (item?.payload.summary ?? "").split("\n\n")
    : [];
  const plan = rest.length > 0;
  const question = developer
    ? "Allow developer mode on this site?"
    : execute
      ? "Allow this command?"
      : plan
        ? asked
        : "Allow this action?";
  const detail = plan ? rest.join("\n\n") : item?.payload.summary;
  const option = (index: number) =>
    optionsRef.current?.querySelectorAll<HTMLButtonElement>("[role=radio]")[
      index
    ];
  useEffect(() => {
    if (!item) return;
    // A Deny pressed on the loading fallback carries into the card.
    const card = sectionRef.current;
    const first = option(0);
    runCardArrival(
      item,
      card,
      focused,
      canTakeFocus,
      () => setSent([item.id, false]),
      () => {
        // Developer mode is never one key away: focus rests on the card.
        (developer ? card : first)?.focus();
        setFocusState([item.id, document.activeElement === first]);
      },
      () => setFocusState([item.id, false]),
    );
    // Focus is decided once per request; later renders never steal it.
  }, [item?.id]); // eslint-disable-line react-hooks/exhaustive-deps -- focus is decided once per permission request id
  if (!item) return null;
  const initialFocus = focusState?.[0] === item.id ? focusState[1] : null;
  const { payload } = item;
  const browser = payload.source === "browser" || developer;
  const choices: Choice[] = [];
  const push = (decision: PermissionDecision, label: string, scope?: string) =>
    choices.push({ decision, label, scope });
  const offered = payload.offeredOptionKinds;
  const canDeny =
    browser ||
    !offered ||
    offered.includes("reject_once") ||
    offered.includes("reject_always");
  const writeIn = canDeny && !browser && !!payload.acceptsDenyReason;
  const copy = approvalCardCopy(plan, browser, execute, writeIn);
  for (const kind of developer
    ? ["developer"]
    : browser
      ? ["allow_once", "origin"]
      : new Set(payload.offeredOptionKinds)) {
    if (kind === "developer")
      push("allowDeveloperMode", "Allow developer mode");
    else if (kind === "allow_once") push("allowOnce", copy.allowOnce);
    else if (kind === "origin")
      push("allowForOriginSession", "Allow for this tab and origin");
    else if (kind === "allow_always" && !payload.alwaysAllowScopes?.length)
      push("allowAlways", copy.allowAlways);
  }
  for (const scope of browser ? [] : (payload.alwaysAllowScopes ?? []))
    push("allowAlways", copy.scope(scope.label), scope.id);
  const denyChoice: Choice = { decision: "deny", label: copy.deny };
  if (canDeny) push("deny", copy.denyOption);
  const current = Math.min(picked, choices.length - 1);
  const pending =
    sent?.[0] === item.id ? sent[1] : approvalHold.denies.has(item.id);
  const resolve = (choice: Choice | undefined) => {
    if (pending || !choice) return;
    approvalHold.at = Date.now();
    setSent([item.id, true]);
    const reason =
      choice.decision === "deny" && writeIn
        ? reasonRef.current?.value.trim()
        : undefined;
    void resolveApproval(item, choice.decision, {
      ...(reason ? { reason } : {}),
      ...(choice.scope ? { scope: choice.scope } : {}),
    }).then(
      () => {
        if (switchMode) void leavePlanAccess(item.sessionId, choice.decision);
      },
      () => setSent([item.id, false]),
    );
  };
  const pick = (index: number) => {
    setPicked(index);
    option(index)?.focus();
  };
  const Detail = execute || item.payload.category === "extension" ? "pre" : "p";
  return (
    <ApprovalCard
      cardRef={sectionRef}
      ariaLabel={copy.ariaLabel}
      itemId={item.id}
      keyGuard={keyGuard}
      onKeyDown={(event) => {
        const typing = event.target instanceof HTMLTextAreaElement;
        const digit = Number(event.key);
        if (event.key === "Escape" && canDeny) {
          event.preventDefault();
          resolve(denyChoice);
        } else if (
          event.key === "Enter" &&
          !event.shiftKey &&
          !developer &&
          // Skip and Submit answer Enter as their own click.
          !(
            event.target instanceof HTMLButtonElement &&
            event.target.getAttribute("role") !== "radio"
          )
        ) {
          event.preventDefault();
          resolve(choices[current]);
        } else if (
          !typing &&
          Number.isInteger(digit) &&
          digit >= 1 &&
          digit <= Math.min(DIGIT_KEYS, choices.length)
        ) {
          event.preventDefault();
          pick(digit - 1);
        } else if (
          !typing &&
          (event.key === "ArrowDown" || event.key === "ArrowUp")
        ) {
          event.preventDefault();
          const step = event.key === "ArrowDown" ? 1 : choices.length - 1;
          pick((current + step) % choices.length);
        }
      }}
      kind={browser ? "fetch" : (payload.category ?? "other")}
      title={question}
      count={items.length}
      headerExtra={
        developer ? (
          <b className="acp-permission-prompt__elevated">Elevated</b>
        ) : null
      }
      failed={Boolean(sent?.[0] === item.id && !sent[1])}
      failedNoun="decision"
      announcement={
        initialFocus === false ? `Approval needed: ${question}` : null
      }
      canSkip={canDeny}
      pending={pending}
      onSkip={() => resolve(denyChoice)}
      submitLabel={
        <>
          Submit <span aria-hidden="true">↵</span>
        </>
      }
      submitDisabled={pending || choices.length === 0}
      onSubmit={() => resolve(choices[current])}
    >
      {payload.reason ? (
        <p className="acp-permission-prompt__reason" title={payload.reason}>
          <span>Agent&apos;s reason:</span> {payload.reason}
        </p>
      ) : null}
      {detail ? (
        plan ? (
          <div className="acp-permission-prompt__detail acp-permission-prompt__detail--plan">
            {renderMarkdown(detail)}
          </div>
        ) : (
          <Detail className="acp-permission-prompt__detail">{detail}</Detail>
        )
      ) : null}
      {developer ? (
        <p className="acp-permission-prompt__risk">
          The agent gets allowlisted Chrome DevTools Protocol access to this
          tab. Scripts run as the signed-in user and can read data available to
          the page until you stop it, take over or leave the site. Only allow
          this for sites you trust.
        </p>
      ) : null}
      <div
        ref={optionsRef}
        className="acp-permission-prompt__options"
        role="radiogroup"
        aria-label="Decision"
      >
        {choices.map((choice, index) => (
          <button
            key={`${choice.decision}:${choice.scope ?? ""}`}
            type="button"
            role="radio"
            className="acp-permission-prompt__option"
            aria-checked={index === current}
            tabIndex={index === current ? 0 : -1}
            data-initial-focus={
              (index === 0 && initialFocus && index === current) || undefined
            }
            disabled={pending}
            onBlur={() => index === 0 && setFocusState(null)}
            onClick={() => setPicked(index)}
          >
            <kbd aria-hidden="true">{index + 1}</kbd>
            {choice.label}
          </button>
        ))}
      </div>
      {writeIn ? (
        // The refusal's reason: typing in it picks No.
        <div className="acp-permission-prompt__write-in-wrap">
          <textarea
            ref={reasonRef}
            className="acp-permission-prompt__write-in"
            aria-label="What the agent should do instead"
            placeholder={copy.placeholder}
            rows={1}
            maxLength={2000}
            disabled={pending}
            onFocus={() => setPicked(choices.length - 1)}
          />
          <LazyFieldMic
            text=""
            onTextChange={(next) => {
              if (reasonRef.current)
                reasonRef.current.value = next.slice(0, 2000);
              setPicked(choices.length - 1);
            }}
            scope={`perm-${item.id}`}
            suspended={pending}
            inputRef={reasonRef}
            maxBytes={2000}
          />
        </div>
      ) : null}
    </ApprovalCard>
  );
}
