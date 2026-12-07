import type { ReactNode } from "react";
import { Notice } from "../../ui/Notice";
import type {
  ComposerProblem,
  ComposerStatusNoticeProps,
} from "./chatComposerRegionProps";
import { useVoiceStatusStore } from "./voice/voiceStatusStore";

/**
 * The composer's one notice stack, blocking first: a failed load's Retry,
 * sign-in recovery, then errors and the image status (information), then
 * the composer's information. Errors remain available while the optional
 * notice surface loads.
 */
export function ComposerNoticeFrame(
  props: ComposerStatusNoticeProps & { children?: ReactNode },
) {
  const { workbenchError, chatError, imageStatus, before, after, children } =
    props;
  const problems = resolveComposerProblems([
    workbenchError,
    chatError,
    imageStatus,
    useVoiceStatusStore((s) => s.clipboardNotice),
  ]);
  return problems.length || children || before || after ? (
    <div
      className="composer__notices"
      role="region"
      aria-label="Composer notices"
      tabIndex={0}
    >
      {before}
      {children}
      {problems.map((problem) => (
        // A problem is the notice's own props; Notice ignores `subject`.
        <Notice
          key={problem.identity}
          {...problem}
          progress={problem.severity === "info"}
        />
      ))}
      {after}
    </div>
  ) : null;
}

/** The nearest owner wins; equal copy on different resources stays separate. */
function resolveComposerProblems(
  problems: readonly (ComposerProblem | null | undefined)[],
) {
  const resolved = new Map<string, ComposerProblem>();
  for (const problem of problems) {
    if (!problem) continue;
    const id = problem.identity;
    const previous = resolved.get(id);
    resolved.set(
      id,
      previous
        ? {
            ...(problem.subject === "attachment" ? problem : previous),
            // Blocking wins; incoming information cannot downgrade a problem.
            severity:
              previous.severity === "blocking" || problem.severity === "info"
                ? previous.severity
                : problem.severity,
          }
        : problem,
    );
  }
  return [...resolved.values()];
}
