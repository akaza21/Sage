import {
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
  type RefObject,
} from "react";
import { useWorkbenchStore } from "../../app/store";
import type {
  ProviderUsageSummary,
  QuotaWindowSummary,
} from "../../domain/acpUsage";
import { isTauriRuntime } from "../../ports/desktopRuntime";
import { acpProviderUsageDesktop } from "../../services/acpProviderUsageDesktop";
import { MenuPopover } from "../../ui/MenuPopover";
import { Laptop, RefreshCw } from "../../ui/leanIcons";
import {
  ensureHarnessSignInChecked,
  harnessSignInRevision,
  harnessSignInStatus,
  harnessSupportsSignIn,
  startHarnessSignIn,
  subscribeHarnessSignIn,
} from "../harness/harnessSignIn";
import { useAgentSettingsState } from "../settings/agentSettingsState";

const RING_CIRCUMFERENCE = 113.1;
const USAGE_EVENT_NAME = "sage:usage";
const PROVIDER_NAMES = {
  "claude-code": "Claude Code",
  codex: "Codex",
  antigravity: "Antigravity",
} as const;
const PROVIDER_IDS = Object.keys(PROVIDER_NAMES) as UsageProviderId[];
const SIGN_IN_BADGES: Record<string, string> = {
  signedIn: "Signed in",
  signedOut: "Signed out",
  checking: "Checking…",
  refused: "Sign-in needed",
};

function windowTitle({ label, windowMinutes }: QuotaWindowSummary) {
  const span =
    windowMinutes === 10_080
      ? label
        ? "weekly"
        : "Weekly"
      : windowMinutes % 1_440
        ? windowMinutes % 60
          ? `${windowMinutes}-minute`
          : `${windowMinutes / 60}-hour`
        : `${windowMinutes / 1_440}-day`;
  return `${label ? (/\b(\d+[hmd]|weekly|daily)\b/i.test(label) ? label : `${label} ${span}`) : span} limit`;
}

function resetText(resetAtMs: number) {
  const minutesUntilReset = Math.round((resetAtMs - Date.now()) / 6e4);
  if (minutesUntilReset <= 1) return "Resets soon";
  if (minutesUntilReset < 60) return `Resets in ${minutesUntilReset}m`;
  const resetDate = new Date(resetAtMs);
  const sameDay = resetDate.toDateString() === new Date().toDateString();
  const formatTime = (weekday?: "short") =>
    resetDate.toLocaleString(undefined, {
      weekday,
      hour: "numeric",
      minute: "2-digit",
    });
  return `Resets ${minutesUntilReset < 1440 && sameDay ? `in ${Math.floor(minutesUntilReset / 60)}h${minutesUntilReset % 60 ? ` ${minutesUntilReset % 60}m` : ""} (${formatTime()})` : formatTime(sameDay ? undefined : "short")}`;
}

export type UsageProviderId = keyof typeof PROVIDER_NAMES;

