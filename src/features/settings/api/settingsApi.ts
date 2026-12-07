import { invokeNative, isTauriRuntime } from "../../../ports/nativeInvoke";
import type { VoicePreferences } from "../../chat";
import type {
  ResourceHistoryResponse,
  ResourceSnapshot,
} from "../resourceTelemetryModel";

/**
 * The settings feature's native commands (FE-16). Each page reaches the
 * desktop runtime through these typed calls with the Rust command name and
 * argument shape kept verbatim; harness overrides live beside them.
 */

// Data -------------------------------------------------------------------

/** How many chats older than `cutoff` (epoch ms) a cleanup would delete. */
export const countStaleChats = (cutoff: number) =>
  invokeNative<number>("count_stale_chats", { cutoff });

// Thread titles ----------------------------------------------------------

export const getTitlePreferences = () =>
  invokeNative<unknown>("get_title_preferences");

export const setTitlePreferences = (preferences: unknown) =>
  invokeNative<unknown>("set_title_preferences", { preferences });

// Voice ------------------------------------------------------------------

export interface VoiceInputDevice {
  id: string;
  name: string;
  isDefault: boolean;
}

export const listVoiceInputDevices = () =>
  invokeNative<VoiceInputDevice[]>("list_voice_input_devices");

export const setVoicePreferences = (preferences: VoicePreferences) =>
  invokeNative<VoicePreferences>("set_voice_preferences", { preferences });

export const startVoiceMicTest = (deviceId: string | null) =>
  invokeNative<void>("start_voice_mic_test", { deviceId });

export const stopVoiceMicTest = () => invokeNative<void>("stop_voice_mic_test");

/** A voice maintenance command that takes no arguments. */
export type VoiceMaintenanceCommand =
  "delete_voice_model" | "unload_voice_worker";

export const runVoiceMaintenance = (command: VoiceMaintenanceCommand) =>
  invokeNative<void>(command);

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
  if (isTauriRuntime())
    return invokeNative("harness_set_update_check", { enabled });
  browserUpdateCheck = enabled;
  return Promise.resolve(enabled);
}

// Resource telemetry -----------------------------------------------------

export const getResourceTelemetrySnapshot = () =>
  invokeNative<ResourceSnapshot>("get_resource_telemetry_snapshot");

export const getResourceTelemetryHistory = (windowMs: number) =>
  invokeNative<ResourceHistoryResponse>("get_resource_telemetry_history", {
    windowMs,
  });

export const setResourceMonitorActive = (active: boolean) =>
  invokeNative<unknown>("set_resource_monitor_active", { active });
