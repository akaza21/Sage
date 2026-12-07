import { Check, MessageSquare, X } from "../../ui/leanIcons";
import { MAX_CHAT_TITLE_BYTES } from "../../domain/chatTitle";
import { Notice } from "../../ui/Notice";
import { useRailChatRename } from "./railChatActions";

export function ProjectChatRename({
  chatId,
  projectId,
  title,
  onDone,
}: {
  chatId: string;
  projectId: string;
  title: string;
  onDone: (chatId: string) => void;
}) {
  const { draft, setDraft, saving, error, inputRef, onSubmit } =
    useRailChatRename(chatId, projectId, title, onDone);
  const errorId = `chat-rename-error-${chatId}`;
  return (
    <form className="project-chat-edit" onSubmit={onSubmit}>
      <MessageSquare size={14} aria-hidden="true" />
      <input
        ref={inputRef}
        aria-label={`New name for ${title}`}
        aria-invalid={error ? true : undefined}
        aria-describedby={error ? errorId : undefined}
        autoFocus
        disabled={saving}
        maxLength={MAX_CHAT_TITLE_BYTES}
        value={draft}
        onChange={(event) => setDraft(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            onDone(chatId);
          }
        }}
      />
      <button
        type="submit"
        aria-label="Save chat name"
        title="Save chat name"
        disabled={saving}
      >
        <Check size={14} aria-hidden="true" />
      </button>
      <button
        type="button"
        aria-label="Cancel chat rename"
        title="Cancel chat rename"
        disabled={saving}
        onClick={() => onDone(chatId)}
      >
        <X size={14} aria-hidden="true" />
      </button>
      {error ? (
        <div className="project-chat-edit__error" id={errorId}>
          <Notice
            identity={`chat-rename:${chatId}`}
            severity="warning"
            message={error}
          />
        </div>
      ) : null}
    </form>
  );
}
