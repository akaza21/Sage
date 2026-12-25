//! The review bar of the Review tab: which changes are reviewed, the steps from file to file, and
//! where the chat stands.

use gpui::{AnyElement, App, Div, Entity, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Selectable as _, Sizable as _, h_flex};
use sage_domain::resource::ResourceRef;
use sage_ui_model::{
    EditorChatPopoverMode, EditorReviewIntent, EditorReviewScope, EditorReviewSession,
    MAX_EDITOR_REVIEW_FILES,
};

use crate::runtime::ChatTurn;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::ghost_icon_button;

use super::review_parts::set_popover_mode;

const WORD_HEIGHT_PX: f32 = 22.0;
pub(super) const SHRINKS_FIRST: f32 = 1e9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewBarNavState {
    pub total: usize,
    pub index: Option<usize>,
    pub counter: String,
    pub prev: Option<ResourceRef>,
    pub next: Option<ResourceRef>,
}

/// Pure navigation projection for `EditorReviewBar` (`R5`, `R7`): matches by full `ResourceRef`
/// and reports `"- of N"` with Next -> index 0 whenever the active file is outside the active scope.
pub fn review_bar_nav_state(
    st: &WorkbenchState,
    session: &EditorReviewSession,
) -> ReviewBarNavState {
    let files = scope_resources(st, session);
    let total = files.len();
    let index = session
        .active_resource
        .as_ref()
        .and_then(|res| files.iter().position(|r| r == res));
    let is_counting =
        session.scope == EditorReviewScope::ThisChat && st.is_counting_edits(&session.chat_id);
    let more = if is_counting { "+" } else { "" };
    let counter = match (total, index) {
        (0, _) => format!("0 of 0{more}"),
        (_, Some(idx)) => format!("{} of {total}{more}", idx + 1),
        (_, None) => format!("- of {total}{more}"),
    };
    let (prev, next) = match (total, index) {
        (0, _) => (None, None),
        (1, Some(_)) => (None, None),
        (_, Some(idx)) => (
            Some(files[(idx + total - 1) % total].clone()),
            Some(files[(idx + 1) % total].clone()),
        ),
        (_, None) => (files.last().cloned(), files.first().cloned()),
    };
    ReviewBarNavState {
        total,
        index,
        counter,
        prev,
        next,
    }
}

pub(super) enum ReviewChoice {
    Scope(EditorReviewScope),
    Chat(EditorChatPopoverMode),
}

impl ReviewChoice {
    pub(super) fn is_chosen(&self, state: &WorkbenchState, session: &EditorReviewSession) -> bool {
        match self {
            Self::Scope(scope) => session.scope == *scope,
            Self::Chat(mode) => state.editor_chat_mode() == *mode,
        }
    }

    pub(super) fn choose(&self, state: &Entity<WorkbenchState>, cx: &mut App) {
        match self {
            Self::Scope(scope) => review_scope(state, *scope, cx),
            Self::Chat(mode) => set_popover_mode(state, *mode, cx),
        }
    }
}

pub(super) const REVIEW_SCOPES: [(&str, ReviewChoice); 3] = [
    (
        "This turn",
        ReviewChoice::Scope(EditorReviewScope::ThisTurn),
    ),
    (
        "This chat",
        ReviewChoice::Scope(EditorReviewScope::ThisChat),
    ),
    ("All Git", ReviewChoice::Scope(EditorReviewScope::AllGit)),
];

pub(super) const REVIEW_CHAT_PLACES: [(&str, &str, ReviewChoice); 4] = [
    (
        "Float",
        "Float Chat",
        ReviewChoice::Chat(EditorChatPopoverMode::Floating),
    ),
    (
        "Dock",
        "Dock Chat",
        ReviewChoice::Chat(EditorChatPopoverMode::Docked),
    ),
    (
        "Pill",
        "Minimize Chat",
        ReviewChoice::Chat(EditorChatPopoverMode::Pill),
    ),
    (
        "Hide",
        "Hide Chat",
        ReviewChoice::Chat(EditorChatPopoverMode::Closed),
    ),
];

pub(super) type ReviewedChat = (String, Option<ChatTurn>);

/// The chat of the open review, and which of its edits the review shows.
pub(super) fn reviewed_chat(st: &WorkbenchState) -> Option<ReviewedChat> {
    let session = st.editor_review.session.as_ref()?;
    let chat = session.chat_id.clone();
    let edits = match session.scope {
        EditorReviewScope::ThisTurn => Some((chat.clone(), session.turn_id.clone())),
        EditorReviewScope::ThisChat => Some((chat.clone(), None)),
        EditorReviewScope::AllGit => None,
    };
    Some((chat, edits))
}

