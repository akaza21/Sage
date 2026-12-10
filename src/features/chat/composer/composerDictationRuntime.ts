import { MAX_CHAT_COMPOSER_BYTES } from "../../../domain/chatOwnership";
import { isTauriRuntime } from "../../../ports/nativeInvoke";
import type { VoiceNativeInvoke } from "../api/chatApi";
import {
  applySelectionMove,
  applySpeech,
  applyUserEdit,
  createReconcilerState,
  fullSessionTranscript,
  setComposing,
  type DictationReconcilerState,
} from "../voice/dictationReconciler";
import { useVoiceStatusStore } from "../voice/voiceStatusStore";
export { registerDictationElement } from "../voice/dictationRegistry";
import {
  createFieldDictationHandle,
  type DictationController,
  type DictationInputElement,
  type DictationOptions,
  type FieldDictationHandle,
  type FieldDictationOpts,
  type FieldDictationUiState,
} from "../voice/fieldDictationController";
import { loadNativeListen } from "../../../ports/nativeEvents";
import { refreshVoiceStatus } from "../voice/VoiceUnreadyPopover";
export { refreshVoiceStatus };
export type {
  DictationInputElement,
  FieldDictationHandle,
  FieldDictationOpts,
  FieldDictationUiState,
};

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
  invoke: VoiceNativeInvoke,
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

export interface VoiceEventPayload {
  id: string;
  kind: "partial" | "final" | "ended" | "error";
  utteranceId?: number;
  text?: string;
  message?: string;
  reason?: string;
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
  let discardTrailing = false;
  let unlistenInput: (() => void) | undefined;
  let unlistenLevel: (() => void) | undefined;
  let detachDom: (() => void) | undefined;
  let clipboardBackedUp = false;
  let lastSpanStart = -1;
  let lastSpanEnd = -1;

  const emitActiveSpan = (span: { start: number; end: number } | null) => {
    const start = span ? span.start : -1;
    const end = span ? span.end : -1;
    if (start === lastSpanStart && end === lastSpanEnd) return;
    lastSpanStart = start;
    lastSpanEnd = end;
    options.onActiveSpan?.(span ? { start, end } : null);
  };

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
    emitActiveSpan(state.activeSpan);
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
    const pairs: [string, EventListener][] = [
      ["input", handleDomInput],
      ["select", syncSelectionFromDom],
      ["keyup", syncSelectionFromDom],
      ["mouseup", syncSelectionFromDom],
      ["compositionstart", handleCompositionStart],
      ["compositionend", handleCompositionEnd],
    ];
    for (const [ev, fn] of pairs) el.addEventListener(ev, fn);
    detachDom = () => {
      for (const [ev, fn] of pairs) el.removeEventListener(ev, fn);
    };
  };

  const backupToClipboard = (text: string, message: string) => {
    if (clipboardBackedUp || !text.trim()) return;
    clipboardBackedUp = true;
    void writeVoiceClipboardFallback(options.invoke, text, message);
  };

  const backupIfGone = (msg: string) => {
    const spoken = fullSessionTranscript(state);
    if (spoken && options.input && !options.input.isConnected)
      backupToClipboard(spoken, msg);
  };

  const applyReconcilerResult = (res: ReturnType<typeof applySpeech>) => {
    state = res.state;
    emitActiveSpan(state.activeSpan);
    const targetGone = Boolean(options.input && !options.input.isConnected);
    if (res.changed && !targetGone) {
      options.onText(state.text);
      const selStart = state.selectionStart;
      const selEnd = state.selectionEnd;
      queueMicrotask(() => {
        const el = options.input;
        if (!el?.isConnected || document.activeElement !== el) return;
        try {
          el.setSelectionRange(selStart, selEnd);
        } catch {
          // Some input types disallow selection ranges.
        }
      });
    }
    if (res.overflowText) {
      backupToClipboard(
        res.overflowText,
        "Input limit reached — remaining dictation copied to clipboard (press Ctrl+V).",
      );
      close(false);
    } else if (res.changed) {
      backupIfGone(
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
    discard = false,
  ) => {
    if (!active) return;
    active = false;
    discardTrailing = discard;
    emitActiveSpan(null);
    if (discard) {
      cleanupListeners();
      void options
        .invoke("stop_voice_input", { id, cancel: true })
        .catch(() => undefined);
      return;
    }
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
    stop: (onStopError) => close(false, onStopError, false, false),
    cancel: (opts) =>
      close(
        true,
        undefined,
        opts?.copyToClipboardIfDismissed ?? false,
        opts?.discard ?? false,
      ),
    start: async () => {
      attachDomListeners();
      const listen = await loadNativeListen();
      if (!active) {
        cleanupListeners();
        return false;
      }
      unlistenInput = await listen<VoiceEventPayload>(
        "voice-input",
        (event) => {
          const payload = event.payload;
          if (discardTrailing || payload.id !== id) return;
          if (payload.kind === "error") {
            emitActiveSpan(null);
            backupIfGone(
              "Dictation interrupted — transcript copied to clipboard.",
            );
            cleanupListeners();
            active = false;
            options.onError(
              payload.message ??
                "Offline dictation failed. Check microphone access.",
            );
            return;
          }
          if (payload.kind === "ended") {
            emitActiveSpan(null);
            if (payload.reason === "duration_cap")
              backupIfGone(
                "Maximum dictation length reached — transcript copied to clipboard.",
              );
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
