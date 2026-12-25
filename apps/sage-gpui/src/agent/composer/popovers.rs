//! Composer popovers (`+` menu and Access mode with FullAccess confirmation)
//! plus shared popover shell helpers.

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, Hsla, IntoElement, ParentElement, Role,
    ScrollHandle, SharedString, Stateful, Styled, Toggled, Window, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, ModelOption};
use sage_domain::project::{ProjectListItem, ProjectSummary};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_git::LocalBranchList;
use sage_ui_model::HarnessMark;
use sage_workbench_store::{DevicePreferences, PullRequestRecord};

use super::carried_summary::CarriedEditor;
use super::context_popover::ContextUsage;
use super::pill::access_mode_icon;
use super::{ComposerPopover, ComposerView, ModelFlyout};
use crate::popover::{popover_menu_row_shell, popover_surface};
use crate::runtime::SlashCommandEntry;
use crate::state::{ComposerContextChip, RightPaneLens, SettingsSection};
use crate::theme::{SagePalette, harness_mark_tinted};
use crate::ui::{KeyboardStop as _, picks, switch_track};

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
    div()
        .h(px(24.0))
        .px(px(10.0))
        .flex()
        .items_end()
        .pb(px(3.0))
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text_muted)
        .child(label)
}

pub(super) struct ActivePopoverCtx<'a> {
    pub kind: ComposerPopover,
    pub draft: &'a str,
    pub chat_key: &'a str,
    pub slot_tag: &'a str,
    pub narrow: bool,
    pub harness_name: &'a str,
    pub harness_brand: Option<HarnessBrand>,
    pub harness_dot: Hsla,
    pub access_mode: SessionAccessMode,
    pub access_label: &'a str,
    pub access_modes: &'a [AccessModeCapability],
    pub confirm_full_access: bool,
    pub plan_mode: bool,
    pub harnesses: &'a [HarnessDefinition],
    pub disabled_harnesses: &'a [String],
    pub selected_harness_id: Option<&'a str>,
    pub models: &'a [ModelOption],
    pub most_model_rows: usize,
    pub is_chosen_harness: bool,
    pub models_loading: bool,
    pub selected_model_id: Option<&'a str>,
    pub selected_effort: Option<&'a str>,
    pub starred_models: &'a HashSet<String>,
    pub model_flyout: ModelFlyout,
    pub flyout_from_hover: bool,
    pub slash_commands: &'a [SlashCommandEntry],
    pub slash_scroll: &'a ScrollHandle,
    pub mention_files: &'a [String],
    pub mention_loading: bool,
    pub inline_selected_idx: usize,
    pub usage: &'a ContextUsage,
    pub device_prefs: &'a DevicePreferences,
    pub projects: &'a [ProjectListItem],
    pub active_project: Option<&'a ProjectSummary>,
    pub active_project_id: Option<&'a str>,
    pub is_projectless: bool,
    pub project_filter: &'a str,
    pub branch_filter: &'a str,
    pub branch_list: Option<&'a LocalBranchList>,
    pub branch_loading: bool,
    pub creating_branch: bool,
    pub repositories: &'a ProjectRepositoryStatus,
    pub chat_prs: &'a [PullRequestRecord],
    pub chips: &'a [ComposerContextChip],
    pub carried_editor: Option<&'a Entity<CarriedEditor>>,
}

pub(super) fn picker_row(id: String, palette: &SagePalette) -> Stateful<Div> {
    popover_menu_row_shell(SharedString::from(id), palette)
        .px(px(10.0))
        .rounded(px(8.0))
}

pub(super) fn empty_hint(text: &'static str, palette: &SagePalette) -> Div {
    div()
        .px(px(10.0))
        .py(px(8.0))
        .text_xs()
        .text_color(palette.text_muted)
        .child(text)
}

pub(super) fn name_and_detail(
    name: String,
    detail: Option<String>,
    is_picked: bool,
    palette: &SagePalette,
) -> Div {
    let color = if is_picked {
        palette.text_primary
    } else {
        palette.text_body
    };
    let name = div()
        .truncate()
        .text_size(px(12.5))
        .when(is_picked, |name| name.font_weight(FontWeight::MEDIUM))
        .text_color(color)
        .child(name);
    let detail = detail.map(|detail| {
        div()
            .truncate()
            .text_size(px(10.5))
            .text_color(palette.text_dim)
            .child(detail)
    });
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(1.0))
        .child(name)
        .children(detail)
}

