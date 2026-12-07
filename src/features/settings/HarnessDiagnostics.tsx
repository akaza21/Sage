import { useScopedAcpPage } from "../../app/acpProjectionRegistry";
import { useAgentChatFocus } from "../../app/agentChatOwner";
import { useWorkbenchStore } from "../../app/store";

export function HarnessDiagnostics() {
  const chatId = useAgentChatFocus();
  const projectId = useWorkbenchStore((s) => s.project?.id ?? null);
  const projectGeneration = useWorkbenchStore((s) => s.projectGeneration);
  const transitioning = useWorkbenchStore((s) => s.projectTransitioning);
  const harnesses = useWorkbenchStore((s) => s.harnesses);
  const page = useScopedAcpPage(chatId, projectId, projectGeneration);
  if (transitioning || !page || page.chatId !== chatId) return null;
  const session = page.sessions.find((e) => e.id === page.currentSessionId);
  const harness = harnesses.find((e) => e.bindingId === session?.bindingId);
  const notices =
    page.sessionNotices?.filter((n) => n.diagnostic && n.level !== "error") ??
    [];
  if (!harness || !notices.length) return null;
  return (
    <section aria-label={`${harness.name} diagnostics`}>
      <h3>{harness.name} diagnostics</h3>
      <ul>
        {notices.map((notice, index) => (
          <li key={index}>{notice.text}</li>
        ))}
      </ul>
    </section>
  );
}
