import type { ComponentType, RefObject } from "react";
import { isTauriRuntime } from "../../../ports/nativeInvoke";
import { voiceNativeInvoke, type VoiceNativeInvoke } from "../api/chatApi";
import { registerDictationElement } from "./dictationRegistry";
import { useVoiceStatusStore } from "./voiceStatusStore";
import VoiceUnreadyPopover from "./VoiceUnreadyPopover";

export interface FieldDictationDeps {
  createDictation: (options: DictationOptions) => DictationController;
  refreshVoiceStatus: (invoke: VoiceNativeInvoke) => Promise<unknown>;
}

export interface FieldDictationOpts {
  text: string;
  onTextChange: (value: string) => void;
  scope: string;
  suspended: boolean;
  inputRef: RefObject<DictationInputElement | null>;
  maxBytes?: number;
  singleLine?: boolean;
  copyOnDismiss?: boolean;
}

interface VoiceUnreadyPopoverProps {
  id?: string;
  triggerRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}

export interface FieldDictationUiState {
  listening: boolean;
  error: string | null;
  unreadyOpen: boolean;
  Popover: ComponentType<VoiceUnreadyPopoverProps> | null;
  closeUnready: () => void;
}

export interface FieldDictationHandle {
  sync: (opts: FieldDictationOpts) => void;
  start: () => Promise<void>;
  stop: () => void;
  cancel: (copy?: boolean) => void;
  toggle: () => void;
  closeUnready: () => void;
  dispose: () => void;
}

export function createFieldDictationHandle(
  initialOpts: FieldDictationOpts,
  setUi: (next: Partial<FieldDictationUiState>) => void,
  deps: FieldDictationDeps,
): FieldDictationHandle {
  const { createDictation, refreshVoiceStatus } = deps;
  let opts = initialOpts;
  let ui: Partial<FieldDictationUiState> = {};
  const onUi = (patch: Partial<FieldDictationUiState>) => {
    ui = { ...ui, ...patch };
    setUi(ui);
  };
  let rec: DictationController | null = null;
  let gen = 0;
  let listening = false;
  let disposed = false;
  let unregister: (() => void) | undefined;

  const setListening = (next: boolean) => {
    listening = next;
    onUi({ listening: next });
  };

  const end = (copy = false) => {
    if (!rec && !listening) return;
    const epoch = ++gen;
    const cur = rec;
    rec = null;
    setListening(false);
    if (!cur) return;
    if (copy) cur.cancel({ copyToClipboardIfDismissed: true });
    else cur.stop((m) => gen === epoch && onUi({ error: m }));
  };

  const start = async () => {
    const store = useVoiceStatusStore.getState();
    if (!store.supported || opts.suspended || disposed) return;
    if (!store.ready) {
      void refreshVoiceStatus(voiceNativeInvoke);
      onUi({
        unreadyOpen: true,
        Popover: VoiceUnreadyPopover,
        closeUnready: () => onUi({ unreadyOpen: false }),
      });
      return;
    }
    end(false);
    const req = gen;
    onUi({ error: null, unreadyOpen: false });
    try {
      const cur = createDictation({
        sequence: req,
        text: opts.text,
        input: opts.inputRef.current,
        getText: () => opts.inputRef.current?.value ?? opts.text,
        maxBytes: opts.maxBytes,
        singleLine: opts.singleLine,
        invoke: voiceNativeInvoke,
        onText: (v) => opts.onTextChange(v),
        onError: (m) => {
          rec = null;
          setListening(false);
          onUi({ error: m });
        },
        onEnded: () => {
          rec = null;
          setListening(false);
        },
      });
      rec = cur;
      if ((await cur.start()) && gen === req && !disposed) {
        setListening(true);
      }
    } catch (e) {
      if (gen !== req || disposed) return;
      rec = null;
      setListening(false);
      onUi({
        error: typeof e === "string" ? e : "Offline dictation could not start.",
      });
    }
  };

  const toggle = () => {
    if (rec || listening) end(false);
    else void start();
  };

  const bindElement = () => {
    unregister?.();
    unregister = undefined;
    if (!opts.suspended && !disposed) {
      if (!useVoiceStatusStore.getState().loaded && isTauriRuntime()) {
        void refreshVoiceStatus(voiceNativeInvoke);
      }
      unregister = registerDictationElement(opts.inputRef.current, {
        isListening: () => Boolean(rec),
        toggle,
      });
    }
  };

  bindElement();

  return {
    sync(next) {
      const prevScope = opts.scope;
      const prevSuspended = opts.suspended;
      opts = next;
      if (prevScope !== next.scope || (!prevSuspended && next.suspended)) {
        end(Boolean(next.copyOnDismiss));
        if (ui.unreadyOpen) onUi({ unreadyOpen: false });
      }
      if (prevSuspended !== next.suspended) {
        bindElement();
      }
    },
    start,
    stop: () => end(false),
    cancel: (copy = Boolean(opts.copyOnDismiss)) => end(copy),
    toggle,
    closeUnready: () => onUi({ unreadyOpen: false }),
    dispose() {
      disposed = true;
      unregister?.();
      unregister = undefined;
      end(Boolean(opts.copyOnDismiss));
    },
  };
}

export type DictationInputElement = HTMLTextAreaElement | HTMLInputElement;

export interface DictationOptions {
  sequence: number;
  text: string;
  input: DictationInputElement | null;
  getText: () => string;
  maxBytes?: number;
  singleLine?: boolean;
  invoke: VoiceNativeInvoke;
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
