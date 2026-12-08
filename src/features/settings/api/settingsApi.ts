import { invokeNative, isTauriRuntime } from "../../../ports/nativeInvoke";

/**
 * The settings feature's native commands (FE-16). Each page reaches the
 * desktop runtime through these typed calls with the Rust command name and
 * argument shape kept verbatim; harness overrides live beside them.
 */

// Data -------------------------------------------------------------------

/** How many chats older than `cutoff` (epoch ms) a cleanup would delete. */
export const countStaleChats = (cutoff: number) =>
  invokeNative<number>("count_stale_chats", { cutoff });

// Custom ACP agents ------------------------------------------------------

/** A user-defined ACP agent as Rust stores it (names only, never values). */
export interface CustomAcpAgent {
  id: string;
  name: string;
  executable: string;
  args: string[];
  env: string[];
}

export const listCustomAcpAgents = () =>
  invokeNative<CustomAcpAgent[]>("custom_acp_agents");

/** Saves or removes one agent; Rust answers with the stored list. */
export const changeCustomAcpAgents = (
  command: "save_custom_acp_agent" | "remove_custom_acp_agent",
  args: Record<string, unknown>,
) => invokeNative<CustomAcpAgent[]>(command, args);

// Harness update check ---------------------------------------------------

let browserUpdateCheck = true;

export function harnessUpdateCheck(): Promise<boolean> {
  return isTauriRuntime()
    ? invokeNative("harness_update_check")
    : Promise.resolve(browserUpdateCheck);
}

export function harnessSetUpdateCheck(enabled: boolean): Promise<boolean> {
  if (isTauriRuntime()) {
    return invokeNative("harness_set_update_check", { enabled });
  }
  browserUpdateCheck = enabled;
  return Promise.resolve(enabled);
}
