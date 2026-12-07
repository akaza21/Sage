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

const IDLE_PRESETS = [
  { value: "0", label: "Immediately (0 s)", secs: 0 },
  { value: "60", label: "1 minute", secs: 60 },
  { value: "300", label: "5 minutes (Default)", secs: 300 },
  { value: "900", label: "15 minutes", secs: 900 },
  { value: "never", label: "Never", secs: null },
] as const;

const idleSelectValue = (secs: number | null | undefined) =>
  secs === null
    ? "never"
    : secs === 0 || secs === 60 || secs === 300 || secs === 900
      ? String(secs)
      : "300";

const refreshVoice = () =>
  loadVoiceRuntime().then((m) => m.refreshVoiceStatus(invokeNative));

export default function AgentVoiceSettings() {
  const ready = useVoiceStatusStore((s) => s.ready);
  const supported = useVoiceStatusStore((s) => s.supported);
  const downloading = useVoiceStatusStore((s) => s.downloading);
  const progress = useVoiceStatusStore((s) => s.downloadProgress);
  const snapshot = useVoiceStatusStore((s) => s.snapshot);
  const [devices, setDevices] = useState<VoiceInputDevice[]>([]);
  const [testingMic, setTestingMic] = useState(false);
  const [micLevel, setMicLevel] = useState(0);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    void ensureVoiceDownloadListener(refreshVoice);
    void refreshVoice();
    if (!isTauriRuntime()) return;
    let active = true;
    void invokeNative<VoiceInputDevice[]>("list_voice_input_devices").then(
      (list) => active && setDevices(list),
      () => undefined,
    );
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
        const stop = await listen<{ rms: number }>("voice-level", (event) => {
          if (active) setMicLevel(Math.min(1, event.payload.rms * 4));
        });
        if (!active) {
          stop();
          return;
        }
        unlisten = stop;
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

  const runVoiceAction = async (
    task: () => Promise<void>,
    fallback: string,
    busy?: string,
  ) => {
    if (!isTauriRuntime()) return;
    if (busy) setBusyAction(busy);
    setError(null);
    try {
      await task();
    } catch (cause) {
      setError(typeof cause === "string" ? cause : fallback);
    } finally {
      if (busy) setBusyAction(null);
    }
  };

  const updatePrefs = (patch: Partial<VoicePreferences>) =>
    runVoiceAction(async () => {
      await invokeNative<VoicePreferences>("set_voice_preferences", {
        preferences: { ...prefs, ...patch },
      });
      await refreshVoice();
    }, "Could not save voice preferences.");

  const invokeAndRefresh = (cmd: string, fallback: string, busy: string) =>
    runVoiceAction(
      async () => {
        await invokeNative<void>(cmd);
        await refreshVoice();
      },
      fallback,
      busy,
    );

  const toggleMicTest = () => {
    if (!isTauriRuntime()) return;
    if (testingMic) {
      setError(null);
      setTestingMic(false);
      return invokeNative<void>("stop_voice_mic_test").catch(() => undefined);
    }
    return runVoiceAction(async () => {
      await invokeNative<void>("start_voice_mic_test", {
        deviceId: prefs.inputDeviceId,
      });
      setTestingMic(true);
    }, "Could not start microphone test.");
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
      {error && (
        <p className="agent-voice-settings__error" role="alert">
          {error}
        </p>
      )}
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
                onClick={() =>
                  void invokeAndRefresh(
                    "delete_voice_model",
                    "Could not delete voice model.",
                    "delete",
                  )
                }
              >
                {busyAction === "delete" ? "Deleting…" : "Delete model"}
              </button>
            ) : (
              <button
                type="button"
                className="button button--compact button--primary"
                disabled={!supported}
                onClick={() => void startVoiceModelDownload(refreshVoice)}
              >
                Download model (~{formatBytesCompact(totalBytes)})
              </button>
            )}
          </div>
        </SettingsRow>
        {downloading && progress && (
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
        )}
        {!downloading && progress?.stage === "error" && progress.message && (
          <p className="agent-voice-settings__error" role="alert">
            {progress.message}
          </p>
        )}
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
            onChange={(e) =>
              void updatePrefs({
                inputDeviceId:
                  e.target.value === "default" ? null : e.target.value,
              })
            }
          >
            <option value="default">System default microphone</option>
            {devices.map((d) => (
              <option key={d.id} value={d.id}>
                {d.name}
                {d.isDefault ? " (Default)" : ""}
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
            onChange={(e) => {
              const p = IDLE_PRESETS.find((x) => x.value === e.target.value);
              if (p) void updatePrefs({ idleUnloadSecs: p.secs });
            }}
          >
            {IDLE_PRESETS.map((p) => (
              <option key={p.value} value={p.value}>
                {p.label}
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
            onClick={() =>
              void invokeAndRefresh(
                "unload_voice_worker",
                "Could not unload voice worker.",
                "unload",
              )
            }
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
