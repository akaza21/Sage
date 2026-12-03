import type { ComponentProps } from "react";
import type { BrowserOperations } from "./BrowserOperations";
import type { InlineSavedDiff } from "./InlineSavedDiff";
import type { TurnFileActivity } from "./TurnFileActivity";
import { LazyModuleBoundary } from "../../../ui/LazyModuleBoundary";
import { hasSettledTurnEdits } from "./acpTurnState";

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
    !hasSettledTurnEdits(props.turn, props.workspaceChanges) &&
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
