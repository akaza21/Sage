import {
  dispatchApplyHarnessDiscovery,
  readWorkbenchNavigationSnapshot,
} from "../../app/workbenchReads";
import { getWorkbenchPorts } from "../../ports/workbenchRuntime";
import { AcpDesktopError, invokeAcp } from "../../services/acpDesktopCommand";
import {
  isOneOf,
  isRecord,
  safeMessage,
} from "../../services/acpDesktopGuards";

async function syncHarnessInventory(
  kind: "refreshHarnesses" | "listHarnesses",
): Promise<void> {
  const initialInventory = readWorkbenchNavigationSnapshot().harnesses;
  const inventory = await getWorkbenchPorts().agent[kind]();
  if (readWorkbenchNavigationSnapshot().harnesses === initialInventory)
    await dispatchApplyHarnessDiscovery(inventory);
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

interface AuthenticateHarnessRequest {
  bindingId: string;
  methodId: string;
}

interface AuthenticateHarnessResponse {
  status: "authenticated" | "terminalLaunched" | "terminalRequired";
  message?: string;
}

export async function authenticateHarness(
  request: AuthenticateHarnessRequest,
): Promise<AuthenticateHarnessResponse> {
  const value = await invokeAcp<unknown, AuthenticateHarnessRequest>(
    "authenticate_acp_harness",
    request,
  );
  if (
    !isRecord(value) ||
    !isOneOf(value.status, [
      "authenticated",
      "terminalLaunched",
      "terminalRequired",
    ] as const)
  ) {
    throw new AcpDesktopError({
      kind: "internal",
      message: "ACP authentication returned an invalid response.",
    });
  }
  const message =
    value.message === undefined || value.message === null
      ? undefined
      : (safeMessage(value.message) ?? undefined);
  return message ? { status: value.status, message } : { status: value.status };
}
