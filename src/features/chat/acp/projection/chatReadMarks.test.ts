import { renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import {
  MAX_HELD_READ_STATES,
  chatReadThrough,
  markChatRead,
  markChatUnread,
  resetChatReadMarks,
  restoreChatReadMarks,
  useChatReadMarks,
} from "./chatReadMarks";
import { sessionRailUnreadVisible } from "../controls/sessionRail";
import { useWorkbenchStore } from "../../../../app/store";
import {
  clearTauriInternals,
  installTauriInternals,
} from "../../../../test/__tests__/tauri";

const store = vi.hoisted(() => ({
  capacity: 64,
  marks: new Map<string, number>(),
  failWrites: false,
  writes: 0,
  holdLoad: null as Promise<void> | null,
  failLoad: false,
  failUnread: false,
  holdUnread: null as Promise<void> | null,
  unreadOutcomes: [] as boolean[],
  holdRead: null as Promise<void> | null,
  sequence: 0,
  evicts: new Map<string, string[]>(),
  holdAnswer: new Map<string, Promise<void>>(),
}));
vi.mock("../../../../ports/nativeInvoke", async (importOriginal) => ({
  ...((await importOriginal()) as object),
  invokeNative: async (
    command: string,
    args?: { mark?: { chatId: string; readThrough: number }; chatId?: string },
  ) => {
    if (command === "chat_read_marks") {
      if (store.failLoad) throw new Error("settings store is locked");
      const snapshot = [...store.marks];
      if (store.holdLoad) await store.holdLoad;
      return {
        marks: snapshot
          .reverse()
          .map(([chatId, readThrough]) => ({ chatId, readThrough })),
        capacity: store.capacity,
      };
    }
    if (command === "chat_mark_read" && args?.mark) {
      store.writes += 1;
      if (store.holdRead) await store.holdRead;
      if (store.failWrites) throw new Error("settings store is busy");
      const { chatId, readThrough } = args.mark;
      store.marks.set(
        chatId,
        Math.max(store.marks.get(chatId) ?? 0, readThrough),
      );
      const evicted = store.evicts.get(chatId) ?? [];
      for (const pruned of evicted) store.marks.delete(pruned);
      const answer = {
        chatId,
        readThrough: store.marks.get(chatId),
        evicted,
        sequence: (store.sequence += 1),
        capacity: store.capacity,
      };
      const hold = store.holdAnswer.get(chatId);
      if (hold) await hold;
      return answer;
    }
    if (command === "chat_mark_unread" && args?.chatId) {
      if (store.holdUnread) await store.holdUnread;
      if (store.failUnread || store.unreadOutcomes.shift() === false)
        throw new Error("settings store is busy");
      store.marks.delete(args.chatId);
      return null;
    }
    throw new Error(`unexpected command ${command}`);
  },
}));

beforeEach(() => {
  installTauriInternals();
  store.marks.clear();
  store.failWrites = false;
  store.writes = 0;
  store.holdLoad = null;
  store.failLoad = false;
  store.failUnread = false;
  store.holdUnread = null;
  store.unreadOutcomes = [];
  store.holdRead = null;
  store.sequence = 0;
  store.evicts.clear();
  store.holdAnswer.clear();
  resetChatReadMarks();
});

afterEach(() => {
  clearTauriInternals();
  resetChatReadMarks();
});

const unread = (chatId: string, finishedAt: number) =>
  sessionRailUnreadVisible({
    focused: false,
    status: "complete",
    finishedAt,
    readThrough: chatReadThrough(chatId),
  });

it("drops a cached read mark when an inactive private chat is archived", async () => {
  const previous = useWorkbenchStore.getState().unscopedChats;
  try {
    useWorkbenchStore.setState({
      unscopedChats: [
        {
          id: "private-owner",
          name: "",
          rootCount: 1,
          lastOpenedAt: 0,
          railArchived: [],
        },
      ],
    });
    store.marks.set("private-chat", 100);
    await restoreChatReadMarks();
    expect(chatReadThrough("private-chat")).toBe(100);
    useWorkbenchStore.setState({
      unscopedChats: [
        {
          id: "private-owner",
          name: "",
          rootCount: 1,
          lastOpenedAt: 0,
          railArchived: [{ id: "private-chat", title: "Private chat" }],
        },
      ],
    });
    expect(chatReadThrough("private-chat")).toBeUndefined();
  } finally {
    useWorkbenchStore.setState({ unscopedChats: previous });
  }
});

async function reload() {
  resetChatReadMarks();
  await restoreChatReadMarks();
}

it("keeps a viewed finished chat read after a reload (B-19)", async () => {
  markChatRead("chat-a", 1_000);
  await vi.waitFor(() => expect(store.marks.get("chat-a")).toBe(1_000));
  await reload();
  expect(unread("chat-a", 1_000)).toBe(false);
  expect(unread("chat-a", 2_000)).toBe(true);
});

it("keeps the later time when a mark lands before the stored ones load", async () => {
  store.marks.set("chat-a", 1_000);
  markChatRead("chat-a", 3_000);
  await restoreChatReadMarks();
  expect(chatReadThrough("chat-a")).toBe(3_000);
});

it("keeps a chat marked unread Unread after a reload", async () => {
  markChatRead("chat-a", 1_000);
  await vi.waitFor(() => expect(store.marks.has("chat-a")).toBe(true));
  markChatUnread("chat-a");
  await vi.waitFor(() => expect(store.marks.has("chat-a")).toBe(false));
  await reload();
  expect(unread("chat-a", 1_000)).toBe(true);
});

it("writes a failed read mark again when the chat is viewed again", async () => {
  store.failWrites = true;
  markChatRead("chat-a", 1_000);
  await vi.waitFor(() => expect(store.writes).toBe(1));
  await new Promise((resolve) => setTimeout(resolve, 0));
  store.failWrites = false;
  markChatRead("chat-a", 1_000);
  await vi.waitFor(() => expect(store.marks.get("chat-a")).toBe(1_000));
  await reload();
  expect(unread("chat-a", 1_000)).toBe(false);
});

it("does not write a mark the store already holds", async () => {
  markChatRead("chat-a", 1_000);
  await vi.waitFor(() => expect(store.marks.get("chat-a")).toBe(1_000));
  markChatRead("chat-a", 1_000);
  await Promise.resolve();
  expect(store.writes).toBe(1);
});

it("keeps a mark made while a full stored snapshot loads", async () => {
  for (let index = 0; index < store.capacity; index += 1)
    store.marks.set(`stored-${index}`, 1);
  let release!: () => void;
  store.holdLoad = new Promise((resolve) => (release = resolve));
  const loading = restoreChatReadMarks();
  markChatRead("chat-new", 2_000);
  release();
  await loading;
  expect(chatReadThrough("chat-new")).toBe(2_000);
  expect(chatReadThrough("stored-0")).toBeUndefined();
  expect(chatReadThrough(`stored-${store.capacity - 1}`)).toBe(1);
});

it("shows the stored mark again when Mark unread is refused", async () => {
  markChatRead("chat-a", 1_000);
  await vi.waitFor(() => expect(store.marks.get("chat-a")).toBe(1_000));
  store.failUnread = true;
  markChatUnread("chat-a");
  expect(chatReadThrough("chat-a")).toBeUndefined();
  await vi.waitFor(() => expect(chatReadThrough("chat-a")).toBe(1_000));
  await reload();
  expect(unread("chat-a", 1_000)).toBe(false);
});

it("bounds the Mark unread requests held while the stored marks fail to load", async () => {
  store.marks.set("chat-0", 1);
  store.marks.set("chat-1", 1);
  store.failLoad = true;
  await restoreChatReadMarks();
  let release!: () => void;
  store.holdUnread = new Promise((resolve) => (release = resolve));
  const first = markChatUnread("chat-0");
  for (let index = 0; index < MAX_HELD_READ_STATES - 1; index += 1)
    void markChatUnread(`other-${index}`);
  await expect(markChatUnread("chat-1")).resolves.toBe(false);
  store.failLoad = false;
  await restoreChatReadMarks();
  expect(chatReadThrough("chat-0")).toBeUndefined();
  expect(chatReadThrough("chat-1")).toBe(1);
  release();
  await expect(first).resolves.toBe(true);
  expect(store.marks.has("chat-0")).toBe(false);
});

it("keeps a chat read when it is reopened before Mark unread reaches the store", async () => {
  let release!: () => void;
  store.holdLoad = null;
  const held = new Promise<void>((resolve) => (release = resolve));
  store.holdRead = held;
  markChatRead("chat-a", 1_000);
  const unreadRequest = markChatUnread("chat-a");
  markChatRead("chat-a", 1_000);
  release();
  await expect(unreadRequest).resolves.toBe(true);
  await vi.waitFor(() => expect(store.writes).toBe(2));
  expect(store.marks.get("chat-a")).toBe(1_000);
  await reload();
  expect(unread("chat-a", 1_000)).toBe(false);
});

it("shows the stored mark when Mark unread made while it loads is refused", async () => {
  store.marks.set("chat-a", 1_000);
  let releaseLoad!: () => void;
  store.holdLoad = new Promise((resolve) => (releaseLoad = resolve));
  let releaseDelete!: () => void;
  store.holdUnread = new Promise((resolve) => (releaseDelete = resolve));
  const loading = restoreChatReadMarks();
  store.failUnread = true;
  const request = markChatUnread("chat-a");
  releaseLoad();
  await loading;
  expect(chatReadThrough("chat-a")).toBeUndefined();
  releaseDelete();
  await expect(request).resolves.toBe(false);
  expect(chatReadThrough("chat-a")).toBe(1_000);
  expect(store.marks.get("chat-a")).toBe(1_000);
});

it("keeps the newest Mark unread when an earlier one is refused", async () => {
  markChatRead("chat-a", 1_000);
  await vi.waitFor(() => expect(store.marks.get("chat-a")).toBe(1_000));
  store.unreadOutcomes = [false, true];
  let release!: () => void;
  store.holdUnread = new Promise((resolve) => (release = resolve));
  const first = markChatUnread("chat-a");
  const second = markChatUnread("chat-a");
  release();
  await expect(first).resolves.toBe(true);
  await expect(second).resolves.toBe(true);
  expect(chatReadThrough("chat-a")).toBeUndefined();
  expect(store.marks.has("chat-a")).toBe(false);
});

it("loads the stored marks again after a failed load while the rail is mounted", async () => {
  vi.useFakeTimers();
  try {
    store.marks.set("chat-a", 1_000);
    store.failLoad = true;
    const rail = renderHook(() => useChatReadMarks());
    await vi.advanceTimersByTimeAsync(0);
    expect(chatReadThrough("chat-a")).toBeUndefined();
    store.failLoad = false;
    await vi.advanceTimersByTimeAsync(1_000);
    expect(chatReadThrough("chat-a")).toBe(1_000);
    rail.unmount();
  } finally {
    vi.useRealTimers();
  }
});

it("drops a mark the store evicted even when that chat's own answer arrives later", async () => {
  let release!: () => void;
  store.holdAnswer.set("chat-a", new Promise((resolve) => (release = resolve)));
  markChatRead("chat-a", 1_000);
  await vi.waitFor(() => expect(store.marks.get("chat-a")).toBe(1_000));
  store.evicts.set("chat-b", ["chat-a"]);
  markChatRead("chat-b", 2_000);
  await vi.waitFor(() => expect(store.marks.has("chat-a")).toBe(false));
  release();
  await vi.waitFor(() => expect(chatReadThrough("chat-b")).toBe(2_000));
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(chatReadThrough("chat-a")).toBeUndefined();
  await reload();
  expect(chatReadThrough("chat-a")).toBeUndefined();
});
