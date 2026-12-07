import {
  useEffect,
  useLayoutEffect,
  type ReactNode,
  type RefObject,
} from "react";
import { isImeComposing } from "../../../ui/imeComposition";
import { lazyParts } from "../../../ui/lazyPartsFactory";
import type * as SuggestionsChunk from "../../../ui/TextFieldSuggestions";
import {
  suggestionOptionId,
  useSuggestionNavigation,
  type SuggestionKeyEvent,
  type TextFieldSuggestion,
  type TextFieldSuggestionsState,
} from "../../../ui/textFieldSuggestionNavigation";

const SuggestionsPart = lazyParts<typeof SuggestionsChunk>(
  () => import("../../../ui/TextFieldSuggestions"),
);
SuggestionsPart.preload().catch(() => {});

export function ComposerSuggestionMenu({
  anchorRef,
  ariaLabel,
  className,
  footer,
  items,
  keyHandlerRef,
  listboxId,
  loading,
  onActiveOptionChange,
  onDismiss,
  onPick,
  onStatusChange,
  beforeKeyDown,
  state,
  status,
}: {
  anchorRef: RefObject<HTMLElement | null>;
  ariaLabel: string;
  className: string;
  footer?: ReactNode;
  items: readonly TextFieldSuggestion[];
  keyHandlerRef: RefObject<((event: SuggestionKeyEvent) => boolean) | null>;
  listboxId: string;
  loading: boolean;
  onActiveOptionChange: (optionId: string | null) => void;
  onDismiss: () => void;
  onPick: (item: TextFieldSuggestion) => void;
  onStatusChange: (status: string) => void;
  beforeKeyDown?: (
    event: SuggestionKeyEvent,
    active: TextFieldSuggestion | undefined,
  ) => boolean | undefined;
  state: TextFieldSuggestionsState;
  status: string;
}) {
  const navigation = useSuggestionNavigation(items, onPick, onDismiss);
  const activeId = navigation.active?.id ?? null;

  useLayoutEffect(() => {
    keyHandlerRef.current = (event) => {
      const handled = beforeKeyDown?.(event, navigation.active);
      if (handled !== undefined) return handled;
      // While suggestions load, Enter must not send a half-typed input.
      if (
        loading &&
        event.key === "Enter" &&
        !event.shiftKey &&
        !event.altKey &&
        !event.ctrlKey &&
        !event.metaKey &&
        !isImeComposing(event)
      ) {
        event.preventDefault();
        return true;
      }
      return navigation.onKeyDown(event);
    };
  });
  useLayoutEffect(
    () => () => {
      keyHandlerRef.current = null;
    },
    [keyHandlerRef],
  );
  useLayoutEffect(() => {
    onActiveOptionChange(
      activeId ? suggestionOptionId(listboxId, activeId) : null,
    );
  }, [activeId, listboxId, onActiveOptionChange]);
  useLayoutEffect(
    () => () => onActiveOptionChange(null),
    [onActiveOptionChange],
  );
  useEffect(() => onStatusChange(status), [onStatusChange, status]);

  return (
    <SuggestionsPart
      part="TextFieldSuggestions"
      anchorRef={anchorRef}
      ariaLabel={ariaLabel}
      className={className}
      items={items}
      activeId={activeId}
      listboxId={listboxId}
      onActivate={navigation.setActiveId}
      onDismiss={onDismiss}
      onPick={onPick}
      state={state}
      footer={footer}
    />
  );
}
