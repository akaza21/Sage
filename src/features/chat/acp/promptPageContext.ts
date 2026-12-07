import { createContext } from "react";
import type { AcpChatPage } from "../../../domain/acp";

/** The page whose prompts the transcript renders, for their lazy actions. */
export const PromptPageContext = createContext<AcpChatPage | null>(null);
