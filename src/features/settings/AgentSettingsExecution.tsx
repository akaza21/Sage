import { lazy, Suspense, useState } from "react";
import { pinnedAcpProjectionIds } from "../../app/acp/acpProjectionRegistry";
import { featureLoaders } from "../../shared/state/featureAdapters";

const AgentChatRuntime = lazy(() => featureLoaders.chatRuntime());

export default function AgentSettingsExecution() {
  const [ids] = useState(pinnedAcpProjectionIds);
  return (
    <Suspense fallback={null}>
      <AgentChatRuntime ids={ids} visible={false} />
    </Suspense>
  );
}
