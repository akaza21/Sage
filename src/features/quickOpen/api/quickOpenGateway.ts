import { invokeNative, isTauriRuntime } from "../../../ports/nativeInvoke";
import { registerWorkbenchSlots } from "../../../shared/state/workbenchSlots";

import {
  parseQuickOpenResponse,
  type QuickOpenInvoke,
  type QuickOpenRequest,
  type QuickOpenResponse,
} from "../quickOpenDomain";

function invokeDesktop(command: string, args: Record<string, unknown>) {
  if (!isTauriRuntime()) {
    return Promise.reject(
      new Error("Quick Open is available in the Sage desktop runtime."),
    );
  }
  return invokeNative(command, args);
}

let invoke: QuickOpenInvoke = invokeDesktop;

export function setQuickOpenInvoke(next: QuickOpenInvoke | null) {
  invoke = next ?? invokeDesktop;
  if (next) {
    registerWorkbenchSlots({ queryQuickOpen });
  }
}

export async function queryQuickOpen(
  request: QuickOpenRequest,
): Promise<QuickOpenResponse> {
  return parseQuickOpenResponse(await invoke("quick_open_query", { request }));
}
