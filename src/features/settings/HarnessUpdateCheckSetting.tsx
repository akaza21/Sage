import { useEffect, useState } from "react";

import { errorMessage } from "../../domain/errors";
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
