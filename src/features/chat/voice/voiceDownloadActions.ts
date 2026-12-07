import { isTauriRuntime } from "../../../ports/nativeInvoke";
import {
  startVoiceModelDownloadNative,
  cancelVoiceModelDownloadNative,
} from "../api/chatApi";
import {
  useVoiceStatusStore,
  type VoiceDownloadProgress,
} from "./voiceStatusStore";
import { loadNativeListen } from "../../../ports/nativeEvents";

let listening = false;

/** `refreshStatus` re-reads the voice status once a download ends; each
 *  caller supplies its own so these actions never load the dictation runtime. */
export async function ensureVoiceDownloadListener(
  refreshStatus: () => Promise<unknown>,
) {
  if (listening || !isTauriRuntime()) return;
  listening = true;
  try {
    const listen = await loadNativeListen();
    await listen<VoiceDownloadProgress>("voice-download", ({ payload: p }) => {
      const done =
        p.stage === "ready" || p.stage === "cancelled" || p.stage === "error";
      useVoiceStatusStore.setState((prev) => ({
        downloading: !done,
        ready: p.stage === "ready" ? true : prev.ready,
        downloadProgress: p,
      }));
      if (done) void refreshStatus();
    });
  } catch {
    listening = false;
  }
}

export async function startVoiceModelDownload(
  refreshStatus: () => Promise<unknown>,
) {
  if (!isTauriRuntime()) return;
  await ensureVoiceDownloadListener(refreshStatus);
  useVoiceStatusStore.setState({ downloading: true });
  await startVoiceModelDownloadNative();
}

export async function cancelVoiceModelDownload() {
  if (isTauriRuntime()) await cancelVoiceModelDownloadNative();
}

export function openVoiceSettings() {
  void import("../../../shared/state/agentSettingsState").then((m) =>
    m.useAgentSettingsState.getState().open("Voice"),
  );
}

export function formatBytesCompact(bytes: number): string {
  if (bytes <= 0) return "0 MB";
  const mb = bytes / 1048576;
  return mb < 1000 ? `${Math.round(mb)} MB` : `${(mb / 1024).toFixed(2)} GB`;
}
