//! Composer popovers (`+` menu and Access mode with FullAccess confirmation)
//! plus shared popover shell helpers.

use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, IntoElement, ParentElement, Role,
    SharedString, Stateful, Styled, Toggled, Window, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::harness::HarnessDefinition;
use sage_domain::repository::ProjectRepositoryStatus;
use sage_ui_model::HarnessMark;

use super::ComposerView;
use super::context_popover::ContextUsage;
use super::model_menu_parts::text_when;
use super::pill::access_mode_icon;
use super::queued::render_full_access_confirm;
use super::target::SlotProject;
use crate::agent::brand_color;
use sage_gpui_core::popover::{popover_menu_row_shell, popover_surface};
use sage_gpui_core::state::{ComposerContextChip, SettingsSection, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, harness_mark_tinted, ui_px};
use sage_gpui_core::ui::{
    KeyboardStop as _, menu_separator, picks, switch_track, tinted_icon, words,
};

impl ComposerView {
    pub(super) fn open_settings(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.close_popover_silent(cx);
        self.state
            .update(cx, |s, cx| s.open_settings_section(section, cx));
    }

    pub(super) fn manage_harnesses(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(SettingsSection::Harnesses, cx);
    }

    pub(super) fn choose_access_mode(
        &mut self,
        chat_key: &str,
        mode: SessionAccessMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |s, cx| {
            s.select_access_mode_for_chat(chat_key, Some(mode), cx);
        });
        self.access_change_notice = None;
        self.close_popover(window, cx);
    }
}

pub(super) fn section_head(label: &'static str, palette: &SagePalette) -> impl IntoElement {
    words(11.0, palette.text_muted, label)
        .h(px(24.0))
        .px(px(10.0))
        .flex()
        .items_end()
        .pb(px(3.0))
        .font_semibold()
}

pub(super) struct ActivePopoverCtx<'a> {
    pub view: &'a ComposerView,
    pub state: &'a WorkbenchState,
    pub app: &'a App,
    pub draft: &'a str,
    pub chat_key: &'a str,
    pub slot_tag: &'static str,
    pub narrow: bool,
    pub harness: Option<&'a HarnessDefinition>,
    pub harness_name: &'a str,
    pub access_mode: SessionAccessMode,
    pub access_label: &'a str,
    pub shown_harness_id: Option<&'a str>,
    pub is_chosen_harness: bool,
    pub selected_model_id: Option<&'a str>,
    pub selected_effort: Option<&'a str>,
    pub usage: &'a ContextUsage,
    pub project: Option<&'a SlotProject>,
    pub repositories: &'a ProjectRepositoryStatus,
    pub chips: &'a [ComposerContextChip],
}

pub(super) fn picker_row(id: String, palette: &SagePalette) -> Stateful<Div> {
    popover_menu_row_shell(SharedString::from(id), palette)
        .px(px(10.0))
        .rounded(px(8.0))
}

pub(super) fn empty_hint(text: impl Into<SharedString>, palette: &SagePalette) -> Div {
    div()
        .px(px(10.0))
        .py(px(8.0))
        .text_size(ui_px(12.0))
        .text_color(palette.text_muted)
        .child(text.into())
}

pub(super) fn name_and_detail(
    name: String,
    detail: Option<String>,
    is_picked: bool,
    palette: &SagePalette,
) -> Div {
    let color = text_when(is_picked, palette);
    let name = words(12.5, color, name).truncate();
    let detail = detail.map(|detail| words(10.5, palette.text_dim, detail).truncate());
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(1.0))
        .child(name.when(is_picked, |name| name.font_weight(FontWeight::MEDIUM)))
        .children(detail)
}

