import { MAX_CHAT_COMPOSER_BYTES } from "../../domain/chatOwnership";
import { isTauriRuntime, type invokeNative } from "../../ports/nativeInvoke";
import {
  applySelectionMove,
  applySpeech,
  applyUserEdit,
  createReconcilerState,
  fullSessionTranscript,
  setComposing,
  type DictationReconcilerState,
} from "./voice/dictationReconciler";
import {
  useVoiceStatusStore,
  type VoiceStatusSnapshot,
} from "./voice/voiceStatusStore";
export { registerDictationElement } from "./voice/dictationRegistry";
import {
  createFieldDictationHandle,
  type FieldDictationHandle,
  type FieldDictationOpts,
  type FieldDictationUiState,
} from "./voice/fieldDictationController";
export type { FieldDictationHandle, FieldDictationOpts, FieldDictationUiState };

export function mountVoice(
  initialOpts: FieldDictationOpts,
  setUi: (next: Partial<FieldDictationUiState>) => void,
): FieldDictationHandle {
  return createFieldDictationHandle(initialOpts, setUi, {
    createDictation,
    refreshVoiceStatus,
  });
}

let noticeSeq = 0;
let noticeTimer: ReturnType<typeof setTimeout> | null = null;

function notifyClipboardFallback(message: string) {
  const identity = `voice-clip:${++noticeSeq}`;
  if (noticeTimer) clearTimeout(noticeTimer);
  useVoiceStatusStore.setState({
    clipboardNotice: { identity, severity: "info", message },
  });
  noticeTimer = setTimeout(() => {
    if (useVoiceStatusStore.getState().clipboardNotice?.identity === identity) {
      useVoiceStatusStore.setState({ clipboardNotice: null });
    }
  }, 6000);
}

async function writeVoiceClipboardFallback(
  invoke: typeof invokeNative,
  text: string,
  reasonMessage: string,
): Promise<boolean> {
  const trimmed = text.trim();
  if (!trimmed) return false;
  let copied = false;
  if (isTauriRuntime()) {
    try {
      await invoke<void>("write_voice_clipboard_fallback", { text: trimmed });
      copied = true;
    } catch {
      copied = false;
    }
  }
  if (
    !copied &&
    typeof navigator !== "undefined" &&
    navigator.clipboard?.writeText
  ) {
    try {
      await navigator.clipboard.writeText(trimmed);
      copied = true;
    } catch {
      copied = false;
    }
  }
  if (copied) notifyClipboardFallback(reasonMessage);
  return copied;
}

export type DictationInputElement = HTMLTextAreaElement | HTMLInputElement;

export interface VoiceEventPayload {
  id: string;
  kind: "partial" | "final" | "ended" | "error";
  utteranceId?: number;
  text?: string;
  message?: string;
  reason?: string;
}

export interface DictationOptions {
  sequence: number;
  text: string;
  input: DictationInputElement | null;
  getText: () => string;
  maxBytes?: number;
  singleLine?: boolean;
  invoke: typeof invokeNative;
  onText: (text: string) => void;
  onError: (message: string) => void;
  onEnded: () => void;
  onLevel?: (rms: number) => void;
}

export interface DictationController {
  start: () => Promise<boolean>;
  stop: (onError?: (message: string) => void) => void;
  cancel: (opts?: { copyToClipboardIfDismissed?: boolean }) => void;
  getSpokenTranscript: () => string;
}

export async function refreshVoiceStatus(invoke: typeof invokeNative) {
  if (!isTauriRuntime()) {
    useVoiceStatusStore.setState({
      loaded: true,
      supported: false,
      ready: false,
      downloading: false,
    });
    return null;
  }
  try {
    const s = await invoke<VoiceStatusSnapshot>("get_voice_status");
    useVoiceStatusStore.setState({
      loaded: true,
      supported: s.supported,
      ready: s.ready,
      downloading: s.downloading,
      downloadProgress: s.downloadProgress,
      snapshot: s,
    });
    return s;
  } catch {
    useVoiceStatusStore.setState({ loaded: true });
    return null;
  }
}

