import { useEffect, useState } from "react";

import {
  browserPermissionResolve,
  browserPermissionStatus,
  browserSiteSettingReset,
  type BrowserPermissionKind,
  type BrowserPermissionSnapshot,
} from "../../ports/nativeBrowserPort";
import { isTauriRuntime } from "../../ports/nativeInvoke";
import { SettingsRow } from "../settings/SettingsRow";
import {
  browserErrorMessage,
  subscribeLatestBrowserTab,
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
  const [snapshot, setSnapshot] = useState<BrowserPermissionSnapshot | null>(
    null,
  );
  const [busy, setBusy] = useState<number | null>(null);
  const [revokeBusy, setRevokeBusy] = useState<string | null>(null);
  const [expanded, setExpanded] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    return subscribeLatestBrowserTab(
      "browser:permissions",
      tabId,
      setSnapshot,
      () => browserPermissionStatus(tabId),
      setError,
    );
  }, [tabId]);

  async function decide(id: number, allow: boolean) {
    setBusy(id);
    setError(null);
    try {
      await browserPermissionResolve(tabId, id, allow);
      setSnapshot((current) =>
        current
          ? {
              ...current,
              pending: current.pending.filter((item) => item.id !== id),
            }
          : current,
      );
    } catch (cause) {
      setError(browserErrorMessage(cause));
    } finally {
      setBusy(null);
    }
  }

  async function revoke(origin: string, kind: BrowserPermissionKind) {
    setRevokeBusy(`${origin}:${kind}`);
    setError(null);
    try {
      // Rust sends every tab's fresh snapshot once the reset is saved.
      await browserSiteSettingReset(origin, kind);
    } catch (cause) {
      setError(browserErrorMessage(cause));
    } finally {
      setRevokeBusy(null);
    }
  }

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
              disabled={busy !== null}
              onClick={() => void decide(prompt.id, false)}
            >
              Block {label}
            </button>
            <button
              type="button"
              disabled={busy !== null}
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
                        disabled={revokeBusy !== null}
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
      <SettingsRow
        title={title}
        description="Review and reset this tab's permissions. Reload to end revoked access."
      >
        <button
          type="button"
          className="button button--compact"
          aria-expanded={permissions}
          onClick={() => setPermissions(!permissions)}
        >
          Manage site permissions
        </button>
      </SettingsRow>
      {permissions ? <BrowserSitePermissions tabId={tabId} showEmpty /> : null}
    </div>
  );
}
