import { invokeNative } from "./nativeInvoke";

export interface DelegatedSubthreadSummary {
  childChatId: string;
  projectId: string;
  parentChatId: string;
  rootChatId: string;
  title: string;
  role: string;
  depth: number;
  bindingId: string | null;
  modelId: string | null;
  accessMode: string;
  workspaceMode: string;
  status: string;
  turnCount: number;
  changedFilesCount: number;
  needsApproval: boolean;
  needsInput: boolean;
  createdAt: number;
  updatedAt: number;
}

const subthread =
  <R>(cmd: string) =>
  (projectId: string, childChatId: string): Promise<R> =>
    invokeNative<R>(cmd, { request: { projectId, childChatId } });

export function listDelegatedSubthreadsNative<T = DelegatedSubthreadSummary>(
  projectId: string,
): Promise<T[]> {
  return invokeNative<T[]>("list_delegated_subthreads_command", {
    request: { projectId },
  });
}

export const openDelegatedSubthreadNative = /*#__PURE__*/ subthread<void>(
  "open_delegated_subthread_command",
);

export const cancelDelegatedSubthreadNative = /*#__PURE__*/ subthread<void>(
  "cancel_delegated_subthread_command",
);

export function statusTone(item: DelegatedSubthreadSummary): string {
  if (item.needsApproval || item.needsInput) return "attention";
  if (item.status === "working") return "working";
  if (item.status === "completed") return "completed";
  if (item.status === "failed") return "failed";
  return "idle";
}

export function statusLabel(item: DelegatedSubthreadSummary): string {
  if (item.needsApproval) return "Needs approval";
  if (item.needsInput) return "Needs input";
  if (item.status === "working") return "Working";
  if (item.status === "completed") return "Done";
  if (item.status === "failed") return "Failed";
  if (item.status === "cancelled") return "Cancelled";
  return "Idle";
}
