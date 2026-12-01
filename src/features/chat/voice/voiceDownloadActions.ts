import { invokeNative, isTauriRuntime } from "../../../ports/nativeInvoke";
import {
  loadVoiceRuntime,
  useVoiceStatusStore,
  type VoiceDownloadProgress,
} from "./voiceStatusStore";

let listening = false;

export async function ensureVoiceDownloadListener() {
  if (listening || !isTauriRuntime()) return;
  listening = true;
  try {
    const { listen } = await import("@tauri-apps/api/event");
    await listen<VoiceDownloadProgress>("voice-download", ({ payload: p }) => {
      const done =
        p.stage === "ready" || p.stage === "cancelled" || p.stage === "error";
      useVoiceStatusStore.setState((prev) => ({
        downloading: !done,
        ready: p.stage === "ready" ? true : prev.ready,
        downloadProgress: p,
      }));
      if (done) {
        void loadVoiceRuntime().then((m) => m.refreshVoiceStatus(invokeNative));
      }
    });
  } catch {
    listening = false;
  }
}

export async function startVoiceModelDownload() {
  if (!isTauriRuntime()) return;
  await ensureVoiceDownloadListener();
  useVoiceStatusStore.setState({ downloading: true });
  await invokeNative<void>("start_voice_model_download");
}

export async function cancelVoiceModelDownload() {
  if (isTauriRuntime()) await invokeNative<void>("cancel_voice_model_download");
}

export function openVoiceSettings() {
  void import("../../settings/agentSettingsState").then((m) =>
    m.useAgentSettingsState.getState().open("Voice"),
  );
}

export function formatBytesCompact(bytes: number): string {
  if (bytes <= 0) return "0 MB";
  const mb = bytes / 1048576;
  return mb < 1000 ? `${Math.round(mb)} MB` : `${(mb / 1024).toFixed(2)} GB`;
}
