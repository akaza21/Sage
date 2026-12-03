import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { useHarnessSignIn } from "../chat/ComposerHarnessMenuExtras";
import { HarnessLoginAction } from "./HarnessSignInAction";
import type { ComposerStatusNoticeProps } from "../chat/ComposerStatusNotices";
import { lazyParts } from "../chat/lazyParts";
import type * as AuthPickerChunk from "./AcpAuthMethodPicker";
import type * as MenuChunk from "./HarnessSignInMenu";
import { harnessesNeedingSignIn, harnessSignInStatus } from "./harnessSignIn";
import { hydrateHarnessOnboardingDetails } from "./refreshHarnessDiscovery";

export { HarnessTurnFailureDetails as default } from "./HarnessTurnRecovery";
export { SignInRequiredMessage } from "../chat/HarnessSignInRequiredMessage";
export { ComposerHarnessMenuExtras } from "../chat/ComposerHarnessMenuExtras";
export { AgentHarnessPanel } from "./AgentHarnessPanel";

const MenuPart = lazyParts<typeof MenuChunk>(
  () => import("./HarnessSignInMenu"),
);
const AuthPickerPart = lazyParts<typeof AuthPickerChunk>(
  () => import("./AcpAuthMethodPicker"),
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
  const hydrated = useRef<string | null>(null);
  const { state: recoveryState, evidenceAt } = harnessSignInStatus(recoveryId);
  const awaitingFreshRead =
    receivedAt != null && (evidenceAt == null || evidenceAt <= receivedAt);
  const offered =
    recoveryState === "unsupported"
      ? harnesses.find((entry) => entry.id === recoveryId)
      : undefined;
  const methods = offered?.signIn?.offeredMethods;
  useEffect(() => {
    if (awaitingFreshRead || recoveryState !== "signedIn") {
      completed.current = null;
    } else if (completed.current !== scope) {
      completed.current = scope;
      onSignedIn();
    }
  }, [onSignedIn, recoveryState, scope, awaitingFreshRead]);
  useEffect(() => {
    if (
      recoveryState === "unsupported" &&
      offered?.bindingId &&
      !methods?.length &&
      hydrated.current !== scope
    ) {
      hydrated.current = scope;
      void hydrateHarnessOnboardingDetails().catch(() => {});
    }
  }, [methods?.length, offered?.bindingId, recoveryState, scope]);
  if (recoveryState === "unsupported") {
    const actionable = methods?.some(
      (method) => method.kind === "agent" || method.kind === "terminal",
    );
    return offered?.bindingId && actionable && methods ? (
      <AuthPickerPart
        part="AcpAuthMethodPicker"
        bindingId={offered.bindingId}
        harnessName={offered.name}
        methods={methods}
        onAuthenticated={onSignedIn}
        fallback={refusal}
      />
    ) : (
      refusal
    );
  }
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
