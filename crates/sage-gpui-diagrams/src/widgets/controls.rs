use gpui::{AnyElement, FontWeight, SharedString, div, prelude::*, px, relative};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Sizable as _, h_flex, v_flex};
use sage_core::widget_spec::{ActionVariant, ChecklistItem, KpiCompute, TextStyle, WidgetTone};

use super::nodes::Painter;
use super::state::write_prompt_to_composer;
use sage_gpui_core::theme::MONO_FONT_FAMILY;
use sage_gpui_core::ui::{check_mark, words};

impl Painter<'_> {
    pub(super) fn kpi(
        &self,
        label: &str,
        value: &str,
        delta: Option<&str>,
        tone: WidgetTone,
        compute: Option<&KpiCompute>,
        path: &str,
    ) -> AnyElement {
        let p = self.p;
        let shown = compute.map_or_else(
            || value.to_owned(),
            |c| self.local.read(self.cx).eval_kpi(c),
        );
        let sel = format!("widget-kpi-{path}");
        let val_el = words(20.0, p.text_primary, shown)
            .debug_selector(move || sel)
            .font_weight(FontWeight::BOLD);
        self.panel()
            .p(px(10.0))
            .gap(px(4.0))
            .child(words(11.0, p.text_muted, label.to_owned()).truncate())
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .items_baseline()
                    .justify_between()
                    .gap(px(6.0))
                    .child(val_el)
                    .children(delta.map(|delta| {
                        words(10.5, self.tone_color(tone), delta.to_owned())
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded(px(99.0))
                            .bg(self.tone_surface(tone))
                            .font_weight(FontWeight::MEDIUM)
                    })),
            )
            .into_any_element()
    }

    pub(super) fn progress(
        &self,
        label: &str,
        value: f32,
        tone: WidgetTone,
        detail: Option<&str>,
    ) -> AnyElement {
        let p = self.p;
        let done = value.clamp(0.0, 1.0);
        let detail =
            detail.map_or_else(|| format!("{:.0}%", (done * 100.0).round()), str::to_owned);
        let color = match tone {
            WidgetTone::Neutral => p.accent,
            tone => self.tone_color(tone),
        };
        let filled = div().h_full().w(relative(done)).rounded_full().bg(color);
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(4.0))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        words(12.0, p.text_primary, label.to_owned())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .child(
                        words(11.5, p.text_secondary, detail)
                            .flex_shrink_0()
                            .font_family(MONO_FONT_FAMILY),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(7.0))
                    .rounded_full()
                    .bg(p.fill_soft)
                    .overflow_hidden()
                    .child(filled),
            )
            .into_any_element()
    }

    pub(super) fn badge(&self, label: &str, tone: WidgetTone) -> AnyElement {
        let color = self.tone_color(tone);
        words(11.0, color, label.to_owned())
            .px(px(8.0))
            .py(px(2.0))
            .rounded_full()
            .bg(self.tone_surface(tone))
            .border_1()
            .border_color(color.opacity(0.30))
            .font_weight(FontWeight::MEDIUM)
            .into_any_element()
    }

    pub(super) fn text(&self, content: &str, style: TextStyle) -> AnyElement {
        let p = self.p;
        let content = content.to_owned();
        match style {
            TextStyle::Heading => self.title(14.0, &content),
            TextStyle::Body => words(13.0, p.text_body, content),
            TextStyle::Muted => words(12.0, p.text_muted, content),
            TextStyle::Mono => words(12.0, p.text_primary, content)
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(p.card)
                .border_1()
                .border_color(p.hairline)
                .font_family(MONO_FONT_FAMILY),
        }
        .w_full()
        .min_w_0()
        .into_any_element()
    }

    pub(super) fn checklist(&self, title: &str, items: &[ChecklistItem], path: &str) -> AnyElement {
        let p = self.p;
        let checked = &self.local.read(self.cx).checked;
        let is_checked = |item: &ChecklistItem| {
            let key = format!("{path}:{}", item.id);
            checked.get(&key).copied().unwrap_or(item.checked)
        };
        let done = items.iter().filter(|item| is_checked(item)).count();
        let total = items.len();
        let rows = items.iter().map(|item| {
            let (key, is_checked) = (format!("{path}:{}", item.id), is_checked(item));
            let id = format!("widget-chk-{path}-{}", item.id);
            let (verb, color) = if is_checked {
                ("Uncheck", p.text_muted)
            } else {
                ("Check", p.text_primary)
            };
            let label = words(12.5, color, item.label.clone());
            let note = item.note.clone();
            self.button(id, format!("{verb}: {}", item.label), move |local| {
                let checked = local.checked.entry(key.clone()).or_insert(is_checked);
                *checked = !*checked;
            })
            .w_full()
            .min_w_0()
            .items_start()
            .gap(px(8.0))
            .px(px(6.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .hover(move |row| row.bg(p.row_hover))
            .child(div().pt(px(2.0)).child(check_mark(is_checked, p)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.0))
                    .child(label.when(is_checked, |label| label.line_through()))
                    .children(note.map(|note| words(11.0, p.text_muted, note))),
            )
        });
        self.panel()
            .p(px(10.0))
            .gap(px(6.0))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap(px(6.0))
                    .child(self.title(12.5, title).truncate())
                    .child(
                        words(11.0, p.text_muted, format!("{done}/{total}"))
                            .debug_selector(move || format!("widget-chk-count-{done}-of-{total}"))
                            .font_family(MONO_FONT_FAMILY),
                    ),
            )
            .children(rows)
            .into_any_element()
    }

    pub(super) fn action_button(
        &self,
        label: &str,
        variant: ActionVariant,
        prompt: String,
        path: &str,
    ) -> AnyElement {
        let (state, id) = (self.state.clone(), format!("widget-action-{path}"));
        let button = Button::new(SharedString::from(id.clone()))
            .small()
            .label(label.to_owned())
            .tooltip("Stage prompt in active chat composer")
            .on_click(move |_, _, cx| write_prompt_to_composer(&state, &prompt, cx));
        let button = match variant {
            ActionVariant::Primary => button.primary(),
            ActionVariant::Secondary => button.outline(),
            ActionVariant::Ghost => button.ghost(),
        };
        div()
            .debug_selector(move || id)
            .child(button)
            .into_any_element()
    }
}
