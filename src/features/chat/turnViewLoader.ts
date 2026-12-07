import type { ComponentType } from "react";
import type { AcpChatPage, TurnProjection } from "../../domain/acp";

/** A transcript turn as the chat presentation renders it. */
export type TurnView = ComponentType<{
  page: AcpChatPage;
  turn: TurnProjection;
  inherited?: boolean;
}>;

/**
 * How the chat presentation chunk loads, bound by the chat projection as it
 * loads, so fork history renders inherited turns without importing that
 * chunk. Its caller's loader boundary reports a call before then as a failed
 * load.
 */
export const turnViews: { load?: () => Promise<{ Turn: TurnView }> } = {};
