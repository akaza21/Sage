import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useWorkbenchStore } from "../../app/store";
import type { ImageAttachedContext } from "../../domain/attachedContext";
import { deferred, fakeNativeEachTest } from "../../test/fakeNative";
import { useChatImageAttachments } from "./useChatImageAttachments";

const native = fakeNativeEachTest();
const png = () => new Uint8Array([137, 80, 78, 71]).buffer;
const thumbnailReads = () => native.argsOf("read_chat_image_thumbnail");

const initialState = useWorkbenchStore.getState();
afterEach(() => {
  useWorkbenchStore.setState(initialState, true);
  vi.unstubAllGlobals();
});

const image: ImageAttachedContext = {
  kind: "image",
  artifactId: "00000000-0000-4000-8000-000000000000",
  mediaType: "image/png",
  width: 1,
  height: 1,
  byteLength: 1,
  sha256: "a".repeat(64),
  label: "sample.png",
};

function seedChat() {
  useWorkbenchStore.setState({
    project: { id: "project-a", name: "A", roots: [] },
    tabs: [
      {
        id: "chat-a",
        kind: "chat",
        title: "A",
        position: 0,
        pinned: false,
        dirty: false,
      },
    ],
    activeTabId: "chat-a",
    chatOwnershipEpoch: 1,
    chatUiById: {
      "chat-a": {
        composerText: "",
        attachedContext: [],
        sending: false,
        error: null,
        errorKind: null,
        requestGeneration: 0,
      },
    },
  });
}

function stubObjectUrls() {
  let created = 0;
  const urls = {
    create: vi.fn(() => `blob:thumbnail-${++created}`),
    revoke: vi.fn(),
  };
  // jsdom has no object URLs (a platform edge); keep URL itself working.
  vi.stubGlobal(
    "URL",
    Object.assign(class extends URL {}, {
      createObjectURL: urls.create,
      revokeObjectURL: urls.revoke,
    }),
  );
  return urls;
}

function renderAttachments() {
  return renderHook(
    ({ contexts }) => useChatImageAttachments("chat-a", contexts),
    { initialProps: { contexts: [image] as ImageAttachedContext[] } },
  );
}

it("previews an attached image's native thumbnail and releases it once the image is gone", async () => {
  const urls = stubObjectUrls();
  seedChat();
  native.handle("read_chat_image_thumbnail", png);
  const view = renderAttachments();

  await waitFor(() =>
    expect(view.result.current.imagePreviews).toEqual({
      [image.artifactId]: "blob:thumbnail-1",
    }),
  );
  expect(thumbnailReads()).toEqual([
    {
      request: {
        projectId: "project-a",
        chatId: "chat-a",
        artifactId: image.artifactId,
      },
    },
  ]);

  view.rerender({ contexts: [] });
  expect(urls.revoke).toHaveBeenCalledWith("blob:thumbnail-1");
});

it("creates no object URL for a thumbnail that arrives after its image was removed", async () => {
  const urls = stubObjectUrls();
  seedChat();
  const thumbnail = deferred<ArrayBuffer>();
  native.handle("read_chat_image_thumbnail", () => thumbnail.promise);
  const view = renderAttachments();
  await waitFor(() => expect(thumbnailReads()).toHaveLength(1));

  view.rerender({ contexts: [] });
  await act(async () => thumbnail.resolve(png()));

  expect(urls.create).not.toHaveBeenCalled();
  expect(view.result.current.imagePreviews).toEqual({});
});

function attachInStore() {
  useWorkbenchStore.setState((state) => ({
    chatUiById: {
      "chat-a": { ...state.chatUiById["chat-a"]!, attachedContext: [image] },
    },
  }));
}

