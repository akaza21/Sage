import { create } from "zustand";
import { isTauriRuntime } from "../../../ports/nativeInvoke";

export interface VoicePreferences {
  selectedModel: string;
  inputDeviceId: string | null;
  idleUnloadSecs: number | null;
}

export interface VoiceDownloadProgress {
  stage: "downloading" | "verifying" | "ready" | "cancelled" | "error";
  bytesDownloaded: number;
  totalBytes: number;
  currentFile: string | null;
  message: string | null;
}

export interface WorkerRuntimeInfo {
  workerRunning: boolean;
  modelLoaded: boolean;
  workerPid: number | null;
  idleSeconds: number | null;
}

export interface VoiceStatusSnapshot {
  supported: boolean;
  modelId: string;
  modelDisplayName: string;
  ready: boolean;
  downloading: boolean;
  downloadProgress: VoiceDownloadProgress | null;
  downloadBytes: number;
  diskBytes: number;
  installedBytes: number;
  storageDir: string;
  preferences: VoicePreferences;
  runtime: WorkerRuntimeInfo;
}

export interface VoiceStatusStore {
  loaded?: boolean;
  supported: boolean;
  ready: boolean;
  downloading: boolean;
  downloadProgress?: VoiceDownloadProgress | null;
  snapshot?: VoiceStatusSnapshot | null;
  clipboardNotice?: {
    identity: string;
    severity: "info";
    message: string;
  } | null;
}

export const loadVoiceRuntime = () => import("../composerDictationRuntime");

export const useVoiceStatusStore = create<VoiceStatusStore>(
  () => ({ supported: isTauriRuntime() }) as VoiceStatusStore,
);
