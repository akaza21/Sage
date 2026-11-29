import type { ComponentProps } from "react";
import type { BrowserOperations } from "./BrowserOperations";
import type { InlineSavedDiff } from "./InlineSavedDiff";
import type { TurnFileActivity } from "./TurnFileActivity";
import { LazyModuleBoundary } from "../../../ui/LazyModuleBoundary";

const loadBrowserOperations = () =>
  import("./BrowserOperations").then(({ BrowserOperations }) => ({
    default: BrowserOperations,
  }));

const loadInlineSavedDiff = () => import("./InlineSavedDiff");

const loadTurnFiles = () =>
  import("./TurnFileActivity").then(({ TurnFileActivity }) => ({
    default: TurnFileActivity,
  }));

export function DeferredBrowserOperations(
  props: ComponentProps<typeof BrowserOperations>,
) {
  if (props.operations.length === 0 && props.collapsed === 0) return null;
  return (
    <LazyModuleBoundary
      label="Browser activity"
      load={loadBrowserOperations}
      render={(Surface) => <Surface {...props} />}
    />
  );
}
export function DeferredTurnFileActivity(
  props: ComponentProps<typeof TurnFileActivity>,
) {
  if (
    !props.turn.items.some((item) => item.kind === "fileChangeDiff") &&
    !props.workspaceChanges?.some(
      (change) => change.turnId === props.turn.id,
    ) &&
    !props.workspaceIncomplete
  )
    return null;
  return (
    <LazyModuleBoundary
      label="Edited files"
      load={loadTurnFiles}
      render={(Surface) => <Surface {...props} />}
    />
  );
}

export function DeferredInlineSavedDiff(
  props: ComponentProps<typeof InlineSavedDiff>,
) {
  return (
    <LazyModuleBoundary
      label="Saved diff"
      load={loadInlineSavedDiff}
      render={(Surface) => <Surface {...props} />}
    />
  );
}
