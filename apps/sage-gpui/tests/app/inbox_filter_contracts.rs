//! Black-box contract tests for the Agent Inbox Filter & Display Options popover,
//! durable SQLite persistence, live grouping/sorting/filtering, git branch pills,
//! and archived search input rendering.
//!
//! Contracts locked in:
//! 1. `WorkbenchState` persists all Inbox display options (`group_by`, `sort_by`, `filter`),
//!    metadata visibility toggles (including `show_branches`), and row flags (`show_timestamps`,
//!    `show_badges`) durably in SQLite across runtime reopens and resets defaults cleanly.
//! 2. `SidebarEnrichment::has_non_default_inbox_view()` tracks non-default grouping, sorting,
//!    and filters accurately for the header active accent indicator while ignoring invalid keys.
//! 3. Live `AgentView` renders cleanly across every Inbox Group-by (`Status`, `Project`, `None`),
//!    Sort-by (`Last activity`, `Created`), Filter (`All`, `Needs attention`, `Working`, `Has PR`),
//!    branch pill visibility, Dark/Light themes, and `Archived` search view without panics.

use std::fs;
use std::path::PathBuf;

use gpui::{AppContext as _, TestAppContext, VisualTestContext};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::repository::{ProjectRepositoryStatus, RootRepositoryStatus};
use sage_gpui::agent::{AgentView, equalizer_bar_frames};
use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::register_keybindings;
use sage_gpui::state::{SidebarRailTab, WorkbenchState};
use sage_gpui::theme::DarkThemePreset;
use sage_workbench_store::{PullRequestRecord, PullRequestState, SidebarEnrichment, UiTheme};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-inbox-filter-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[gpui::test]
fn inbox_display_prefs_and_row_flags_persist_across_reopen_contract(cx: &mut TestAppContext) {
    let profile = temp_dir("persist");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(runtime));

    state.update(cx, |s, cx| {
        let (g, sort, f, br) = s.sidebar_inbox_prefs();
        assert!(!SidebarEnrichment::is_non_default_inbox_view(g, sort, f));
        assert_eq!(g, SidebarEnrichment::GROUP_STATUS);
        assert_eq!(sort, SidebarEnrichment::SORT_LAST_ACTIVITY);
        assert_eq!(f, SidebarEnrichment::FILTER_ALL);
        assert!(br);
        assert!(s.sidebar_show_timestamps);
        assert!(s.sidebar_show_badges);

        // Invalid keys must be ignored without altering persisted state.
        s.set_inbox_display_option(Some("bogus"), Some("bogus"), Some("bogus"), None, cx);
        let (g, sort, f, _) = s.sidebar_inbox_prefs();
        assert!(!SidebarEnrichment::is_non_default_inbox_view(g, sort, f));

        // Apply non-default group, sort, filter, metadata toggles, and row flags.
        s.set_inbox_display_option(
            Some(SidebarEnrichment::GROUP_PROJECT),
            Some(SidebarEnrichment::SORT_CREATED),
            Some(SidebarEnrichment::FILTER_NEEDS_ATTENTION),
            Some(false),
            cx,
        );
        let mut next = s.sidebar_enrichment;
        next.show_diff_stats = false;
        next.show_hover_overview = false;
        s.set_sidebar_enrichment(next, cx);
        s.set_sidebar_row_flags(Some(false), Some(false), cx);
        let (g, sort, f, br) = s.sidebar_inbox_prefs();
        assert!(SidebarEnrichment::is_non_default_inbox_view(g, sort, f));
        assert!(!br);
    });

    // Reopen runtime & WorkbenchState from the same SQLite profile directory.
    let reopened_runtime = BackendRuntime::open_in(profile.clone()).expect("reopen runtime");
    let reopened = cx.new(|_| WorkbenchState::new(reopened_runtime));
    reopened.update(cx, |s, cx| {
        let (g, sort, f, br) = s.sidebar_inbox_prefs();
        assert!(SidebarEnrichment::is_non_default_inbox_view(g, sort, f));
        assert_eq!(g, SidebarEnrichment::GROUP_PROJECT);
        assert_eq!(sort, SidebarEnrichment::SORT_CREATED);
        assert_eq!(f, SidebarEnrichment::FILTER_NEEDS_ATTENTION);
        assert!(!br);
        assert!(!s.sidebar_enrichment.show_diff_stats);
        assert!(!s.sidebar_enrichment.show_hover_overview);
        assert!(!s.sidebar_show_timestamps);
        assert!(!s.sidebar_show_badges);

        // Reset restores Status / Last activity / All while preserving show_branches & enrichment toggles.
        s.reset_inbox_display_defaults(cx);
        let (g, sort, f, br) = s.sidebar_inbox_prefs();
        assert!(!SidebarEnrichment::is_non_default_inbox_view(g, sort, f));
        assert_eq!(g, SidebarEnrichment::GROUP_STATUS);
        assert_eq!(sort, SidebarEnrichment::SORT_LAST_ACTIVITY);
        assert_eq!(f, SidebarEnrichment::FILTER_ALL);
        assert!(!br);
    });

    let _ = fs::remove_dir_all(profile);
}

