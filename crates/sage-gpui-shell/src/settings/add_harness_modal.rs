//! Shared `Add / Install harness` modal used by Onboarding Step 2 and `Settings -> Harnesses`.

mod actions;
mod tabs;

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_base::FocusTrapElement as _;
use gpui_component::input::{InputEvent, InputState, TextareaState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, IconName, StyledExt as _, h_flex, v_flex};
use sage_host_protocol::event::{WireHarnessInstallProgress, WireHarnessInstallState};

use super::harness_readiness::locatable_curated_harnesses;
use super::rows::{error_text, muted_text, row_title};
use super::ui::{
    SegmentSize, divider, segment_pill, segmented_bar, status_badge, subtle_action_button,
};
use sage_gpui_core::runtime::VerifiedHarnessBinary;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{ghost_icon_button, modal_card, over_window};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AddHarnessTab {
    Install,
    Locate,
    CustomAcp,
}

pub(super) type CloseModalCallback = Rc<dyn Fn(&mut Window, &mut App)>;

pub(super) struct AddHarnessModal {
    state: Entity<WorkbenchState>,
    focus: FocusHandle,
    tab: AddHarnessTab,
    on_close: CloseModalCallback,
    locate_harness_id: Option<String>,
    locate_bin_input: Entity<InputState>,
    locate_verifying: bool,
    locate_verify_result: Option<Result<VerifiedHarnessBinary, String>>,
    locate_verify_seq: u64,
    locate_task: Option<Task<()>>,
    custom_name_input: Entity<InputState>,
    custom_exe_input: Entity<InputState>,
    custom_args_input: Entity<TextareaState>,
    custom_acp_count: usize,
    custom_busy: bool,
    custom_task: Option<Task<()>>,
    _subs: [Subscription; 2],
}

impl AddHarnessModal {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        initial_tab: AddHarnessTab,
        initial_harness_id: Option<String>,
        on_close: CloseModalCallback,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let (harnesses, runtime) = {
            let s = state.read(cx);
            (s.harnesses.clone(), s.runtime.clone())
        };
        let default_locate = initial_harness_id.or_else(|| {
            locatable_curated_harnesses(&harnesses)
                .first()
                .map(|h| h.id.clone())
        });
        let locate_bin_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Absolute path to harness binary (.exe, .cmd, or executable)")
        });
        if let Some(ref hid) = default_locate
            && let Some(saved) = runtime
                .harness_overrides()
                .into_iter()
                .find(|o| o.harness_id == *hid)
                .and_then(|o| o.binary_path)
        {
            locate_bin_input.update(cx, |inp, cx| inp.set_value(saved, window, cx));
        }
        let custom_acp_count = runtime.custom_acp_agents().len();
        let custom_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("e.g. My Local Agent"));
        let exe_hint = if cfg!(windows) {
            r"C:\path\to\agent.exe"
        } else {
            "/usr/local/bin/my-agent"
        };
        let custom_exe_input = cx.new(|cx| InputState::new(window, cx).placeholder(exe_hint));
        let custom_args_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 4)
                .placeholder("--acp\n--stdio")
        });
        let bin_changed = cx.subscribe(&locate_bin_input, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.clear_locate_verify();
                cx.notify();
            }
        });
        let state_obs = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            focus,
            tab: initial_tab,
            on_close,
            locate_harness_id: default_locate,
            locate_bin_input,
            locate_verifying: false,
            locate_verify_result: None,
            locate_verify_seq: 0,
            locate_task: None,
            custom_name_input,
            custom_exe_input,
            custom_args_input,
            custom_acp_count,
            custom_busy: false,
            custom_task: None,
            _subs: [bin_changed, state_obs],
        }
    }
}

