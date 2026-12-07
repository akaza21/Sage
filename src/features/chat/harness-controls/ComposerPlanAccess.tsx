import { Lightbulb } from "../../../ui/leanIconNodesLazy";
import { ChatAccessView } from "./ChatAccessView";
import { chooseAccess, CONFIRMED_ACCESS } from "./chatAccessChoice";
import { composerMenuRow } from "../commands/composerMenuRow";
import type { PlanAccessTarget } from "../composer/chatComposerRegionProps";

/**
 * Plan mode where the harness's access modes carry its session modes: on
 * gives the chat the Plan access mode, off its default, through the access
 * menu's own path, including its confirmation for a default that needs one.
 */
export function ComposerPlanAccess({
  target: { onOpenAccess, ...target },
  disabled,
  onClose,
}: {
  target: PlanAccessTarget;
  disabled: boolean;
  onClose: () => void;
}) {
  return (
    <ChatAccessView {...target} error={null}>
      {({ candidates, effective, defaultMode, sessionId, onDraft }) => {
        if (!candidates.some((mode) => mode.id === "plan")) return null;
        const on = effective === "plan";
        // A default that is Plan itself leaves the person to pick the mode.
        const next = !on ? "plan" : defaultMode !== "plan" ? defaultMode : null;
        const description = on ? "Turn plan mode off" : "Turn plan mode on";
        return composerMenuRow(
          {
            role: "menuitemcheckbox",
            "aria-label": "Plan mode",
            "aria-checked": on,
            disabled,
            onClick: () => {
              onClose();
              if (!next) onOpenAccess();
              else if (CONFIRMED_ACCESS.includes(next)) onOpenAccess(next);
              else chooseAccess({ sessionId, onDraft }, next);
            },
          },
          {
            text: "Plan mode",
            description,
            icon: <Lightbulb size={14} aria-hidden="true" />,
          },
        );
      }}
    </ChatAccessView>
  );
}
