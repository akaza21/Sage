import type { ReactNode } from "react";
import { Notice } from "../../../ui/Notice";
import { isTransientWaitReason } from "../composer/composerDisabledReason";
import type { ComposerStatusNoticeProps } from "../composer/ComposerStatusNotices";

/**
 * Send's disabled reason and a failed load's Retry, for the composer's
 * notice stack: Retry leads it, a visible reason closes it. When a picker,
 * the Retry, or an in-flight wait explains the refusal, the reason stays
 * Send's sr-only description instead of flashing a visible row in the box.
 */
export function composerAvailability({
  reason,
  id,
  scope,
  compact,
  onRetry,
}: {
  reason: string | null;
  id: string;
  scope: string;
  compact: boolean;
  onRetry?: (() => void) | null;
}): [
  described: ReactNode,
  notices: Pick<ComposerStatusNoticeProps, "before" | "after">,
] {
  const quiet = compact || !!onRetry || isTransientWaitReason(reason);
  const text = reason && (
    <p id={id} className={quiet ? "sr-only" : "composer__disabled-reason"}>
      {reason}
    </p>
  );
  return [
    quiet && text,
    {
      before: onRetry && (
        <Notice
          identity={`${scope}:chat-load`}
          severity="blocking"
          message="This chat failed to load."
          action={{ label: "Retry", onClick: onRetry }}
        />
      ),
      after: !quiet && text,
    },
  ];
}
