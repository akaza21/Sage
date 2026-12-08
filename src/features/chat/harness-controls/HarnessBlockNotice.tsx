import { dispatchAddProjectRoot } from "../state/lazySelectors";
import { dispatchRetryHarnessDiscovery } from "../../../app/workbenchReads";
import type { RefObject } from "react";
import { useAgentSettingsState } from "../../../shared/state/agentSettingsState";
import type { HarnessBlock, HarnessBlockAction } from "./harnessBlockReason";

const ACTIONS: Record<
  HarnessBlockAction,
  readonly [string, (surface: HTMLElement | null) => void]
> = {
  switchHarness: [
    "Switch harness",
    (surface) =>
      surface
        ?.querySelector<HTMLButtonElement>(
          'button[aria-label="Harness and model"], button[aria-label="Harness"]',
        )
        ?.click(),
  ],
  addFolder: ["Add a project folder", () => void dispatchAddProjectRoot()],
  signIn: ["Sign in", () => useAgentSettingsState.getState().open("Harnesses")],
  install: [
    "Install",
    () => useAgentSettingsState.getState().open("Harnesses"),
  ],
  retry: ["Retry", () => void dispatchRetryHarnessDiscovery()],
};

/** A blocked composer's reason, with its ways out beside it. */
export function HarnessBlockNotice({
  block,
  surfaceRef,
  disabled = false,
}: {
  block: HarnessBlock;
  /** Where the composer's Harness pill lives; Switch harness opens it. */
  surfaceRef: RefObject<HTMLElement | null>;
  disabled?: boolean;
}) {
  return (
    <>
      {block.text}
      {block.actions.map((action) => {
        const [label, run] = ACTIONS[action];
        return (
          <button
            key={action}
            type="button"
            className="button button--compact"
            disabled={disabled}
            onClick={() => run(surfaceRef.current)}
          >
            {label}
          </button>
        );
      })}
    </>
  );
}
