import { createContext } from "react";

export const AgentChatRuntimeContext = createContext<
  ((ids: readonly string[]) => void) | null
>(null);

/** The toolbar slot a lone chat's header renders into. A context, so the
 *  slot coming and going never re-renders the sleeping Agent body. */
export const AgentChatToolbarContext = createContext<HTMLElement | null>(null);
