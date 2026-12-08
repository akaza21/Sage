import { invokeNative } from "./nativeInvoke";

export type LaunchMilestone = "first_paint" | "first_interactive";
export type CloseTraceStage =
  | "closeRequested"
  | "editorFlush"
  | "appearanceFlush"
  | "workspaceUnwatch"
  | "persistAndDestroy";
export type CloseTraceStatus = "start" | "end" | "error";

const withArg =
  <A, R = void>(cmd: string, key: string) =>
  (value: A): Promise<R> =>
    invokeNative<R>(cmd, { [key]: value });

export const markFrontendLaunchMilestone =
  /*#__PURE__*/ withArg<LaunchMilestone>(
    "mark_frontend_launch_milestone",
    "milestone",
  );
export const destroyCurrentWindow = /*#__PURE__*/ withArg<string>(
  "plugin:window|destroy",
  "label",
);
export const traceCloseStageNative = (
  stage: CloseTraceStage,
  status: CloseTraceStatus,
): Promise<void> => invokeNative<void>("trace_close_stage", { stage, status });
export const setWorkbenchLayoutNative = /*#__PURE__*/ withArg<unknown>(
  "set_workbench_layout",
  "layout",
);
export const getAgentRailViewNative = (): Promise<unknown> =>
  invokeNative<unknown>("agent_rail_view");
export const setAgentRailViewNative = /*#__PURE__*/ withArg<unknown>(
  "agent_rail_set_view",
  "view",
);
export const getAgentChatSplitNative = <T>(
  projectId: string,
): Promise<T | null> =>
  invokeNative<T | null>("get_agent_chat_split", { projectId });
export const setAgentChatSplitNative = /*#__PURE__*/ withArg<unknown>(
  "set_agent_chat_split",
  "record",
);
export const clearAgentChatSplitNative = /*#__PURE__*/ withArg<string>(
  "clear_agent_chat_split",
  "projectId",
);
export const recordLoadingTrace = (event: {
  surface: string;
  trigger: string;
  shownAt: number;
  visibleMs: number;
}): Promise<void> =>
  invokeNative<void>(
    "record_loading_trace",
    event as unknown as Record<string, unknown>,
  );
export const readTerminalClipboardText = (): Promise<string> =>
  invokeNative<string>("read_terminal_clipboard_text");