pub(super) fn render_plus_popover(
    ctx: &ActivePopoverCtx<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let slot_tag = ctx.slot_tag;
    let row = |name: &str, icon: IconName, title: &'static str, desc: &'static str| {
        picker_row(format!("plus-{name}-{slot_tag}"), palette)
            .menu_stop(title, palette)
            .h_auto()
            .py(px(6.0))
            .gap(px(10.0))
            .child(
                Icon::new(icon)
                    .size(px(14.0))
                    .text_color(palette.text_secondary),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(palette.text_muted)
                            .child(desc),
                    ),
            )
    };
    let leads_on = || {
        Icon::new(IconName::ChevronRight)
            .size(px(11.0))
            .text_color(palette.text_muted)
    };
    let mark = HarnessMark::from_harness(ctx.harness_brand, ctx.harness_name, None);

    popover_surface(palette)
        .w(px(280.0))
        .child(section_head("Add to message", palette))
        .child(
            row(
                "attach",
                IconName::FolderOpen,
                "Attach files",
                "Code, images, or logs",
            )
            .on_click(picks(composer, ComposerView::pick_attachment)),
        )
        .child(section_head("Model and access", palette))
        .child(
            row(
                "plan",
                IconName::FileText,
                "Plan mode",
                "Plan first, ask before editing",
            )
            .role(Role::MenuItemCheckBox)
            .aria_toggled(Toggled::from(ctx.plan_mode))
            .child(switch_track(
                format!("plus-plan-switch-{slot_tag}"),
                ctx.plan_mode,
                *palette,
            ))
            .on_click(picks(composer, ComposerView::toggle_plan_mode)),
        )
        .child(section_head("Tools", palette))
        .child(
            row("chg", IconName::Eye, "Workspace changes", "Open Changes")
                .child(leads_on())
                .on_click(picks(composer, |c, window, cx| {
                    c.state.update(cx, |s, cx| {
                        s.open_right_pane_lens(RightPaneLens::Changes, cx);
                    });
                    c.close_popover(window, cx);
                })),
        )
        .child(
            row(
                "set",
                IconName::Settings,
                "Manage harnesses",
                "Install, models & defaults",
            )
            .child(leads_on())
            .on_click(picks(composer, ComposerView::manage_harnesses)),
        )
        .child(crate::ui::menu_separator(palette))
        .child(
            h_flex()
                .h(px(26.0))
                .px(px(10.0))
                .gap(px(6.0))
                .items_center()
                .child(harness_mark_tinted(&mark, 12.0, ctx.harness_dot, palette))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child(format!("{} · {}", ctx.harness_name, ctx.access_label)),
                ),
        )
        .into_any_element()
}

pub(super) fn render_access_popover(
    ctx: &ActivePopoverCtx<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let (harness_name, slot_tag) = (ctx.harness_name, ctx.slot_tag);
    if ctx.confirm_full_access {
        return super::queued::render_full_access_confirm(
            harness_name,
            ctx.chat_key,
            slot_tag,
            palette,
            composer,
        );
    }

    let pop = popover_surface(palette).w(px(360.0)).max_w_full().child(
        div()
            .px(px(10.0))
            .py(px(6.0))
            .whitespace_normal()
            .text_size(px(12.0))
            .text_color(palette.text_muted)
            .child(format!("How should {harness_name} actions be approved?")),
    );
    if ctx.access_modes.is_empty() {
        let managed = empty_hint("Access mode is managed by this harness.", palette);
        return pop.child(managed).into_any_element();
    }

    let rows = ctx.access_modes.iter().enumerate().map(|(idx, cap)| {
        let mode = cap.id;
        let is_sel = mode == ctx.access_mode;
        let is_full = mode == SessionAccessMode::FullAccess;
        let mark_color = if is_full {
            palette.warning
        } else {
            palette.accent
        };
        let chat_key = ctx.chat_key.to_owned();
        let mark = |icon: Icon, size: f32, color| {
            let icon = icon.size(px(size)).text_color(color);
            div().flex_shrink_0().pt(px(2.0)).child(icon)
        };
        let text = || div().w_full().min_w_0().whitespace_normal();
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
                        text()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if is_full {
                                palette.warning
                            } else {
                                palette.text_primary
                            })
                            .child(cap.label.clone()),
                    )
                    .child(
                        text()
                            .text_size(px(11.5))
                            .line_height(px(16.0))
                            .text_color(palette.text_muted)
                            .child(cap.description.clone()),
                    ),
            )
            .when(is_sel, |row| {
                row.child(mark(Icon::new(IconName::Check), 12.0, mark_color))
            });
        let separator = (is_full && idx > 0).then(|| crate::ui::menu_separator(palette));
        v_flex().children(separator).child(row)
    });
    pop.children(rows).into_any_element()
}
