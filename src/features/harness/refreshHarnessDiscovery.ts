import { useWorkbenchStore } from "../../app/store";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";

async function syncHarnessInventory(
  kind: "refreshHarnesses" | "listHarnesses",
): Promise<void> {
  const initialInventory = useWorkbenchStore.getState().harnesses;
  const inventory = await getWorkbenchPorts().agent[kind]();
  const current = useWorkbenchStore.getState();
  if (current.harnesses === initialInventory)
    await current.applyHarnessDiscovery(inventory);
}

/**
 * Asks the native side to discover harnesses again and applies the result,
 * unless a newer inventory (from discovery or another refresh) arrived while
 * this one ran. Settings and the composer's harness menu share it.
 */
export function refreshHarnessDiscovery(): Promise<void> {
  return syncHarnessInventory("refreshHarnesses");
}

/**
 * Hydrates onboarding-only metadata (resolved binary path, install command,
 * config dir env var) from the native catalog without re-probing disk.
 */
export function hydrateHarnessOnboardingDetails(): Promise<void> {
  return syncHarnessInventory("listHarnesses");
}
