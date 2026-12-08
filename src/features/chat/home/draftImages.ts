import {
  dispatchUpdateNewChatDraft,
  readNewChatDraft,
} from "../state/lazySelectors";
import {
  dispatchCaptureChatOwnership,
  dispatchDetachChatContext,
  readChatUiById,
} from "../../../app/workbenchReads";
import { chatAccessDraftPort } from "../state/chatAccessDraftPort";
import type { DraftImage } from "../state/newChatDraftSlice";
import {
  attachedContextKey,
  MAX_PROMPT_IMAGES,
} from "../../../domain/attachedContext";

const draftOf = () => readNewChatDraft();

/**
 * Loaded only once a new-chat draft takes its first image, or sends with one.
 * Chips join the draft that accepted the files at once, at most
 * MAX_PROMPT_IMAGES; their sizes are decoded afterwards, one file at a time,
 * and never hold up a send.
 */
export function addDraftImages(draftId: object, files: readonly File[]) {
  const draft = draftOf();
  if (draft?.id !== draftId) return;
  const added = files.map((file): DraftImage => ({
    kind: "image",
    artifactId: crypto.randomUUID(),
    mediaType: file.type as DraftImage["mediaType"],
    width: 0,
    height: 0,
    byteLength: file.size,
    sha256: "",
    label: file.name.slice(0, 80),
    file,
  }));
  dispatchUpdateNewChatDraft({
    images: [...(draftOf()?.images ?? []), ...added].slice(
      0,
      MAX_PROMPT_IMAGES,
    ),
  });
  void sizeDraftImages(draftId, added);
}

async function sizeDraftImages(draftId: object, added: readonly DraftImage[]) {
  if (typeof createImageBitmap !== "function") return;
  for (const image of added) {
    const bitmap = await createImageBitmap(image.file).catch(() => null);
    const current = draftOf();
    if (bitmap && current?.id === draftId && current.images?.includes(image))
      dispatchUpdateNewChatDraft({
        images: current.images.map((held) =>
          held === image
            ? { ...image, width: bitmap.width, height: bitmap.height }
            : held,
        ),
      });
    bitmap?.close();
  }
}

// Loads with the draft's first image, so a send has it before its chat exists.
const transfer = import("../composer/chatImageTransfer");
let undo = () => {};

/**
 * The handoff's upload. It moves every draft image into the created chat's
 * composer, or none: on any failure the ones already there are removed
 * again, the draft keeps them all and a retry uploads them all. Called
 * without a chat, it takes them back out of the chat they went to, as a
 * handoff that fails after uploading does.
 */
async function uploadDraftImages(chatId?: string) {
  if (!chatId) return undo();
  const { uploadChatImages, removeChatImage } = await transfer;
  const draft = readNewChatDraft();
  // Without ownership the handoff's own check refuses the chat.
  const intent = dispatchCaptureChatOwnership(chatId, draft?.id);
  if (!intent) return;
  undo = () => {
    for (const context of readChatUiById()[chatId]?.attachedContext ?? [])
      if (context.kind === "image") {
        dispatchDetachChatContext(intent, attachedContextKey(context));
        void removeChatImage(intent, context.artifactId).catch(Boolean);
      }
  };
  await uploadChatImages(
    intent,
    (draft?.images ?? []).map((image) => image.file),
  ).catch((error: unknown) => {
    undo();
    throw error;
  });
}

// A draft holds images only once this module has loaded, so its send reaches
// the upload through the port from then on.
chatAccessDraftPort.uploadDraftImages = uploadDraftImages;
