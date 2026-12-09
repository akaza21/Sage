export type WorkbenchSidebarWidth = {
  defaultWidth: number;
  minWidth: number;
  maxWidth: number;
};

/** The Agent icon rail; matches --agent-icon-rail-width in global.css. */
export const AGENT_ICON_RAIL_WIDTH = 48;

/** The chat and project panel beside the icon rail: 256 px by default,
 *  dragged up to 456 px. The one source of the panel's range. */
export const AGENT_SIDEBAR_PANEL_WIDTH: WorkbenchSidebarWidth = {
  defaultWidth: 256,
  minWidth: 256,
  maxWidth: 456,
};

/** Below this window width the panel hides itself; the toggle brings it back
 *  as an overlay above the chat. */
export const AGENT_SIDEBAR_AUTO_HIDE_BELOW = 800;

/** The icon rail plus the panel, as the Agent grid column measures it. */
export const AGENT_LEFT_RAIL_WIDTH: WorkbenchSidebarWidth = {
  defaultWidth: AGENT_ICON_RAIL_WIDTH + AGENT_SIDEBAR_PANEL_WIDTH.defaultWidth,
  minWidth: AGENT_ICON_RAIL_WIDTH + AGENT_SIDEBAR_PANEL_WIDTH.minWidth,
  maxWidth: AGENT_ICON_RAIL_WIDTH + AGENT_SIDEBAR_PANEL_WIDTH.maxWidth,
};

export const EDITOR_TOOL_RAIL_WIDTH: WorkbenchSidebarWidth = {
  defaultWidth: 272,
  minWidth: 200,
  maxWidth: 420,
};

export const EDITOR_ACTIVITY_BAR_WIDTH = 48;

export const AGENT_CHAT_MIN_WIDTH = 360;

const AGENT_SPLITTER_WIDTH = 8;
const AGENT_ARTIFACT_FLOOR_WIDTH = 160;

export const AGENT_ARTIFACT_WIDTH: WorkbenchSidebarWidth = {
  defaultWidth: 1046,
  minWidth: 280,
  maxWidth: 1200,
};

export type AgentDesktopSidebarWidths = {
  leftRailWidth: number;
  artifactWidth: number;
};

export type AgentDesktopSidebarPriority = "left" | "artifact";

function desktopSidebarBounds(viewportWidth: number) {
  const available = Math.max(
    0,
    Math.round(viewportWidth) - AGENT_CHAT_MIN_WIDTH - AGENT_SPLITTER_WIDTH * 2,
  );
  const maxForArtifact = available - AGENT_LEFT_RAIL_WIDTH.minWidth;
  const artifactMin = Math.min(
    AGENT_ARTIFACT_WIDTH.minWidth,
    Math.max(AGENT_ARTIFACT_FLOOR_WIDTH, maxForArtifact),
  );
  const artifactMax = Math.min(
    AGENT_ARTIFACT_WIDTH.maxWidth,
    Math.max(artifactMin, maxForArtifact),
  );
  const leftCap = available - artifactMin;
  return {
    available,
    artifact: {
      defaultWidth: Math.min(AGENT_ARTIFACT_WIDTH.defaultWidth, artifactMax),
      minWidth: artifactMin,
      maxWidth: artifactMax,
    },
    leftRail: {
      minWidth: AGENT_LEFT_RAIL_WIDTH.minWidth,
      defaultWidth: Math.min(AGENT_LEFT_RAIL_WIDTH.defaultWidth, leftCap),
      maxWidth: Math.min(AGENT_LEFT_RAIL_WIDTH.maxWidth, leftCap),
    },
  };
}

export const agentDesktopLeftRailWidth = (viewportWidth: number) =>
  desktopSidebarBounds(viewportWidth).leftRail;

export const agentDesktopArtifactWidth = (viewportWidth: number) =>
  desktopSidebarBounds(viewportWidth).artifact;

export function fitAgentDesktopSidebarWidths({
  viewportWidth,
  leftRailWidth,
  artifactWidth,
  prioritize,
}: AgentDesktopSidebarWidths & {
  viewportWidth: number;
  prioritize: AgentDesktopSidebarPriority;
}): AgentDesktopSidebarWidths {
  const { leftRail, artifact, available } = desktopSidebarBounds(viewportWidth);
  let left = clampWorkbenchSidebarWidth(leftRail, leftRailWidth);
  let right = clampWorkbenchSidebarWidth(artifact, artifactWidth);
  if (left + right > available) {
    if (prioritize === "left")
      right = clampWorkbenchSidebarWidth(artifact, available - left);
    else left = clampWorkbenchSidebarWidth(leftRail, available - right);
  }
  return { leftRailWidth: left, artifactWidth: right };
}

export function initialAgentDesktopSidebarWidths(
  viewportWidth: number,
): AgentDesktopSidebarWidths {
  return fitAgentDesktopSidebarWidths({
    viewportWidth,
    leftRailWidth: AGENT_LEFT_RAIL_WIDTH.defaultWidth,
    artifactWidth: Math.round(viewportWidth * 0.45),
    prioritize: "left",
  });
}

export const initialAgentLeftRailWidth = (viewportWidth: number) =>
  clampWorkbenchSidebarWidth(
    agentDesktopLeftRailWidth(viewportWidth),
    AGENT_LEFT_RAIL_WIDTH.defaultWidth,
  );

export const initialAgentArtifactWidth = (viewportWidth: number) =>
  clampWorkbenchSidebarWidth(
    agentDesktopArtifactWidth(viewportWidth),
    Math.round(viewportWidth * 0.45),
  );

type ResizeInput =
  | { pointerOffset: number }
  | { currentWidth?: number; key: string; shiftKey?: boolean };

export function resizeWorkbenchSidebar(
  width: WorkbenchSidebarWidth,
  input: ResizeInput,
): number {
  if ("pointerOffset" in input)
    return clampWorkbenchSidebarWidth(width, input.pointerOffset);
  if (input.key === "Home") return width.minWidth;
  if (input.key === "End") return width.maxWidth;
  const cur = clampWorkbenchSidebarWidth(
    width,
    input.currentWidth ?? width.defaultWidth,
  );
  const delta =
    (input.shiftKey ? 20 : 8) *
    (input.key === "ArrowLeft" ? -1 : input.key === "ArrowRight" ? 1 : 0);
  return delta ? clampWorkbenchSidebarWidth(width, cur + delta) : cur;
}

export function clampWorkbenchSidebarWidth(
  width: WorkbenchSidebarWidth,
  value: number,
): number {
  return Number.isFinite(value)
    ? Math.min(width.maxWidth, Math.max(width.minWidth, Math.round(value)))
    : width.defaultWidth;
}
