import { useWorkbenchStore } from "../../app/store";
import type { ResourceRef } from "../../domain/workbench";
import {
  gitDecorationAt,
  resourceGitDecoration,
  rootGitDecorations,
  type GitDecoration,
} from "./gitDecorations";
import "./git-decorations.css";

export { gitDecorationAt, rootGitDecorations };

/** The row's accessible name carries the meaning, so the badge is hidden. */
export function GitDecorationBadge({
  decoration,
}: {
  decoration: GitDecoration;
}) {
  return (
    <span
      className={`git-badge git-tone--${decoration.tone}`}
      title={decoration.label}
      aria-hidden="true"
    >
      {decoration.badge}
    </span>
  );
}

export function GitTabTitle({
  title,
  resource,
}: {
  title: string;
  resource: ResourceRef;
}) {
  const git = useWorkbenchStore((state) =>
    resourceGitDecoration(state.repositories, resource),
  );
  if (!git) return <span>{title}</span>;
  return (
    <>
      <span className={`tab__title--git git-tone--${git.tone}`}>{title}</span>
      <span className="sr-only">, {git.label}</span>
      <GitDecorationBadge decoration={git} />
    </>
  );
}
