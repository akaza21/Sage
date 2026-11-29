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
  const { state: recoveryState, evidenceAt } = harnessSignInStatus(recoveryId);
  const awaitingFreshRead =
    receivedAt != null && (evidenceAt == null || evidenceAt <= receivedAt);
  useEffect(() => {
    if (awaitingFreshRead || recoveryState !== "signedIn") {
      completed.current = null;
    } else if (completed.current !== scope) {
      completed.current = scope;
      onSignedIn();
    }
  }, [onSignedIn, recoveryState, scope, awaitingFreshRead]);
  if (recoveryState === "unsupported") return refusal;
  const harness =
    recoveryState !== "signedIn" || awaitingFreshRead
      ? harnesses.find((entry) => entry.id === recoveryId)
      : undefined;
  return harness ? (
    <div className="acp-turn__sign-in" role="status">
      <span>
        {recoveryState !== "signedOut"
          ? `Recheck ${harness.name} sign-in`
          : `${harness.name} isn't signed in`}
      </span>
      <HarnessLoginAction harness={harness} />
      <HarnessLoginAction
        key={`${harness.id}:${scope}`}
        harness={harness}
        check
      />
    </div>
  ) : null;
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
        aria-haspopup={missing ? "menu" : undefined}
        aria-expanded={missing ? open : undefined}
        aria-controls={missing && open ? menuId : undefined}
        onKeyDown={
          missing
            ? (e) =>
                (e.key === "ArrowDown" || e.key === "ArrowUp") &&
                (e.preventDefault(), setOpen(true))
            : undefined
        }
      >
        <span aria-hidden={missing || undefined}>{avatar}</span>
        <span
          className={`harness-account__attention${missing ? "" : " harness-account__attention--ok"}`}
          role={missing ? "img" : undefined}
          aria-label={missing ? "Harness sign-in needs attention" : undefined}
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
