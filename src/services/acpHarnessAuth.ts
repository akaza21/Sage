import { AcpDesktopError, invokeAcp } from "./acpDesktopCommand";
import { isOneOf, isRecord, safeMessage } from "./acpDesktopGuards";

export interface AuthenticateHarnessRequest {
  bindingId: string;
  methodId: string;
}

export interface AuthenticateHarnessResponse {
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
