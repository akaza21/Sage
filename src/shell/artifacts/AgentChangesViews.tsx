import { Suspense } from "react";
import { loadChangesSurface } from "../../features/diff";
import { lazyParts } from "../../ui/lazyPartsFactory";

const ChangesSurfacePart = lazyParts(loadChangesSurface);

export function AgentChangesView({ chatId }: { chatId: string | null }) {
  return (
    <Suspense
      fallback={
        <p role="status" className="load-delay">
          Loading changes…
        </p>
      }
    >
      <ChangesSurfacePart part="ChangesSurface" chatId={chatId} />
    </Suspense>
  );
}
