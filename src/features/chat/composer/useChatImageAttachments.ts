import { useEffect, useRef, useState } from "react";
import { useWorkbenchStore } from "../../../app/store";
import {
  attachedContextKey,
  type AttachedContext,
} from "../../../domain/attachedContext";
import { isTauriRuntime } from "../../../ports/nativeInvoke";

const transfer = () => import("./chatImageTransfer");

// The store and the chat that owns this composer, captured for one action.
function capture(chatId: string | undefined) {
  const state = useWorkbenchStore.getState();
  const owner = chatId ?? state.activeTabId ?? undefined;
  return { state, intent: owner ? state.captureChatOwnership(owner) : null };
}

export function useChatImageAttachments(
  chatId: string | undefined,
  attachedContext: readonly AttachedContext[],
) {
  const [imagePreviews, setImagePreviews] = useState<Record<string, string>>(
    {},
  );
  const [imageUploading, setImageUploading] = useState(false);
  const imageUploadBusy = useRef(false);
  // Artifact id to its thumbnail's object URL, or null while it is read.
  const thumbnails = useRef(new Map<string, string | null>());
  // Local object URLs created eagerly on drop/paste/pick before native upload settles.
  const pendingFiles = useRef<
    { chatId: string; label: string; byteLength: number; url: string }[]
  >([]);
  // Kept through a removal until native code confirms it, for a rollback.
  const removing = useRef(new Set<string>());
  const imageIds = attachedContext
    .flatMap((context) =>
      context.kind === "image" ? [context.artifactId] : [],
    )
    .join();

  function publish() {
    setImagePreviews(
      Object.fromEntries(
        [...thumbnails.current].filter((entry) => entry[1]),
      ) as Record<string, string>,
    );
  }

  function release(id: string) {
    const url = thumbnails.current.get(id);
    if (url && typeof URL.revokeObjectURL === "function")
      URL.revokeObjectURL(url);
    thumbnails.current.delete(id);
  }

  function takePendingUrl(
    ownerChatId: string,
    label: string,
    byteLength: number,
  ): string | null {
    let index = pendingFiles.current.findIndex(
      (entry) =>
        entry.chatId === ownerChatId &&
        entry.label === label &&
        entry.byteLength === byteLength,
    );
    if (index < 0) {
      index = pendingFiles.current.findIndex(
        (entry) => entry.chatId === ownerChatId && entry.label === label,
      );
    }
    if (index < 0) return null;
    return pendingFiles.current.splice(index, 1)[0]!.url;
  }

  useEffect(() => {
    const ids = new Set(imageIds.split(","));
    const loaded = thumbnails.current;
    const stale = [...loaded.keys()].filter(
      (id) => !ids.has(id) && !removing.current.has(id),
    );
    stale.forEach(release);
    let published = stale.length > 0;
    const { intent } = capture(chatId);
    if (intent && isTauriRuntime()) {
      for (const context of attachedContext) {
        if (context.kind !== "image") continue;
        const id = context.artifactId;
        if (!id || loaded.has(id)) continue;
        const localUrl = takePendingUrl(
          intent.chatId,
          context.label,
          context.byteLength,
        );
        if (localUrl) {
          loaded.set(id, localUrl);
          published = true;
          continue;
        }
        loaded.set(id, null);
        void transfer()
          .then(({ readChatImageThumbnail }) =>
            readChatImageThumbnail(intent, id),
          )
          .then((thumbnail) => {
            if (!thumbnail || loaded.get(id) !== null) return;
            loaded.set(id, URL.createObjectURL(thumbnail));
            publish();
          });
      }
    }
    if (published) publish();
  }, [attachedContext, chatId, imageIds]);

  useEffect(() => {
    const loaded = thumbnails.current;
    const pending = pendingFiles.current;
    return () => {
      if (typeof URL.revokeObjectURL === "function") {
        for (const url of loaded.values()) if (url) URL.revokeObjectURL(url);
        for (const entry of pending) URL.revokeObjectURL(entry.url);
      }
      loaded.clear();
      pending.length = 0;
    };
  }, []);

  async function addImages(files: File[]) {
    if (imageUploadBusy.current) return;
    const { state, intent } = capture(chatId);
    if (!intent || !isTauriRuntime()) return;
    const existing = state.chatUiById[intent.chatId]?.attachedContext ?? [];
    if (
      existing.filter((context) => context.kind === "image").length +
        files.length >
      4
    )
      return;
    const batch =
      typeof URL.createObjectURL === "function"
        ? files.map((file) => ({
            chatId: intent.chatId,
            label: file.name.slice(0, 80),
            byteLength: file.size,
            url: URL.createObjectURL(file),
          }))
        : [];
    pendingFiles.current.push(...batch);
    imageUploadBusy.current = true;
    setImageUploading(true);
    try {
      const { uploadChatImages } = await transfer();
      await uploadChatImages(intent, files);
      const current =
        useWorkbenchStore.getState().chatUiById[intent.chatId]
          ?.attachedContext ?? [];
      let attached = false;
      for (const context of current) {
        if (
          context.kind === "image" &&
          !thumbnails.current.has(context.artifactId)
        ) {
          const url = takePendingUrl(
            intent.chatId,
            context.label,
            context.byteLength,
          );
          if (url) {
            thumbnails.current.set(context.artifactId, url);
            attached = true;
          }
        }
      }
      if (attached) publish();
    } catch (error) {
      useWorkbenchStore.getState().setChatActionState(intent, {
        sending: false,
        error:
          error instanceof Error ? error.message : "Could not attach image.",
      });
    } finally {
      for (const entry of batch) {
        const idx = pendingFiles.current.indexOf(entry);
        if (idx >= 0) {
          pendingFiles.current.splice(idx, 1);
          if (typeof URL.revokeObjectURL === "function")
            URL.revokeObjectURL(entry.url);
        }
      }
      imageUploadBusy.current = false;
      setImageUploading(false);
    }
  }

  function removeAttachedContext(context: AttachedContext) {
    const contextKey = attachedContextKey(context);
    const { state, intent } = capture(chatId);
    if (!intent) return;
    const image = state.chatUiById[intent.chatId]?.attachedContext.find(
      (context) =>
        context.kind === "image" && attachedContextKey(context) === contextKey,
    );
    if (!image || image.kind !== "image") {
      state.detachChatContext(intent, contextKey);
      return;
    }
    const id = image.artifactId;
    removing.current.add(id);
    if (!state.detachChatContext(intent, contextKey)) {
      removing.current.delete(id);
      return;
    }
    void transfer()
      .then(({ removeChatImage }) => removeChatImage(intent, id))
      .then(() => {
        removing.current.delete(id);
        release(id);
        publish();
      })
      .catch(() => {
        removing.current.delete(id);
        if (!useWorkbenchStore.getState().attachChatContext(intent, image)) {
          release(id);
          publish();
        }
        useWorkbenchStore.getState().setChatActionState(intent, {
          sending: false,
          error: "Could not retire the removed image.",
        });
      });
  }

  return { imagePreviews, imageUploading, addImages, removeAttachedContext };
}
