import type { RefObject } from "react";
import { useWorkbenchStore } from "../../app/store";
import { useAgentSettingsState } from "../settings/agentSettingsState";
import type { HarnessBlock, HarnessBlockAction } from "./harnessBlockReason";

const LABELS: Record<HarnessBlockAction, string> = {
  switchHarness: "Switch harness",
  addFolder: "Add a project folder",
  signIn: "Sign in",
  install: "Install",
  retry: "Retry",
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
  const run = (action: HarnessBlockAction) => {
    const state = useWorkbenchStore.getState();
    switch (action) {
      case "switchHarness":
        return surfaceRef.current
          ?.querySelector<HTMLButtonElement>('button[aria-label="Harness"]')
          ?.click();
      case "addFolder":
        return void state.addProjectRoot();
      case "signIn":
      case "install":
        return useAgentSettingsState.getState().open("Harnesses");
      case "retry":
        return void state.retryHarnessDiscovery();
    }
  };
  return (
    <>
      {block.text}
      {block.actions.map((action) => (
        <button
          key={action}
          type="button"
          className="button button--compact"
          disabled={disabled}
          onClick={() => run(action)}
        >
          {LABELS[action]}
        </button>
      ))}
    </>
  );
}
