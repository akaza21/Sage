import {
  lazy,
  Suspense,
  useLayoutEffect,
  useRef,
  type ComponentType,
  type RefObject,
} from "react";
import {
  chatEffortField,
  DEFAULT_EFFORT_DRAFT,
  useChatEffortDraft,
} from "../state/chatEffortDraft";
import { useSessionAccessModeStore } from "../../../shared/state/sessionAccessModeStore";
import { formatEffortLabel } from "../../../domain/text";
import { ChatAccessView } from "./ChatAccessView";
import type {
  AccessView,
  ComposerAccessControlProps,
  ComposerEffortMenuProps,
  DraftEffort,
} from "../composer/chatComposerRegionProps";
import { ComposerMenuLoading } from "../commands/ComposerMenuLoading";
const AccessMenu = lazy(() => import("./ComposerAccessMenu"));

/** The access menu's anchor, as the composer's trigger holds it. */
export interface AccessMenuAnchor {
  id: string;
  triggerRef: RefObject<HTMLButtonElement | null>;
  open: boolean;
  onDismiss: () => void;
}

/**
 * The trigger stays the composer's own, so it is never remounted as this
 * chunk loads.
 */
function ReportView({
  view,
  onView,
}: {
  view: AccessView;
  onView: (view: AccessView | null) => void;
}) {
  const latest = useRef(view);
  const shown = [view.effective, view.tone]
    .concat(view.candidates.map(({ id, label }) => id + label))
    .join("\n");
  // The newest view is kept first, so a report always hands it over; a
  // report is made only when what the trigger shows has changed.
  useLayoutEffect(() => {
    latest.current = view;
  });
  useLayoutEffect(() => onView(latest.current), [shown, onView]);
  useLayoutEffect(() => () => onView(null), [onView]);
  return null;
}

/** Loaded on demand, so the chat path carries none of it. */
export default function ChatAccessSelection({
  harnessName,
  confirmation,
  id,
  triggerRef,
  open,
  onDismiss,
  onView,
  ...props
}: ComposerAccessControlProps &
  AccessMenuAnchor & {
    onView: (view: AccessView | null) => void;
  }) {
  const error = useSessionAccessModeStore((state) => state.error);
  const withMenu = (view: AccessView) => (
    <>
      <ReportView view={view} onView={onView} />
      {view.candidates.length > 0 && view.error ? (
        <span
          className="select-control__reason composer-access-error"
          role="alert"
        >
          {view.error}
        </span>
      ) : null}
      {view.candidates.length > 0 && open ? (
        <Suspense
          fallback={
            <ComposerMenuLoading
              triggerRef={triggerRef}
              onDismiss={onDismiss}
            />
          }
        >
          <AccessMenu
            key={props.bindingId + view.sessionId}
            id={id}
            triggerRef={triggerRef}
            candidates={view.candidates}
            effective={view.effective}
            onDismiss={onDismiss}
            sessionId={view.sessionId}
            harnessName={harnessName}
            confirmation={confirmation}
            onDraft={view.onDraft}
          />
        </Suspense>
      ) : null}
    </>
  );
  return (
    <ChatAccessView {...props} error={error}>
      {withMenu}
    </ChatAccessView>
  );
}

export function DraftEffortControl({
  draft,
  Control,
  ...props
}: {
  draft: DraftEffort;
  Control: ComponentType<
    ComposerEffortMenuProps & {
      mode: "label" | "panel";
      onLabel?: (label: string | null) => void;
    }
  >;
  mode: "label" | "panel";
  onLabel?: (label: string | null) => void;
  disabled: boolean;
  pending: boolean;
}) {
  useChatEffortDraft((state) => state.draft);
  const { chatId, bindingId, modelId } = draft;
  const current =
    (draft.onChange
      ? draft.value
      : chatId && chatEffortField(chatId, bindingId, modelId).effort) ||
    DEFAULT_EFFORT_DRAFT;
  const values = [...new Set([DEFAULT_EFFORT_DRAFT, ...draft.levels, current])];
  return (
    <Control
      {...props}
      option={{
        id: "effort",
        name: "Thinking level",
        category: "thought_level",
        type: "select",
        currentValue: current,
        options: values.map((value) => ({
          value,
          name: formatEffortLabel(value),
        })),
      }}
      onSetOption={async (_, value) => {
        if ("value" in value && typeof value.value === "string") {
          if (draft.onChange) draft.onChange(value.value);
          else if (chatId)
            useChatEffortDraft.setState({
              draft: { chatId, bindingId, modelId, effort: value.value },
            });
        }
      }}
    />
  );
}
