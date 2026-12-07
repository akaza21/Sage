import type {
  ComposerProblem,
  ComposerStatusNoticeProps,
} from "./chatComposerRegionProps";
import { ComposerOptionsPart } from "./lazy/composerOptionsPart";
import type { ReactNode } from "react";
import type { NoticeSeverity } from "../../ui/Notice";
import { ComposerNoticeFrame } from "./ComposerNoticeFrame";

export type { ComposerProblem, ComposerStatusNoticeProps };
export { ComposerNoticeFrame };

export function ComposerStatusNotices(props: ComposerStatusNoticeProps) {
  const refusal =
    props.authRecovery || props.chatAuth?.errorKind === "signInRequired";
  const frame = <ComposerNoticeFrame {...props} />;
  return refusal ? (
    <ComposerOptionsPart
      part="ComposerNoticeSurface"
      {...props}
      fallback={frame}
    />
  ) : (
    frame
  );
}

export function composerProblem(
  kind: string,
  scope:
    | string
    | readonly [string | null | undefined, string | number | null | undefined],
  message: ReactNode,
  subject?: ComposerProblem["subject"],
  severity: NoticeSeverity = "blocking",
): ComposerProblem | null {
  return message
    ? { identity: JSON.stringify([kind, scope]), message, subject, severity }
    : null;
}