impl Render for AddHarnessModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (palette, harnesses) = {
            let s = self.state.read(cx);
            (s.palette(), s.harnesses.clone())
        };
        let mono = cx.theme().mono_font_family.clone();
        let tab_specs = [
            (
                "add-harness-tab-install",
                "Install",
                IconName::ArrowDown,
                AddHarnessTab::Install,
            ),
            (
                "add-harness-tab-locate",
                "Locate binary…",
                IconName::FolderOpen,
                AddHarnessTab::Locate,
            ),
            (
                "add-harness-tab-custom",
                "Custom ACP",
                IconName::SquareTerminal,
                AddHarnessTab::CustomAcp,
            ),
        ];
        let tabs = tab_specs.map(|(id, label, icon, tab)| {
            segment_pill(
                id,
                label,
                Some(icon),
                self.tab == tab,
                SegmentSize::Regular,
                palette,
                cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }),
            )
        });
        let body = match self.tab {
            AddHarnessTab::Install => self.render_install_tab(&harnesses, palette, &mono, cx),
            AddHarnessTab::Locate => self.render_locate_tab(&harnesses, palette, &mono, cx),
            AddHarnessTab::CustomAcp => self.render_custom_tab(palette, cx),
        };
        let (close_hdr, close_ftr, close_bg) = (
            self.on_close.clone(),
            self.on_close.clone(),
            self.on_close.clone(),
        );
        let title = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(2.0))
            .child(
                row_title("Add or install a harness", palette)
                    .text_size(ui_px(14.5))
                    .font_semibold(),
            )
            .child(muted_text(
                px(12.0),
                "Install a supported CLI, locate an existing binary, or add a custom ACP agent.",
                palette,
            ));
        let card =
            modal_card(560.0, &palette)
                .id("add-harness-modal")
                .debug_selector(|| "add-harness-modal".to_owned())
                .max_w(relative(0.94))
                .max_h(relative(0.86))
                .child(
                    h_flex()
                        .px(px(18.0))
                        .py(px(14.0))
                        .justify_between()
                        .gap(px(10.0))
                        .child(title)
                        .child(
                            ghost_icon_button("add-harness-close", IconName::Close, "Close")
                                .on_click(move |_, window, cx| close_hdr(window, cx)),
                        ),
                )
                .child(divider(palette))
                .child(
                    div()
                        .px(px(18.0))
                        .py(px(10.0))
                        .child(segmented_bar(palette).children(tabs)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .px(px(18.0))
                        .pb(px(14.0))
                        .child(body),
                )
                .child(divider(palette))
                .child(h_flex().px(px(18.0)).py(px(10.0)).justify_end().child(
                    subtle_action_button(
                        "add-harness-done",
                        "Close",
                        palette,
                        move |_, window, cx| close_ftr(window, cx),
                    ),
                ))
                .focus_trap("add-harness-modal-focus", &self.focus);

        over_window(
            card,
            &self.focus,
            &self.focus,
            palette,
            move |window, cx| close_bg(window, cx),
            window,
            cx,
        )
    }
}

pub(super) fn render_install_status_tail(
    progress: &WireHarnessInstallProgress,
    palette: SagePalette,
    mono: &SharedString,
) -> Div {
    let (label, bg, fg) = match progress.state {
        WireHarnessInstallState::Running => {
            ("Installing…", palette.accent_surface, palette.accent_text)
        }
        WireHarnessInstallState::Completed => ("Installed", palette.diff_add_bg, palette.success),
        WireHarnessInstallState::Cancelled => {
            ("Cancelled", palette.row_selected, palette.text_muted)
        }
        WireHarnessInstallState::Failed => ("Failed", palette.danger_surface, palette.danger),
    };
    let tail = progress.output_tail.trim().to_owned();
    let tail_id = SharedString::from(format!("install-tail-{}", progress.harness_id));
    v_flex()
        .gap(px(5.0))
        .child(
            h_flex()
                .gap(px(8.0))
                .child(status_badge(label, bg, fg))
                .children(
                    progress
                        .error
                        .clone()
                        .map(|e| error_text(e, palette).flex_1().min_w_0()),
                ),
        )
        .when(!tail.is_empty(), |col| {
            col.child(
                div()
                    .id(tail_id)
                    .max_h(px(84.0))
                    .overflow_y_scrollbar()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(palette.well())
                    .border_1()
                    .border_color(palette.hairline)
                    .text_size(ui_px(11.0))
                    .font_family(mono.clone())
                    .text_color(palette.text_secondary)
                    .child(tail),
            )
        })
}
