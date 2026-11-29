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
import { CommandPanelPart } from "../chat/lazyParts";
import { harnessRowStatus } from "../chat/harnessAvailability";
import { harnessSignInStatus, type HarnessSignInState } from "./harnessSignIn";
// Styles live in harness-picker.css loaded with ComposerHarnessPicker in agent-workbench.

const SIGN_IN_LABELS: Partial<Record<HarnessSignInState, string>> = {
  checking: "checking sign-in…",
  signedIn: "signed in",
  signedOut: "not signed in",
  refused: "sign-in needed",
};

/** Agent rail Harnesses panel: availability, sign-in, durable usage rings, and settings link. */
export function AgentHarnessPanel() {
  const harnesses = useHarnessSignIn();
  const current = useWorkbenchStore((s) =>
    s.agentCenter === "draft" && s.newChatDraft
      ? s.newChatDraft.harnessId
      : s.selectedHarnessId,
  );
  const installed = harnesses
    .filter((h) => h.installState !== "notInstalled")
    .slice(0, MAX_LISTED);
  return (
    <div className="agent-harness-panel">
      <div role="group" aria-label="Installed">
        {installed.map((h) => {
          const row = harnessRowStatus(h);
          const account =
            h.installState === "available"
              ? SIGN_IN_LABELS[harnessSignInStatus(h.id).state]
              : undefined;
          const status = account ? `${row.status} · ${account}` : row.status;
          return (
            <button
              key={h.id}
              type="button"
              className="agent-harness-panel__row"
              aria-current={h.id === current || undefined}
              aria-label={`${h.name} — ${status}`}
              onClick={() => {
                const s = useWorkbenchStore.getState();
                if (
                  !row.disabledReason &&
                  s.agentCenter === "draft" &&
                  s.newChatDraft
                )
                  s.selectDraftHarness(h.id);
                else openHarnessSettings();
              }}
            >
              <PickerLogo icon={h.brand ?? "generic"} />
              <span className="agent-harness-panel__name">{h.name}</span>
              <span className="agent-harness-panel__status">{status}</span>
            </button>
          );
        })}
        {!installed.length && (
          <p className="project-empty-copy">No harness is installed yet.</p>
        )}
      </div>
      <NotInstalledHarnesses harnesses={harnesses} />
      <CommandPanelPart part="ProviderUsageRings" />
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
