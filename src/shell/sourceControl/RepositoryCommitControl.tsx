import { ModalDialog } from "../../ui/ModalDialog";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";

import {
  dispatchAbortInProgress,
  dispatchClearRepositoryCommitError,
  dispatchCommitRepository,
  dispatchContinueCherryPick,
  dispatchContinueRebase,
  dispatchContinueRevert,
  useRepositoryCommitErrorForRoot,
} from "../state/sourceControlSelectors";
import {
  formatKeymapChords,
  keymapBinding,
  matchesPlatformChord,
} from "../../domain/keymapRegistry";
import { usesMetaModifier } from "../../ui/shortcutLabel";
import {
  canCommitRepository,
  exclusiveGitSequence,
  gitCommitMessageError,
  MAX_GIT_COMMIT_MESSAGE_BYTES,
  type ExclusiveGitSequence,
} from "../../domain/gitCommit";
import { isConflictedChange } from "../../domain/gitMutation";
import type { RootRepositoryStatus } from "../../domain/repository";
import { mutateSourceGroup, sourceActionChanges } from "../../features/git";
import { SearchablePicker } from "../../ui/SearchablePicker";

interface RepositoryCommitControlProps {
  repository: RootRepositoryStatus;
  rootLabel: string;
  controlsDisabled: boolean;
  formId?: string;
}

function sequenceName(kind: ExclusiveGitSequence): string {
  return kind === "cherryPick" ? "cherry-pick" : kind;
}

