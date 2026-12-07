import { useEffect, useState } from "react";
import { invokeNative, isTauriRuntime } from "../../ports/nativeInvoke";
import { usesMetaModifier } from "../../ui/shortcutLabel";
import { SettingsRow } from "./SettingsRow";
import { loadVoiceRuntime } from "../chat/voice/voiceRuntimeLoader";
import {
  useVoiceStatusStore,
  type VoicePreferences,
} from "../chat/voice/voiceStatusStore";
import {
  cancelVoiceModelDownload,
  ensureVoiceDownloadListener,
  formatBytesCompact,
  startVoiceModelDownload,
} from "../chat/voice/voiceDownloadActions";
import "./agent-voice-settings.css";
import { loadNativeListen } from "../../ports/nativeEvents";

interface VoiceInputDevice {
  id: string;
  name: string;
  isDefault: boolean;
}

const IDLE_PRESETS: ReadonlyArray<{
  value: string;
  label: string;
  secs: number | null;
}> = [
  { value: "0", label: "Immediately (0 s)", secs: 0 },
  { value: "60", label: "1 minute", secs: 60 },
  { value: "300", label: "5 minutes (Default)", secs: 300 },
  { value: "900", label: "15 minutes", secs: 900 },
  { value: "never", label: "Never", secs: null },
];

function idleSelectValue(secs: number | null | undefined): string {
  if (secs === null) return "never";
  if (secs === 0 || secs === 60 || secs === 300 || secs === 900)
    return String(secs);
  return "300";
}

const refreshAfterDownload = () =>
  loadVoiceRuntime().then((m) => m.refreshVoiceStatus(invokeNative));

