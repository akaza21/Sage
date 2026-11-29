import { useEffect, useState } from "react";

import { errorMessage } from "../../domain/errors";
import type { HarnessDefinition } from "../../domain/harness";
import {
  harnessSetUpdateCheck,
  harnessUpdateCheck,
} from "../../ports/nativeHarnessUpdateCheckPort";

/** Compact npm update-check toggle in the Harnesses toolbar. */
export function HarnessUpdateCheckSetting() {
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = (work: Promise<boolean>, active = () => true) =>
    work
      .then((value) => active() && setEnabled(value))
      .catch((cause) => active() && setError(errorMessage(cause)));
  useEffect(() => {
    let current = true;
    void run(harnessUpdateCheck(), () => current);
    return () => {
      current = false;
    };
  }, []);
  const change = (next: boolean) => {
    setSaving(true);
    setError(null);
    void run(harnessSetUpdateCheck(next)).finally(() => setSaving(false));
  };
  return (
    <>
      <label
        className="agent-settings__row"
        title="Check npm for new harness versions at startup and refresh (at most every 6 hours)."
      >
        <span>Check for updates</span>
        <input
          className="switch"
          type="checkbox"
          role="switch"
          aria-label="Check npm for new harness versions"
          checked={enabled ?? false}
          disabled={enabled === null || saving}
          onChange={(event) => change(event.target.checked)}
        />
      </label>
      {error ? <p role="alert">{error}</p> : null}
    </>
  );
}

/** Installed, Sage runs and Latest, why they differ, and what an update adds. */
export function HarnessVersionDetails({
  harness,
}: {
  harness: HarnessDefinition;
}) {
  const { name, version, update } = harness;
  if (!version) return null;
  const available = harness.installState === "available";
  return (
    <>
      <p>
        Installed {version} · Sage runs {available ? version : "nothing yet"} ·
        Latest {harness.latestVersion ?? "not checked"}
      </p>
      {update ? (
        <>
          <p>
            Update available: {version} → {update.latestVersion}. Run{" "}
            <code>{update.command}</code> in a terminal, then choose Refresh
            discovery.
          </p>
          {update.unlocks?.length ? (
            <>
              <p>Updating adds:</p>
              <ul aria-label={`${name} ${update.latestVersion} adds`}>
                {update.unlocks.slice(0, 16).map((command) => (
                  <li key={command}>
                    <code>/{command}</code>
                  </li>
                ))}
              </ul>
            </>
          ) : null}
        </>
      ) : null}
    </>
  );
}
