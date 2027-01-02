//! Unified controls for `EditorOptions`: User / `<ProjectName> (Workspace)` scope switch,
//! option search box, and Modified filter toggle pill.

use gpui::{Context, div, prelude::*, px};
use gpui_component::{StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::editor_options::{EditorOptions, Layer};
use super::ui::{SegmentSize, search_box, segment_pill, segmented_bar};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, ReadAsDisabled as _, tinted_icon, words};

impl EditorOptions {
    /// Unified Surface Settings toolbar: User / `<ProjectName> (Workspace)` switch,
    /// search input, and `Modified` filter toggle pill.
    pub(super) fn render_surface_controls(
        &self,
        count: usize,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let shown = self.layer(cx);
        let has_project = self.state.read(cx).active_repo_project().is_some();
        let ws_label = self.workspace_scope_label(cx);
        let modified_on = self.only_modified(cx);
        let modified_total = self.modified_count(cx);
        let is_searching = !self.search.read(cx).value().is_empty() || modified_on;

        let user_pill = segment_pill(
            "editor-options-user",
            "User",
            None,
            shown == Layer::User,
            SegmentSize::Regular,
            palette,
            cx.listener(|this, _, window, cx| this.show_layer(Layer::User, window, cx)),
        )
        .debug_selector(|| "editor-options-user".to_owned());

        let workspace_pill = if has_project {
            segment_pill(
                "editor-options-workspace",
                ws_label,
                None,
                shown == Layer::Workspace,
                SegmentSize::Regular,
                palette,
                cx.listener(|this, _, window, cx| this.show_layer(Layer::Workspace, window, cx)),
            )
            .debug_selector(|| "editor-options-workspace".to_owned())
            .into_any_element()
        } else {
            h_flex()
                .id("editor-options-workspace")
                .debug_selector(|| "editor-options-workspace".to_owned())
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(5.0))
                .text_size(ui_px(12.0))
                .text_color(palette.text_disabled)
                .cursor_default()
                .child(ws_label)
                .read_as_disabled(true)
                .into_any_element()
        };

        let scope_bar = segmented_bar(palette)
            .child(user_pill)
            .child(workspace_pill);
        let scope_note = if has_project {
            if shown == Layer::Workspace {
                "Editing overrides for this workspace only."
            } else {
                "Editing default options across all projects."
            }
        } else {
            "Open a project folder to set workspace-specific overrides."
        };

        let mod_label = if modified_total > 0 {
            format!("Modified ({modified_total})")
        } else {
            "Modified".to_owned()
        };
        let modified_pill = h_flex()
            .id("editor-options-modified-filter")
            .debug_selector(|| "editor-options-modified-filter".to_owned())
            .h(px(32.0))
            .px(px(11.0))
            .gap(px(6.0))
            .rounded(px(7.0))
            .border_1()
            .text_size(ui_px(12.0))
            .font_medium()
            .cursor_pointer()
            .choice_stop("Modified options only", modified_on, &palette)
            .when(modified_on, |el| {
                el.bg(palette.accent_surface)
                    .border_color(palette.accent)
                    .text_color(palette.accent_text)
            })
            .when(!modified_on, |el| {
                el.bg(palette.well())
                    .border_color(palette.hairline)
                    .text_color(palette.text_secondary)
                    .hover(move |s| {
                        s.bg(palette.row_hover)
                            .border_color(palette.hairline_strong)
                            .text_color(palette.text_primary)
                    })
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_modified_filter(window, cx)))
            .child(tinted_icon(
                AssetIcon::ListFilter,
                13.0,
                if modified_on {
                    palette.accent
                } else {
                    palette.text_muted
                },
            ))
            .child(mod_label);

        let match_label = match count {
            1 => "1 option".to_owned(),
            n => format!("{n} options"),
        };

        v_flex()
            .w_full()
            .gap(px(10.0))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_x_3()
                    .gap_y_2()
                    .child(scope_bar)
                    .child(words(11.5, palette.text_muted, scope_note)),
            )
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.0))
                            .debug_selector(|| "editor-options-search".to_owned())
                            .child(search_box(&self.search, palette)),
                    )
                    .child(modified_pill)
                    .when(is_searching, |row| {
                        row.child(words(11.5, palette.text_muted, match_label).flex_shrink_0())
                    }),
            )
    }
}
