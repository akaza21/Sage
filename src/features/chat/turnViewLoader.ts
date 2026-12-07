import type { ComponentType } from "react";
import type { AcpChatPage, TurnProjection } from "../../domain/acp";

/** A transcript turn as the chat presentation renders it. */
export type TurnView = ComponentType<{
  page: AcpChatPage;
  turn: TurnProjection;
  inherited?: boolean;
}>;

/** Bound by AcpChatProjection so fork history loads Turn without a cycle. */
export const turnViews: { load?: () => Promise<{ Turn: TurnView }> } = {};
