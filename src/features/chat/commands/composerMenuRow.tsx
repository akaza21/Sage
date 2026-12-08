import { Info, Command, FileDiff } from "../../../ui/leanIcons";
import { ListChecks, ListFilter } from "../../../ui/leanIconNodesLazy";

import type { ComponentProps, ReactNode } from "react";

export interface ComposerMenuRowContent {
  text: string;
  hint?: string | null;
  description?: string;
  icon?: ReactNode;
  trailing?: ReactNode;
}

/** Shared label, description and trailing columns; callers own the action. */
export function composerMenuRow(
  props: ComponentProps<"button"> & {
    "data-restored"?: boolean;
    "data-slash-command"?: "true";
  },
  { text, hint, description, icon, trailing }: ComposerMenuRowContent,
) {
  return (
    <button
      type="button"
      role="menuitem"
      className="menu-item composer__add-action"
      tabIndex={-1}
      aria-description={description}
      {...props}
    >
      {icon}
      <span>
        {text}
        {hint ? <span className="composer-menu__hint"> {hint}</span> : null}
      </span>
      {description ? (
        <span className="menu-description" title={description}>
          {description}
        </span>
      ) : null}
      {trailing}
    </button>
  );
}

const iconProps = { size: 14, "aria-hidden": true } as const;

export function SlashCommandIcon({ name }: { name: string }) {
  switch (name) {
    case "compact":
      return <ListFilter {...iconProps} />;
    case "review":
      return <FileDiff {...iconProps} />;
    case "status":
      return <Info {...iconProps} />;
    case "plan":
      return <ListChecks {...iconProps} />;
    default:
      return <Command {...iconProps} />;
  }
}
