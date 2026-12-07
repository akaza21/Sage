import { useState, type ComponentProps } from "react";
import { ComposerFileParts } from "../composer/ComposerFileContext";
import { imagesOffered } from "../composer/useComposerImageInput";
import { SageMark } from "../../../ui/leanIconCore";
import { NoticePart } from "../lazyParts";
import { ProjectScopeChip } from "../commands/ComposerMenuLoading";
import "./chat-home.css";

export function ChatHome({
  projectName,
  ...suggestions
}: {
  projectName?: string | null;
  harnessName?: string | null;
  modelId?: string | null;
  onSelectStarter?: (prompt: string) => void;
}) {
  return (
    <section className="chat-home" aria-label="New chat">
      <SageMark />
      <h3>What should we work on?</h3>
      <div className="chat-home__meta">
        {projectName ? (
          <ProjectScopeChip projectName={projectName} variant="caption" />
        ) : null}
        <NoticePart part="ChatHomeSuggestions" {...suggestions} />
      </div>
    </section>
  );
}

function useComposerFileContext(text: string) {
  const [mentionArmed, setMentionArmed] = useState(false);
  if (!mentionArmed && text.includes("@")) setMentionArmed(true);
  const [attachPresses, setAttachPresses] = useState(0);
  return {
    mentionArmed,
    attachPresses,
    pressAttach: () => setAttachPresses((count) => count + 1),
  };
}

export function useComposerFiles({
  attachable,
  ...parts
}: Omit<ComponentProps<typeof ComposerFileParts>, "files"> & {
  attachable: boolean;
}) {
  const files = useComposerFileContext(parts.text);
  const attach = attachable && !parts.disabled ? files.pressAttach : undefined;
  return {
    parts: <ComposerFileParts files={files} {...parts} />,
    attach,
    /** Images keep the attach menu open where files are refused. */
    refusalChatId:
      attach && !imagesOffered(parts.imageAction) ? parts.chatId : undefined,
  };
}
