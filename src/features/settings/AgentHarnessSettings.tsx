import { useScopedAcpPage } from "../../app/acp/acpProjectionRegistry";
import { useAgentChatFocus } from "../../app/chat/agentChatOwner";
import { useEffect, useState, useSyncExternalStore } from "react";
import { useWorkbenchStore } from "../../app/store";
import { isTauriRuntime } from "../../ports/desktopRuntime";
import { errorMessage } from "../../domain/errors";
import { harnessAvailability } from "../../domain/harnessAvailability";
import { LazyHarnessNotice, type HarnessNoticePresentation } from "../chat";
import {
  ensureHarnessSignInChecked,
  harnessSignInRevision,
  harnessSignInStatus,
  subscribeHarnessSignIn,
} from "../harness";
import {
  hydrateHarnessOnboardingDetails,
  refreshHarnessDiscovery,
} from "../harness";
import { LazyModuleBoundary } from "../../ui/LazyModuleBoundary";
import { RefreshCw } from "../../ui/leanIcons";
import { HarnessCard } from "./HarnessCard";
import { harnessCardStatus, harnessGroupRank } from "./harnessCardStatus";
import { getHarnessOverrides, type HarnessOverride } from "./harnessOverrides";
import { HarnessUpdateCheckSetting } from "./HarnessUpdateCheckSetting";

const GROUPS = [
  "Available harnesses",
  "Unavailable harnesses",
  "Harnesses not installed",
] as const;

// The user-defined agent editor loads only when Harnesses is open, below
// the harness list, so it arrives without a loading notice.
const loadCustomAgentSettings = () => import("./CustomAgentSettings");

export function AgentHarnessSettings({
  presentation,
}: {
  presentation: HarnessNoticePresentation;
}) {
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  const selectedId = useWorkbenchStore((state) => state.selectedHarnessId);
  const phase = useWorkbenchStore((state) => state.harnessDiscoveryPhase);
  const transitioning = useWorkbenchStore(
    (state) => state.projectTransitioning,
  );
  const projectId = useWorkbenchStore((state) => state.project?.id);
  const [overrides, setOverrides] = useState<HarnessOverride[]>([]);
  useSyncExternalStore(subscribeHarnessSignIn, harnessSignInRevision);

  useEffect(() => {
    let active = true;
    if (isTauriRuntime())
      void hydrateHarnessOnboardingDetails().catch(() => {});
    void getHarnessOverrides()
      .then((list) => {
        if (active) setOverrides(list);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  // A new inventory (Refresh discovery) or window focus rechecks a signed-out
  // probe at once, so a terminal sign-in shows without waiting for the TTL.
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const ids = harnesses.slice(0, 32).map(({ id }) => id);
    const recheck = () => ensureHarnessSignInChecked(ids, true);
    recheck();
    window.addEventListener("focus", recheck);
    return () => window.removeEventListener("focus", recheck);
  }, [harnesses]);

  const [{ refreshing = false, error }, setRefreshState] = useState<{
    refreshing?: boolean;
    error?: string;
  }>({});

  async function refresh() {
    setRefreshState({ refreshing: true });
    try {
      await refreshHarnessDiscovery();
      setRefreshState({});
    } catch (cause) {
      setRefreshState({ error: errorMessage(cause) });
    }
  }

  const disabled =
    transitioning || refreshing || phase === "checking" || phase === "waiting";
  const overrideById = new Map(
    overrides.map((entry) => [entry.harnessId, entry]),
  );
  const cards = harnesses
    .slice(0, 32)
    // A Chat bound to a harness this build lacks keeps its name for that
    // Chat; it is not a harness on this computer, so Settings omits it.
    .filter(
      (harness) =>
        harness.unavailableReason !== "bindingMissing" &&
        (harness.source !== "development" ||
          import.meta.env.MODE === "test" ||
          import.meta.env.MODE === "ui-fixture"),
    )
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((harness) => {
      const availability = harnessAvailability(harness);
      const label =
        harness.installState === "available" &&
        availability.label !== "available"
          ? availability.label.replace(/^available — /, "")
          : null;
      return {
        harness,
        override: overrideById.get(harness.id),
        note: label ? label.charAt(0).toUpperCase() + label.slice(1) : null,
        status: harnessCardStatus({
          harness,
          disabledReason: availability.disabledReason,
          selected: harness.id === selectedId,
          phase,
          probe: harnessSignInStatus(harness.id).state,
        }),
      };
    });

  return (
    <>
      <p>
        Sage finds the harnesses installed on this computer. Install a harness
        outside Sage, then refresh discovery.
      </p>
      <div className="agent-settings__row harness-card__flex">
        <button
          className="button button--compact"
          type="button"
          disabled={disabled}
          onClick={() => void refresh()}
        >
          <RefreshCw size={14} aria-hidden="true" />
          {refreshing ? "Checking harnesses..." : "Refresh discovery"}
        </button>
        <HarnessUpdateCheckSetting />
      </div>
      {error ? <p role="alert">{error}</p> : null}
      {GROUPS.map((label, rank) => {
        const list = cards
          .filter((card) => harnessGroupRank(card.status.badge) === rank)
          .sort((a, b) => a.harness.name.localeCompare(b.harness.name));
        return list.length ? (
          <div
            key={label}
            className="harness-group"
            role="group"
            aria-label={label}
          >
            <p aria-hidden="true">{label}</p>
            {list.map(({ harness, override, status, note }) => (
              <HarnessCard
                key={harness.id}
                harness={harness}
                override={override}
                status={status}
                note={note}
                selected={harness.id === selectedId}
                disabled={disabled || !projectId}
                onSelect={() =>
                  void useWorkbenchStore.getState().selectHarness(harness.id)
                }
                onOverridesChange={setOverrides}
              />
            ))}
          </div>
        ) : null;
      })}
      {!harnesses.length ? <p role="status">No harnesses discovered.</p> : null}
      <LazyModuleBoundary
        label="Your ACP agents"
        fallback={null}
        load={loadCustomAgentSettings}
        render={(CustomAgentSettings) => <CustomAgentSettings />}
      />
      <LazyHarnessNotice presentation={presentation} />
      <HarnessDiagnostics />
    </>
  );
}

function HarnessDiagnostics() {
  const chatId = useAgentChatFocus();
  const projectId = useWorkbenchStore((s) => s.project?.id ?? null);
  const projectGeneration = useWorkbenchStore((s) => s.projectGeneration);
  const transitioning = useWorkbenchStore((s) => s.projectTransitioning);
  const harnesses = useWorkbenchStore((s) => s.harnesses);
  const page = useScopedAcpPage(chatId, projectId, projectGeneration);
  if (transitioning || !page || page.chatId !== chatId) return null;
  const session = page.sessions.find((e) => e.id === page.currentSessionId);
  const harness = harnesses.find((e) => e.bindingId === session?.bindingId);
  const notices =
    page.sessionNotices?.filter((n) => n.diagnostic && n.level !== "error") ??
    [];
  if (!harness || !notices.length) return null;
  return (
    <section aria-label={`${harness.name} diagnostics`}>
      <h3>{harness.name} diagnostics</h3>
      <ul>
        {notices.map((notice, index) => (
          <li key={index}>{notice.text}</li>
        ))}
      </ul>
    </section>
  );
}
