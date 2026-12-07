import { useEffect, useRef, type ReactNode } from "react";
import { useHarnessSignIn } from "./ComposerHarnessMenuExtras";
import { lazyParts } from "../../ui/lazyPartsFactory";
import type * as AuthPickerChunk from "./AcpAuthMethodPicker";
import { HarnessLoginAction } from "./HarnessSignInAction";
import { harnessSignInStatus } from "./harnessSignIn";
import { hydrateHarnessOnboardingDetails } from "./refreshHarnessDiscovery";

export interface HarnessAuthRecovery {
  harnessId: string;
  scope: string;
  receivedAt?: number | null;
  onSignedIn: () => void;
}

const AuthPickerPart = lazyParts<typeof AuthPickerChunk>(
  () => import("./AcpAuthMethodPicker"),
);

export function HarnessSignInRecovery({
  recovery,
  refusal,
}: {
  recovery: HarnessAuthRecovery;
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
