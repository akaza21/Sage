//! The bubble of a sent message, with its pictures and files, cut to a few lines until opened.

use gpui::{
    AnyElement, Div, Entity, FontWeight, ImageSource, InteractiveElement as _, IntoElement as _,
    ObjectFit, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, img, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::ItemProjection;

use super::ChatPane;
use super::folds::flip;
use super::format::clamp_prompt_preview;
use super::images_strip::images_sent_with;
use super::md_view::FindHighlight;
use super::message_buttons::{button_row, copy_button, message_time};
use super::turn_ctx::TurnRenderCtx;
use super::user_bubble_body::render_user_bubble_body;
use sage_gpui_core::popover::bounds_tracker;
use sage_gpui_core::state::LightboxImageItem;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::words;

pub(super) struct UserBubble<'a> {
    pub pane_ref: &'a ChatPane,
    pub pane: &'a Entity<ChatPane>,
    pub palette: &'a SagePalette,
    pub item_id: &'a str,
    pub text: &'a str,
    pub sent_at: i64,
    pub images: Vec<LightboxImageItem>,
    pub hl: FindHighlight<'a>,
    /// What stands after Copy.
    pub buttons: Vec<AnyElement>,
}

impl TurnRenderCtx<'_> {
    pub(super) fn user_bubble(
        &self,
        item: &ItemProjection,
        text: &str,
        hl: FindHighlight<'_>,
        buttons: Vec<AnyElement>,
    ) -> AnyElement {
        let bubble = UserBubble {
            pane_ref: self.pane_ref,
            pane: self.pane,
            palette: self.palette,
            item_id: item.id.as_str(),
            text,
            sent_at: item.created_at,
            images: images_sent_with(item, self),
            hl,
            buttons,
        };
        bubble.render()
    }
}

impl UserBubble<'_> {
    pub(super) fn render(self) -> AnyElement {
        let (hl, palette, state) = (self.hl, self.palette, &self.pane_ref.state);
        let place = format!("{}-{}", self.pane_ref.slot.tag(), self.item_id);
        let key = format!("{}-p-{}", self.pane_ref.slot.tag(), self.item_id);
        let open = hl.is_active() || self.pane_ref.expanded_prompts.contains(&key);
        let (own_text, files) = sage_acp_core::split_attached_files(self.text);
        let (preview, is_cut) = clamp_prompt_preview(&own_text);
        let can_open = is_cut || !files.is_empty();
        let shown = if open { self.text } else { &preview };
        let body = render_user_bubble_body(&place, shown, hl, palette);

        let chips = (0..self.images.len())
            .map(|at| self.image_chip(&place, at))
            .chain(files.iter().map(|file| {
                let icon = chip_icon(AssetIcon::FileText, palette);
                attached_chip(icon, file.label.to_owned(), palette).into_any_element()
            }));
        let chips: Vec<_> = chips.collect();
        let chips = (!chips.is_empty()).then(|| {
            let row = h_flex().flex_wrap().gap(px(6.0)).pt(px(2.0));
            row.children(chips)
        });
        let hover = palette.fill_soft;
        let toggle = can_open.then(|| {
            let label = if open {
                "Show less"
            } else {
                "Show full message"
            };
            let toggle = words(11.5, palette.text_secondary, label)
                .id(SharedString::from(format!("exp-u-{place}")))
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(move |toggle| toggle.bg(hover));
            let pane = self.pane.clone();
            let toggle = toggle.on_click(move |_, _, cx| {
                pane.update(cx, |pane, cx| {
                    flip(&mut pane.expanded_prompts, &key);
                    cx.notify();
                });
            });
            h_flex().w_full().justify_end().pt(px(2.0)).child(toggle)
        });
        let border = if hl.is_match() {
            palette.accent
        } else {
            palette.accent_surface
        };
        let copy = copy_button(
            format!("copy-u-{place}"),
            "Copy prompt",
            "Copied prompt",
            self.text,
            state,
        );
        let bubble = v_flex()
            .debug_selector(|| format!("user-prompt-{place}"))
            .min_w_0()
            .max_w(relative(0.80))
            .px(px(16.0))
            .py(px(10.0))
            .gap(px(6.0))
            .rounded(px(20.0))
            .bg(palette.accent_surface)
            .border_1()
            .border_color(border)
            .when(hl.is_active(), |bubble| bubble.border_2())
            .children(
                self.pane_ref
                    .jump_anchor_of(self.item_id)
                    .map(bounds_tracker),
            )
            .child(body)
            .children(chips)
            .children(toggle);
        let buttons = button_row("prompt-actions")
            .max_w_full()
            .flex_wrap()
            .justify_end()
            .children(message_time(
                format!("age-u-{}-{}", self.pane_ref.slot.tag(), self.item_id),
                self.sent_at,
                &self.pane_ref.age_clock,
                palette,
            ))
            .child(copy)
            .children(self.buttons);
        v_flex()
            .w_full()
            .items_end()
            .gap(px(4.0))
            .child(bubble)
            .child(buttons)
            .into_any_element()
    }

    fn image_chip(&self, place: &str, at: usize) -> AnyElement {
        let (palette, image) = (self.palette, &self.images[at]);
        let (hover, images) = (palette.row_hover, self.images.clone());
        let state = self.pane_ref.state.clone();
        let thumb = match &image.decoded {
            Some(picture) => img(ImageSource::Image(picture.clone()))
                .size(px(18.0))
                .rounded(px(4.0))
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => chip_icon(AssetIcon::Images, palette),
        };
        attached_chip(thumb, image.label.clone(), palette)
            .id(SharedString::from(format!("uimg-{place}-{at}")))
            .cursor_pointer()
            .hover(move |chip| chip.bg(hover))
            .on_click(move |_, _, cx| {
                let images = images.clone();
                state.update(cx, |s, cx| s.open_lightbox(images, at, cx));
            })
            .into_any_element()
    }
}

fn chip_icon(icon: AssetIcon, palette: &SagePalette) -> AnyElement {
    let icon = Icon::new(icon).size(px(13.0));
    icon.text_color(palette.accent_text).into_any_element()
}

fn attached_chip(icon: AnyElement, label: String, palette: &SagePalette) -> Div {
    h_flex()
        .h(px(24.0))
        .px(px(6.0))
        .gap(px(5.0))
        .rounded(px(6.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline)
        .child(icon)
        .child(words(11.5, palette.accent_text, label))
}
