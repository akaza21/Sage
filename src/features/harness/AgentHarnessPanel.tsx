import { useWorkbenchStore } from "../../app/store";
import { PickerLogo } from "../../ui/PickerLogo";
import { Settings } from "../../ui/leanIcons";
import {
  HarnessRefreshButton,
  MAX_LISTED,
  NotInstalledHarnesses,
  openHarnessSettings,
  useHarnessSignIn,
} from "../chat/ComposerHarnessMenuExtras";
import { harnessRowStatus } from "../chat/harnessAvailability";
import { harnessSignInStatus, type HarnessSignInState } from "./harnessSignIn";
// Styles live in harness-picker.css loaded with ComposerHarnessPicker in agent-workbench.

const SIGN_IN_LABELS: Partial<Record<HarnessSignInState, string>> = {
  checking: "checking sign-in…",
  signedIn: "signed in",
  signedOut: "not signed in",
  refused: "sign-in needed",
};

/**
 * The Agent rail's Harnesses panel: installed harnesses with availability
 * and sign-in, then not-installed ones with Install, then Refresh. It reads
 * the same catalog, status helpers and refresh as the composer's harness
 * menu. A row selects the harness for the new-chat draft when one is open;
 * otherwise, or when the harness cannot start, it opens Settings › Harnesses.
 */
export function AgentHarnessPanel() {
  const harnesses = useHarnessSignIn();
  const current = useWorkbenchStore((state) =>
    state.agentCenter === "draft" && state.newChatDraft
      ? state.newChatDraft.harnessId
      : state.selectedHarnessId,
  );
  const installed = harnesses
    .filter((harness) => harness.installState !== "notInstalled")
    .slice(0, MAX_LISTED);
  const choose = (harnessId: string, runnable: boolean) => {
    const state = useWorkbenchStore.getState();
    if (runnable && state.agentCenter === "draft" && state.newChatDraft)
      return void state.selectDraftHarness(harnessId);
    openHarnessSettings();
  };
  return (
    <div className="agent-harness-panel">
      <div role="group" aria-label="Installed">
        {installed.map((harness) => {
          const { status: rowStatus, disabledReason } =
            harnessRowStatus(harness);
          const account =
            harness.installState === "available"
              ? SIGN_IN_LABELS[harnessSignInStatus(harness.id).state]
              : undefined;
          const status = account ? `${rowStatus} · ${account}` : rowStatus;
          return (
            <button
              key={harness.id}
              type="button"
              className="agent-harness-panel__row"
              aria-current={harness.id === current || undefined}
              aria-label={`${harness.name} — ${status}`}
              onClick={() => choose(harness.id, !disabledReason)}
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