/** Focused quota and sign-in summary for Claude Code, Codex, and Antigravity. */
export function ProviderUsageRings({
  providerId,
  onClose,
}: {
  providerId?: UsageProviderId;
  onClose?: () => void;
}) {
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  useSyncExternalStore(subscribeHarnessSignIn, harnessSignInRevision);
  const [data, setData] = useState<ProviderUsageSummary | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const seqRef = useRef(0);
  const visibleIds = providerId
    ? [providerId]
    : PROVIDER_IDS.filter(
        (id) =>
          id !== "antigravity" ||
          harnesses.some((harness) => harness.id === id),
      );

  const runProbe = (refresh: boolean) => {
    ensureHarnessSignInChecked(PROVIDER_IDS);
    const requestSeq = ++seqRef.current;
    if (!isTauriRuntime()) return;
    void acpProviderUsageDesktop.read(refresh).then(
      (next) => {
        if (requestSeq !== seqRef.current) return;
        setData(next);
        setError(null);
        setBusy(false);
        dispatchEvent(new CustomEvent(USAGE_EVENT_NAME, { detail: next }));
      },
      (cause: unknown) => {
        if (requestSeq !== seqRef.current) return;
        setError((cause as Error)?.message ?? String(cause));
        setBusy(false);
      },
    );
  };

  useEffect(() => {
    const onUsage = (event: Event) => {
      const next = (event as CustomEvent<ProviderUsageSummary | null>).detail;
      if (next?.quotas) {
        setData(next);
        setError(null);
        setBusy(false);
      }
    };
    addEventListener(USAGE_EVENT_NAME, onUsage);
    runProbe(false);
    return () => {
      seqRef.current += 1;
      removeEventListener(USAGE_EVENT_NAME, onUsage);
    };
  }, []);

  return (
    <section className="ur-sec" aria-label="Provider usage">
      {error && <p className="composer__harness-error">{error}</p>}
      <div className="ur-list">
        {visibleIds.map((id) => {
          const harness = harnesses.find((item) => item.id === id);
          const providerName = harness?.name ?? PROVIDER_NAMES[id];
          const quota = data?.quotas.find(
            ({ harnessId }) =>
              harnessId === id || harnessId.startsWith(`${id}-`),
          );
          const signInState = harnessSignInStatus(id).state;
          const needsSignIn =
            signInState === "signedOut" || signInState === "refused";
          const canSignIn =
            harness?.installState === "available" && needsSignIn;
          const badge =
            (quota?.plan && `${quota.plan} plan`) ||
            (quota?.remainingCredits != null &&
              `${quota.remainingCredits} credits`) ||
            SIGN_IN_BADGES[signInState];
          return (
            <div key={id} className="ur-provider">
              <div className="ur-hd">
                <div className="ur-top">
                  <span className="ur-ttl">{providerName}</span>
                  {badge && (
                    <span className="ur-bdg" data-state={signInState}>
                      {badge}
                    </span>
                  )}
                </div>
                <div className="ur-hd-actions">
                  <button
                    type="button"
                    className="ur-ref"
                    aria-label={`Refresh ${providerName} usage`}
                    disabled={busy}
                    onClick={() => {
                      setError(null);
                      setBusy(isTauriRuntime());
                      runProbe(true);
                    }}
                  >
                    <RefreshCw size={12} aria-hidden />
                  </button>
                  <button
                    type="button"
                    className="ur-act"
                    onClick={() => {
                      if (canSignIn && harnessSupportsSignIn(id))
                        return void startHarnessSignIn(id);
                      onClose?.();
                      useAgentSettingsState.getState().open("Harnesses");
                    }}
                  >
                    {canSignIn ? "Sign in" : "Manage"}
                  </button>
                </div>
              </div>
              {quota?.windows.length ? (
                <ul className="ur-windows">
                  {quota.windows.map((window) => {
                    const usedPercent = Math.max(
                      0,
                      Math.min(100, Math.round(window.usedPercent)),
                    );
                    return (
                      <li
                        key={`${window.label}:${window.windowMinutes}`}
                        className="ur-card"
                      >
                        <div
                          className={`ur-ring ur-ring--sm ${usedPercent >= 85 ? "ur-bad" : usedPercent >= 60 ? "ur-warn" : "ur-ok"}`}
                        >
                          <svg
                            width={32}
                            height={32}
                            viewBox="0 0 44 44"
                            aria-hidden
                          >
                            <circle className="ur-trk" cx={22} cy={22} r={18} />
                            <circle
                              className="ur-fill"
                              cx={22}
                              cy={22}
                              r={18}
                              strokeDasharray={RING_CIRCUMFERENCE}
                              strokeDashoffset={
                                RING_CIRCUMFERENCE * (1 - usedPercent / 100)
                              }
                            />
                          </svg>
                        </div>
                        <div className="ur-meta">
                          <div className="ur-win-row">
                            <span className="ur-win-title">
                              {windowTitle(window)}
                            </span>
                            <span className="ur-win-left">{`${100 - usedPercent}% left`}</span>
                          </div>
                          {!!window.resetsAtMs && (
                            <span className="ur-sub">
                              {resetText(window.resetsAtMs)}
                            </span>
                          )}
                        </div>
                      </li>
                    );
                  })}
                </ul>
              ) : (
                <div className="ur-card">
                  <span className="ur-sub">
                    {harness && harness.installState !== "available"
                      ? "Not installed"
                      : needsSignIn
                        ? "Sign in to track usage"
                        : `Signed in · ${busy || !data ? "Checking usage…" : "Refresh to check usage"}`}
                  </span>
                </div>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}

function railPopover(
  popoverProps: {
    menuId?: string;
    triggerRef: RefObject<HTMLElement | null>;
    onClose: () => void;
  },
  ariaLabel: string,
  kind: string,
  body: ReactNode,
) {
  const popoverClass = `rail-${kind}-popover`;
  return (
    <MenuPopover
      open
      focusStrategy="none"
      id={popoverProps.menuId || popoverClass}
      triggerRef={popoverProps.triggerRef}
      ariaLabel={ariaLabel}
      className={`rail-popover ${popoverClass}`}
      positionAt={(element) => {
        const triggerRect =
          popoverProps.triggerRef.current!.getBoundingClientRect();
        return {
          left: triggerRect.right + 8,
          top: Math.max(
            8,
            triggerRect.bottom - element.getBoundingClientRect().height,
          ),
        };
      }}
      onDismiss={popoverProps.onClose}
    >
      {body}
    </MenuPopover>
  );
}

/** Rail footer popover displaying provider quotas & sign-in state. */
export function ProviderUsagePopover(props: {
  menuId?: string;
  providerId?: UsageProviderId;
  triggerRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  return railPopover(
    props,
    `${props.providerId ? PROVIDER_NAMES[props.providerId] : "Provider"} usage and sign-in`,
    "usage",
    <ProviderUsageRings
      providerId={props.providerId}
      onClose={props.onClose}
    />,
  );
}

/** Rail footer popover displaying the active local host name. */
export function LocalHostPopover(props: {
  menuId?: string;
  hostName: string;
  triggerRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  return railPopover(
    props,
    `${props.hostName} local host`,
    "host",
    <div className="rail-host-popover__card">
      <Laptop size={16} aria-hidden />
      <div className="rail-host-popover__meta">
        <strong className="rail-host-popover__name">{props.hostName}</strong>
        <span className="rail-host-popover__sub">
          Local · Sessions run on this machine
        </span>
      </div>
    </div>,
  );
}
