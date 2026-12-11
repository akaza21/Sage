import { expect, it, vi } from "vitest";
import type { GetAcpChatPageRequest } from "../domain/acp";
import { invokeNative } from "../ports/nativeInvoke";
import { getChatStatus, safeChatStatus } from "./acpDesktopProjection";

vi.mock("../ports/nativeInvoke", async () => {
  const { createNativeInvokeMock } = await import("../test/__tests__/tauri");
  const mock = createNativeInvokeMock();
  return {
    invokeNative: mock.invokeNative,
    isTauriRuntime: mock.isTauriRuntime,
  };
});
const response = {
  projectId: "p",
  chatId: "c",
  title: "Chat",
  latestTurn: {
    state: "waitingApproval",
    updatedAt: 3,
    createdAt: 2,
    terminalAt: null,
  },
  rail: {
    status: "waiting",
    attention: "approval",
    label: "Waiting",
    live: true,
  },
};

it("decodes bounded status and rejects malformed native fields", () => {
  expect(safeChatStatus(response)).toEqual(response);
  expect(
    safeChatStatus({ ...response, latestTurn: null })?.latestTurn,
  ).toBeNull();
  for (const invalid of [
    null,
    { ...response, title: "x".repeat(8193) },
    { ...response, latestTurn: {} },
    { ...response, latestTurn: { state: "invented", updatedAt: 3 } },
    { ...response, latestTurn: { state: "running", updatedAt: Infinity } },
    { ...response, rail: undefined },
    { ...response, rail: { status: "invented", label: "", live: false } },
  ])
    expect(safeChatStatus(invalid)).toBeNull();
});

it("uses the narrow native command and rejects a foreign owner", async () => {
  const request = {
    projectId: "p",
    projectGeneration: "1",
    chatId: "c",
  } as Omit<GetAcpChatPageRequest, "cursor">;
  vi.mocked(invokeNative).mockResolvedValueOnce(response);
  await expect(getChatStatus(request)).resolves.toEqual(response);
  expect(invokeNative).toHaveBeenCalledWith("get_acp_chat_status", { request });
  vi.mocked(invokeNative).mockResolvedValueOnce({
    ...response,
    chatId: "foreign",
  });
  await expect(getChatStatus(request)).rejects.toThrow(
    "Invalid bounded ACP chat status",
  );
});

it("decodes the native sign-in and background flags, only when exactly true", () => {
  const flagged = (signIn: unknown, background: unknown) =>
    safeChatStatus({
      ...response,
      latestTurn: { ...response.latestTurn, signIn, background },
    })?.latestTurn;
  expect(flagged(true, true)).toMatchObject({ signIn: true, background: true });
  const loose = flagged("yes", 1);
  expect(loose?.signIn).toBeUndefined();
  expect(loose?.background).toBeUndefined();
});
