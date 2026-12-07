import type { SessionStatus } from "../../../domain/workbench";
import { currentLocalBranchName } from "../../../domain/gitBranch";

const MAX_SESSION_RAIL_GIT_CHARS = 24;

export function sessionRailGitLabel(branch: string | null | undefined): string {
  const name = currentLocalBranchName(branch);
  if (!name) {
    return "";
  }
  return name.length <= MAX_SESSION_RAIL_GIT_CHARS
    ? name
    : `${name.slice(0, MAX_SESSION_RAIL_GIT_CHARS - 1)}…`;
}

/** What a chat's latest turn waits on the user for. */
export type RailAttention = "approval" | "input" | "signIn";

/** The pill of a chat waiting on the user; a mounted chat's own approval counts. */
export function sessionRailPill(mounted: boolean, attention?: RailAttention) {
  return attention === "input"
    ? "Needs input"
    : mounted || attention === "approval"
      ? "Awaiting approval"
      : "";
}

export function sessionRailStatusLabel(
  status: SessionStatus | undefined,
  attention?: RailAttention,
): string {
  if (status === "failed" && attention === "signIn") return "Sign in";
  switch (status) {
    case "working":
      return "Working…";
    case "waiting":
      return "Waiting";
    case "recovering":
      return "Recovering";
    case "failed":
      return "Failed";
    case "complete":
      return "Done";
    default:
      return "";
  }
}

export function sessionRailLive(status: SessionStatus | undefined): boolean {
  return (
    status === "working" || status === "waiting" || status === "recovering"
  );
}

export function sessionRailFinished(status: SessionStatus | undefined) {
  return status === "complete" || status === "failed";
}

export function sessionRailUnreadVisible(input: {
  focused: boolean;
  status: SessionStatus | undefined;
  finishedAt?: number;
  readThrough: number | undefined;
}): boolean {
  if (input.focused) return false;
  if (sessionRailLive(input.status)) return true;
  if (!sessionRailFinished(input.status)) return false;
  return (
    input.readThrough === undefined ||
    (input.finishedAt ?? 0) > input.readThrough
  );
}
