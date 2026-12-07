import { useId, useRef, useState } from "react";
import { useWorkbenchStore } from "../../app/store";
import { MoreHorizontal } from "../../ui/leanIcons";
import { MenuPopover } from "../../ui/MenuPopover";

export function AgentProjectMenu({
  projectId,
  name,
  onCreateChat,
  onOpenProject,
}: {
  projectId: string;
  name: string;
  onCreateChat: () => void;
  onOpenProject: () => void;
}) {
  // 0 = closed, 1 = actions menu, 2 = permanent removal confirmation.
  const [mode, setMode] = useState<0 | 1 | 2>(0);
  const trigger = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const label = `Project actions for ${name}`;
  const noteId = mode === 2 ? `${menuId}n` : undefined;
  const rows: readonly (
    readonly [string, (() => void) | 2] | readonly [string]
  )[] = noteId
    ? [
        ["Cancel"],
        [
          "Remove project",
          () => {
            void import("../../features/chat/state/chatArchiveActions").then(
              (a) =>
                a.cleanUpProjectData(
                  useWorkbenchStore,
                  "remove_project",
                  projectId,
                ),
            );
          },
        ],
      ]
    : [
        ["New chat in project", onCreateChat],
        ["Open project", onOpenProject],
        ["Remove project…", 2],
      ];
  return (
    <div className="project-chat-actions">
      <button
        ref={trigger}
        type="button"
        className="project-chat__actions"
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={mode > 0}
        aria-controls={menuId}
        onClick={() => setMode(mode ? 0 : 1)}
      >
        <MoreHorizontal size={16} aria-hidden />
      </button>
      <MenuPopover
        id={menuId}
        open={mode > 0}
        placement="below-start"
        triggerRef={trigger}
        ariaLabel={label}
        ariaDescribedBy={noteId}
        focusKey={mode}
        onDismiss={() => setMode(0)}
      >
        {noteId && (
          <p className="menu-item" role="none" id={noteId}>
            {`Delete ${name} and its chats? Files stay.`}
          </p>
        )}
        {rows.map(([text, action]) => (
          <button
            key={text}
            className="menu-item"
            type="button"
            role="menuitem"
            onClick={() => {
              if (action === 2) setMode(2);
              else {
                setMode(0);
                trigger.current?.focus();
                action?.();
              }
            }}
          >
            {text}
          </button>
        ))}
      </MenuPopover>
    </div>
  );
}
