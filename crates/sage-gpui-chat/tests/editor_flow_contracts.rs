//! Black-box contract tests for Agent right-pane refocus, Agent -> Editor Changes/Files
//! handoffs, width-based Companion Chat docking (`>= 860px` Docked / `< 860px` Pill),
//! no-project chat safety, retired Editor Settings tab routing, and narrow composer footer labels.
//!
//! Locked contracts:
//! 1. Agent's right pane admits only Artifacts, Terminal, Browser, Subagent, and NewTab
//!    (excluding Changes and Files), and exposes `["Terminal", "Browser", "Artifacts"]` tiles.
//! 2. Agent -> Editor handoffs route Changes to Editor Source Control/Review with width-based
//!    companion docking (`>= 860px` Docked, `< 860px` Pill, manual switching preserved), route
//!    Files to Explorer with Pill, no-op safely when no project is attached, and route Editor
//!    `open_settings` directly to unified Surface Settings -> Editor without creating a Settings tab.
//! 3. Composer footer keeps `Work in` chip labels visible across narrow widths (`>= 340px`) and
//!    split panes, hiding only the `"Work in"` prefix below `700px`.

use gpui::{AppContext as _, TestAppContext};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_gpui_chat::agent::{
    RIGHT_PANE_LAUNCHER_TOOLS, is_supported_right_pane_lens, resolve_footer_layout_for_width,
};
use sage_gpui_core::state::editor_chat::{
    COMPANION_CHAT_DOCK_MIN_WIDTH_PX, default_companion_chat_mode,
};
use sage_gpui_core::state::{
    EditorRailTab, RightPaneLens, SettingsSection, SurfacePage, WorkbenchState,
};
use sage_ui_model::EditorChatPopoverMode;

mod project_with_chat;

use self::project_with_chat::ProjectWithChat;

#[test]
fn right_pane_excludes_changes_and_files_and_footer_preserves_narrow_chip_labels() {
    let lens_cases = [
        (RightPaneLens::Artifacts, true),
        (RightPaneLens::Terminal, true),
        (RightPaneLens::Browser(1), true),
        (RightPaneLens::Subagent(1), true),
        (RightPaneLens::NewTab, true),
        (RightPaneLens::Changes, false),
        (RightPaneLens::Files, false),
    ];
    for (lens, expected) in lens_cases {
        assert_eq!(is_supported_right_pane_lens(lens), expected, "{lens:?}");
    }
    assert_eq!(
        RIGHT_PANE_LAUNCHER_TOOLS,
        ["Terminal", "Browser", "Artifacts"]
    );

    assert_eq!(
        default_companion_chat_mode(COMPANION_CHAT_DOCK_MIN_WIDTH_PX),
        EditorChatPopoverMode::Docked
    );
    assert_eq!(
        default_companion_chat_mode(COMPANION_CHAT_DOCK_MIN_WIDTH_PX - 1.0),
        EditorChatPopoverMode::Pill
    );

    let wide = resolve_footer_layout_for_width(820.0, false);
    assert!(wide.show_work_in_prefix && wide.show_chip_labels);

    let narrow = resolve_footer_layout_for_width(520.0, false);
    assert!(!narrow.show_work_in_prefix && narrow.show_chip_labels);

    let split = resolve_footer_layout_for_width(480.0, true);
    assert!(!split.show_work_in_prefix && split.show_chip_labels);

    let cramped = resolve_footer_layout_for_width(320.0, false);
    assert!(!cramped.show_work_in_prefix && !cramped.show_chip_labels);
}

#[gpui::test]
fn agent_to_editor_handoffs_companion_docking_no_project_and_unified_settings(
    cx: &mut TestAppContext,
) {
    let at = ProjectWithChat::new();
    let sample = at.folder.join("repo/src.rs");
    std::fs::write(&sample, "fn a() {}\n").unwrap();
    let state = cx.new(|_| WorkbenchState::new(at.runtime.clone()));

    // 1. No project attached: Changes and Files handoffs must be safe no-ops in Agent mode.
    state.update(cx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.active_project = None;
        s.open_changes_in_editor_from_chat(Some(1280.0), cx);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);
        s.open_files_in_editor_from_chat(cx);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);
    });

    // 2. Wide window (>= 860px): Changes jump opens Editor Source Control with Docked companion chat.
    state.update(cx, |s, cx| {
        s.select_chat_in_project(&at.project.id, at.chat.clone(), cx);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.open_changes_in_editor_from_chat(Some(1280.0), cx);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Editor);
        assert_eq!(s.editor_rail_tab, EditorRailTab::Git);
        assert!(!s.sidebar_collapsed);
        assert_eq!(s.editor_chat_mode(), EditorChatPopoverMode::Docked);
        assert_eq!(
            s.editor_origin.as_ref().map(|o| o.chat_id.as_str()),
            Some(at.chat.as_str())
        );

        // Manual switching remains supported after entering docked.
        s.set_editor_chat_mode(EditorChatPopoverMode::Floating, cx);
        assert_eq!(s.editor_chat_mode(), EditorChatPopoverMode::Floating);
        assert!(s.return_to_origin_chat_from_editor(cx));
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);
    });

    // 3. Narrow window (< 860px): entering Review defaults companion chat to minimized Pill.
    let res = ResourceRef {
        root_id: at.project.roots[0].id.clone(),
        relative_path: "src.rs".into(),
    };
    state.update(cx, |s, cx| {
        s.enter_editor_review_for_file_in_chat_with_width(
            Some(at.chat.clone()),
            None,
            res,
            Some(760.0),
            cx,
        );
        assert_eq!(s.window_mode, WorkbenchWindowMode::Editor);
        assert_eq!(s.editor_chat_mode(), EditorChatPopoverMode::Pill);

        // 4. Files jump from Agent focuses Explorer and minimizes companion chat to Pill.
        s.return_to_origin_chat_from_editor(cx);
        s.set_editor_viewport_width(1280.0);
        s.open_files_in_editor_from_chat(cx);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Editor);
        assert_eq!(s.editor_rail_tab, EditorRailTab::Explorer);
        assert_eq!(s.editor_chat_mode(), EditorChatPopoverMode::Pill);

        // 5. Opening Settings from Editor routes to unified Surface Settings -> Editor (no Settings tab).
        let tabs_before = s.editor_tabs.len();
        s.open_settings(cx);
        assert_eq!(s.window_mode, WorkbenchWindowMode::Surface);
        assert_eq!(s.surface_page, SurfacePage::Settings);
        assert_eq!(s.requested_settings_section, Some(SettingsSection::Editor));
        assert_eq!(s.editor_tabs.len(), tabs_before);
        assert!(!s.editor_tabs.iter().any(|t| t.id == "settings"));
    });
}
