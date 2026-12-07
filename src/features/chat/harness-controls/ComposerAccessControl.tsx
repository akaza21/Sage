import { lazy, Suspense, useId, useRef, useState } from "react";
import { useSessionAccessSelection } from "../../../app/chat/chatAccessDraftPort";
import { SESSION_ACCESS_MODE_SCOPE } from "../../../domain/sessionAccessMode";
import { Eye, Hand, Pencil } from "../../../ui/leanIcons";

const ACCESS_ICONS = {
  readOnly: Eye,
  ask: Hand,
  workspaceWrite: Pencil,
};
import type {
  AccessView,
  ComposerAccessControlProps,
} from "../composer/chatComposerRegionProps";
// A chat's own access (live or drafted), its menu, errors, modes and icons
// load off the chat path. The chunk reports what the trigger shows; until
// then it shows the default, and the same trigger stays mounted throughout.
import { preloadChatAccess } from "../composer/composerLazyParts";
const ChatAccess = lazy(preloadChatAccess);

export function ComposerAccessControl(props: ComposerAccessControlProps) {
  const { bindingId, capabilities, disabled, busy, open, onToggle } = props;
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const base = useSessionAccessSelection(bindingId, capabilities);
  const [chat, setChat] = useState<AccessView | null>(null);
  const ready = base.ready;
  const shown = open && !disabled && ready;
  const { candidates, effective, icon, tone }: AccessView = chat ?? base;
  const selected = candidates.find((candidate) => candidate.id === effective);
  const Icon =
    icon ??
    ACCESS_ICONS[(effective ?? "workspaceWrite") as keyof typeof ACCESS_ICONS];
  return (
    <>
      {candidates.length > 0 && (
        <>
          <button
            ref={trigger}
            type="button"
            className={`composer__control-trigger composer__access-label${tone ?? ""}`}
            aria-label="Access options"
            title={
              busy
                ? "Access can't change while the agent is running"
                : selected?.label
            }
            aria-describedby={`${id}-scope`}
            aria-haspopup="menu"
            aria-controls={id}
            aria-expanded={!!chat && shown}
            data-selected-id={effective}
            disabled={disabled || !ready}
            onClick={onToggle}
          >
            {Icon && <Icon size={14} aria-hidden="true" />}
            <span className="composer__access-text">
              {selected?.label ?? "Choose access"}
            </span>
          </button>
          <span id={`${id}-scope`} className="sr-only">
            {selected?.description} {SESSION_ACCESS_MODE_SCOPE}
          </span>
        </>
      )}
      <Suspense fallback={null}>
        <ChatAccess
          {...props}
          id={id}
          triggerRef={trigger}
          open={shown}
          onView={setChat}
        />
      </Suspense>
    </>
  );
}
