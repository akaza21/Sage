import type { HarnessDiscoveryPhase } from "../../app/harnessSlice";
import {
  harnessUnavailableReason,
  type HarnessDefinition,
} from "../../domain/harness";

/** The one-click ways out a blocked composer offers, in order. */
export type HarnessBlockAction =
  "switchHarness" | "addFolder" | "signIn" | "install" | "retry";

export interface HarnessBlock {
  text: string;
  actions: readonly HarnessBlockAction[];
}

/**
 * Why the chosen harness cannot take a prompt here, in plain words, from the
 * catalog, discovery and project data Sage already has; null when nothing
 * known blocks it. Reasons come from install state, discovery phase and the
 * failure's reported reason, never from the harness's name.
 */
export function harnessBlockReason({
  harness,
  phase,
  error,
  failureReason,
  projectHasFolder,
}: {
  harness: HarnessDefinition | null | undefined;
  phase: HarnessDiscoveryPhase;
  error: string | null;
  failureReason: string | null;
  projectHasFolder: boolean;
}): HarnessBlock | null {
  // With no harness at all, the picker explains; the composer stays quiet.
  if (!harness) return null;
  const { name } = harness;
  if (harness.installState === "notInstalled")
    return {
      text: `${name} isn't installed.`,
      actions: ["install", "switchHarness"],
    };
  if (harness.installState === "installing")
    return {
      text: `${name} is still installing.`,
      actions: ["switchHarness"],
    };
  if (
    harness.installState === "unavailable" ||
    (harness.transport === "acp" && !harness.bindingId)
  )
    return {
      text: harnessUnavailableReason(harness.unavailableReason, name),
      actions: ["switchHarness"],
    };
  if (phase === "signInRequired")
    return {
      text: `${name} isn't signed in.`,
      actions: ["signIn", "switchHarness"],
    };
  if (phase !== "error") return null;
  // The harness needs a project folder to run in and this one has none.
  if (failureReason === "capabilityUnavailable" && !projectHasFolder)
    return {
      text: `${name} needs a project folder to run in.`,
      actions: ["addFolder", "switchHarness"],
    };
  return {
    text: error ?? `${name} couldn't be checked.`,
    actions: ["retry", "switchHarness"],
  };
}
