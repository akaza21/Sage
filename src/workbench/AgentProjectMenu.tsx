import { useId, useRef, useState } from "react";
import { MoreHorizontal } from "../ui/leanIcons";
import { MenuPopover } from "../ui/MenuPopover";

function ProjectMenuItem({
  text,
  onClick,
}: {
  text: string;
  onClick: () => void;
}) {
  return (
    <button
      className="menu-item"
      type="button"
      role="menuitem"
      onClick={onClick}
    >
      {text}
    </button>
  );
}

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
  const [open, setOpen] = useState(false);
  // Removal is permanent, so the menu asks again in place before it runs.
  const [confirming, setConfirming] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const menuId = useId();
  const label = `Project actions for ${name}`;
  const complete = (action?: () => void) => {
    setOpen(false);
    trigger.current?.focus();
    action?.();
  };
  return (
    <div className="project-chat-actions">
      <button
        ref={trigger}
        type="button"
        className="project-chat__actions"
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={menuId}
        onClick={() => {
          setConfirming(false);
          setOpen(!open);
        }}
      >
        <MoreHorizontal size={16} aria-hidden="true" />
      </button>
      <MenuPopover
        id={menuId}
        open={open}
        triggerRef={trigger}
        ariaLabel={label}
        ariaDescribedBy={confirming ? `${menuId}-note` : undefined}
        focusKey={confirming}
        onDismiss={() => setOpen(false)}
      >
        {confirming ? (
          <>
            <p className="menu-item" role="none" id={`${menuId}-note`}>
              Delete {name} and its chats? Files stay.
            </p>
            <ProjectMenuItem text="Cancel" onClick={() => complete()} />
            <ProjectMenuItem
              text="Remove project"
              onClick={() =>
                complete(
                  () =>
                    void import("../app/chatArchiveActions").then((actions) =>
                      actions.cleanUpProjectData("remove_project", projectId),
                    ),
                )
              }
            />
          </>
        ) : (
          <>
            <ProjectMenuItem
              text="New chat in project"
              onClick={() => complete(onCreateChat)}
            />
            <ProjectMenuItem
              text="Open project"
              onClick={() => complete(onOpenProject)}
            />
            <ProjectMenuItem
              text="Remove project…"
              onClick={() => setConfirming(true)}
            />
          </>
        )}
      </MenuPopover>
    </div>
  );
}
