import { useEffect, useSyncExternalStore } from "react";
import { useWorkbenchStore } from "../../app/store";
import type { HarnessDefinition } from "../../domain/harness";
import { isTauriRuntime } from "../../ports/desktopRuntime";
import { PickerLogo } from "../../ui/PickerLogo";
import { Settings } from "../../ui/leanIcons";
import {
  HarnessRefreshButton,
  NotInstalledHarnesses,
} from "../chat/ComposerHarnessMenuExtras";
import { harnessRowStatus } from "../chat/harnessAvailability";
import { useAgentSettingsState } from "../settings/agentSettingsState";
import {
  ensureHarnessSignInChecked,
  harnessSignInRevision,
  harnessSignInStatus,
  subscribeHarnessSignIn,
  type HarnessSignInState,
} from "./harnessSignIn";
import "../../styles/harness-picker.css";

const MAX_LISTED = 32;
const SIGN_IN_LABELS: Partial<Record<HarnessSignInState, string>> = {
  checking: "checking sign-in…",
  signedIn: "signed in",
  signedOut: "not signed in",
  refused: "sign-in needed",
};

const openHarnessSettings = () =>
  useAgentSettingsState.getState().open("Harnesses");

/** What a harness row shows: availability, then sign-in when Sage reads it. */
function harnessPanelStatus(
  harness: HarnessDefinition,
  signIn: HarnessSignInState,
): string {
  const { status } = harnessRowStatus(harness);
  const account =
    harness.installState === "available" ? SIGN_IN_LABELS[signIn] : undefined;
  return account ? `${status} · ${account}` : status;
}

/**
 * The Agent rail's Harnesses panel: installed harnesses with availability
 * and sign-in, then not-installed ones with Install, then Refresh. It reads
 * the same catalog, status helpers and refresh as the composer's harness
 * menu. A row selects the harness for the new-chat draft when one is open;
 * otherwise, or when the harness cannot start, it opens Settings › Harnesses.
 */
export function AgentHarnessPanel() {
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const draftHarnessId = useWorkbenchStore((state) =>
    state.agentCenter === "draft" ? state.newChatDraft?.harnessId : undefined,
  );
  const selectedHarnessId = useWorkbenchStore(
    (state) => state.selectedHarnessId,
  );
  useSyncExternalStore(subscribeHarnessSignIn, harnessSignInRevision);
  useEffect(() => {
    if (isTauriRuntime())
      ensureHarnessSignInChecked(
        harnesses.slice(0, MAX_LISTED).map((harness) => harness.id),
      );
  }, [harnesses]);
  const current =
    draftHarnessId === undefined ? selectedHarnessId : draftHarnessId;
  const installed = harnesses
    .filter((harness) => harness.installState !== "notInstalled")
    .slice(0, MAX_LISTED);
  const choose = (harness: HarnessDefinition) => {
    const state = useWorkbenchStore.getState();
    if (
      !harnessRowStatus(harness).disabledReason &&
      state.agentCenter === "draft" &&
      state.newChatDraft
    )
      return void state.selectDraftHarness(harness.id);
    openHarnessSettings();
  };
  return (
    <div className="agent-harness-panel">
      <div role="group" aria-label="Installed">
        {installed.map((harness) => {
          const status = harnessPanelStatus(
            harness,
            harnessSignInStatus(harness.id).state,
          );
          return (
            <button
              key={harness.id}
              type="button"
              className="agent-harness-panel__row"
              aria-current={harness.id === current || undefined}
              aria-label={`${harness.name} — ${status}`}
              onClick={() => choose(harness)}
            >
              <PickerLogo icon={harness.brand ?? "generic"} />
              <span className="agent-harness-panel__name">{harness.name}</span>
              <span className="agent-harness-panel__status">{status}</span>
            </button>
          );
        })}
        {installed.length === 0 ? (
          <p className="project-empty-copy">No harness is installed yet.</p>
        ) : null}
      </div>
      <NotInstalledHarnesses harnesses={harnesses} />
      <HarnessRefreshButton />
      <button
        type="button"
        className="composer__harness-refresh"
        onClick={openHarnessSettings}
      >
        <Settings size={14} aria-hidden="true" />
        Harness settings
      </button>
    </div>
  );
}
