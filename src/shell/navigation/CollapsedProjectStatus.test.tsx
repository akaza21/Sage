import { render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";

import type { AgentRailChat } from "../../domain/project";
import { resetChatReadMarks } from "../../features/chat/acp/projection/chatReadMarks";
import { CollapsedProjectStatus } from "./CollapsedProjectStatus";
import { chatTab } from "../../test/__tests__/factories";

afterEach(() => {
  resetChatReadMarks();
});

const chat = (id: string, status: AgentRailChat["status"]) =>
  chatTab({ id, title: id, status }) as AgentRailChat;

it("shows a collapsed project as needing attention when one chat waits, like its expanded row", () => {
  const { container } = render(
    <CollapsedProjectStatus
      chats={[chat("chat:run", "working"), chat("chat:wait", "waiting")]}
      selected={false}
    />,
  );
  expect(container.querySelector(".project-chat__state")).toHaveAccessibleName(
    "Needs attention",
  );
});