export default function AgentVoiceSettings() {
  const ready = useVoiceStatusStore((s) => s.ready);
  const supported = useVoiceStatusStore((s) => s.supported);
  const downloading = useVoiceStatusStore((s) => s.downloading);
  const progress = useVoiceStatusStore((s) => s.downloadProgress);
  const snapshot = useVoiceStatusStore((s) => s.snapshot);
  const refresh = () =>
    loadVoiceRuntime().then((m) => m.refreshVoiceStatus(invokeNative));

  const [devices, setDevices] = useState<VoiceInputDevice[]>([]);
  const [testingMic, setTestingMic] = useState(false);
  const [micLevel, setMicLevel] = useState(0);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    void ensureVoiceDownloadListener(refreshAfterDownload);
    void loadVoiceRuntime().then((m) => m.refreshVoiceStatus(invokeNative));
    if (!isTauriRuntime()) return;
    let active = true;
    void invokeNative<VoiceInputDevice[]>("list_voice_input_devices")
      .then((list) => {
        if (active) setDevices(list);
      })
      .catch(() => {
        // Leave device list empty if enumeration fails.
      });
    return () => {
      active = false;
    };
  }, []);

  // Stop microphone test automatically if user leaves Settings > Voice.
  useEffect(() => {
    if (!testingMic || !isTauriRuntime()) return;
    let active = true;
    let unlisten: (() => void) | undefined;
    void (async () => {
      try {
        const listen = await loadNativeListen();
        if (!active) return;
        unlisten = await listen<{ rms: number }>("voice-level", (event) => {
          if (active) setMicLevel(Math.min(1, event.payload.rms * 4));
        });
      } catch {
        // Ignore listener failure.
      }
    })();
    return () => {
      active = false;
      unlisten?.();
      setMicLevel(0);
      void invokeNative<void>("stop_voice_mic_test").catch(() => undefined);
    };
  }, [testingMic]);

  const prefs: VoicePreferences = snapshot?.preferences ?? {
    selectedModel: "parakeet-tdt-0.6b-v3",
    inputDeviceId: null,
    idleUnloadSecs: 300,
  };

  const updatePrefs = async (patch: Partial<VoicePreferences>) => {
    if (!isTauriRuntime()) return;
    setError(null);
    const next: VoicePreferences = { ...prefs, ...patch };
    try {
      await invokeNative<VoicePreferences>("set_voice_preferences", {
        preferences: next,
      });
      await refresh();
    } catch (cause) {
      setError(
        typeof cause === "string" ? cause : "Could not save voice preferences.",
      );
    }
  };

  const handleDeleteModel = async () => {
    if (!isTauriRuntime()) return;
    setBusyAction("delete");
    setError(null);
    try {
      await invokeNative<void>("delete_voice_model");
      await refresh();
    } catch (cause) {
      setError(
        typeof cause === "string" ? cause : "Could not delete voice model.",
      );
    } finally {
      setBusyAction(null);
    }
  };

  const handleUnloadNow = async () => {
    if (!isTauriRuntime()) return;
    setBusyAction("unload");
    setError(null);
    try {
      await invokeNative<void>("unload_voice_worker");
      await refresh();
    } catch (cause) {
      setError(
        typeof cause === "string" ? cause : "Could not unload voice worker.",
      );
    } finally {
      setBusyAction(null);
    }
  };

  const toggleMicTest = async () => {
    if (!isTauriRuntime()) return;
    setError(null);
    if (testingMic) {
      setTestingMic(false);
      await invokeNative<void>("stop_voice_mic_test").catch(() => undefined);
      return;
    }
    try {
      await invokeNative<void>("start_voice_mic_test", {
        deviceId: prefs.inputDeviceId,
      });
      setTestingMic(true);
    } catch (cause) {
      setError(
        typeof cause === "string" ? cause : "Could not start microphone test.",
      );
    }
  };

  const totalBytes =
    progress?.totalBytes || snapshot?.downloadBytes || 676_000_000;
  const doneBytes = progress?.bytesDownloaded ?? 0;
  const pct =
    totalBytes > 0
      ? Math.min(100, Math.round((doneBytes / totalBytes) * 100))
      : 0;
  const chord = usesMetaModifier() ? "\u2318\u21E7D" : "Ctrl+Shift+D";

  return (
    <div className="agent-voice-settings">
      {error ? (
        <p className="agent-voice-settings__error" role="alert">
          {error}
        </p>
      ) : null}

      <section
        className="agent-settings__card"
        aria-label="Offline speech model"
      >
        <SettingsRow
          title={
            snapshot?.modelDisplayName ??
            "Parakeet TDT 0.6B v3 (Multilingual, INT8)"
          }
          description={
            !supported
              ? "Offline voice dictation is unavailable on this platform."
              : ready
                ? `Downloaded and verified (${formatBytesCompact(snapshot?.installedBytes ?? totalBytes)} on disk). Runs 100% locally.`
                : `Not downloaded. One-time ~${formatBytesCompact(totalBytes)} SHA-256 verified download; runs 100% offline.`
          }
        >
          <div className="agent-voice-settings__actions">
            {downloading ? (
              <button
                type="button"
                className="button button--compact"
                onClick={() => void cancelVoiceModelDownload()}
              >
                Cancel download
              </button>
            ) : ready ? (
              <button
                type="button"
                className="button button--compact"
                disabled={busyAction !== null}
                onClick={() => void handleDeleteModel()}
              >
                {busyAction === "delete" ? "Deleting…" : "Delete model"}
              </button>
            ) : (
              <button
                type="button"
                className="button button--compact button--primary"
                disabled={!supported}
                onClick={() =>
                  void startVoiceModelDownload(refreshAfterDownload)
                }
              >
                Download model (~{formatBytesCompact(totalBytes)})
              </button>
            )}
          </div>
        </SettingsRow>

        {downloading && progress ? (
          <div className="agent-voice-settings__progress" role="status">
            <div className="agent-voice-settings__bar" aria-hidden="true">
              <div style={{ width: `${pct}%` }} />
            </div>
            <span className="agent-voice-settings__meta">
              {progress.stage === "verifying"
                ? (progress.message ?? "Verifying SHA-256 checksum…")
                : `${formatBytesCompact(doneBytes)} / ${formatBytesCompact(totalBytes)} (${pct}%)${progress.currentFile ? ` · ${progress.currentFile}` : ""}`}
            </span>
          </div>
        ) : null}

        {!downloading && progress?.stage === "error" && progress.message ? (
          <p className="agent-voice-settings__error" role="alert">
            {progress.message}
          </p>
        ) : null}
      </section>

      <section className="agent-settings__card" aria-label="Microphone">
        <SettingsRow
          title="Input device"
          description="Choose which microphone Sage listens to during voice dictation."
        >
          <select
            aria-label="Microphone input device"
            className="select agent-voice-settings__select"
            disabled={!supported}
            value={prefs.inputDeviceId ?? "default"}
            onChange={(event) => {
              const raw = event.target.value;
              void updatePrefs({
                inputDeviceId: raw === "default" ? null : raw,
              });
            }}
          >
            <option value="default">System default microphone</option>
            {devices.map((device) => (
              <option key={device.id} value={device.id}>
                {device.name}
                {device.isDefault ? " (Default)" : ""}
              </option>
            ))}
          </select>
        </SettingsRow>

        <SettingsRow
          title="Microphone test"
          description="Verify input signal locally without starting a transcription."
        >
          <div className="agent-voice-settings__mic-test">
            <div className="agent-voice-settings__meter" aria-hidden="true">
              <div style={{ width: `${Math.round(micLevel * 100)}%` }} />
            </div>
            <button
              type="button"
              className="button button--compact"
              disabled={!supported}
              aria-pressed={testingMic}
              onClick={() => void toggleMicTest()}
            >
              {testingMic ? "Stop test" : "Test microphone"}
            </button>
          </div>
        </SettingsRow>
      </section>

      <section
        className="agent-settings__card"
        aria-label="Memory and idle unload"
      >
        <SettingsRow
          title="Unload model after idle"
          description="Automatically stop the offline speech worker after inactivity to return memory to the OS."
        >
          <select
            aria-label="Unload model after idle"
            className="select agent-voice-settings__select"
            disabled={!supported}
            value={idleSelectValue(prefs.idleUnloadSecs)}
            onChange={(event) => {
              const preset = IDLE_PRESETS.find(
                (p) => p.value === event.target.value,
              );
              if (preset) void updatePrefs({ idleUnloadSecs: preset.secs });
            }}
          >
            {IDLE_PRESETS.map((preset) => (
              <option key={preset.value} value={preset.value}>
                {preset.label}
              </option>
            ))}
          </select>
        </SettingsRow>

        <SettingsRow
          title="Speech worker status"
          description={
            snapshot?.runtime.modelLoaded
              ? `Loaded in separate worker process (PID ${snapshot.runtime.workerPid ?? "?"}).`
              : "Unloaded (0 MB worker memory)."
          }
        >
          <button
            type="button"
            className="button button--compact"
            disabled={!snapshot?.runtime.workerRunning || busyAction !== null}
            onClick={() => void handleUnloadNow()}
          >
            {busyAction === "unload" ? "Unloading…" : "Unload now"}
          </button>
        </SettingsRow>

        <SettingsRow
          title="Dictation shortcut"
          description={`Press ${chord} from any composer or annotation box to start or stop dictation.`}
        >
          <kbd className="agent-voice-settings__kbd">{chord}</kbd>
        </SettingsRow>
      </section>
    </div>
  );
}