pub(super) fn render_plus_popover(
    ctx: &ActivePopoverCtx<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let slot_tag = ctx.slot_tag;
    let row = |name: &str, icon: Icon, title: &'static str, desc: &'static str| {
        picker_row(format!("plus-{name}-{slot_tag}"), palette)
            .menu_stop(title, palette)
            .h_auto()
            .py(px(6.0))
            .gap(px(10.0))
            .child(tinted_icon(icon, 14.0, palette.text_secondary))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.0))
                    .child(words(13.0, palette.text_primary, title).font_medium())
                    .child(words(11.5, palette.text_muted, desc)),
            )
    };
    let leads_on = || tinted_icon(IconName::ChevronRight, 11.0, palette.text_muted);
    let brand = ctx.harness.and_then(|h| h.brand);
    let mark = HarnessMark::from_harness(brand, ctx.harness_name, None);
    let plan_mode = ctx.view.plan_mode;

    popover_surface(palette)
        .w(px(280.0))
        .child(section_head("Add to message", palette))
        .child(
            row(
                "attach",
                IconName::FolderOpen.into(),
                "Attach files",
                "Code, images, or logs",
            )
            .on_click(picks(composer, ComposerView::pick_attachment)),
        )
        .child(section_head("Model and access", palette))
        .child(
            row(
                "plan",
                AssetIcon::Lightbulb.into(),
                "Plan mode",
                "Plan first, ask before editing",
            )
            .role(Role::MenuItemCheckBox)
            .aria_toggled(Toggled::from(plan_mode))
            .child(switch_track(
                format!("plus-plan-switch-{slot_tag}"),
                plan_mode,
                *palette,
            ))
            .on_click(picks(composer, ComposerView::toggle_plan_mode)),
        )
        .child(section_head("Tools", palette))
        .child(
            row(
                "chg",
                AssetIcon::FileDiff.into(),
                "Workspace changes",
                "Open in Editor",
            )
            .child(leads_on())
            .on_click(picks(composer, |c, window, cx| {
                let width = f32::from(window.viewport_size().width);
                c.state.update(cx, |s, cx| {
                    s.open_changes_in_editor_from_chat(Some(width), cx);
                });
                c.close_popover(window, cx);
            })),
        )
        .child(
            row(
                "set",
                IconName::Settings.into(),
                "Manage harnesses",
                "Install, models & defaults",
            )
            .child(leads_on())
            .on_click(picks(composer, ComposerView::manage_harnesses)),
        )
        .child(menu_separator(palette))
        .child(
            h_flex()
                .h(px(26.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .child(harness_mark_tinted(
                    &mark,
                    12.0,
                    brand_color(brand, palette),
                    palette,
                ))
                .child(words(
                    11.5,
                    palette.text_muted,
                    format!("{} · {}", ctx.harness_name, ctx.access_label),
                )),
        )
        .into_any_element()
}

pub(super) fn render_access_popover(
    ctx: &ActivePopoverCtx<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let (harness_name, slot_tag) = (ctx.harness_name, ctx.slot_tag);
    if ctx.view.confirm_full_access {
        return render_full_access_confirm(harness_name, ctx.chat_key, slot_tag, palette, composer);
    }

    let pop = popover_surface(palette).w(px(360.0)).max_w_full().child(
        words(
            12.0,
            palette.text_muted,
            format!("How should {harness_name} actions be approved?"),
        )
        .px(px(10.0))
        .py(px(6.0))
        .whitespace_normal(),
    );
    let modes = ctx.harness.map_or(&[][..], |h| h.access_modes.as_slice());
    if modes.is_empty() {
        let managed = empty_hint("Access mode is managed by this harness.", palette);
        return pop.child(managed).into_any_element();
    }

    let rows = modes.iter().enumerate().map(|(idx, cap)| {
        let mode = cap.id;
        let is_sel = mode == ctx.access_mode;
        let is_full = mode == SessionAccessMode::FullAccess;
        let mark_color = if is_full {
            palette.warning
        } else {
            palette.accent
        };
        let chat_key = ctx.chat_key.to_owned();
        let mark = |icon: Icon, size, color| {
            let icon = tinted_icon(icon, size, color);
            div().flex_shrink_0().pt(px(2.0)).child(icon)
        };
        let title_color = if is_full {
            palette.warning
        } else {
            palette.text_primary
        };
        let row = picker_row(format!("acc-{slot_tag}-{}", mode.as_str()), palette)
            .h_auto()
            .py(px(8.0))
            .gap(px(10.0))
            .items_start()
            .menu_stop(cap.label.clone(), palette)
            .role(Role::MenuItemRadio)
            .aria_toggled(Toggled::from(is_sel))
            .when(is_sel, |row| {
                row.bg(if is_full {
                    palette.warning.opacity(0.12)
                } else {
                    palette.fill_soft
                })
            })
            .on_click(picks(composer, move |c, window, cx| {
                if is_full && !is_sel {
                    c.confirm_full_access = true;
                    cx.notify();
                } else {
                    c.choose_access_mode(&chat_key, mode, window, cx);
                }
            }))
            .child(mark(
                Icon::new(access_mode_icon(mode)),
                14.0,
                if is_full || is_sel {
                    mark_color
                } else {
                    palette.text_muted
                },
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.0))
                    .child(
                        words(13.0, title_color, cap.label.clone())
                            .whitespace_normal()
                            .font_medium(),
                    )
                    .child(
                        words(11.5, palette.text_muted, cap.description.clone())
                            .whitespace_normal()
                            .line_height(ui_px(16.0)),
                    ),
            )
            .when(is_sel, |row| {
                row.child(mark(Icon::new(IconName::Check), 12.0, mark_color))
            });
        let separator = (is_full && idx > 0).then(|| menu_separator(palette));
        v_flex().children(separator).child(row)
    });
    pop.children(rows).into_any_element()
}
