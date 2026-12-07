import { afterEach, describe, expect, it } from "vitest";

import type { ChatLiveSnapshot } from "./chatLiveSnapshot";
import {
  MAX_UNREAD_ACK_SLOTS,
  ackChatUnread,
  chatActivityFingerprint,
  clearUnreadAcks,
  pinUnreadAckIds,
  seenChatUnreadFingerprint,
  snapshotIsLive,
} from "./chatUnread";

afterEach(() => {
  clearUnreadAcks();
});

const neverStarted: ChatLiveSnapshot = {
  chatId: "chat-2",
  statusLabel: "Idle",
  statusTone: "idle",
  latestText: "",
  streaming: false,
  waiting: false,
  working: false,
};

describe("chatActivityFingerprint", () => {
  it("returns an empty fingerprint for a never-started idle snapshot", () => {
    expect(snapshotIsLive(neverStarted)).toBe(false);
    expect(chatActivityFingerprint(neverStarted)).toBe("");
  });

  it("keeps a finished-turn fingerprint when latestText is empty", () => {
    expect(
      chatActivityFingerprint({
        ...neverStarted,
        statusLabel: "Completed",
      }),
    ).toBe("Completed:");
    expect(
      chatActivityFingerprint({
        ...neverStarted,
        statusLabel: "Failed",
      }),
    ).toBe("Failed:");
  });
});

describe("unread ack slots", () => {
  it("reuses a slot when the same visible chat is seen again", () => {
    ackChatUnread("chat-a", "Running:one");
    ackChatUnread("chat-a", "Completed:Done.");
    expect(seenChatUnreadFingerprint("chat-a")).toBe("Completed:Done.");
    expect(MAX_UNREAD_ACK_SLOTS).toBe(2);
    expect(seenChatUnreadFingerprint("chat-b")).toBeUndefined();
  });

  it("evicts an unpinned ack instead of growing past two visible panes", () => {
    ackChatUnread("chat-a", "Idle:");
    ackChatUnread("chat-b", "Running:two");
    pinUnreadAckIds(["chat-b", "chat-c"]);
    ackChatUnread("chat-c", "Completed:Done.");
    expect(seenChatUnreadFingerprint("chat-a")).toBeUndefined();
    expect(seenChatUnreadFingerprint("chat-b")).toBe("Running:two");
    expect(seenChatUnreadFingerprint("chat-c")).toBe("Completed:Done.");
  });

  it("evicts an unpinned full slot while preserving a pinned ack", () => {
    pinUnreadAckIds(["chat-a"]);
    ackChatUnread("chat-a", "Completed:pinned");
    ackChatUnread("chat-b", "Completed:unfocused");
    ackChatUnread("chat-c", "Completed:new");
    expect(seenChatUnreadFingerprint("chat-a")).toBe("Completed:pinned");
    expect(seenChatUnreadFingerprint("chat-b")).toBeUndefined();
    expect(seenChatUnreadFingerprint("chat-c")).toBe("Completed:new");
    ackChatUnread("chat-c", "Completed:updated");
    expect(seenChatUnreadFingerprint("chat-a")).toBe("Completed:pinned");
    expect(seenChatUnreadFingerprint("chat-c")).toBe("Completed:updated");
  });

  it("evicts the oldest ack when a third chat is seen and every slot is pinned", () => {
    pinUnreadAckIds(["chat-a", "chat-b"]);
    ackChatUnread("chat-a", "Idle:");
    ackChatUnread("chat-b", "Running:two");
    ackChatUnread("chat-c", "Completed:Done.");
    expect(seenChatUnreadFingerprint("chat-a")).toBeUndefined();
    expect(seenChatUnreadFingerprint("chat-b")).toBe("Running:two");
    expect(seenChatUnreadFingerprint("chat-c")).toBe("Completed:Done.");
  });
});