it("keeps showing the same thumbnail when a failed removal restores the image", async () => {
  const urls = stubObjectUrls();
  seedChat();
  attachInStore();
  native.handle("read_chat_image_thumbnail", png);
  native.handle("remove_chat_image", () => {
    throw new Error("disk busy");
  });
  const view = renderAttachments();
  await waitFor(() =>
    expect(view.result.current.imagePreviews[image.artifactId]).toBeDefined(),
  );

  act(() => view.result.current.removeAttachedContext(image));
  view.rerender({ contexts: [] });
  await waitFor(() =>
    expect(
      useWorkbenchStore.getState().chatUiById["chat-a"]!.attachedContext,
    ).toEqual([image]),
  );
  view.rerender({ contexts: [image] });

  expect(view.result.current.imagePreviews).toEqual({
    [image.artifactId]: "blob:thumbnail-1",
  });
  expect(urls.revoke).not.toHaveBeenCalled();
  expect(thumbnailReads()).toHaveLength(1);
});

it("releases the thumbnail when a failed removal cannot restore the image because a send started", async () => {
  const urls = stubObjectUrls();
  seedChat();
  attachInStore();
  native.handle("read_chat_image_thumbnail", png);
  const removal = deferred();
  native.handle("remove_chat_image", () => removal.promise);
  const view = renderAttachments();
  await waitFor(() =>
    expect(view.result.current.imagePreviews[image.artifactId]).toBeDefined(),
  );

  act(() => view.result.current.removeAttachedContext(image));
  view.rerender({ contexts: [] });
  await waitFor(() =>
    expect(native.argsOf("remove_chat_image")).toEqual([
      {
        request: {
          projectId: "project-a",
          projectGeneration: expect.anything(),
          chatId: "chat-a",
          artifactId: image.artifactId,
        },
      },
    ]),
  );
  useWorkbenchStore.setState((state) => ({
    chatUiById: {
      "chat-a": { ...state.chatUiById["chat-a"]!, sending: true },
    },
  }));
  await act(async () => removal.reject(new Error("disk busy")));

  expect(
    useWorkbenchStore.getState().chatUiById["chat-a"]!.attachedContext,
  ).toEqual([]);
  expect(urls.revoke).toHaveBeenCalledWith("blob:thumbnail-1");
  expect(view.result.current.imagePreviews).toEqual({});
});

it("releases a removed image's thumbnail once native code retires it", async () => {
  const urls = stubObjectUrls();
  seedChat();
  attachInStore();
  native.handle("read_chat_image_thumbnail", png);
  native.handle("remove_chat_image", () => null);
  const view = renderAttachments();
  await waitFor(() =>
    expect(view.result.current.imagePreviews[image.artifactId]).toBeDefined(),
  );

  act(() => view.result.current.removeAttachedContext(image));
  view.rerender({ contexts: [] });

  await waitFor(() => expect(view.result.current.imagePreviews).toEqual({}));
  expect(urls.revoke).toHaveBeenCalledWith("blob:thumbnail-1");
});

it("releases every thumbnail when the composer unmounts", async () => {
  const urls = stubObjectUrls();
  seedChat();
  native.handle("read_chat_image_thumbnail", png);
  const view = renderAttachments();
  await waitFor(() =>
    expect(view.result.current.imagePreviews[image.artifactId]).toBeDefined(),
  );

  view.unmount();

  expect(urls.revoke).toHaveBeenCalledWith("blob:thumbnail-1");
});

it("stops showing a released thumbnail even if the restored image's thumbnail cannot be read", async () => {
  stubObjectUrls();
  seedChat();
  // The first read succeeds; the second fails, which reads as no thumbnail.
  let reads = 0;
  native.handle("read_chat_image_thumbnail", () => {
    if (reads++ === 0) return png();
    throw new Error("thumbnail unavailable");
  });
  const view = renderAttachments();
  await waitFor(() =>
    expect(view.result.current.imagePreviews[image.artifactId]).toBeDefined(),
  );

  view.rerender({ contexts: [] });
  view.rerender({ contexts: [image] });
  await waitFor(() => expect(thumbnailReads()).toHaveLength(2));

  expect(view.result.current.imagePreviews).toEqual({});
});
