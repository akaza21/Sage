import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { useHarnessSignIn } from "../chat/ComposerHarnessMenuExtras";
import { HarnessLoginAction } from "./HarnessSignInAction";
import type { ComposerStatusNoticeProps } from "../chat/ComposerStatusNotices";
import { lazyParts } from "../chat/lazyParts";
import type * as MenuChunk from "./HarnessSignInMenu";
import { harnessesNeedingSignIn, harnessSignInStatus } from "./harnessSignIn";

export { HarnessTurnFailureDetails as default } from "./HarnessTurnRecovery";
export { SignInRequiredMessage } from "../chat/HarnessSignInRequiredMessage";
export { ComposerHarnessMenuExtras } from "../chat/ComposerHarnessMenuExtras";
export { AgentHarnessPanel } from "./AgentHarnessPanel";

const MenuPart = lazyParts<typeof MenuChunk>(
  () => import("./HarnessSignInMenu"),
);

export function HarnessSignInRecovery({
  recovery,
  refusal,
}: {
  recovery: NonNullable<ComposerStatusNoticeProps["authRecovery"]>;
  refusal?: ReactNode;
}) {
  const harnesses = useHarnessSignIn(true);
  const { harnessId: recoveryId, scope, onSignedIn, receivedAt } = recovery;
  const completed = useRef<string | null>(null);
  const { state: recoveryState, evidenceAt: accountReadStartedAt } =
    harnessSignInStatus(recoveryId);
  const awaitingFreshRead =
    receivedAt != null &&
    (accountReadStartedAt == null || accountReadStartedAt <= receivedAt);
  useEffect(() => {
    if (
      awaitingFreshRead ||
      harnessSignInStatus(recoveryId).state !== "signedIn"
    ) {
      completed.current = null;
    } else if (completed.current !== scope) {
      completed.current = scope;
      onSignedIn();
    }
  }, [onSignedIn, recoveryId, recoveryState, scope, awaitingFreshRead]);
  if (recoveryState === "unsupported") return refusal;
  const harness =
    recoveryState !== "signedIn" || awaitingFreshRead
      ? harnesses.find((entry) => entry.id === recoveryId)
      : undefined;
  if (!harness) return null;
  return (
    <div className="acp-turn__sign-in" role="status">
      <span>
        {recoveryState !== "signedOut"
          ? `Recheck ${harness.name} sign-in`
          : `${harness.name} isn't signed in`}
      </span>
      <HarnessLoginAction key={harness.id} harness={harness} />
      <HarnessLoginAction
        key={`${harness.id}:${scope}`}
        harness={harness}
        check
      />
    </div>
  );
}

/** With `onShowHarnesses` this is the Agent rail's harness button: a green
 *  dot when no checked harness needs sign-in, amber with the sign-in menu
 *  when one does. */
export function HarnessAccountMenu({
  avatar,
  onShowHarnesses,
}: {
  avatar: ReactNode;
  onShowHarnesses?: () => void;
}) {
  useHarnessSignIn(true);
  const needsSignIn = harnessesNeedingSignIn();
  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const missing = needsSignIn.length > 0;
  if (!missing && open) setOpen(false);
  return (
    <>
      <button
        ref={missing ? triggerRef : undefined}
        type="button"
        className="account-avatar harness-account"
        aria-label={
          missing ? "Account: sign-in needed" : "Harnesses: signed in"
        }
        onClick={() => (missing ? setOpen((v) => !v) : onShowHarnesses?.())}
        {...(missing && {
          "aria-haspopup": "menu",
          "aria-expanded": open,
          "aria-controls": open ? menuId : undefined,
          onKeyDown: (event) => {
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault();
              setOpen(true);
            }
          },
        })}
      >
        {missing ? <span aria-hidden="true">{avatar}</span> : avatar}
        <span
          className={`harness-account__attention${missing ? "" : " harness-account__attention--ok"}`}
          {...(missing && {
            role: "img",
            "aria-label": "Harness sign-in needs attention",
          })}
        />
      </button>
      {missing && open ? (
        <MenuPart
          part="HarnessSignInMenu"
          menuId={menuId}
          triggerRef={triggerRef}
          onDismiss={() => setOpen(false)}
        >
          {needsSignIn.map((harness) => (
            <div key={harness.id} role="none">
              <HarnessLoginAction harness={harness} menuItem />
            </div>
          ))}
        </MenuPart>
      ) : null}
    </>
  );
}
