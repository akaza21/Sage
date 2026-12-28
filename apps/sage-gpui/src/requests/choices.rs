use gpui::{
    Div, FontFeatures, Hsla, InteractiveElement as _, ParentElement as _, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};

use sage_acp_protocol::intent::ToolCategory;

use super::RequestCard;
use crate::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};
use crate::ui::tinted_icon;

pub(crate) fn is_file_change(category: ToolCategory) -> bool {
    matches!(
        category,
        ToolCategory::Edit | ToolCategory::Create | ToolCategory::Delete
    )
}

pub(crate) fn line_sign(line: &str) -> Option<char> {
    line.chars().next().filter(|sign| " +-".contains(*sign))
}

pub(crate) fn change_lines(text: &str, palette: &SagePalette) -> Div {
    let (added, removed) = (palette.diff_add_bg, palette.diff_del_bg);
    v_flex().children(text.lines().map(|line| {
        let fill = match line_sign(line) {
            Some('+') => Some(added),
            Some('-') => Some(removed),
            _ => None,
        };
        div()
            .min_h(px(18.0))
            .when_some(fill, |row, fill| row.bg(fill))
            .child(line.to_owned())
    }))
}

pub(crate) fn request_text(card: &RequestCard, question_px: f32, palette: &SagePalette) -> Div {
    v_flex()
        .gap(px(4.0))
        .font_features(FontFeatures::disable_ligatures())
        .child(
            div()
                .text_size(ui_px(question_px))
                .line_height(ui_px(question_px + 7.0))
                .font_medium()
                .text_color(palette.text_primary)
                .child(card.question.clone()),
        )
        .when(!card.context.is_empty(), |text| {
            text.child(
                div()
                    .text_size(ui_px(12.5))
                    .line_height(ui_px(19.0))
                    .text_color(palette.text_secondary)
                    .when(card.context_is_code || card.context_is_change, |context| {
                        context.font_family(MONO_FONT_FAMILY).text_size(ui_px(12.0))
                    })
                    .map(|context| {
                        if card.context_is_change {
                            context.child(change_lines(&card.context, palette))
                        } else {
                            context.child(card.context.clone())
                        }
                    }),
            )
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChoiceMark {
    Number,
    Selected,
    Picked,
}

impl ChoiceMark {
    pub(crate) fn of(index: usize, selected: Option<usize>, picked: Option<usize>) -> Self {
        if picked == Some(index) {
            Self::Picked
        } else if selected == Some(index) {
            Self::Selected
        } else {
            Self::Number
        }
    }
}

pub(crate) fn confirm_badge() -> Div {
    div()
        .debug_selector(|| "confirm-with-enter".into())
        .flex_shrink_0()
        .text_size(ui_px(11.0))
        .child("Enter to confirm")
}

pub(crate) fn choice_row(
    id: &'static str,
    index: usize,
    label: &str,
    detail: &str,
    primary: bool,
    mark: ChoiceMark,
    palette: &SagePalette,
) -> Stateful<Div> {
    let key_border = if primary {
        palette.text_inverse.opacity(0.25)
    } else {
        palette.hairline_strong
    };
    choice_surface(h_flex().id((id, index)), label, primary, palette)
        .debug_selector(move || format!("{id}-{index}"))
        .w_full()
        .min_h(px(34.0))
        .py(px(6.0))
        .flex_shrink_0()
        .pl(px(12.0))
        .pr(px(10.0))
        .gap(px(8.0))
        .rounded(px(8.0))
        .text_size(ui_px(13.0))
        .child(v_flex().flex_1().min_w_0().child(label.to_owned()).when(
            !detail.is_empty(),
            |text| {
                let line = div().text_size(ui_px(12.0)).opacity(0.7);
                text.child(line.child(detail.to_owned()))
            },
        ))
        .map(|button| match (mark, index) {
            (ChoiceMark::Picked, _) => button.child(tick(primary, palette)),
            (ChoiceMark::Selected, _) => button.border_color(palette.accent).child(confirm_badge()),
            (ChoiceMark::Number, 0..=8) => button.child(
                h_flex()
                    .justify_center()
                    .flex_shrink_0()
                    .min_w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(5.0))
                    .border_1()
                    .border_color(key_border)
                    .text_size(ui_px(11.0))
                    .child((index + 1).to_string()),
            ),
            _ => button,
        })
}

/// The fill, text and border of a choice.
pub(crate) const fn choice_colors(primary: bool, palette: &SagePalette) -> (Hsla, Hsla, Hsla) {
    let text = palette.text_primary;
    if primary {
        (text, palette.text_inverse, text)
    } else {
        (palette.row_selected, text, palette.hairline_strong)
    }
}

pub(crate) fn choice_surface(
    button: Stateful<Div>,
    label: &str,
    primary: bool,
    palette: &SagePalette,
) -> Stateful<Div> {
    let (fill, text, border) = choice_colors(primary, palette);
    let focus = palette.accent;
    button
        .border_1()
        .border_color(border)
        .bg(fill)
        .text_color(text)
        .font_medium()
        .cursor_pointer()
        .hover(move |button| button.bg(fill.opacity(0.88)))
        .tab_index(0)
        .focus_visible(move |button| button.border_color(focus))
        .role(Role::Button)
        .aria_label(label.to_owned())
}

pub(crate) fn tick(on_light: bool, palette: &SagePalette) -> Icon {
    let color = if on_light {
        palette.text_inverse
    } else {
        palette.accent_text
    };
    tinted_icon(IconName::Check, 14.0, color).flex_shrink_0()
}