#[gpui::test]
fn agent_sidebar_renders_all_inbox_modes_branch_pills_and_archived_search(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        register_keybindings(cx);
    });

    let profile = temp_dir("render-profile");
    let repo_a = temp_dir("render-repo-a");
    let repo_b = temp_dir("render-repo-b");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap_a = runtime.create_project(&repo_a).expect("create project a");
    let proj_a = snap_a.project.expect("project a");
    let chat_a1 = runtime.create_chat(&proj_a.id).expect("chat a1");
    let chat_a2 = runtime.create_chat(&proj_a.id).expect("chat a2");
    runtime
        .rename_chat(&proj_a.id, &chat_a1, "PR thread")
        .expect("rename a1");
    runtime
        .rename_chat(&proj_a.id, &chat_a2, "Archived thread")
        .expect("rename a2");
    runtime
        .archive_chat(&proj_a.id, &chat_a2)
        .expect("archive a2");

    let snap_b = runtime.create_project(&repo_b).expect("create project b");
    let proj_b = snap_b.project.expect("project b");
    let _chat_b1 = runtime.create_chat(&proj_b.id).expect("chat b1");

    let state = cx.new(|_| WorkbenchState::new(runtime));
    state.update(cx, |s, cx| {
        s.reload_bootstrap();
        s.window_mode = WorkbenchWindowMode::Agent;
        s.repositories = ProjectRepositoryStatus {
            roots: vec![RootRepositoryStatus {
                root_id: proj_b.roots[0].id.clone(),
                state: "repository".into(),
                branch: Some("feat/inbox-filter".into()),
                ..RootRepositoryStatus::not_repository(&proj_b.roots[0].id, 1)
            }],
            truncated: false,
            elapsed_ms: 1,
        };
        s.chat_pull_requests.insert(
            chat_a1.clone(),
            vec![PullRequestRecord {
                url: "https://github.com/sage/sage/pull/42".into(),
                repo: "sage/sage".into(),
                number: 42,
                state: PullRequestState::Open,
                title: Some("Add Inbox Filter Popover".into()),
                author: Some("sage".into()),
                head_ref: Some("swarm/w2-inbox".into()),
                base_ref: Some("main".into()),
                body_preview: None,
                fetched_at_ms: Some(1_700_000_000_000),
                host: "github.com".into(),
                ..Default::default()
            }],
        );
        cx.notify();
    });

    let window = cx.add_window(|window, cx| {
        let dock = cx.new(|cx| sage_gpui::terminal::TerminalDock::new(state.clone(), window, cx));
        AgentView::new(state.clone(), dock, window, cx)
    });
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    // Exercise every Group by x Sort by x Filter matrix and both themes.
    for (group_by, sort_by, filter, theme) in [
        (
            SidebarEnrichment::GROUP_STATUS,
            SidebarEnrichment::SORT_LAST_ACTIVITY,
            SidebarEnrichment::FILTER_ALL,
            UiTheme::Dark,
        ),
        (
            SidebarEnrichment::GROUP_PROJECT,
            SidebarEnrichment::SORT_CREATED,
            SidebarEnrichment::FILTER_ALL,
            UiTheme::Dark,
        ),
        (
            SidebarEnrichment::GROUP_NONE,
            SidebarEnrichment::SORT_CREATED,
            SidebarEnrichment::FILTER_HAS_PR,
            UiTheme::Light,
        ),
        (
            SidebarEnrichment::GROUP_STATUS,
            SidebarEnrichment::SORT_LAST_ACTIVITY,
            SidebarEnrichment::FILTER_WORKING,
            UiTheme::Light,
        ),
        (
            SidebarEnrichment::GROUP_PROJECT,
            SidebarEnrichment::SORT_LAST_ACTIVITY,
            SidebarEnrichment::FILTER_NEEDS_ATTENTION,
            UiTheme::Dark,
        ),
    ] {
        state.update(&mut vcx, |s, cx| {
            s.sidebar_rail_tab = SidebarRailTab::Home;
            s.set_inbox_display_option(Some(group_by), Some(sort_by), Some(filter), None, cx);
            s.set_theme_and_preset(theme, DarkThemePreset::Warm, None, cx);
        });
        vcx.run_until_parked();
    }

    // Exercise Archived tab (with comfortable 34px search input) and Projects tab.
    for tab in [
        SidebarRailTab::Archived,
        SidebarRailTab::Projects,
        SidebarRailTab::Recent,
        SidebarRailTab::Home,
    ] {
        state.update(&mut vcx, |s, cx| {
            s.sidebar_rail_tab = tab;
            cx.notify();
        });
        vcx.run_until_parked();
    }

    let _ = fs::remove_dir_all(profile);
    let _ = fs::remove_dir_all(repo_a);
    let _ = fs::remove_dir_all(repo_b);
}

#[test]
fn equalizer_bar_frames_breathe_within_bounds_and_separate_bars() {
    let phases = [0.0_f32, 0.25, 0.5, 0.75];
    let samples: Vec<[(f32, f32); 3]> = phases.into_iter().map(equalizer_bar_frames).collect();

    for &frames in &samples {
        for (h, opacity) in frames {
            assert!((3.5..=11.5).contains(&h), "height out of bounds: {h}");
            assert!(
                (0.5..=1.0).contains(&opacity),
                "opacity out of bounds: {opacity}"
            );
        }
        assert!((frames[0].0 - frames[1].0).abs() > 0.25);
        assert!((frames[1].0 - frames[2].0).abs() > 0.25);
        assert!((frames[0].0 - frames[2].0).abs() > 0.25);
    }

    for bar in 0..3 {
        let min_h = samples
            .iter()
            .map(|s| s[bar].0)
            .fold(f32::INFINITY, f32::min);
        let max_h = samples
            .iter()
            .map(|s| s[bar].0)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(max_h - min_h > 3.0, "bar {bar} did not animate enough");
    }

    for edge in [-0.25_f32, 1.25, f32::NAN, f32::INFINITY] {
        for (h, opacity) in equalizer_bar_frames(edge) {
            assert!(h.is_finite() && (3.5..=11.5).contains(&h));
            assert!(opacity.is_finite() && (0.5..=1.0).contains(&opacity));
        }
    }
}
