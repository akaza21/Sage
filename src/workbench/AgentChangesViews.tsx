import { Suspense } from "react";
import { lazyParts } from "../features/chat/lazyParts";

const ChangesSurfacePart = lazyParts(
  () => import("../features/diff/ChangesSurface"),
);
const ChangesTabPart = lazyParts(() => import("../features/diff/ChangesTab"));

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

export function AgentChangesTab(props: {
  selected: boolean;
  select: () => void;
  close: () => void;
}) {
  return <ChangesTabPart part="ChangesTab" {...props} />;
}
