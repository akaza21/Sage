import { invokeNative } from "../../../ports/nativeInvoke";
import type { VoicePreferences } from "../../chat";

export interface VoiceInputDevice {
  id: string;
  name: string;
  isDefault: boolean;
}

export type VoiceMaintenanceCommand =
  "delete_voice_model" | "unload_voice_worker";

export const listVoiceInputDevices = () =>
  invokeNative<VoiceInputDevice[]>("list_voice_input_devices");

export const setVoicePreferences = (preferences: VoicePreferences) =>
  invokeNative<VoicePreferences>("set_voice_preferences", { preferences });

export const startVoiceMicTest = (deviceId: string | null) =>
  invokeNative<void>("start_voice_mic_test", { deviceId });

export const stopVoiceMicTest = () => invokeNative<void>("stop_voice_mic_test");

export const runVoiceMaintenance = (command: VoiceMaintenanceCommand) =>
  invokeNative<void>(command);

export const IDLE_PRESETS = [
  { value: "0", label: "Immediately (0 s)", secs: 0 },
  { value: "60", label: "1 minute", secs: 60 },
  { value: "300", label: "5 minutes (Default)", secs: 300 },
  { value: "900", label: "15 minutes", secs: 900 },
  { value: "never", label: "Never", secs: null },
] as const;

export const idleSelectValue = (secs: number | null | undefined) => {
  if (secs === null) {
    return "never";
  }
  if (secs === 0 || secs === 60 || secs === 300 || secs === 900) {
    return String(secs);
  }
  return "300";
};

export function idleSecondsFromChoice(
  choice: string,
): number | null | undefined {
  const preset = IDLE_PRESETS.find((entry) => entry.value === choice);
  if (!preset) {
    return undefined;
  }
  return preset.secs;
}