export function RepositoryCommitControl({
  repository,
  rootLabel,
  controlsDisabled,
  formId,
}: RepositoryCommitControlProps) {
  const [message, setMessage] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [confirmSmartCommit, setConfirmSmartCommit] = useState(false);
  const messageRef = useRef<HTMLTextAreaElement>(null);
  const focusAfterSubmit = useRef(false);
  useLayoutEffect(() => {
    const field = messageRef.current;
    if (!field) return;
    field.style.height = field.value ? "auto" : "";
    if (field.value) {
      field.style.height = `${field.scrollHeight + field.offsetHeight - field.clientHeight}px`;
    }
  }, [message]);
  const id = useId();
  const helpId = `${id}-h`;
  const validationId = `${id}-v`;
  const errorId = `${id}-e`;
  const error = useRepositoryCommitErrorForRoot(repository.rootId);
  const sequence = exclusiveGitSequence(repository);
  const historyContinue =
    sequence && sequence !== "merge"
      ? sequence
      : repository.mergeInProgress
        ? exclusiveGitSequence({ ...repository, mergeInProgress: false })
        : null;
  const hasConflicts = repository.changes.some(isConflictedChange);
  const editorUnavailable = repository.state !== "repository";
  const repositoryUnavailable = editorUnavailable || repository.truncated;
  const ready = !repositoryUnavailable && !hasConflicts;
  const completingMerge = sequence === "merge" && ready;
  const historyContinuable =
    historyContinue !== null && sequence === historyContinue && ready;
  const committable = canCommitRepository(repository);
  const canSmartCommit =
    !repository.mergeInProgress &&
    !hasConflicts &&
    sourceActionChanges(repository, "stage").length > 0;
  const messageError = gitCommitMessageError(message);
  const validationError = message ? messageError : null;
  const busy = controlsDisabled || submitting || repositoryUnavailable;
  const commitDisabled =
    busy ||
    historyContinue !== null ||
    (!committable && !canSmartCommit) ||
    messageError !== null;
  const continueDisabled = busy || !historyContinuable;
  const abortable = sequence !== null && !repositoryUnavailable;
  const abortDisabled = busy || !abortable;
  const abortName = sequenceName(sequence ?? "rebase");
  const continueName = sequenceName(historyContinue ?? "rebase");
  const abortAction = `Abort ${abortName} in ${rootLabel}`;
  const commitLabel = completingMerge
    ? "Commit merge"
    : "Commit staged changes";
  const commitAction = `${commitLabel} in ${rootLabel}`;
  const continueAction = `Continue ${continueName} in ${rootLabel}`;
  const commitBinding = keymapBinding("commit");
  const usesMeta = usesMetaModifier();
  const commitShortcut = formatKeymapChords(commitBinding, usesMeta)[0];
  const description = [
    helpId,
    validationError && validationId,
    error && errorId,
  ]
    .filter(Boolean)
    .join(" ");

  useEffect(() => {
    if (!submitting && focusAfterSubmit.current) {
      focusAfterSubmit.current = false;
      messageRef.current?.focus();
    }
  }, [submitting]);

  const runSubmit = async (work: () => Promise<boolean | void>) => {
    setSubmitting(true);
    const result = await work();
    focusAfterSubmit.current = true;
    setSubmitting(false);
    return result;
  };

  const submitCommit = async (stageAll = false) => {
    if (commitDisabled) return;
    if (!committable && !stageAll) {
      setConfirmSmartCommit(true);
      return;
    }
    setConfirmSmartCommit(false);
    if (
      await runSubmit(async () => {
        const staged =
          !stageAll || (await mutateSourceGroup(repository, "stage"));
        return staged
          ? dispatchCommitRepository(repository.rootId, message)
          : false;
      })
    ) {
      setMessage("");
    }
  };

  const errorBanner = (alertId: string, label: string, text: string) => (
    <p
      id={alertId}
      className="repository-commit__error"
      role="alert"
      aria-label={label}
    >
      {text}
    </p>
  );

  return (
    <form
      id={formId}
      className="repository-commit"
      aria-label={historyContinue ? continueAction : commitAction}
      onSubmit={(event) => {
        event.preventDefault();
        void submitCommit();
      }}
    >
      <label className="repository-commit__label">
        <span className="sr-only">Commit message for {rootLabel}</span>
        <textarea
          ref={messageRef}
          rows={1}
          maxLength={MAX_GIT_COMMIT_MESSAGE_BYTES}
          value={message}
          placeholder={`Commit message (${commitShortcut})`}
          aria-describedby={description}
          aria-invalid={validationError || error ? "true" : undefined}
          disabled={
            controlsDisabled ||
            submitting ||
            editorUnavailable ||
            historyContinue !== null
          }
          onChange={(event) => {
            setMessage(event.target.value);
            dispatchClearRepositoryCommitError(repository.rootId);
          }}
          onKeyDown={(event) => {
            if (matchesPlatformChord(commitBinding, event, usesMeta)) {
              event.preventDefault();
              void submitCommit();
            }
          }}
        />
      </label>
      <div className="repository-commit__footer">
        <span
          id={helpId}
          className={`repository-commit__help${sequence || repositoryUnavailable ? "" : " sr-only"}`}
        >
          {repositoryUnavailable
            ? "Repository status must be complete before committing."
            : historyContinue && hasConflicts
              ? `Resolve remaining conflicts to continue ${continueName}.`
              : historyContinue
                ? `This continues the in-progress ${continueName}.`
                : completingMerge
                  ? "This completes the in-progress merge."
                  : hasConflicts && repository.mergeInProgress
                    ? "Resolve remaining conflicts to enable commit."
                    : committable
                      ? `Only staged changes will be committed. ${commitShortcut} to commit.`
                      : "Stage changes to enable commit."}
        </span>
        <span className="repository-commit__actions">
          {abortable ? (
            <button
              type="button"
              aria-label={abortAction}
              disabled={abortDisabled}
              onClick={() => {
                if (!abortDisabled)
                  void runSubmit(() =>
                    dispatchAbortInProgress(repository.rootId),
                  );
              }}
            >
              {`${submitting ? "Aborting" : "Abort"} ${abortName}${submitting ? "…" : ""}`}
            </button>
          ) : null}
          {historyContinue ? (
            <button
              type="button"
              aria-label={continueAction}
              disabled={continueDisabled}
              onClick={() => {
                if (!continueDisabled)
                  void runSubmit(() => {
                    const actions = {
                      cherryPick: dispatchContinueCherryPick,
                      revert: dispatchContinueRevert,
                    };
                    return (
                      actions[historyContinue as keyof typeof actions] ??
                      dispatchContinueRebase
                    )(repository.rootId);
                  });
              }}
            >
              {`${submitting ? "Continuing" : "Continue"} ${continueName}${submitting ? "…" : ""}`}
            </button>
          ) : (
            <>
              <button
                type="submit"
                aria-label={commitAction}
                disabled={commitDisabled}
              >
                {submitting
                  ? "Committing…"
                  : completingMerge
                    ? "Commit merge"
                    : "Commit"}
              </button>
              <SearchablePicker
                ariaLabel="Commit actions"
                searchable={false}
                appearance="plain"
                chevron
                triggerLabel=""
                selectedId={null}
                disabled={commitDisabled}
                candidates={[{ id: "commit", label: commitLabel }]}
                onSelect={() => void submitCommit()}
              />
            </>
          )}
        </span>
      </div>
      {confirmSmartCommit ? (
        <SmartCommitPrompt
          onConfirm={() => void submitCommit(true)}
          onCancel={() => setConfirmSmartCommit(false)}
        />
      ) : null}
      {validationError &&
        errorBanner(
          validationId,
          `${rootLabel} commit message invalid`,
          validationError,
        )}
      {error &&
        errorBanner(
          errorId,
          `${rootLabel} ${historyContinue ? `continue ${continueName}` : "commit"} failed`,
          error.message,
        )}
    </form>
  );
}

function SmartCommitPrompt({
  onConfirm,
  onCancel,
}: {
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const id = useId();
  const cancel = useRef<HTMLButtonElement>(null);
  return (
    <ModalDialog
      className="dirty-dialog--editor"
      labelledBy={id}
      initialFocusRef={cancel}
      restoreFocus
      onDismiss={onCancel}
    >
      <p id={id}>
        There are no staged changes to commit. Stage all your changes and commit
        them directly?
      </p>
      <div className="dirty-dialog__actions">
        <button
          className="button"
          type="button"
          ref={cancel}
          onClick={onCancel}
        >
          No
        </button>
        <button className="button" type="button" onClick={onConfirm}>
          Yes
        </button>
      </div>
    </ModalDialog>
  );
}
