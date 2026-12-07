import { useWorkbenchStore } from "../app/store";
import type { RepositoryMutationError } from "../features/git/state/repositoryMutationSlice";
import { resourceKey } from "../domain/resourceIdentity";
import { Notice } from "../ui/Notice";

/** One explanation of a failed Git file action, above the repository list. */
export function RepositoryMutationNotice({
  error,
}: {
  error: RepositoryMutationError;
}) {
  const path = error.resource.relativePath;
  const { action, kind } = error;
  const detail =
    kind === "containment"
      ? `containment blocked ${action} for ${path}`
      : kind === "effectUnknown"
        ? `could not confirm ${action} for ${path}`
        : `could not ${action} ${path}`;
  return (
    <Notice
      identity={`repository-mutation:${resourceKey(error.resource)}:${action}`}
      severity="blocking"
      message={`Source Control ${detail}.`}
      details={error.message}
      onDismiss={() =>
        useWorkbenchStore.getState().clearRepositoryMutationError()
      }
    />
  );
}
