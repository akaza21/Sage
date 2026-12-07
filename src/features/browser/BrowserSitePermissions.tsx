import { useEffect, useState } from "react";

import {
  browserPermissionResolve,
  browserPermissionStatus,
  browserSiteSettingReset,
  type BrowserPermissionKind,
  type BrowserPermissionSnapshot,
} from "../../ports/nativeBrowserPort";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import {
  browserErrorMessage,
  subscribeLatestBrowserTab,
  useTabError,
} from "./browserTabEvents";

const labels: Record<BrowserPermissionKind, string> = {
  camera: "camera",
  microphone: "microphone",
  geolocation: "location",
  notifications: "notifications",
  clipboardRead: "clipboard",
};

export function BrowserSitePermissions({
  tabId,
  showEmpty = false,
}: {
  tabId: string;
  showEmpty?: boolean;
}) {
  const [reported, setSnapshot] = useState<BrowserPermissionSnapshot | null>(
    null,
  );
  const [busy, setBusy] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [error, setError] = useTabError(tabId);
  const snapshot = reported?.tabId === tabId ? reported : null;

  useEffect(() => {
    if (!isTauriRuntime()) return;
    return subscribeLatestBrowserTab(
      "browser:permissions",
      tabId,
      (next) => {
        setError(null);
        setSnapshot(next);
      },
      () => browserPermissionStatus(tabId),
      setError,
    );
  }, [tabId, setError]);

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (cause) {
      setError(browserErrorMessage(cause));
    } finally {
      setBusy(false);
    }
  }

  const decide = (id: number, allow: boolean) =>
    run(async () => {
      await browserPermissionResolve(tabId, id, allow);
      setSnapshot((current) =>
        current
          ? {
              ...current,
              pending: current.pending.filter((item) => item.id !== id),
            }
          : current,
      );
    });

  // Rust sends every tab's fresh snapshot once the reset is saved.
  const revoke = (origin: string, kind: BrowserPermissionKind) =>
    run(() => browserSiteSettingReset(origin, kind).then(() => undefined));

  if (
    !showEmpty &&
    !snapshot?.staleAccess &&
    !snapshot?.pending.length &&
    !snapshot?.decisions.length &&
    !error
  )
    return null;
  return (
    <aside className="browser-site-permissions" aria-label="Site permissions">
      {snapshot?.pending.map((prompt) => {
        const label = labels[prompt.kind];
        return (
          <div className="browser-site-permissions__prompt" key={prompt.id}>
            <span>
              {prompt.origin} wants to use your {label}.
            </span>
            <button
              type="button"
              disabled={busy}
              onClick={() => void decide(prompt.id, false)}
            >
              Block {label}
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => void decide(prompt.id, true)}
            >
              Allow {label}
            </button>
          </div>
        );
      })}
      {snapshot?.decisions.length ? (
        <>
          <button
            type="button"
            aria-expanded={expanded}
            onClick={() => setExpanded((value) => !value)}
          >
            Site permissions
          </button>
          {expanded || showEmpty ? (
            <>
              <p>Saved for this site. Revoking an Allow reloads the site.</p>
              <ul>
                {snapshot.decisions.map((decision) => {
                  const label = labels[decision.kind];
                  return (
                    <li key={`${decision.origin}:${decision.kind}`}>
                      <span>
                        {decision.origin} — {label}:{" "}
                        {decision.decision === "allow" ? "Allowed" : "Blocked"}
                      </span>
                      <button
                        type="button"
                        aria-label={`Revoke ${label} for ${decision.origin}`}
                        disabled={busy}
                        onClick={() =>
                          void revoke(decision.origin, decision.kind)
                        }
                      >
                        Revoke
                      </button>
                    </li>
                  );
                })}
              </ul>
            </>
          ) : null}
        </>
      ) : showEmpty ? (
        <p>No site permissions saved for this tab.</p>
      ) : null}
      {snapshot?.staleAccess ? (
        <p role="alert">Reload this page to end revoked access.</p>
      ) : null}
      {error ? <p role="alert">{error}</p> : null}
    </aside>
  );
}

export function LiveTabSitePermissions({
  tabId,
  title,
  open,
}: {
  tabId: string;
  title: string;
  open: boolean;
}) {
  const [permissions, setPermissions] = useState(open);
  return (
    <div className="agent-settings__card">
      <div className="agent-settings__row">
        <div className="agent-settings__copy">
          <strong>{title}</strong>
          <p>
            Review and reset this tab&apos;s permissions. Reload to end revoked
            access.
          </p>
        </div>
        <div className="agent-settings__control">
          <button
            type="button"
            className="button button--compact"
            aria-expanded={permissions}
            onClick={() => setPermissions(!permissions)}
          >
            Manage site permissions
          </button>
        </div>
      </div>
      {permissions ? <BrowserSitePermissions tabId={tabId} showEmpty /> : null}
    </div>
  );
}
