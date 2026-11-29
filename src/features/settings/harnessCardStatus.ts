import type { HarnessDefinition } from "../../domain/harness";
import type { HarnessSignInState } from "../harness/harnessSignIn";
import type { HarnessDiscoveryPhase as Phase } from "../../app/harnessSlice";

export type HarnessBadge =
  | "ready"
  | "checking"
  | "available"
  | "signInNeeded"
  | "unavailable"
  | "notInstalled";

export const HARNESS_BADGE_LABEL: Record<HarnessBadge, string> = {
  ready: "Ready",
  checking: "Checking",
  available: "Available",
  signInNeeded: "Sign-in needed",
  unavailable: "Unavailable",
  notInstalled: "Not installed",
};

export interface HarnessCardStatus {
  badge: HarnessBadge;
  /** One line under the harness name: why it can't run, or its sign-in. */
  summary: string;
  /** Whether a terminal sign-in hint still helps: hidden once signed in. */
  showSignInHint: boolean;
}

const SIGN_IN_REQUIRED = "Sign-in required.";
const CHECKING: readonly [HarnessBadge, string] = [
  "available",
  "Checking sign-in...",
];

const DISCOVERY: Partial<Record<Phase, readonly [HarnessBadge, string]>> = {
  ready: ["ready", "Signed in; account models discovered."],
  signInRequired: ["signInNeeded", SIGN_IN_REQUIRED],
  consent: ["signInNeeded", SIGN_IN_REQUIRED],
  waiting: ["signInNeeded", "Waiting for sign-in."],
  checking: CHECKING,
};

const PROBE: Partial<
  Record<HarnessSignInState, readonly [HarnessBadge, string]>
> = {
  unsupported: ["available", "Sign-in status is not exposed by this harness."],
  signedIn: ["ready", "Signed in."],
  signedOut: ["signInNeeded", "Not signed in."],
  checking: CHECKING,
};

/**
 * Derives a card's badge from capability data only: the account-model
 * discovery phase for harnesses that expose it, the shared sign-in cache
 * for harnesses with a native status probe, and nothing otherwise.
 */
export function harnessCardStatus({
  harness,
  disabledReason,
  selected,
  phase,
  probe,
}: {
  harness: HarnessDefinition;
  disabledReason: string | undefined;
  selected: boolean;
  phase: Phase;
  /** The shared sign-in cache state; "unsupported" when no probe exists. */
  probe: HarnessSignInState;
}): HarnessCardStatus {
  if (harness.installState === "notInstalled")
    return {
      badge: "notInstalled",
      summary: "Install it, then choose Refresh discovery.",
      showSignInHint: false,
    };
  if (disabledReason)
    return {
      // Detection or an install in progress is not a fault: say so, undimmed.
      badge:
        harness.installState === "detecting" ||
        harness.installState === "installing"
          ? "checking"
          : "unavailable",
      summary: disabledReason,
      showSignInHint: false,
    };
  const [badge, summary] = (harness.accountModelDiscovery
    ? selected
      ? DISCOVERY[phase]
      : (["available", "Select this harness to check sign-in."] as const)
    : PROBE[probe]) ?? ["available", "Sign-in status unknown."];
  return { badge, summary, showSignInHint: badge !== "ready" };
}

/** Runnable harnesses first, then unavailable, then not installed; stable. */
export function harnessGroupRank(badge: HarnessBadge): number {
  return badge === "notInstalled" ? 2 : badge === "unavailable" ? 1 : 0;
}
