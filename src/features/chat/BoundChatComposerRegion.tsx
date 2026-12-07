import { useCallback, type FormEvent } from "react";
import { ChatComposerRegion } from "./ChatComposerRegion";
import type { ChatComposerRegionProps } from "./chatComposerRegionProps";
import { SESSION_PROMPT_REFUSAL, sizeReason } from "./composerDisabledReason";
import { usePreloadComposerChunks } from "./composerLazyParts";
import { useBoundComposerText } from "./useBoundChatComposer";

export interface ComposerSizingInputs {
  accessReason: string | null;
  baseSendBlocked: boolean;
  fallbackReason: string | null;
  sessionRefusesPrompts: boolean;
}

export function BoundChatComposerRegion({
  chatId,
  sizing,
  onSubmitText,
  ...props
}: Omit<
  ChatComposerRegionProps,
  | "text"
  | "sendBlocked"
  | "disabledReason"
  | "sessionPromptUnavailable"
  | "onSubmit"
> & {
  chatId?: string;
  sizing: ComposerSizingInputs;
  onSubmitText: (
    event: FormEvent<HTMLFormElement>,
    stagedRevision?: string | null,
    submittedText?: string,
  ) => void;
}) {
  const composerText = useBoundComposerText(chatId);
  usePreloadComposerChunks();
  const oversize = sizeReason(composerText, props.attachedContext);
  const sendBlocked = sizing.baseSendBlocked || oversize !== null;
  const reason = sizing.accessReason ?? oversize ?? sizing.fallbackReason;
  const disabledReason =
    reason ??
    (props.queueAvailable || props.canPrompt ? null : SESSION_PROMPT_REFUSAL);
  const sessionPromptUnavailable =
    !reason && !props.queueAvailable && sizing.sessionRefusesPrompts;
  const handleSubmit = useCallback(
    (event: FormEvent<HTMLFormElement>, stagedRevision?: string | null) =>
      onSubmitText(event, stagedRevision, composerText),
    [composerText, onSubmitText],
  );
  return (
    <ChatComposerRegion
      {...props}
      text={composerText}
      sendBlocked={sendBlocked}
      disabledReason={disabledReason}
      sessionPromptUnavailable={sessionPromptUnavailable}
      onSubmit={handleSubmit}
    />
  );
}