export function createDictation(
  options: DictationOptions,
): DictationController {
  const maxBytes = options.maxBytes ?? MAX_CHAT_COMPOSER_BYTES;
  const singleLine =
    options.singleLine ??
    (options.input !== null && options.input.tagName === "INPUT");
  const reconcileOpts = { maxBytes, singleLine };
  const id =
    globalThis.crypto?.randomUUID?.() ??
    `voice-${Date.now()}-${options.sequence}`;

  const initialText = options.input?.value ?? options.text;
  let state: DictationReconcilerState = createReconcilerState(
    initialText,
    options.input?.selectionStart ?? initialText.length,
    options.input?.selectionEnd ?? initialText.length,
  );
  let active = true;
  let unlistenInput: (() => void) | undefined;
  let unlistenLevel: (() => void) | undefined;
  let detachDom: (() => void) | undefined;
  let clipboardBackedUp = false;

  const syncSelectionFromDom = () => {
    const el = options.input;
    if (!el || !el.isConnected) return;
    state = applySelectionMove(
      state,
      el.selectionStart ?? state.selectionStart,
      el.selectionEnd ?? state.selectionEnd,
    );
  };

  const handleDomInput = () => {
    const el = options.input;
    if (!el || !active) return;
    const result = applyUserEdit(
      state,
      el.value,
      el.selectionStart ?? el.value.length,
      el.selectionEnd ?? el.value.length,
    );
    state = result.state;
    if (result.sealedUtteranceId !== null) {
      void options
        .invoke("seal_voice_utterance", { id })
        .catch(() => undefined);
    }
  };

  const handleCompositionStart = () => {
    if (!active) return;
    state = setComposing(state, true, reconcileOpts).state;
  };

  const handleCompositionEnd = () => {
    if (!active) return;
    const res = setComposing(state, false, reconcileOpts);
    applyReconcilerResult(res);
  };

  const attachDomListeners = () => {
    const el = options.input;
    if (!el) return;
    el.addEventListener("input", handleDomInput);
    el.addEventListener("select", syncSelectionFromDom);
    el.addEventListener("keyup", syncSelectionFromDom);
    el.addEventListener("mouseup", syncSelectionFromDom);
    el.addEventListener("compositionstart", handleCompositionStart);
    el.addEventListener("compositionend", handleCompositionEnd);
    detachDom = () => {
      el.removeEventListener("input", handleDomInput);
      el.removeEventListener("select", syncSelectionFromDom);
      el.removeEventListener("keyup", syncSelectionFromDom);
      el.removeEventListener("mouseup", syncSelectionFromDom);
      el.removeEventListener("compositionstart", handleCompositionStart);
      el.removeEventListener("compositionend", handleCompositionEnd);
    };
  };

  const backupToClipboard = (text: string, message: string) => {
    if (clipboardBackedUp || !text.trim()) return;
    clipboardBackedUp = true;
    void writeVoiceClipboardFallback(options.invoke, text, message);
  };

  const applyReconcilerResult = (res: ReturnType<typeof applySpeech>) => {
    state = res.state;
    const targetGone = Boolean(options.input && !options.input.isConnected);
    if (res.changed && !targetGone) {
      options.onText(state.text);
      const selStart = state.selectionStart;
      const selEnd = state.selectionEnd;
      queueMicrotask(() => {
        const el = options.input;
        if (!el || !el.isConnected) return;
        if (document.activeElement === el) {
          try {
            el.setSelectionRange(selStart, selEnd);
          } catch {
            // Some input types disallow selection ranges.
          }
        }
      });
    }
    if (res.overflowText) {
      backupToClipboard(
        res.overflowText,
        "Input limit reached — remaining dictation copied to clipboard (press Ctrl+V).",
      );
      close(false);
    } else if (targetGone && res.changed) {
      backupToClipboard(
        fullSessionTranscript(state),
        "Input closed — spoken transcript copied to clipboard (press Ctrl+V).",
      );
    }
  };

  const cleanupListeners = () => {
    detachDom?.();
    detachDom = undefined;
    unlistenInput?.();
    unlistenInput = undefined;
    unlistenLevel?.();
    unlistenLevel = undefined;
  };

  const close = (
    cancelMode: boolean,
    onStopError?: (message: string) => void,
    copyIfDismissed = false,
  ) => {
    if (!active) return;
    active = false;
    const spoken = fullSessionTranscript(state);
    const targetGone = Boolean(options.input && !options.input.isConnected);
    if ((copyIfDismissed || targetGone) && spoken) {
      backupToClipboard(
        spoken,
        "Dictation saved to clipboard — press Ctrl+V to paste.",
      );
    }
    // Always flush buffered speech on stop so zero spoken audio is dropped.
    void options
      .invoke("stop_voice_input", { id, cancel: cancelMode && copyIfDismissed })
      .catch(() => {
        if (!cancelMode) onStopError?.("Dictation could not stop cleanly.");
      })
      .finally(() => {
        cleanupListeners();
      });
  };

  return {
    getSpokenTranscript: () => fullSessionTranscript(state),
    stop: (onStopError) => close(false, onStopError, false),
    cancel: (opts) =>
      close(true, undefined, opts?.copyToClipboardIfDismissed ?? false),
    start: async () => {
      attachDomListeners();
      const { listen } = await import("@tauri-apps/api/event");
      if (!active) {
        cleanupListeners();
        return false;
      }
      unlistenInput = await listen<VoiceEventPayload>(
        "voice-input",
        (event) => {
          const payload = event.payload;
          if (payload.id !== id) return;
          if (payload.kind === "error") {
            const spoken = fullSessionTranscript(state);
            if (spoken && options.input && !options.input.isConnected) {
              backupToClipboard(
                spoken,
                "Dictation interrupted — transcript copied to clipboard.",
              );
            }
            cleanupListeners();
            active = false;
            options.onError(
              payload.message ??
                "Offline dictation failed. Check microphone access.",
            );
            return;
          }
          if (payload.kind === "ended") {
            if (payload.reason === "duration_cap") {
              const spoken = fullSessionTranscript(state);
              if (spoken && options.input && !options.input.isConnected) {
                backupToClipboard(
                  spoken,
                  "Maximum dictation length reached — transcript copied to clipboard.",
                );
              }
            }
            cleanupListeners();
            active = false;
            options.onEnded();
            return;
          }
          if (!payload.text) return;
          const utteranceId = payload.utteranceId ?? 1;
          const res = applySpeech(
            state,
            {
              utteranceId,
              text: payload.text,
              isFinal: payload.kind === "final",
            },
            reconcileOpts,
          );
          applyReconcilerResult(res);
        },
      );
      if (options.onLevel) {
        const onLevel = options.onLevel;
        unlistenLevel = await listen<{ rms: number }>(
          "voice-level",
          (event) => {
            if (active) onLevel(event.payload.rms);
          },
        );
      }
      if (!active) {
        cleanupListeners();
        return false;
      }
      await options.invoke("start_voice_input", { id });
      if (!active) {
        await options.invoke("stop_voice_input", { id, cancel: true });
        cleanupListeners();
        return false;
      }
      return true;
    },
  };
}