fn review_scope(state: &Entity<WorkbenchState>, scope: EditorReviewScope, cx: &mut App) {
    state.update(cx, |st, cx| {
        st.dispatch_review_intent(EditorReviewIntent::SetScope { scope }, cx);
        let session = st.editor_review.session.as_ref();
        let nav = session.map(|session| review_bar_nav_state(st, session));
        if let Some(first) = nav
            .filter(|nav| nav.index.is_none())
            .and_then(|nav| nav.next)
        {
            st.review_file(first, cx);
        }
    });
}

pub(super) fn words(shrink: f32) -> Div {
    let mut words = h_flex()
        .h(px(WORD_HEIGHT_PX))
        .min_w_0()
        .flex_wrap()
        .overflow_hidden()
        .gap_x(px(4.0))
        .gap_y(px(8.0))
        .child(div().h_full());
    words.style().flex_shrink = Some(shrink);
    words
}

/// The line under the tab strip while the Review tab is on top. Words that don't fit wrap out of
/// sight, those for the chat first (the empty first child lets even the first word wrap); the More menu has all of them.
pub(super) fn render_review_bar(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    cx: &App,
) -> Option<AnyElement> {
    let st = state.read(cx);
    let session = st.editor_review.session.as_ref()?;
    let nav = review_bar_nav_state(st, session);

    let word = |label: &'static str, choice: &'static ReviewChoice| {
        let state = state.clone();
        let is_chosen = choice.is_chosen(st, session);
        Button::new(format!("review-{label}"))
            .debug_selector(move || format!("review-{label}"))
            .ghost()
            .xsmall()
            .h(px(WORD_HEIGHT_PX))
            .flex_shrink_0()
            .selected(is_chosen)
            .when(!is_chosen, |word| word.text_color(palette.text_secondary))
            .label(label)
            .on_click(move |_, _, cx| choice.choose(&state, cx))
    };
    let step = |id: &'static str, icon, label, file: Option<ResourceRef>| {
        let state = state.clone();
        ghost_icon_button(id, icon, label)
            .debug_selector(move || id.into())
            .size(px(WORD_HEIGHT_PX))
            .disabled(file.is_none())
            .on_click(move |_, _, cx| {
                if let Some(file) = file.clone() {
                    step_to_review_file(&state, file, cx);
                }
            })
    };
    let done = state.clone();

    Some(
        h_flex()
            .debug_selector(|| "review-bar".into())
            .h(px(36.0))
            .w_full()
            .px(px(10.0))
            .gap(px(4.0))
            .flex_shrink_0()
            .overflow_hidden()
            .bg(palette.accent_surface)
            .border_b_1()
            .border_color(palette.hairline)
            .text_xs()
            .child(
                Icon::new(IconName::Bot)
                    .size(px(14.0))
                    .text_color(palette.accent_text),
            )
            .child(
                words(1.0).children(
                    REVIEW_SCOPES
                        .iter()
                        .map(|(label, choice)| word(label, choice)),
                ),
            )
            .child(div().flex_1())
            .child(step(
                "review-previous-file",
                IconName::ChevronLeft,
                "Previous File",
                nav.prev,
            ))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(palette.text_primary)
                    .child(nav.counter),
            )
            .child(step(
                "review-next-file",
                IconName::ChevronRight,
                "Next File",
                nav.next,
            ))
            .child(div().flex_1())
            .child(
                words(SHRINKS_FIRST).children(
                    REVIEW_CHAT_PLACES
                        .iter()
                        .map(|(label, _, choice)| word(label, choice)),
                ),
            )
            .child(
                Button::new("review-done")
                    .debug_selector(|| "review-done".into())
                    .primary()
                    .xsmall()
                    .h(px(WORD_HEIGHT_PX))
                    .flex_shrink_0()
                    .label("Done")
                    .on_click(move |_, _, cx| {
                        done.update(cx, |st, cx| st.finish_review(cx));
                    }),
            )
            .into_any_element(),
    )
}

pub(super) fn scope_resources(
    st: &WorkbenchState,
    session: &EditorReviewSession,
) -> Vec<ResourceRef> {
    match session.scope {
        EditorReviewScope::ThisTurn => session.files.iter().map(|f| f.resource.clone()).collect(),
        EditorReviewScope::ThisChat => session
            .chat_files
            .as_deref()
            .unwrap_or(&session.files)
            .iter()
            .map(|f| f.resource.clone())
            .collect(),
        EditorReviewScope::AllGit => st
            .repositories
            .roots
            .iter()
            .flat_map(|r| r.changes.iter().map(|c| c.resource.clone()))
            .take(MAX_EDITOR_REVIEW_FILES)
            .collect(),
    }
}

pub fn step_to_review_file(state: &Entity<WorkbenchState>, resource: ResourceRef, cx: &mut App) {
    state.update(cx, |st, cx| st.review_file(resource, cx));
}
