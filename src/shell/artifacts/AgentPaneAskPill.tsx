import {
  dispatchActivateTab,
  dispatchCaptureChatOwnership,
  dispatchSetChatComposer,
} from "../../app/workbenchReads";
import { useRef, useState, type FormEvent } from "react";
import { ArrowUp } from "../../ui/leanIcons";
import { MAX_CHAT_COMPOSER_BYTES } from "../../domain/chatOwnership";
import { DictationMicButton } from "../../features/chat";
import { useFieldDictation } from "../../features/chat";

export function AgentPaneAskPill({
  chatId,
  onRestore,
}: {
  chatId: string;
  onRestore: () => void;
}) {
  const [text, setText] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);
  const dictation = useFieldDictation({
    text,
    onTextChange: setText,
    scope: `pane-ask-${chatId}`,
    suspended: false,
    inputRef,
    maxBytes: MAX_CHAT_COMPOSER_BYTES,
    singleLine: true,
  });

  const send = async (event: FormEvent) => {
    event.preventDefault();
    const prompt = text.trim();
    if (!prompt) return;
    await dispatchActivateTab(chatId);
    const intent = dispatchCaptureChatOwnership(chatId);
    if (!intent || !dispatchSetChatComposer(intent, prompt)) return;
    setText("");
    onRestore();
    const sel = `.agent-chat-pane[data-chat-id="${CSS.escape(chatId)}"] form.composer`;
    for (let i = 0; i < 120; i += 1) {
      await new Promise(requestAnimationFrame);
      const field = document
        .querySelector<HTMLFormElement>(sel)
        ?.querySelector("textarea");
      if (!field || field.value === prompt) break;
    }
    document.querySelector<HTMLFormElement>(sel)?.requestSubmit();
  };

  return (
    <form className="agent-pane-ask" onSubmit={(event) => void send(event)}>
      <input
        ref={inputRef}
        aria-label="Ask anything"
        placeholder="Ask anything"
        value={text}
        onChange={(event) => setText(event.currentTarget.value)}
      />
      <DictationMicButton
        dictation={dictation}
        className="icon-button voice-field-mic"
      />
      <button type="submit" aria-label="Send message" disabled={!text.trim()}>
        <ArrowUp size={16} aria-hidden="true" />
      </button>
    </form>
  );
}
