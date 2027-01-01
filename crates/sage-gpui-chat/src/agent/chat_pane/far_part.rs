use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Size, Style, Window, relative, size,
};
use gpui_component::text::RenderedText;

struct LastDrawn {
    shown: RenderedText,
    size: Size<Pixels>,
    rem_size: Pixels,
    is_far: bool,
}

/// A part of a long answer. While it is more than a screen away it only keeps its height.
pub(super) struct FarPart {
    pub(super) id: ElementId,
    pub(super) shown: RenderedText,
    pub(super) is_always_drawn: bool,
    pub(super) content: AnyElement,
}

impl Element for FarPart {
    type RequestLayoutState = Option<Size<Pixels>>;
    type PrepaintState = bool;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let resting = window.with_optional_element_state(id, |last, window| {
            let last: Option<LastDrawn> = last.flatten().flatten();
            let resting = last.as_ref().filter(|last| {
                last.is_far
                    && !self.is_always_drawn
                    && last.shown == self.shown
                    && last.rem_size == window.rem_size()
            });
            (resting.map(|last| last.size), Some(last))
        });
        let Some(kept) = resting else {
            return (self.content.request_layout(window, cx), None);
        };
        let style = Style {
            size: size(relative(1.0).into(), kept.height.into()),
            flex_shrink: 0.0,
            ..Style::default()
        };
        (window.request_layout(style, None, cx), resting)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        resting: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let screen = window.content_mask().bounds;
        let is_far = bounds.top() > screen.bottom() + screen.size.height
            || bounds.bottom() < screen.top() - screen.size.height;
        let mut drawn = bounds.size;
        let rests = is_far && resting.is_some_and(|last| last.width == bounds.size.width);
        if resting.is_none() {
            self.content.prepaint(window, cx);
        } else if !rests {
            let room = size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::MinContent,
            );
            drawn = self.content.layout_as_root(room, window, cx);
            self.content.prepaint_at(bounds.origin, window, cx);
            if drawn.height != bounds.size.height {
                window.on_next_frame(|window, _| window.refresh());
            }
        }
        window.with_optional_element_state(id, |_: Option<Option<Option<LastDrawn>>>, window| {
            let last = LastDrawn {
                shown: self.shown.clone(),
                size: size(bounds.size.width, drawn.height),
                rem_size: window.rem_size(),
                is_far,
            };
            ((), Some(Some(last)))
        });
        !rests
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        is_drawn: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if *is_drawn {
            self.content.paint(window, cx);
        }
    }
}
