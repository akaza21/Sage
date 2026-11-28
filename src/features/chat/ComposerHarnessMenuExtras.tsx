import { useState } from "react";
import { useWorkbenchStore } from "../../app/store";
import { errorMessage } from "../../domain/errors";
import type { HarnessDefinition } from "../../domain/harness";
import { PickerLogo } from "../../ui/PickerLogo";
import { RefreshCw } from "../../ui/leanIcons";
import { refreshHarnessDiscovery } from "../harness/refreshHarnessDiscovery";
import { useAgentSettingsState } from "../settings/agentSettingsState";
import { notInstalledHarnesses } from "./harnessAvailability";

const openHarnessSettings = () =>
  useAgentSettingsState.getState().open("Harnesses");

/** Harnesses discovery knows but this computer lacks, each with Install
 * (Settings' harness page, where installing is explained). */
export function NotInstalledHarnesses({
  harnesses,
}: {
  harnesses: readonly HarnessDefinition[];
}) {
  const missing = notInstalledHarnesses(harnesses);
  return missing.length > 0 ? (
    <div role="group" aria-label="Not installed">
      <p className="composer__harness-group-label" aria-hidden="true">
        Not installed
      </p>
      {missing.map((harness) => (
        <div className="composer__harness-missing" key={harness.id}>
          <PickerLogo icon={harness.brand ?? "generic"} />
          <span>{harness.name}</span>
          <button
            type="button"
            className="composer__harness-install"
            aria-label={`Install ${harness.name}`}
            onClick={openHarnessSettings}
          >
            Install
          </button>
        </div>
      ))}
    </div>
  ) : null;
}

/** The same discovery refresh Settings runs, with its own pending state. */
export function HarnessRefreshButton({
  disabled = false,
}: {
  disabled?: boolean;
}) {
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const refresh = async () => {
    setRefreshing(true);
    setError(null);
    try {
      await refreshHarnessDiscovery();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setRefreshing(false);
    }
  };
  return (
    <>
      <button
        type="button"
        className="composer__harness-refresh"
        disabled={disabled || refreshing}
        onClick={() => void refresh()}
      >
        <RefreshCw size={14} aria-hidden="true" />
        {refreshing ? "Checking harnesses…" : "Refresh harnesses"}
      </button>
      {error ? (
        <p className="composer__harness-error" role="alert">
          {error}
        </p>
      ) : null}
    </>
  );
}

/** The harness menu's tail: not-installed harnesses, then Refresh. */
export function ComposerHarnessMenuExtras({
  disabled = false,
}: {
  disabled?: boolean;
}) {
  const harnesses = useWorkbenchStore((state) => state.harnesses);
  return (
    <div className="composer__harness-extras">
      <NotInstalledHarnesses harnesses={harnesses} />
      <HarnessRefreshButton disabled={disabled} />
    </div>
  );
}
