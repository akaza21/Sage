import { invokeNative } from "./nativeInvoke";

export type LaunchMilestone = "first_paint" | "first_interactive";

export function markFrontendLaunchMilestone(
  milestone: LaunchMilestone,
): Promise<void> {
  return invokeNative<void>("mark_frontend_launch_milestone", { milestone });
}

export function destroyCurrentWindow(label: string): Promise<void> {
  return invokeNative<void>("plugin:window|destroy", { label });
}

export type CloseTraceStage =
  | "closeRequested"
  | "editorFlush"
  | "appearanceFlush"
  | "workspaceUnwatch"
  | "persistAndDestroy";
export type CloseTraceStatus = "start" | "end" | "error";

export function traceCloseStageNative(
  stage: CloseTraceStage,
  status: CloseTraceStatus,
): Promise<void> {
  return invokeNative<void>("trace_close_stage", { stage, status });
}

export function setWorkbenchLayoutNative(layout: unknown): Promise<void> {
  return invokeNative<void>("set_workbench_layout", { layout });
}

export function getAgentRailViewNative(): Promise<unknown> {
  return invokeNative<unknown>("agent_rail_view");
}

export function setAgentRailViewNative(view: unknown): Promise<void> {
  return invokeNative<void>("agent_rail_set_view", { view });
}

export function getAgentChatSplitNative<T>(
  projectId: string,
): Promise<T | null> {
  return invokeNative<T | null>("get_agent_chat_split", { projectId });
}

export function setAgentChatSplitNative(record: unknown): Promise<void> {
  return invokeNative<void>("set_agent_chat_split", { record });
}

export function clearAgentChatSplitNative(projectId: string): Promise<void> {
  return invokeNative<void>("clear_agent_chat_split", { projectId });
}

export function listDelegatedSubthreadsNative<T>(
  projectId: string,
): Promise<T[]> {
  return invokeNative<T[]>("list_delegated_subthreads_command", {
    request: { projectId },
  });
}

export function openDelegatedSubthreadNative(
  projectId: string,
  childChatId: string,
): Promise<void> {
  return invokeNative<void>("open_delegated_subthread_command", {
    request: { projectId, childChatId },
  });
}

export function cancelDelegatedSubthreadNative(
  projectId: string,
  childChatId: string,
): Promise<void> {
  return invokeNative<void>("cancel_delegated_subthread_command", {
    request: { projectId, childChatId },
  });
}

export function readTerminalClipboardText(): Promise<string> {
  return invokeNative<string>("read_terminal_clipboard_text");
}
