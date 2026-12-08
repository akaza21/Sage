import {
  useBrowserClearNotice,
  useRecoveryNotice,
} from "../../app/workbenchReads";
import { lazy, Suspense, type ReactNode } from "react";

import { useActiveFileTabPath } from "../state/selectors";
import { editorLanguageStatusLabel } from "../../domain/editorLanguage";

const SourceBranchStatus = lazy(() => import("./StatusBarDetails"));
const EditorStatusItems = lazy(() => import("./EditorStatusItems"));

/** The Editor status bar. Agent mode has none. */
export function StatusBar({
  inert = false,
  terminalControls,
}: {
  inert?: boolean;
  terminalControls?: ReactNode;
}) {
  const languageLabel = editorLanguageStatusLabel(useActiveFileTabPath());

  return (
    <footer
      className="status-bar"
      inert={inert}
      aria-hidden={inert || undefined}
    >
      <div className="status-bar__group">
        <Suspense fallback={null}>
          <SourceBranchStatus />
        </Suspense>
        <WorkbenchNotices />
      </div>
      <div className="status-bar__group">
        {terminalControls}
        <Suspense fallback={null}>
          <EditorStatusItems />
        </Suspense>
        {languageLabel ? (
          <span title="Editor language">{languageLabel}</span>
        ) : null}
      </div>
    </footer>
  );
}

/** Recovery and browser-data notices; the status bar shows them in Editor,
 *  the toolbar row in Agent. */
export function WorkbenchNotices() {
  const recoveryNotice = useRecoveryNotice();
  const browserClearNotice = useBrowserClearNotice();
  return (
    <>
      {recoveryNotice ? <span role="status">{recoveryNotice}</span> : null}
      {browserClearNotice ? (
        <span role="status">{browserClearNotice}</span>
      ) : null}
    </>
  );
}
