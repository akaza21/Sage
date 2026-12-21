//! Black-box contract tests for `sage-gpui` runtime and workbench invariants.
//!
//! Contracts locked in:
//! 1. `BackendRuntime` opens durable SQLite stores, enforces project-root ownership & bounded
//!    walks, detects external-write save conflicts without overwriting disk, and persists chats.
//! 2. `WorkbenchState` enforces `AGENTS.md` invariants: bounded max-2 chat split & `chat_pages`
//!    cache eviction, File/Diff/Settings-only Editor tab strip with dirty-tab eviction protection,
//!    Settings host split (modal in Agent vs tab in Editor), and bounded Editor review entry.

use std::fs;
use std::path::PathBuf;

use gpui::{AppContext as _, TestAppContext};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_gpui::runtime::{
    BackendRuntime, MAX_EXPLORER_ENTRIES, MAX_GIT_CHANGES, MAX_SEARCH_MATCHES,
};
use sage_gpui::state::{ActiveOverlay, EditorTabKind, MAX_EDITOR_TABS, WorkbenchState};
use sage_ui_model::{EditorChatPopoverMode, EditorReviewIntent};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-gpui-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn backend_runtime_project_chat_workspace_and_pinned_apps_contract() {
    let profile = temp_dir("profile");
    let repo = temp_dir("repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(
        repo.join("src/main.rs"),
        "fn main() {\n    let marker = 42;\n}\n",
    )
    .unwrap();

    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let project = snap.project.expect("active project created");
    assert_eq!(project.roots.len(), 1);
    let root_id = project.roots[0].id.clone();

    let chat_id = runtime.create_chat(&project.id).expect("create chat");
    runtime
        .rename_chat(&project.id, &chat_id, "GPUI Migration")
        .expect("rename chat");
    runtime
        .toggle_pin_chat(&project.id, &chat_id)
        .expect("pin chat");

    let listing = runtime
        .list_directory(&project.id, &root_id, "")
        .expect("list root");
    assert!(listing.entries.len() <= MAX_EXPLORER_ENTRIES);
    assert!(listing.entries.iter().any(|e| e.name == "src"));

    let resource = ResourceRef {
        root_id: root_id.clone(),
        relative_path: "src/main.rs".into(),
    };
    let text = runtime
        .read_text_file(&project.id, &resource)
        .expect("read file");
    assert!(text.content.contains("marker"));

    let (hits, _) = runtime
        .search_workspace(
            &project.id,
            "marker",
            &Default::default(),
            &Default::default(),
        )
        .expect("search workspace");
    assert!(!hits.is_empty());
    assert!(hits.len() <= MAX_SEARCH_MATCHES);

    let (quick, truncated) = runtime
        .list_workspace_files_bounded(&project.id)
        .expect("quick open");
    assert!(!truncated);
    assert!(quick.iter().any(|e| e.name == "main.rs"));

    // Atomic save conflict contract: external write after open must return "conflict"
    // without overwriting disk, and discard_editor_document cleanly reloads disk content.
    let doc = runtime
        .open_editor_document(&project.id, &resource)
        .expect("open editor document");
    fs::write(
        repo.join("src/main.rs"),
        "fn main() { /* external edit */ }\n",
    )
    .unwrap();
    let save_res = runtime
        .save_editor_document(
            &project.id,
            &resource,
            doc.base,
            doc.line_ending,
            doc.buffer.revision + 1,
            "fn main() { /* stale local edit */ }\n".into(),
        )
        .expect("save returns conflict result");
    assert_eq!(save_res.outcome, "conflict");
    assert!(
        fs::read_to_string(repo.join("src/main.rs"))
            .unwrap()
            .contains("external edit")
    );
    let reloaded = runtime
        .discard_editor_document(&project.id, &resource)
        .expect("discard recovers clean disk state");
    assert!(reloaded.buffer.content.contains("external edit"));

    // Cross-project root isolation: a root belonging to another project is rejected.
    let other_repo = temp_dir("other-repo");
    let other_snap = runtime
        .create_project(&other_repo)
        .expect("create second project");
    let other_project = other_snap.project.expect("second project active");
    assert!(
        runtime
            .list_directory(&other_project.id, &root_id, "")
            .is_err()
    );
    assert!(
        runtime
            .open_editor_document(&other_project.id, &resource)
            .is_err()
    );
    assert!(
        runtime
            .save_editor_document(
                &other_project.id,
                &resource,
                reloaded.base.clone(),
                reloaded.line_ending.clone(),
                reloaded.buffer.revision + 1,
                "blocked".into(),
            )
            .is_err()
    );
    let _ = runtime.switch_project(&project.id);
    let _ = fs::remove_dir_all(&other_repo);

    let git = runtime
        .tokio_handle()
        .block_on(
            runtime
                .repo_state()
                .refresh_and_wait(&project.id, sage_repo_state::RefreshReason::UserRefresh),
        )
        .expect("git status");
    assert!(
        git.status
            .roots
            .iter()
            .all(|r| r.changes.len() <= MAX_GIT_CHANGES)
    );

    // P1-3 security regression: SVG preview must reject external href / <image> file/SMB reads.
    fs::write(
        repo.join("evil_smb.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg"><image href="\\attacker\share\x.png"/></svg>"#,
    )
    .expect("write evil_smb.svg");
    fs::write(
        repo.join("evil_unc_use.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg"><use href="\\attacker\share\x.png#a"/></svg>"#,
    )
    .expect("write evil_unc_use.svg");
    fs::write(
        repo.join("evil_dev.svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg"><use xlink:href="file:///dev/zero#a"/></svg>"#,
    )
    .expect("write evil_dev.svg");
    fs::write(
        repo.join("safe.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg"><defs><rect id="r" width="8" height="8"/></defs><use href="#r"/></svg>"##,
    )
    .expect("write safe.svg");
    for bad in ["evil_smb.svg", "evil_unc_use.svg", "evil_dev.svg"] {
        assert!(
            runtime
                .read_image_file(
                    &project.id,
                    &ResourceRef {
                        root_id: root_id.clone(),
                        relative_path: bad.into(),
                    },
                )
                .is_err(),
            "{bad} must be rejected"
        );
    }
    assert!(
        runtime
            .read_image_file(
                &project.id,
                &ResourceRef {
                    root_id: root_id.clone(),
                    relative_path: "safe.svg".into(),
                },
            )
            .is_ok(),
        "clean local vector SVG with internal #fragment must be allowed"
    );

    let (_, pinned) = runtime
        .add_pinned_app("Local Dev", "http://127.0.0.1:3000", Some(&project.id))
        .expect("add pinned app");
    assert_eq!(pinned.len(), 1);
    assert_eq!(pinned[0].title, "Local Dev");

    let resources = runtime.sample_resources();
    assert!(resources.sampled_at_ms > 0);

    // Editor line-ending detection surfaces "CRLF" for Windows CRLF files and "LF" for LF/single-line files.
    fs::write(repo.join("win_crlf.txt"), "one\r\ntwo\r\n").unwrap();
    fs::write(repo.join("unix_lf.txt"), "one\ntwo\n").unwrap();
    let crlf_doc = runtime
        .open_editor_document(
            &project.id,
            &ResourceRef {
                root_id: root_id.clone(),
                relative_path: "win_crlf.txt".into(),
            },
        )
        .expect("open crlf doc");
    assert_eq!(
        sage_gpui::editor::format_line_ending_label(&crlf_doc.line_ending),
        "CRLF"
    );
    let lf_doc = runtime
        .open_editor_document(
            &project.id,
            &ResourceRef {
                root_id: root_id.clone(),
                relative_path: "unix_lf.txt".into(),
            },
        )
        .expect("open lf doc");
    assert_eq!(
        sage_gpui::editor::format_line_ending_label(&lf_doc.line_ending),
        "LF"
    );

    // Archiving the sole attached chat is refused; adding a second chat permits archiving + deletion.
    assert!(runtime.archive_chat(&project.id, &chat_id).is_err());
    let _second_chat = runtime
        .create_chat(&project.id)
        .expect("create second chat");
    runtime
        .archive_chat(&project.id, &chat_id)
        .expect("archive chat");
    runtime
        .delete_archived_chat(&project.id, &chat_id)
        .expect("delete archived chat");

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn workbench_state_enforces_agent_editor_split_tab_and_review_invariants(cx: &mut TestAppContext) {
    // Regression: keybinding registration must parse cleanly without panicking on any OS.
    cx.update(sage_gpui::shell::register_keybindings);

    let profile = temp_dir("state-profile");
    let repo = temp_dir("state-repo");
    fs::write(repo.join("lib.rs"), "pub fn hello() {}\n").unwrap();

    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let snap = runtime.create_project(&repo).expect("create project");
    let project = snap.project.expect("active project");
    let root_id = project.roots[0].id.clone();
    let chat_a = runtime.create_chat(&project.id).expect("chat a");
    let chat_b = runtime.create_chat(&project.id).expect("chat b");
    let chat_c = runtime.create_chat(&project.id).expect("chat c");

    let entity = cx.new(|_| WorkbenchState::new(runtime.clone()));

    // 1. Bounded max-2 Agent chat split.
    entity.update(cx, |s, cx| {
        s.select_chat(chat_a.clone(), cx);
        s.open_chat_to_side(chat_b.clone(), cx);
    });
    entity.read_with(cx, |s, _| {
        let pair = s.split_chats.as_ref().expect("split pair active");
        assert_eq!(pair.primary_chat_id, chat_a);
        assert_eq!(pair.secondary_chat_id, chat_b);
    });

    // Opening a third chat replaces a slot and chat_pages stays bounded to <= 2 visible panes.
    entity.update(cx, |s, cx| s.open_chat_to_side(chat_c.clone(), cx));
    entity.read_with(cx, |s, _| {
        let pair = s.split_chats.as_ref().expect("still max 2 panes");
        assert!(pair.primary_chat_id == chat_c || pair.secondary_chat_id == chat_c);
        assert!(s.chat_pages.len() <= 2);
    });
    entity.update(cx, |s, cx| {
        s.close_split_slot(&chat_c, cx);
        s.select_chat(chat_a.clone(), cx);
        s.select_chat(chat_b.clone(), cx);
        s.select_chat(chat_c.clone(), cx);
    });
    entity.read_with(cx, |s, _| {
        assert!(s.chat_pages.len() <= 1);
    });

    // 2. Settings opens modal in Agent mode, tab in Editor mode.
    entity.update(cx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.open_settings(cx);
    });
    entity.read_with(cx, |s, _| {
        assert_eq!(s.overlay, Some(ActiveOverlay::SettingsModal));
        assert!(s.editor_tabs.is_empty());
    });

    entity.update(cx, |s, cx| {
        s.overlay = None;
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
        s.open_settings(cx);
    });
    entity.read_with(cx, |s, _| {
        assert_eq!(s.overlay, None);
        assert!(
            s.editor_tabs
                .iter()
                .any(|t| matches!(t.kind, EditorTabKind::Settings))
        );
    });

    // 3. Editor review enters Editor mode with per-file Diff tab + bounded review popover.
    let res = ResourceRef {
        root_id: root_id.clone(),
        relative_path: "lib.rs".into(),
    };
    entity.update(cx, |s, cx| s.enter_editor_review_for_file(res.clone(), cx));
    entity.read_with(cx, |s, _| {
        assert_eq!(s.window_mode, WorkbenchWindowMode::Editor);
        let review = s.editor_review.session.as_ref().expect("review session");
        assert_eq!(review.popover_mode, EditorChatPopoverMode::Floating);
        assert!(
            s.editor_tabs
                .iter()
                .any(|t| matches!(t.kind, EditorTabKind::Diff { .. }))
        );
    });

    entity.update(cx, |s, cx| {
        s.dispatch_review_intent(EditorReviewIntent::TogglePopover, cx);
    });
    entity.read_with(cx, |s, _| {
        assert_eq!(
            s.editor_review.session.as_ref().unwrap().popover_mode,
            EditorChatPopoverMode::Pill
        );
    });

    // 4. Editor tab strip stays bounded at MAX_EDITOR_TABS and never evicts dirty tabs.
    let dirty_res = ResourceRef {
        root_id: root_id.clone(),
        relative_path: "dirty_keep.rs".into(),
    };
    entity.update(cx, |s, cx| {
        s.open_file_tab(dirty_res.clone(), cx);
        if let Some(tab) = s
            .editor_tabs
            .iter_mut()
            .find(|t| t.title == "dirty_keep.rs")
            && let EditorTabKind::File { dirty, .. } = &mut tab.kind
        {
            *dirty = true;
        }
        for i in 0..(MAX_EDITOR_TABS + 5) {
            s.open_file_tab(
                ResourceRef {
                    root_id: root_id.clone(),
                    relative_path: format!("file_{i}.rs"),
                },
                cx,
            );
        }
    });
    entity.read_with(cx, |s, _| {
        assert!(s.editor_tabs.len() <= MAX_EDITOR_TABS);
        assert!(
            s.editor_tabs.iter().any(|t| t.title == "dirty_keep.rs"),
            "dirty tab must survive eviction"
        );
    });

    // When every open tab is dirty (or Settings), opening another refuses with an error toast.
    entity.update(cx, |s, cx| {
        for tab in &mut s.editor_tabs {
            if let EditorTabKind::File { dirty, .. } = &mut tab.kind {
                *dirty = true;
            }
        }
        s.toasts.clear();
        s.open_file_tab(
            ResourceRef {
                root_id: root_id.clone(),
                relative_path: "overflow_blocked.rs".into(),
            },
            cx,
        );
    });
    entity.read_with(cx, |s, _| {
        assert!(
            !s.editor_tabs
                .iter()
                .any(|t| t.title == "overflow_blocked.rs")
        );
        assert!(s.toasts.iter().any(|t| t.is_error));
    });

    // Per-chat composer draft isolation (P1-4), stable-ID queue safety (P1-5), and
    // cross-project switch fail-closed (P1-10).
    let prev_active = entity.read_with(cx, |s, _| s.active_chat_id.clone());
    entity.update(cx, |s, cx| {
        assert!(s.push_context_chip(&chat_a, "A chip".into(), "a:1".into(), cx));
        assert!(s.push_context_chip(&chat_b, "B chip".into(), "b:2".into(), cx));
        assert!(s.queue_prompt(&chat_a, "queued first".into(), cx));
        assert!(s.queue_prompt(&chat_a, "queued second".into(), cx));
        // Clear chat A extras only; chat B must remain untouched.
        s.clear_composer_extras(&chat_a, cx);
        // Dispatch with unavailable harness must fail and leave queue intact.
        s.harnesses.clear();
        let first_id = s.queued_prompts_for(&chat_a)[0].id;
        assert!(!s.send_queued_now(&chat_a, first_id, cx));
        // Removing second item by stable ID leaves first intact.
        let second_id = s.queued_prompts_for(&chat_a)[1].id;
        s.remove_queued_prompt(&chat_a, second_id, cx);
        // Switching to a nonexistent project must fail closed without changing active chat.
        assert!(!s.select_chat_in_project("nonexistent-project-id", chat_c.clone(), cx));
    });
    entity.read_with(cx, |s, _| {
        assert!(s.context_chips_for(&chat_a).is_empty());
        assert_eq!(s.context_chips_for(&chat_b).len(), 1);
        assert_eq!(s.queued_prompts_for(&chat_a).len(), 1);
        assert_eq!(s.queued_prompts_for(&chat_a)[0].text, "queued first");
        assert_eq!(s.active_chat_id, prev_active);
    });

    // S1 regression: repeated auto-pin on send must stay pinned (never toggle back off).
    let proj_id = entity.read_with(cx, |s, _| {
        s.active_project
            .as_ref()
            .expect("active project")
            .id
            .clone()
    });
    entity.update(cx, |s, _| {
        s.sidebar_auto_pin = true;
        s.apply_auto_pin_if_enabled(&proj_id, &chat_a);
        s.apply_auto_pin_if_enabled(&proj_id, &chat_a);
    });
    entity.read_with(cx, |s, _| {
        let local_pinned = s
            .projects
            .iter()
            .find(|p| p.id == proj_id)
            .and_then(|p| p.rail_chats.iter().find(|c| c.id == chat_a))
            .is_some_and(|c| c.pinned);
        assert!(local_pinned, "local rail state must reflect auto-pin");
        let db_pinned = s
            .runtime
            .bootstrap()
            .expect("bootstrap")
            .projects
            .iter()
            .find(|p| p.id == proj_id)
            .and_then(|p| p.rail_chats.iter().find(|c| c.id == chat_a))
            .is_some_and(|c| c.pinned);
        assert!(db_pinned, "repeated auto-pin must stay pinned in SQLite");
    });

    // Dynamic right-pane tabs: starts empty on NewTab, adds without duplicates, closes back cleanly.
    entity.update(cx, |s, cx| {
        use sage_gpui::state::RightPaneLens;
        s.set_right_pane(false, false, cx);
        s.right_pane_tabs.clear();
        s.set_right_pane(true, false, cx);
        assert!(s.right_pane_tabs.is_empty());
        assert_eq!(s.right_pane_lens, RightPaneLens::NewTab);

        s.open_right_pane_lens(RightPaneLens::Changes, cx);
        s.open_right_pane_lens(RightPaneLens::Changes, cx);
        s.open_right_pane_lens(RightPaneLens::Files, cx);
        assert_eq!(
            s.right_pane_tabs,
            vec![RightPaneLens::Changes, RightPaneLens::Files]
        );
        assert_eq!(s.right_pane_lens, RightPaneLens::Files);

        s.close_right_pane_tab(RightPaneLens::Files, cx);
        assert_eq!(s.right_pane_tabs, vec![RightPaneLens::Changes]);
        assert_eq!(s.right_pane_lens, RightPaneLens::Changes);

        s.close_right_pane_tab(RightPaneLens::Changes, cx);
        assert!(!s.right_pane_open);
        assert!(s.right_pane_tabs.is_empty());
        assert_eq!(s.right_pane_lens, RightPaneLens::NewTab);

        // Overview is non-modal (never an `overlay`) and its toggle only opens in Agent mode.
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
        s.set_overview_open(false, cx);
        s.toggle_overview(cx);
        assert!(!s.overview_open && s.overlay.is_none());
    });

    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&repo);
}

#[gpui::test]
fn drop_render_image_evicts_atlas_entry_even_when_called_during_window_update(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::{
        Context, Image, ImageFormat, ImageSource, IntoElement, ParentElement, Render, RenderImage,
        Styled, Window, div, img, px,
    };
    use std::sync::Arc;

    struct ImageHost {
        image: Option<Arc<RenderImage>>,
    }
    impl Render for ImageHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let mut root = div().size(px(32.0));
            if let Some(image) = &self.image {
                root = root.child(img(ImageSource::Render(image.clone())).size(px(16.0)));
            }
            root
        }
    }

    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#4C9DF3"/></svg>"##;
    let render_img = cx.update(|cx| {
        Image::from_bytes(ImageFormat::Svg, svg.to_vec())
            .to_image_data(cx.svg_renderer())
            .expect("decode svg")
    });

    let img_for_view = render_img.clone();
    let window = cx.add_window(|_, _| ImageHost {
        image: Some(img_for_view),
    });
    cx.run_until_parked();
    window
        .update(cx, |_, window, _| {
            assert!(
                window.has_image_atlas_entry(&render_img),
                "painted RenderImage must be present in the window sprite atlas"
            );
        })
        .expect("check painted atlas");

    // Simulate a click/render/subscribe_in handler calling drop_render_image while
    // `update_window_erased` has removed this window from `cx.windows`.
    window
        .update(cx, |host, _, cx| {
            if let Some(old) = host.image.take() {
                sage_gpui::editor::image_tab::drop_render_image(old, cx);
            }
        })
        .expect("evict inside window update");
    cx.run_until_parked();

    window
        .update(cx, |_, window, _| {
            assert!(
                !window.has_image_atlas_entry(&render_img),
                "deferred drop_render_image must evict the active window's atlas entry"
            );
        })
        .expect("verify atlas eviction");
}

#[gpui::test]
fn workbench_focus_restore_and_overlay_escape_contract(cx: &mut gpui::TestAppContext) {
    use gpui::VisualTestContext;
    use sage_gpui::shell::{WorkbenchView, register_keybindings};
    use sage_gpui::state::ActiveOverlay;

    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        register_keybindings(cx);
    });
    let profile = temp_dir("focus");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(runtime));
    let window = cx.add_window(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    vcx.run_until_parked();

    let (root_focus, term_focus, external_focus) = window
        .update(&mut vcx, |view, _, cx| {
            (
                view.focus_handle(),
                view.terminal_focus_handle(cx),
                cx.focus_handle(),
            )
        })
        .expect("handles");

    // 1. Escape from QuickOpen restores prior focus (never overwrites with root).
    window
        .update(&mut vcx, |_, window, cx| window.focus(&external_focus, cx))
        .expect("focus external");
    state.update(&mut vcx, |s, cx| {
        s.overlay = Some(ActiveOverlay::QuickOpen);
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(state.read_with(&vcx, |s, _| s.overlay), None);
    window
        .update(&mut vcx, |_, window, cx| {
            assert_eq!(window.focused(cx), Some(external_focus.clone()));
        })
        .expect("check escape restore");

    // 2. 7a: Terminal focused -> direct SettingsModal open -> real Escape closes Settings & restores terminal.
    state.update(&mut vcx, |s, cx| {
        s.terminal_open = true;
        cx.notify();
    });
    vcx.run_until_parked();
    window
        .update(&mut vcx, |_, window, cx| window.focus(&term_focus, cx))
        .expect("focus terminal");
    state.update(&mut vcx, |s, cx| {
        s.overlay = Some(ActiveOverlay::SettingsModal);
        cx.notify();
    });
    vcx.run_until_parked();
    window
        .update(&mut vcx, |_, window, cx| {
            assert_eq!(window.focused(cx), Some(root_focus.clone()));
        })
        .expect("check settings moved focus off terminal");
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(state.read_with(&vcx, |s, _| s.overlay), None);
    window
        .update(&mut vcx, |_, window, cx| {
            assert_eq!(window.focused(cx), Some(term_focus.clone()));
        })
        .expect("check settings escape restored terminal");

    // 3. 7b-terminal: Terminal focused -> palette -> terminal closes under overlay -> Escape lands on root.
    state.update(&mut vcx, |s, cx| {
        s.overlay = Some(ActiveOverlay::CommandPalette);
        cx.notify();
    });
    vcx.run_until_parked();
    state.update(&mut vcx, |s, cx| {
        s.terminal_open = false;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(state.read_with(&vcx, |s, _| s.overlay), None);
    window
        .update(&mut vcx, |_, window, cx| {
            assert_eq!(window.focused(cx), Some(root_focus.clone()));
        })
        .expect("check closed-under-overlay terminal does not regain focus");

    // 4. 7b-find: Find open & focused -> QuickOpen -> find closes under overlay -> Escape lands on root.
    state.update(&mut vcx, |s, cx| {
        s.chat_find_open = true;
        cx.notify();
    });
    vcx.run_until_parked();
    window
        .update(&mut vcx, |_, window, cx| window.focus(&external_focus, cx))
        .expect("focus find surrogate");
    state.update(&mut vcx, |s, cx| {
        s.overlay = Some(ActiveOverlay::QuickOpen);
        cx.notify();
    });
    vcx.run_until_parked();
    state.update(&mut vcx, |s, cx| {
        s.chat_find_open = false;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(state.read_with(&vcx, |s, _| s.overlay), None);
    window
        .update(&mut vcx, |_, window, cx| {
            assert_eq!(window.focused(cx), Some(root_focus.clone()));
        })
        .expect("check closed-under-overlay find falls back to root");

    // 5. Mode switch while closing overlay or while SettingsModal stays open lands on root.
    window
        .update(&mut vcx, |_, window, cx| window.focus(&external_focus, cx))
        .expect("focus external");
    state.update(&mut vcx, |s, cx| {
        s.overlay = Some(ActiveOverlay::CommandPalette);
        cx.notify();
    });
    vcx.run_until_parked();
    state.update(&mut vcx, |s, cx| {
        s.overlay = None;
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
    });
    vcx.run_until_parked();
    window
        .update(&mut vcx, |_, window, cx| {
            assert_eq!(window.focused(cx), Some(root_focus.clone()));
        })
        .expect("check mode switch focus");

    // 6. Swapping QuickOpen -> SettingsModal focuses root so Escape closes Settings.
    state.update(&mut vcx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.overlay = Some(ActiveOverlay::QuickOpen);
        cx.notify();
    });
    vcx.run_until_parked();
    state.update(&mut vcx, |s, cx| {
        s.overlay = Some(ActiveOverlay::SettingsModal);
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(state.read_with(&vcx, |s, _| s.overlay), None);

    // 7. Closing unfocused terminal preserves external focus; closing chat find restores root.
    state.update(&mut vcx, |s, cx| {
        s.terminal_open = true;
        cx.notify();
    });
    vcx.run_until_parked();
    window
        .update(&mut vcx, |_, window, cx| window.focus(&external_focus, cx))
        .expect("focus external while terminal open");
    state.update(&mut vcx, |s, cx| {
        s.terminal_open = false;
        cx.notify();
    });
    vcx.run_until_parked();
    window
        .update(&mut vcx, |_, window, cx| {
            assert_eq!(window.focused(cx), Some(external_focus.clone()));
        })
        .expect("check unfocused terminal preserve");

    // 8. Closing non-modal Overview does not steal focus if user moved focus elsewhere while open.
    state.update(&mut vcx, |s, cx| {
        s.terminal_open = true;
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        cx.notify();
    });
    vcx.run_until_parked();
    window
        .update(&mut vcx, |_, window, cx| window.focus(&term_focus, cx))
        .expect("focus terminal");
    state.update(&mut vcx, |s, cx| s.set_overview_open(true, cx));
    vcx.run_until_parked();
    window
        .update(&mut vcx, |_, window, cx| window.focus(&external_focus, cx))
        .expect("user clicks composer while Overview open");
    state.update(&mut vcx, |s, cx| s.set_overview_open(false, cx));
    vcx.run_until_parked();
    window
        .update(&mut vcx, |_, window, cx| {
            assert_eq!(window.focused(cx), Some(external_focus.clone()));
        })
        .expect("closing Overview must not jump focus back to terminal");

    state.update(&mut vcx, |s, cx| {
        s.chat_find_open = true;
        cx.notify();
    });
    vcx.run_until_parked();
    state.update(&mut vcx, |s, cx| {
        s.chat_find_open = false;
        cx.notify();
    });
    vcx.run_until_parked();
    window
        .update(&mut vcx, |_, window, cx| {
            assert_eq!(window.focused(cx), Some(root_focus.clone()));
        })
        .expect("check find close focus");

    // 9. OverlayHost auto-dismisses info toasts after 4s and error toasts after 10s.
    state.update(&mut vcx, |s, cx| {
        s.push_toast("info notice", false);
        s.push_toast("error notice", true);
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(state.read_with(&vcx, |s, _| s.toasts.len()), 2);
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(4));
    vcx.run_until_parked();
    state.read_with(&vcx, |s, _| {
        assert_eq!(s.toasts.len(), 1);
        assert!(s.toasts[0].is_error, "error toast must survive 4s");
    });
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(6));
    vcx.run_until_parked();
    assert!(
        state.read_with(&vcx, |s, _| s.toasts.is_empty()),
        "error toast must auto-dismiss by 10s"
    );

    // 10. Slash popover keyboard nav (Down/Up/Tab/Enter) via real keystrokes never double-sends,
    //     and cold `/model` + Enter opens the native Model picker.
    state.update(&mut vcx, |s, cx| {
        s.terminal_open = false;
        s.selected_harness_id = Some("claude-code".into());
        cx.notify();
    });
    vcx.run_until_parked();
    let composer_focus = window
        .update(&mut vcx, |view, _, cx| view.composer_snapshot(false, cx).0)
        .expect("composer focus");
    window
        .update(&mut vcx, |_, window, cx| window.focus(&composer_focus, cx))
        .expect("focus composer");
    vcx.run_until_parked();
    // Typing `/p` filters to `plan`; Down/Up keeps selection bounded, Tab autocompletes `/plan `,
    // and Enter executes `/plan` without losing focus.
    vcx.simulate_keystrokes("/ p down up tab");
    vcx.run_until_parked();
    assert!(
        !state.read_with(&vcx, |s, _| {
            s.composer_plan_modes.values().any(|&on| on)
        }),
        "Tab on `/plan` must autocomplete instead of firing immediately"
    );
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(
        state.read_with(&vcx, |s, _| {
            s.composer_plan_modes.values().any(|&on| on)
        }),
        "Down/Up/Tab + Enter must select and execute `/plan` without losing focus"
    );
    assert!(
        state.read_with(&vcx, |s, _| {
            s.toasts.iter().any(|t| t.message == "Plan mode enabled")
        }),
        "Enter on `/plan` must enable Plan mode"
    );
    let toast_count_before_enter = state.read_with(&vcx, |s, _| s.toasts.len());
    // Cold `/model` + Enter must open the native Model picker (never send literal `/model`).
    vcx.simulate_keystrokes("/ m o d e l enter");
    vcx.run_until_parked();
    let model_open = window
        .update(&mut vcx, |view, _, cx| view.composer_snapshot(false, cx).3)
        .expect("check model popover");
    assert!(model_open, "cold `/model` + Enter must open Model picker");
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    // Enter on `/overview` opens Overview once and must NOT double-fire `send_or_queue`.
    window
        .update(&mut vcx, |_, window, cx| window.focus(&composer_focus, cx))
        .expect("refocus composer");
    state.update(&mut vcx, |s, cx| s.set_overview_open(false, cx));
    vcx.simulate_keystrokes("/ o v e r v i e w enter");
    vcx.run_until_parked();
    assert!(state.read_with(&vcx, |s, _| s.overview_open && s.overlay.is_none()));
    assert_eq!(
        state.read_with(&vcx, |s, _| s.toasts.len()),
        toast_count_before_enter,
        "Enter on a slash item must not double-fire send_or_queue"
    );

    // 11. Split-pane drafts & Plan mode survive swapping panes and closing the primary pane,
    //     and Plan mode carries from `__draft__` onto the first created chat (not later chats).
    vcx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    state.update(&mut vcx, |s, cx| {
        s.overlay = None;
        cx.notify();
    });
    let chat_a = state
        .update(&mut vcx, |s, cx| s.create_private_chat(cx))
        .expect("chat A");
    let chat_b = state
        .update(&mut vcx, |s, cx| s.create_private_chat(cx))
        .expect("chat B");
    state.update(&mut vcx, |s, cx| {
        s.select_chat(chat_a.clone(), cx);
        s.open_chat_to_side(chat_b.clone(), cx);
    });
    vcx.run_until_parked();
    // chat_a inherited Plan=true from `__draft__`; type "foo" in primary (chat_a), "bar" in secondary (chat_b).
    let pri_focus = window
        .update(&mut vcx, |v, _, cx| v.composer_snapshot(false, cx).0)
        .unwrap();
    window
        .update(&mut vcx, |_, w, cx| w.focus(&pri_focus, cx))
        .unwrap();
    vcx.simulate_keystrokes("f o o");
    vcx.run_until_parked();
    let sec_focus = window
        .update(&mut vcx, |v, _, cx| v.composer_snapshot(true, cx).0)
        .unwrap();
    window
        .update(&mut vcx, |_, w, cx| w.focus(&sec_focus, cx))
        .unwrap();
    vcx.simulate_keystrokes("b a r");
    vcx.run_until_parked();
    // Swap panes: primary is now chat_b ("bar", plan=false), secondary is chat_a ("foo", plan=true).
    state.update(&mut vcx, |s, cx| s.swap_split_chats(cx));
    vcx.run_until_parked();
    let (_, pri_text, pri_plan, _) = window
        .update(&mut vcx, |v, _, cx| v.composer_snapshot(false, cx))
        .unwrap();
    let (_, sec_text, sec_plan, _) = window
        .update(&mut vcx, |v, _, cx| v.composer_snapshot(true, cx))
        .unwrap();
    assert_eq!(pri_text, "bar");
    assert!(!pri_plan);
    assert_eq!(sec_text, "foo");
    assert!(sec_plan);
    // Close primary pane (chat_b): remaining primary shows chat_a ("foo", plan=true).
    state.update(&mut vcx, |s, cx| s.close_split_slot(&chat_b, cx));
    vcx.run_until_parked();
    let (_, rem_text, rem_plan, _) = window
        .update(&mut vcx, |v, _, cx| v.composer_snapshot(false, cx))
        .unwrap();
    assert_eq!(rem_text, "foo");
    assert!(rem_plan);

    // 12. Uncommitted IME composition text (no `InputEvent::Change`) survives redraws intact.
    let pri_ta = window
        .update(&mut vcx, |v, _, cx| v.primary_composer_textarea(cx))
        .unwrap();
    window
        .update(&mut vcx, |_, win, cx| {
            pri_ta.update(cx, |ta, cx| ta.set_value("foo漢", win, cx));
        })
        .unwrap();
    state.update(&mut vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    let (_, ime_text, _, _) = window
        .update(&mut vcx, |v, _, cx| v.composer_snapshot(false, cx))
        .unwrap();
    assert_eq!(
        ime_text, "foo漢",
        "redraw reconciliation must not wipe uncommitted IME composition text"
    );

    // 13. Clicking the rendered "Return to…" pill in the secondary pane returns cleanly
    //     (not undone by parent ChatPane click propagation, even if primary pane had focus).
    let split_repo = temp_dir("focus-split-repo");
    fs::write(split_repo.join("README.md"), "# split\n").unwrap();
    let split_pid = state.update(&mut vcx, |s, _| {
        let snap = s
            .runtime
            .create_project(&split_repo)
            .expect("split project");
        let pid = snap.project.expect("project").id;
        s.reload_bootstrap();
        pid
    });
    let s_a = state
        .update(&mut vcx, |s, cx| s.create_chat_in_project(&split_pid, cx))
        .expect("split chat A");
    let s_b = state
        .update(&mut vcx, |s, cx| s.create_chat_in_project(&split_pid, cx))
        .expect("split chat B");
    let s_c = state
        .update(&mut vcx, |s, cx| s.create_chat_in_project(&split_pid, cx))
        .expect("split chat C");
    state.update(&mut vcx, |s, cx| {
        s.select_chat(s_a.clone(), cx);
        s.open_chat_to_side(s_b.clone(), cx);
        // Focus secondary (s_b), jump to s_c -> secondary now shows s_c with "Return to s_b".
        s.active_chat_id = Some(s_b.clone());
        s.jump_to_referenced_thread(&split_pid, s_c.clone(), cx);
        // Move focus back to primary (s_a) so clicking the secondary pill tests both
        // stop_propagation AND replacing the pill's pane rather than the focused sibling.
        s.active_chat_id = Some(s_a.clone());
        cx.notify();
    });
    vcx.run_until_parked();
    let pill_bounds = vcx
        .debug_bounds("return-to-origin-thread")
        .expect("Return pill must render in secondary pane");
    vcx.simulate_click(pill_bounds.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    state.read_with(&vcx, |s, _| {
        assert_eq!(
            s.active_chat_id.as_deref(),
            Some(s_b.as_str()),
            "clicking Return pill must navigate back without pane click undoing it"
        );
        assert!(s.return_thread.is_none());
        let split = s.split_chats.as_ref().expect("split remains open");
        assert_eq!(split.primary_chat_id, s_a);
        assert_eq!(split.secondary_chat_id, s_b);
    });

    // 14-17. W21 Live P2, T1 (F-1/F-2), V1, and W28 P3 type-to-focus in split view.
    let step_draw = |vcx: &mut VisualTestContext| {
        vcx.run_until_parked();
        vcx.update(|w, cx| {
            w.simulate_next_frame(cx);
            w.draw(cx).clear(cx);
        });
        vcx.run_until_parked();
    };
    let comp_text = |vcx: &mut VisualTestContext, secondary: bool| -> String {
        window
            .update(vcx, |v, _, cx| v.composer_snapshot(secondary, cx).1)
            .unwrap()
    };
    let term_chord = if cfg!(target_os = "macos") {
        "cmd-j"
    } else {
        "ctrl-j"
    };

    state.update(&mut vcx, |s, cx| {
        s.right_pane_open = false;
        s.split_chats = None;
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.blur(cx));
    state.update(&mut vcx, |s, cx| s.create_projectless_new_chat(cx));
    step_draw(&mut vcx);
    vcx.simulate_keystrokes("h i");
    vcx.run_until_parked();
    assert_eq!(
        comp_text(&mut vcx, false),
        "hi",
        "typing after New chat must reach composer"
    );
    vcx.simulate_keystrokes(term_chord);
    vcx.run_until_parked();
    assert!(
        state.read_with(&vcx, |s, _| s.right_pane_open),
        "Ctrl+J opens terminal"
    );
    vcx.update(|w, cx| {
        w.blur(cx);
        w.draw(cx).clear(cx);
    });
    vcx.run_until_parked();
    assert!(
        vcx.update(|w, cx| w.focused(cx).is_some()),
        "root fallback focus restored"
    );
    vcx.simulate_keystrokes(term_chord);
    vcx.run_until_parked();
    assert!(
        state.read_with(&vcx, |s, _| !s.right_pane_open),
        "Ctrl+J toggles from root focus"
    );

    // 15. T1 (F-1 + F-2): Escape from search popover returns typing + Ctrl+J; clicking inactive
    //     split pane's Project chip keeps focus in its filter box, not its composer.
    step_draw(&mut vcx);
    let b = vcx
        .debug_bounds("comp-foot-proj-primary")
        .expect("T1 F-1: primary project chip");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    step_draw(&mut vcx);
    vcx.simulate_keystrokes("x");
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    step_draw(&mut vcx);
    vcx.simulate_keystrokes("o k");
    vcx.run_until_parked();
    assert_eq!(
        comp_text(&mut vcx, false),
        "hiok",
        "T1 F-1: Escape returns typing to composer"
    );
    vcx.simulate_keystrokes(term_chord);
    vcx.run_until_parked();
    assert!(
        state.read_with(&vcx, |s, _| s.right_pane_open),
        "T1 F-1: Ctrl+J fires after dismiss"
    );
    state.update(&mut vcx, |s, cx| {
        s.right_pane_open = false;
        s.split_chats = Some(sage_domain::chat::AgentChatSplit {
            project_id: split_pid.clone(),
            primary_chat_id: s_a.clone(),
            secondary_chat_id: s_b.clone(),
            split_percent: 50,
        });
        s.active_chat_id = Some(s_a.clone());
        s.sidebar_collapsed = true;
        cx.notify();
    });
    step_draw(&mut vcx);
    let b = vcx
        .debug_bounds("comp-foot-proj-secondary")
        .expect("T1 F-2: secondary project chip");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    step_draw(&mut vcx);
    vcx.simulate_keystrokes("z z");
    vcx.run_until_parked();
    assert!(
        comp_text(&mut vcx, true).is_empty(),
        "T1 F-2: filter box keeps focus, not composer"
    );
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();

    // 16. V1: Clicking pane B in split view moves keyboard focus so typing + Enter routes to chat B.
    state.update(&mut vcx, |s, cx| {
        if let Some(h) = s.harnesses.first_mut() {
            h.install_state = "available".into();
            h.version_checking = false;
            h.binding_id.get_or_insert_with(|| "test-v1".into());
            s.selected_harness_id = Some(h.id.clone());
        }
        s.chat_selections.clear();
        let pending = |raw: &str| sage_gpui::state::PendingSendSnapshot {
            raw_draft: raw.into(),
            attachments: Vec::new(),
            chips: Vec::new(),
        };
        s.pending_sends.insert(s_a.clone(), pending("busy-a"));
        s.pending_sends.insert(s_b.clone(), pending("busy-b"));
        s.select_chat(s_a.clone(), cx);
    });
    step_draw(&mut vcx);
    vcx.simulate_keystrokes("a");
    vcx.run_until_parked();
    assert!(
        comp_text(&mut vcx, false).ends_with('a'),
        "V1 setup: pane A composer focused"
    );
    let pane_b = vcx
        .debug_bounds("chat-pane-secondary")
        .expect("V1: secondary pane bounds");
    vcx.simulate_click(
        gpui::point(pane_b.center().x, pane_b.top() + gpui::px(60.0)),
        gpui::Modifiers::none(),
    );
    step_draw(&mut vcx);
    vcx.simulate_keystrokes("f o r b");
    vcx.run_until_parked();
    assert_eq!(
        comp_text(&mut vcx, true),
        "forb",
        "V1: typing goes to pane B composer"
    );
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    state.read_with(&vcx, |s, _| {
        assert_eq!(s.active_chat_id.as_deref(), Some(s_b.as_str()));
        assert_eq!(
            s.queued_prompts.get(&s_a).map_or(0, Vec::len),
            0,
            "V1: chat A untouched"
        );
        assert_eq!(
            s.queued_prompts.get(&s_b).map_or(0, Vec::len),
            1,
            "V1: chat B received prompt"
        );
        assert_eq!(s.queued_prompts[&s_b][0].text, "forb");
    });

    // 17. Wave 28 live P3: clicking pane B's transcript and typing "x" focuses pane B's composer only.
    {
        use sage_acp_protocol::contract::{
            BoundedVec, EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageItemId,
            SageTurnId,
        };
        use sage_acp_protocol::lifecycle::{ItemLifecycle, TurnState};
        use sage_acp_store::{ItemContent, ItemOrigin, ItemProjection, TextRole, TurnProjection};
        state.update(&mut vcx, |s, cx| {
            s.pending_sends.clear();
            s.queued_prompts.clear();
            for (cid, text) in [
                (&s_a, "Primary transcript."),
                (&s_b, "Secondary transcript."),
            ] {
                let mut page = s.runtime.load_chat_page(&split_pid, cid).unwrap();
                let (tid, sid) = (
                    SageTurnId::parse("turn-t2f").unwrap(),
                    SageAgentSessionId::parse("sess-t2f").unwrap(),
                );
                let (ep, rev) = (
                    RuntimeEpoch::new(1).unwrap(),
                    EntityRevision::new(1).unwrap(),
                );
                let item = ItemProjection {
                    id: SageItemId::parse("item-t2f").unwrap(),
                    project_id: page.project_id.clone(),
                    chat_id: page.chat_id.clone(),
                    session_id: sid.clone(),
                    turn_id: tid.clone(),
                    runtime_epoch: ep,
                    ordinal: 1,
                    origin: ItemOrigin::Primary,
                    activity_id: None,
                    lifecycle: ItemLifecycle::Completed,
                    revision: rev,
                    created_at: 1_000,
                    updated_at: 2_000,
                    terminal_at: Some(2_000),
                    tool_state: None,
                    content: ItemContent::Text {
                        text: SafeText::new("t", text).unwrap(),
                        role: TextRole::Assistant,
                        phase: None,
                    },
                };
                let turn = TurnProjection {
                    conversation_target: true,
                    attached_context: Vec::new(),
                    session_action: None,
                    command: None,
                    id: tid,
                    session_id: sid,
                    runtime_epoch: ep,
                    ordinal: 1,
                    state: TurnState::Completed,
                    revision: rev,
                    created_at: 1_000,
                    updated_at: 2_000,
                    terminal_at: Some(2_000),
                    usage: None,
                    terminal_reason: None,
                    items: BoundedVec::new("items", vec![item]).unwrap(),
                    activities: BoundedVec::default(),
                    browser_operations: BoundedVec::default(),
                    browser_operations_collapsed: 0,
                    session_activities: Vec::new(),
                };
                page.turns = BoundedVec::new("turns", vec![turn]).unwrap();
                let mut cache = sage_ui_model::ChatViewModelCache::new();
                let view = cache.apply_page(&page).clone();
                s.chat_pages.insert(
                    cid.clone(),
                    sage_gpui::state::LoadedChat { page, cache, view },
                );
            }
            s.composer_drafts.clear();
            s.select_chat(s_a.clone(), cx);
        });
    }
    step_draw(&mut vcx);
    let scope_b = vcx
        .debug_bounds("chat-scope-secondary")
        .expect("secondary transcript bounds");
    vcx.simulate_click(scope_b.center(), gpui::Modifiers::none());
    step_draw(&mut vcx);
    vcx.simulate_keystrokes("x");
    vcx.run_until_parked();
    assert_eq!(
        comp_text(&mut vcx, true),
        "x",
        "W28 P3: type-to-focus inserts into pane B"
    );
    assert_eq!(
        comp_text(&mut vcx, false),
        "",
        "W28 P3: pane A composer untouched"
    );

    let _ = fs::remove_dir_all(&split_repo);
    let _ = fs::remove_dir_all(&profile);
}

#[gpui::test]
fn projectless_chat_and_embedded_harness_icons_contract(cx: &mut TestAppContext) {
    use sage_domain::harness::HarnessBrand;
    use sage_gpui::theme::{harness_brand_svg_path, load_embedded_harness_svg};

    for brand in [
        Some(HarnessBrand::Claude),
        Some(HarnessBrand::Codex),
        Some(HarnessBrand::Antigravity),
        Some(HarnessBrand::Pi),
        Some(HarnessBrand::OpenCode),
        None,
    ] {
        let path = harness_brand_svg_path(brand);
        let bytes = load_embedded_harness_svg(path).expect("embedded harness SVG present");
        let text = std::str::from_utf8(&bytes).expect("valid UTF-8 SVG");
        assert!(text.contains("<svg"), "{path} must contain <svg");
    }
    let mark = load_embedded_harness_svg("harnesses/sage-mark.svg").expect("sage-mark.svg");
    assert!(std::str::from_utf8(&mark).expect("utf8").contains("<svg"));

    // Creating a chat with zero user projects open must succeed via private chat storage.
    let profile = temp_dir("projectless-chat");
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let cid = state.update(cx, |s, cx| {
        assert!(s.projects.is_empty());
        assert!(s.active_project.is_none());
        s.create_chat_in_active_project(cx)
            .expect("create projectless chat without user project")
    });
    state.read_with(cx, |s, _| {
        assert_eq!(s.active_chat_id.as_deref(), Some(cid.as_str()));
        assert!(s.is_active_project_private());
        assert!(
            s.unscoped_chats
                .iter()
                .any(|u| u.rail_chats.iter().any(|c| c.id == cid)),
            "projectless chat must appear in unscoped_chats"
        );
        assert!(s.project_id_for_chat(&cid).is_some());
    });

    // Restoring a persisted default harness+model survives startup before discovery completes,
    // and never leaks that default model onto a different selected harness.
    rt.settings()
        .set_new_chat_defaults(sage_workbench_store::NewChatDefaults {
            harness_id: Some("claude-code".to_owned()),
            model_id: Some("claude-opus-4-6".to_owned()),
            effort: None,
        })
        .expect("persist default harness");
    let restored = cx.new(|_| WorkbenchState::new(rt.clone()));
    restored.read_with(cx, |s, _| {
        assert_eq!(s.selected_harness_id.as_deref(), Some("claude-code"));
        assert_eq!(s.selected_model_id.as_deref(), Some("claude-opus-4-6"));
    });
    restored.update(cx, |s, _| {
        s.selected_harness_id = Some("opencode".to_owned());
        s.selected_model_id = None;
        s.reload_bootstrap();
        assert_eq!(s.selected_harness_id.as_deref(), Some("opencode"));
        assert_eq!(
            s.selected_model_id, None,
            "default model for claude-code must never attach to opencode"
        );
    });

    // Harness-derived access mode resolution never dispatches unadmitted modes and never
    // silently widens a restrictive choice (e.g. ReadOnly -> Auto, AcceptEdits -> WorkspaceWrite).
    use sage_acp_protocol::access_mode::SessionAccessMode as M;
    use sage_gpui::state::resolve_harness_access_mode;
    for (binding, requested, plan_mode, expected) in [
        ("claude-code-sdk", None, false, M::Auto),
        ("claude-code-sdk", Some(M::ReadOnly), false, M::Plan),
        (
            "claude-code-sdk",
            Some(M::WorkspaceWrite),
            false,
            M::AcceptEdits,
        ),
        (
            "claude-code-sdk",
            Some(M::AcceptEdits),
            false,
            M::AcceptEdits,
        ),
        ("claude-code-sdk", Some(M::Auto), true, M::Plan),
        ("antigravity-acp", None, false, M::Auto),
        ("antigravity-acp", Some(M::ReadOnly), false, M::Plan),
        (
            "antigravity-acp",
            Some(M::WorkspaceWrite),
            false,
            M::AcceptEdits,
        ),
        ("antigravity-acp", Some(M::Ask), false, M::Ask),
        ("codex-app-server", None, false, M::ReadOnly),
        ("codex-app-server", Some(M::AcceptEdits), false, M::ReadOnly),
        (
            "codex-app-server",
            Some(M::WorkspaceWrite),
            false,
            M::WorkspaceWrite,
        ),
        ("codex-app-server", Some(M::Auto), false, M::WorkspaceWrite),
        (
            "codex-app-server",
            Some(M::WorkspaceWrite),
            true,
            M::ReadOnly,
        ),
    ] {
        let admitted = sage_acp_core::admitted_modes(binding, true, Ok(()));
        assert_eq!(
            resolve_harness_access_mode(&admitted, requested, plan_mode),
            expected,
            "access mode resolution mismatch for {binding}"
        );
    }

    let _ = fs::remove_dir_all(&profile);
}

#[gpui::test]
fn foundation_fonts_chrome_svgs_and_persisted_layout_widths(cx: &mut TestAppContext) {
    use sage_gpui::theme::{
        bundled_ui_font_bytes, load_embedded_harness_svg, register_bundled_fonts,
    };

    // 1. Bundled Google Sans Flex TTF has valid sfnt magic + family name and registers cleanly.
    let font_bytes = bundled_ui_font_bytes();
    assert!(
        font_bytes.starts_with(b"\x00\x01\x00\x00"),
        "bundled UI font must have valid TrueType sfnt magic"
    );
    let utf16_be: Vec<u8> = "Google Sans Flex"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    assert!(
        font_bytes.windows(utf16_be.len()).any(|w| w == utf16_be),
        "bundled UI font must declare Google Sans Flex family name"
    );
    cx.update(|cx| {
        assert!(register_bundled_fonts(cx), "bundled font must register");
    });
    for path in [
        "chrome/chat-resources.svg",
        "chrome/history.svg",
        "chrome/panel-right-close.svg",
        "chrome/panel-right-open-filled.svg",
        "chrome/panel-bottom.svg",
    ] {
        let bytes = load_embedded_harness_svg(path)
            .unwrap_or_else(|| panic!("missing embedded chrome SVG: {path}"));
        assert!(
            std::str::from_utf8(&bytes).is_ok_and(|s| s.contains("<svg")),
            "invalid SVG payload for {path}"
        );
    }

    // 2. Drag-resize layout widths clamp to domain bounds, and right-pane open/close
    //    transitions round-trip persist through SQLite across restarts.
    let profile = temp_dir("layout_widths");
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.set_agent_sidebar_width(999.0, cx);
        s.set_editor_tool_rail_width(120.0, cx);
        s.set_agent_right_pane_width(2500.0, cx);
        assert_eq!(s.agent_sidebar_width, 456.0);
        assert_eq!(s.editor_tool_rail_width, 200.0);
        assert_eq!(s.resolved_agent_right_pane_width(1600.0), 1200.0);
        s.set_agent_sidebar_width(340.0, cx);
        s.set_editor_tool_rail_width(310.0, cx);
        s.set_right_pane(true, true, cx);
    });

    let reopened = cx.new(|_| WorkbenchState::new(rt.clone()));
    reopened.read_with(cx, |s, _| {
        assert_eq!(s.agent_sidebar_width, 340.0);
        assert_eq!(s.editor_tool_rail_width, 310.0);
        assert!(s.right_pane_open);
        assert!(s.right_pane_expanded);
    });

    // Closing the right pane via set_right_pane must persist so restart stays closed.
    reopened.update(cx, |s, cx| s.set_right_pane(false, false, cx));
    let reopened_closed = cx.new(|_| WorkbenchState::new(rt.clone()));
    reopened_closed.read_with(cx, |s, _| {
        assert!(!s.right_pane_open);
        assert!(!s.right_pane_expanded);
    });

    // 3. Pinned-app preview routing opens a new independent Browser tab and queues its URL.
    let opened_tab_id = reopened_closed.update(cx, |s, cx| {
        s.open_or_focus_browser_url("https://example.com/docs".to_owned(), cx)
    });
    reopened_closed.read_with(cx, |s, _| {
        let id = opened_tab_id.expect("browser tab id");
        assert_eq!(
            s.pending_browser_navs,
            vec![(id, "https://example.com/docs".to_owned())]
        );
        assert_eq!(
            s.right_pane_lens,
            sage_gpui::state::RightPaneLens::Browser(id)
        );
        assert!(s.right_pane_open);
    });

    // 4. Sidebar sorting distinguishes Manual (position ascending) from LastUpdated (newest first).
    use sage_domain::project::AgentRailChat;
    use sage_gpui::state::{SidebarSortBy, sort_rail_chats};
    let make_chat = |id: &str, pos: i64, updated_at: i64| AgentRailChat {
        id: id.to_owned(),
        title: id.to_owned(),
        position: pos,
        pinned: false,
        updated_at: Some(updated_at),
        finished_at: None,
        status: None,
        last_binding_id: None,
    };
    let mut manual = vec![
        make_chat("new-pos2", 2, 500),
        make_chat("old-pos0", 0, 100),
        make_chat("mid-pos1", 1, 300),
    ];
    sort_rail_chats(&mut manual, SidebarSortBy::Manual, |c| c);
    let manual_ids: Vec<&str> = manual.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(manual_ids, vec!["old-pos0", "mid-pos1", "new-pos2"]);
    sort_rail_chats(&mut manual, SidebarSortBy::LastUpdated, |c| c);
    let recency_ids: Vec<&str> = manual.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(recency_ids, vec!["new-pos2", "mid-pos1", "old-pos0"]);
    let _ = fs::remove_dir_all(&profile);
}

#[gpui::test]
fn composer_models_lru_cache_optimistic_switch_and_starred_cap(cx: &mut TestAppContext) {
    use sage_acp_core::{AvailableCommand, CommandDispatch, CommandPanel, CommandSource};
    use sage_acp_protocol::access_mode::SessionAccessMode;
    use sage_domain::harness::ModelOption;
    use sage_gpui::runtime::build_command_prompt;

    let profile = temp_dir("models_lru");
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let state = cx.new(|_| WorkbenchState::new(rt));

    let mk_model = |id: &str, efforts: Option<Vec<&str>>| ModelOption {
        id: id.to_owned(),
        name: id.to_owned(),
        description: None,
        is_default: Some(true),
        context_window: Some(200_000),
        effort_levels: efforts.map(|v| v.into_iter().map(str::to_owned).collect()),
    };

    state.update(cx, |s, cx| {
        // 1. LRU cache evicts oldest past 16 entries and promotes touched entries.
        for i in 0..17 {
            s.cache_harness_models(
                format!("h-{i}"),
                vec![mk_model(&format!("m-{i}"), Some(vec!["low", "high"]))],
            );
        }
        assert!(s.cached_models_for_harness("h-0").is_empty());
        // Promote h-1 by re-caching it; inserting h-17 must then evict h-2, not h-1.
        s.cache_harness_models(
            "h-1".into(),
            vec![
                mk_model("m-rich", Some(vec!["low", "high", "xhigh"])),
                mk_model("m-basic", Some(vec!["low", "high"])),
            ],
        );
        s.cache_harness_models("h-17".into(), vec![mk_model("m-17", None)]);
        assert!(!s.cached_models_for_harness("h-1").is_empty());
        assert!(s.cached_models_for_harness("h-2").is_empty());

        // 2. Optimistic harness switch adopts cached model, clears effort, and preserves access
        // mode whenever the target harness supports it (or has not reported restricted modes yet).
        s.selected_effort = Some("high".to_owned());
        s.selected_access_mode = Some(SessionAccessMode::FullAccess);
        s.select_harness_optimistic("h-1".to_owned(), cx);
        assert_eq!(s.selected_harness_id.as_deref(), Some("h-1"));
        assert_eq!(s.selected_model_id.as_deref(), Some("m-rich"));
        assert_eq!(s.selected_effort, None);
        assert_eq!(s.selected_access_mode, Some(SessionAccessMode::FullAccess));

        // 3. select_model retains supported effort and resets unsupported effort.
        s.selected_effort = Some("high".to_owned());
        s.select_model("m-basic".into(), cx);
        assert_eq!(s.selected_effort.as_deref(), Some("high"));
        s.select_model("m-rich".into(), cx);
        s.selected_effort = Some("xhigh".to_owned());
        s.select_model("m-basic".into(), cx);
        assert_eq!(
            s.selected_effort, None,
            "unsupported effort must reset on model switch"
        );

        // 4. Starred models toggle cleanly and enforce the 32-entry cap.
        for i in 0..33 {
            s.toggle_star_model("h-1", &format!("star-{i}"), cx);
        }
        assert!(s.is_model_starred("h-1", "star-0"));
        assert!(!s.is_model_starred("h-1", "star-32"));
        s.toggle_star_model("h-1", "star-0", cx);
        assert!(!s.is_model_starred("h-1", "star-0"));
    });

    // 5. ACP slash command translation preserves revision/mark/action and rejects panels.
    let cmd = |name: &str, dispatch: CommandDispatch| {
        AvailableCommand::new(name, "", None, CommandSource::Builtin, dispatch).expect("cmd")
    };
    let rev = build_command_prompt(
        &cmd("review", CommandDispatch::Action),
        "/review base main",
        7,
    )
    .expect("action command");
    assert!(rev.action.is_some());
    assert_eq!(rev.command_revision, Some(7));
    assert_eq!(
        rev.command.as_ref().map(|m| m.name.as_str()),
        Some("review")
    );
    assert!(
        build_command_prompt(
            &cmd("status", CommandDispatch::Panel(CommandPanel::Status)),
            "/status",
            7,
        )
        .is_err(),
        "panel-only commands must not dispatch prompts"
    );
    let plan = build_command_prompt(&cmd("plan", CommandDispatch::Prompt), "/plan it", 9)
        .expect("prompt command");
    assert!(plan.action.is_none());
    assert_eq!(plan.command_revision, Some(9));

    // 6. Existing-session effort selection handles Codex ("effort" + unreported) and Claude ("thought_level").
    use sage_acp_protocol::contract::BoundedVec;
    use sage_acp_protocol::session_config::{
        Choice, Choices, ConfigId, ConfigKind, ConfigMutation, ConfigOption, ConfigValue, Label,
        SessionConfig,
    };
    use sage_gpui::runtime::{EffortSelection, select_effort_option};

    let mk_cfg = |id: &str, cat: &str, cur: &str, vals: &[&str]| -> SessionConfig {
        let opts = vals
            .iter()
            .map(|v| Choice {
                value: ConfigId::new("v", *v).unwrap(),
                name: Label::new("n", *v).unwrap(),
                description: None,
            })
            .collect();
        let opt = ConfigOption {
            id: ConfigId::new("id", id).unwrap(),
            name: Label::new("n", "Effort").unwrap(),
            description: None,
            category: Some(ConfigId::new("c", cat).unwrap()),
            default_value: None,
            kind: ConfigKind::Select {
                current_value: ConfigId::new("cur", cur).unwrap(),
                options: Choices::Flat(BoundedVec::new("opts", opts).unwrap()),
            },
        };
        SessionConfig {
            config_options: BoundedVec::new("co", vec![opt]).unwrap(),
            ..Default::default()
        }
    };
    let codex_cfg = mk_cfg("effort", "effort", "low", &["low", "high"]);
    assert_eq!(
        select_effort_option(&codex_cfg, Some("low")),
        EffortSelection::Current
    );
    assert_eq!(
        select_effort_option(&codex_cfg, Some("high")),
        EffortSelection::Change(ConfigMutation::Option {
            config_id: ConfigId::new("id", "effort").unwrap(),
            value: ConfigValue::Select {
                value: ConfigId::new("v", "high").unwrap(),
            },
        })
    );
    assert_eq!(
        select_effort_option(&codex_cfg, Some("max")),
        EffortSelection::NotOffered
    );
    // Claude offers "default" as a choice with default_value: None; selecting Default (None) resets to "default".
    let claude_cfg = mk_cfg(
        "effort",
        "thought_level",
        "high",
        &["default", "low", "high"],
    );
    assert_eq!(
        select_effort_option(&claude_cfg, None),
        EffortSelection::Change(ConfigMutation::Option {
            config_id: ConfigId::new("id", "effort").unwrap(),
            value: ConfigValue::Select {
                value: ConfigId::new("v", "default").unwrap(),
            },
        })
    );
    let pending_cfg = SessionConfig {
        unreported: BoundedVec::new("u", vec![ConfigId::new("u", "effort").unwrap()]).unwrap(),
        ..Default::default()
    };
    assert_eq!(
        select_effort_option(&pending_cfg, Some("high")),
        EffortSelection::PendingUnreported
    );

    let _ = fs::remove_dir_all(&profile);
}

#[test]
fn transcript_duration_prompt_clamp_and_tool_grouping_contract() {
    use sage_acp_protocol::contract::{
        EntityRevision, RuntimeEpoch, SafeText, SageAgentSessionId, SageChatId, SageItemId,
        SageProjectId, SageTurnId,
    };
    use sage_acp_protocol::lifecycle::ItemLifecycle;
    use sage_acp_store::{ItemContent, ItemProjection, ToolPresentation};
    use sage_gpui::agent::transcript_format::{
        ToolFamily, clamp_prompt_preview, format_work_duration, group_tool_runs,
    };

    // 1. Duration formatting ignores <1s and invalid ranges, formats seconds and minutes.
    assert_eq!(format_work_duration(10_000, 10_500), None);
    assert_eq!(format_work_duration(10_000, 9_000), None);
    assert_eq!(format_work_duration(1_000, 13_400).as_deref(), Some("12s"));
    assert_eq!(
        format_work_duration(1_000, 75_000).as_deref(),
        Some("1m 14s")
    );

    // 2. Prompt clamping enforces 6-line and 420-char limits cleanly.
    let short = "line 1\nline 2";
    assert_eq!(clamp_prompt_preview(short), (short.to_owned(), false));
    let many_lines = (1..=8)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let (preview, clamped) = clamp_prompt_preview(&many_lines);
    assert!(clamped);
    assert_eq!(preview.lines().count(), 6);
    let long_single = "a".repeat(500);
    let (cut, clamped_long) = clamp_prompt_preview(&long_single);
    assert!(clamped_long);
    assert!(cut.ends_with('…'));

    // 3. Tool grouping merges adjacent same-family calls while keeping shell commands individual.
    use sage_acp_protocol::contract::BoundedVec;
    use sage_acp_protocol::declared_test::CommandActivity;
    use sage_acp_store::ItemOrigin;
    let mk_tool = |id: &str, presentation: ToolPresentation| ItemProjection {
        id: SageItemId::parse(id).unwrap(),
        project_id: SageProjectId::parse("p-1").unwrap(),
        chat_id: SageChatId::parse("c-1").unwrap(),
        session_id: SageAgentSessionId::parse("s-1").unwrap(),
        turn_id: SageTurnId::parse("t-1").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        ordinal: 1,
        origin: ItemOrigin::Primary,
        activity_id: None,
        lifecycle: ItemLifecycle::Completed,
        revision: EntityRevision::new(1).unwrap(),
        created_at: 1_000,
        updated_at: 2_000,
        terminal_at: Some(2_000),
        tool_state: None,
        content: ItemContent::ToolCall {
            presentation,
            input_summary: None,
            output_summary: None,
        },
    };
    let mk_exec = |cmd: &str| ToolPresentation::Execute {
        label: SafeText::new("l", cmd).unwrap(),
        display_command: None,
        cwd: None,
        exit_code: Some(0),
        output_tail: None,
        output_truncated: false,
        output_head: None,
        output_total_bytes: None,
        output_omitted_bytes: None,
        output_omitted_lines: None,
        output_spill: None,
        resources: BoundedVec::default(),
        activity: CommandActivity::default(),
    };
    let i1 = mk_tool(
        "i-1",
        ToolPresentation::Read {
            label: SafeText::new("l", "src/lib.rs").unwrap(),
            resources: BoundedVec::default(),
            line_start: None,
            line_end: None,
        },
    );
    let i2 = mk_tool(
        "i-2",
        ToolPresentation::Search {
            label: SafeText::new("l", "rg foo").unwrap(),
            query_summary: SafeText::new("q", "foo").unwrap(),
            resources: BoundedVec::default(),
            match_count: Some(3),
            truncated: false,
        },
    );
    let i3 = mk_tool("i-3", mk_exec("cargo test"));
    let i4 = mk_tool("i-4", mk_exec("cargo clippy"));
    let groups = group_tool_runs(&[&i1, &i2, &i3, &i4]);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].family, ToolFamily::Explored);
    assert_eq!(groups[0].items.len(), 2);
    assert_eq!(groups[1].family, ToolFamily::Shell);
    assert_eq!(groups[1].items.len(), 2);
    assert_eq!(
        groups[1].family.group_label(groups[1].items.len()),
        "Ran 2 commands"
    );

    // 4. Turn file-change collector merges duplicate paths and caps at 32 unique files + truncated.
    use sage_acp_protocol::intent::{PermissionOptionKind, SafeResourceLocation, SafeResourceRef};
    use sage_acp_protocol::permissions::PermissionDecision;
    use sage_acp_store::{FileChangeProjection, FileOperation, FilePairState};
    use sage_gpui::agent::build_approval_options;
    use sage_gpui::agent::transcript_format::collect_turn_file_changes;

    let mk_diff_item = |id: &str, path: &str, op: FileOperation, add: u32, del: u32| {
        let ch = FileChangeProjection {
            resource: SafeResourceLocation::Resource {
                resource: SafeResourceRef::new(
                    sage_acp_protocol::contract::SageRootId::parse("root-1").unwrap(),
                    path,
                )
                .unwrap(),
            },
            operation: op,
            original_resource: None,
            summary: SafeText::new("s", "").unwrap(),
            additions: Some(add),
            deletions: Some(del),
            pair_state: FilePairState::Unavailable,
            snapshot_revision: 0,
            old_bytes: None,
            new_bytes: None,
            content_digest: None,
        };
        ItemProjection {
            id: SageItemId::parse(id).unwrap(),
            project_id: SageProjectId::parse("p-1").unwrap(),
            chat_id: SageChatId::parse("c-1").unwrap(),
            session_id: SageAgentSessionId::parse("s-1").unwrap(),
            turn_id: SageTurnId::parse("t-1").unwrap(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            ordinal: 1,
            origin: ItemOrigin::HarnessActivity,
            activity_id: None,
            lifecycle: ItemLifecycle::Completed,
            revision: EntityRevision::new(1).unwrap(),
            created_at: 1_000,
            updated_at: 2_000,
            terminal_at: Some(2_000),
            tool_state: None,
            content: ItemContent::FileChangeDiff {
                changes: BoundedVec::new("ch", vec![ch]).unwrap(),
                truncated: false,
            },
        }
    };
    let mut diff_items = vec![
        mk_diff_item("d-dup-1", "src/a.rs", FileOperation::Created, 10, 0),
        mk_diff_item("d-dup-2", "src/a.rs", FileOperation::Updated, 5, 2),
    ];
    for idx in 1..=32 {
        diff_items.push(mk_diff_item(
            &format!("d-{idx}"),
            &format!("src/f{idx}.rs"),
            FileOperation::Updated,
            1,
            1,
        ));
    }
    let (merged, truncated) = collect_turn_file_changes(&diff_items);
    assert_eq!(merged.len(), 32);
    assert!(truncated, "33rd unique file must set truncated");
    assert_eq!(merged[0].operation, FileOperation::Created);
    assert_eq!(merged[0].additions, Some(15));
    assert_eq!(merged[0].deletions, Some(2));

    // 5. Approval options honor offered_option_kinds (None => AllowOnce, AllowAlways, Deny).
    let none_opts = build_approval_options(None);
    assert_eq!(none_opts.len(), 3);
    assert_eq!(none_opts[0].decision, PermissionDecision::AllowOnce);
    assert_eq!(none_opts[0].num, "1");
    assert_eq!(none_opts[1].decision, PermissionDecision::ALLOW_ALWAYS);
    assert_eq!(none_opts[1].num, "2");
    assert_eq!(none_opts[2].decision, PermissionDecision::DENY);
    assert_eq!(none_opts[2].num, "3");

    let once_opts = build_approval_options(Some(&[PermissionOptionKind::AllowOnce]));
    assert_eq!(once_opts.len(), 2);
    assert_eq!(once_opts[0].decision, PermissionDecision::AllowOnce);
    assert_eq!(once_opts[1].decision, PermissionDecision::DENY);

    let all_opts = build_approval_options(Some(&[
        PermissionOptionKind::AllowOnce,
        PermissionOptionKind::AllowAlways,
    ]));
    assert_eq!(all_opts.len(), 3);
    assert_eq!(all_opts[2].num, "3");

    // 6. Session reuse planning (hot same-binding, legacy Claude alias, binding switch, cold next_runtime_epoch).
    use sage_acp_protocol::contract::ProjectionRevision;
    use sage_acp_protocol::intent::{BindingId, CapabilitySnapshotV1, ModelId};
    use sage_acp_protocol::lifecycle::{Residency, SessionState};
    use sage_acp_protocol::session_config::{
        Choice, Choices, ConfigId, ConfigKind, ConfigOption, ConfigOptions, Label, SessionConfig,
    };
    use sage_acp_store::{PENDING_CAPABILITIES_JSON, SessionProjection};
    use sage_gpui::runtime::{
        ModelSelection, SessionReusePlan, plan_session_reuse, select_model_option,
    };

    let caps: CapabilitySnapshotV1 = serde_json::from_str(PENDING_CAPABILITIES_JSON).unwrap();
    let mk_session = |binding: &str,
                      residency: Residency,
                      state: SessionState,
                      epoch: Option<u64>,
                      next_epoch: Option<u64>| SessionProjection {
        id: SageAgentSessionId::parse("sess-1").unwrap(),
        ordinal: 0,
        binding_id: BindingId::new("bindingId", binding).unwrap(),
        model_id: Some(ModelId::new("modelId", "claude-opus-5-5").unwrap()),
        state,
        residency,
        runtime_epoch: epoch.map(|v| RuntimeEpoch::new(v).unwrap()),
        next_runtime_epoch: next_epoch.map(|v| RuntimeEpoch::new(v).unwrap()),
        permission_requests: true,
        capabilities: caps.clone(),
        revision: EntityRevision::new(1).unwrap(),
        projection_revision: ProjectionRevision::new(1).unwrap(),
        legacy: false,
    };

    assert_eq!(
        plan_session_reuse(None, "claude-code-sdk"),
        SessionReusePlan::StartNew
    );
    let reuse_cases = [
        (
            "hot same binding reuses epoch",
            mk_session(
                "claude-code-sdk",
                Residency::Hot,
                SessionState::Ready,
                Some(2),
                None,
            ),
            "claude-code-sdk",
            SessionReusePlan::ReuseHot {
                session_id: SageAgentSessionId::parse("sess-1").unwrap(),
                runtime_epoch: RuntimeEpoch::new(2).unwrap(),
                existing_model_id: Some("claude-opus-5-5".into()),
            },
        ),
        (
            "legacy claude-agent-acp cold ready resumes via ActivateCold",
            mk_session(
                "claude-agent-acp",
                Residency::Cold,
                SessionState::Ready,
                None,
                Some(3),
            ),
            "claude-code-sdk",
            SessionReusePlan::ActivateCold {
                session_id: SageAgentSessionId::parse("sess-1").unwrap(),
                runtime_epoch: RuntimeEpoch::new(3).unwrap(),
                existing_model_id: Some("claude-opus-5-5".into()),
            },
        ),
        (
            "cold session without epoch refuses fabricated epoch 1",
            mk_session(
                "claude-code-sdk",
                Residency::Cold,
                SessionState::Ready,
                None,
                None,
            ),
            "claude-code-sdk",
            SessionReusePlan::Busy,
        ),
        (
            "hot different binding replaces head instead of misrouting",
            mk_session(
                "claude-code-sdk",
                Residency::Hot,
                SessionState::Ready,
                Some(1),
                None,
            ),
            "codex-app-server",
            SessionReusePlan::SwitchHead,
        ),
        (
            "cold ready session uses next_runtime_epoch after Stop",
            mk_session(
                "claude-code-sdk",
                Residency::Cold,
                SessionState::Ready,
                None,
                Some(2),
            ),
            "claude-code-sdk",
            SessionReusePlan::ActivateCold {
                session_id: SageAgentSessionId::parse("sess-1").unwrap(),
                runtime_epoch: RuntimeEpoch::new(2).unwrap(),
                existing_model_id: Some("claude-opus-5-5".into()),
            },
        ),
        (
            "closed head replaces session",
            mk_session(
                "claude-code-sdk",
                Residency::Cold,
                SessionState::Closed,
                None,
                None,
            ),
            "claude-code-sdk",
            SessionReusePlan::SwitchHead,
        ),
        (
            "starting session reports busy",
            mk_session(
                "claude-code-sdk",
                Residency::Cold,
                SessionState::Starting,
                Some(1),
                None,
            ),
            "claude-code-sdk",
            SessionReusePlan::Busy,
        ),
    ];
    for (name, session, target_binding, expected) in reuse_cases {
        assert_eq!(
            plan_session_reuse(Some(&session), target_binding),
            expected,
            "{name}"
        );
    }

    let model_cfg = SessionConfig {
        config_options: ConfigOptions::new(
            "opts",
            vec![ConfigOption {
                id: ConfigId::new("id", "model").unwrap(),
                name: Label::new("n", "Model").unwrap(),
                description: None,
                category: Some(ConfigId::new("c", "model").unwrap()),
                default_value: None,
                kind: ConfigKind::Select {
                    current_value: ConfigId::new("v", "claude-opus-5-5").unwrap(),
                    options: Choices::Flat(
                        BoundedVec::new(
                            "choices",
                            vec![
                                Choice {
                                    value: ConfigId::new("v", "claude-opus-5-5").unwrap(),
                                    name: Label::new("n", "Opus").unwrap(),
                                    description: None,
                                },
                                Choice {
                                    value: ConfigId::new("v", "claude-sonnet-5-5").unwrap(),
                                    name: Label::new("n", "Sonnet").unwrap(),
                                    description: None,
                                },
                            ],
                        )
                        .unwrap(),
                    ),
                },
            }],
        )
        .unwrap(),
        ..Default::default()
    };
    assert_eq!(
        select_model_option(&model_cfg, Some("claude-opus-5-5"), None),
        ModelSelection::Current
    );
    assert!(matches!(
        select_model_option(&model_cfg, Some("claude-sonnet-5-5"), None),
        ModelSelection::Change(_)
    ));
    assert_eq!(
        select_model_option(&model_cfg, Some("unknown-model"), None),
        ModelSelection::NotOffered
    );
    let unreported_model_cfg = SessionConfig {
        unreported: BoundedVec::new("u", vec![ConfigId::new("id", "model").unwrap()]).unwrap(),
        ..Default::default()
    };
    assert_eq!(
        select_model_option(&unreported_model_cfg, Some("claude-sonnet-5-5"), None),
        ModelSelection::PendingUnreported
    );

    // 7. Sticky follow-bottom pins across late >4 KiB async growth, disengages on 1-notch scroll up
    //    or slow 3px trackpad ticks, honors Find pause from the bottom, and re-engages only on
    //    downward return to bottom or a new turn.
    use sage_gpui::agent::FollowBottomState;
    let mut follow = FollowBottomState::new();
    assert!(follow.step(0.0, 0.0, Some("t1")));
    // Prepaint pins cur_y == max_y even across async >4 KiB growth.
    assert!(follow.step(1000.0, 1000.0, Some("t1")));
    assert!(follow.step(1600.0, 1600.0, Some("t1")));
    // Immediately after growth, a single 68px wheel notch up disengages on the first frame, and
    // continued streaming growth does not pull the reader back down.
    assert!(!follow.step(1532.0, 1600.0, Some("t1")));
    assert!(!follow.step(1532.0, 1900.0, Some("t1")));
    // Scrolling down into the bottom 8px band re-engages.
    assert!(follow.step(1895.0, 1900.0, Some("t1")));
    assert!(follow.step(1900.0, 1900.0, Some("t1")));
    // Slow trackpad scrolling up in 50 x 3px steps stays disengaged on every single frame.
    let mut y = 1900.0f32;
    for _ in 0..50 {
        y -= 3.0;
        assert!(
            !follow.step(y, 1900.0, Some("t1")),
            "3px upward scroll to {y} must not re-engage follow-bottom"
        );
    }
    // Re-engage at bottom, then pause() for Find: next frame still sees cur_y == max_y before
    // prepaint applies scroll_to_item and must stay paused.
    assert!(follow.step(1898.0, 1900.0, Some("t1")));
    assert!(follow.step(1900.0, 1900.0, Some("t1")));
    follow.pause();
    assert!(!follow.is_following());
    assert!(
        !follow.step(1900.0, 1900.0, Some("t1")),
        "Find jump from bottom must not re-engage before prepaint scrolls"
    );
    assert!(!follow.step(200.0, 1900.0, Some("t1")));
    // A new turn re-engages follow-bottom.
    assert!(follow.step(200.0, 1900.0, Some("t2")));

    // 8. Breadth-first Explorer refresh skips hidden subdirs under collapsed parents, enforces cap,
    //    and re-expanding a collapsed folder includes its visible expanded subtree.
    use sage_domain::project::WorkspaceEntry;
    use sage_gpui::editor::select_visible_refresh_subtree;
    use std::collections::{HashMap, HashSet};
    let mk_dir = |rel: &str| WorkspaceEntry {
        resource: ResourceRef {
            root_id: "r1".into(),
            relative_path: rel.into(),
        },
        name: rel.rsplit('/').next().unwrap_or(rel).into(),
        kind: "directory".into(),
        byte_len: None,
        ignored: false,
    };
    let mut cache: HashMap<(String, String), Vec<WorkspaceEntry>> = HashMap::new();
    cache.insert(
        ("r1".into(), "".into()),
        vec![mk_dir("vis"), mk_dir("collapsed"), mk_dir("vis2")],
    );
    cache.insert(("r1".into(), "vis".into()), vec![mk_dir("vis/child")]);
    cache.insert(
        ("r1".into(), "collapsed".into()),
        vec![mk_dir("collapsed/hidden_child")],
    );
    let expanded: HashSet<(String, String)> = [
        ("r1".into(), "vis".into()),
        ("r1".into(), "vis2".into()),
        ("r1".into(), "vis/child".into()),
        ("r1".into(), "collapsed/hidden_child".into()),
    ]
    .into_iter()
    .collect();
    let selected =
        select_visible_refresh_subtree(&[("r1".into(), "".into())], &expanded, &cache, 2);
    assert_eq!(
        selected,
        vec![
            ("r1".into(), "".into()),
            ("r1".into(), "vis".into()),
            ("r1".into(), "vis2".into()),
        ],
        "parents must precede children, hidden subdirs under collapsed parents must not consume cap"
    );
    let reexpanded =
        select_visible_refresh_subtree(&[("r1".into(), "collapsed".into())], &expanded, &cache, 4);
    assert_eq!(
        reexpanded,
        vec![
            ("r1".into(), "collapsed".into()),
            ("r1".into(), "collapsed/hidden_child".into()),
        ],
        "re-expanding a folder must refresh the folder and its visible expanded descendants"
    );
}

static VISIBILITY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct VisibilityTestGuard(std::sync::MutexGuard<'static, ()>);

impl VisibilityTestGuard {
    fn lock() -> Self {
        let g = VISIBILITY_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        sage_acp_core::visibility::set_window_minimized(false);
        Self(g)
    }
}

impl Drop for VisibilityTestGuard {
    fn drop(&mut self) {
        sage_acp_core::visibility::set_window_minimized(false);
        let _ = &self.0;
    }
}

#[test]
fn harness_override_verification_and_custom_acp_contract() {
    use sage_workbench_store::CustomAcpAgentDraft;

    let profile = temp_dir("harness-ov");
    let bin_dir = temp_dir("harness-bin");
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");

    // 1. Rejects relative, missing, and UNC binary paths fail-closed.
    for bad in [
        "relative/pi.cmd",
        r"\\server\share\pi.cmd",
        &bin_dir.join("missing.cmd").display().to_string(),
    ] {
        assert!(
            rt.verify_harness_binary_path(bad, Some("pi")).is_err(),
            "must reject {bad}"
        );
        assert!(
            rt.save_harness_override("pi", Some(bad), None).is_err(),
            "save must reject {bad}"
        );
    }

    // 2. Verifies a real local shim (even via Windows `\\?\` canonical path), persists override, and resets.
    #[cfg(windows)]
    let shim = {
        let p = bin_dir.join("probe-harness.cmd");
        fs::write(
            &p,
            "@echo off\r\necho probe-harness 1.2.3 %AGY_CLI_DISABLE_AUTO_UPDATE%\r\n",
        )
        .expect("write cmd shim");
        p
    };
    #[cfg(not(windows))]
    let shim = {
        use std::os::unix::fs::PermissionsExt;
        let p = bin_dir.join("probe-harness");
        fs::write(
            &p,
            "#!/bin/sh\necho \"probe-harness 1.2.3 $AGY_CLI_DISABLE_AUTO_UPDATE\"\n",
        )
        .expect("write sh shim");
        let mut perms = fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&p, perms).unwrap();
        p
    };

    let verified = rt
        .verify_harness_binary_path(&shim.display().to_string(), Some("pi"))
        .expect("verify local shim");
    assert_eq!(verified.version_output, "probe-harness 1.2.3");
    // W4: verifying an Antigravity override passes curated launch_env (AGY_CLI_DISABLE_AUTO_UPDATE=true).
    let agy_verified = rt
        .verify_harness_binary_path(&shim.display().to_string(), Some("antigravity"))
        .expect("verify agy shim");
    assert_eq!(agy_verified.version_output, "probe-harness 1.2.3 true");
    // W4: poll scheduler never launches Antigravity on Background or while unfocused,
    // and admits an explicit focused OnDemand / ManualRefresh trigger.
    let agy_spec = sage_acp_core::known_harness_spec("antigravity").expect("agy spec");
    let codex_spec = sage_acp_core::known_harness_spec("codex").expect("codex spec");
    assert!(agy_spec.usage_probe_on_demand_only);
    assert!(!codex_spec.usage_probe_on_demand_only);
    for (spec, trigger, focused, want) in [
        (
            agy_spec,
            sage_acp_service::QuotaProbeTrigger::Background,
            true,
            false,
        ),
        (
            codex_spec,
            sage_acp_service::QuotaProbeTrigger::Background,
            true,
            true,
        ),
        (
            codex_spec,
            sage_acp_service::QuotaProbeTrigger::Background,
            false,
            false,
        ),
        (
            agy_spec,
            sage_acp_service::QuotaProbeTrigger::OnDemand {
                harness_id: "antigravity".into(),
            },
            false,
            false,
        ),
        (
            agy_spec,
            sage_acp_service::QuotaProbeTrigger::OnDemand {
                harness_id: "codex".into(),
            },
            true,
            false,
        ),
        (
            agy_spec,
            sage_acp_service::QuotaProbeTrigger::OnDemand {
                harness_id: "antigravity".into(),
            },
            true,
            true,
        ),
        (
            agy_spec,
            sage_acp_service::QuotaProbeTrigger::ManualRefresh,
            false,
            false,
        ),
        (
            agy_spec,
            sage_acp_service::QuotaProbeTrigger::ManualRefresh,
            true,
            true,
        ),
    ] {
        assert_eq!(
            sage_acp_service::should_probe_harness_quota(spec, &trigger, focused),
            want,
            "W4 quota policy mismatch for {} trigger={trigger:?} focused={focused}",
            spec.id
        );
    }
    let _vis_guard = VisibilityTestGuard::lock();
    let agy_usage_marker = bin_dir.join("agy-usage.marker");
    let agy_ver_marker = bin_dir.join("agy-version.marker");
    let agy_models_marker = bin_dir.join("agy-models.marker");
    let agy_fail_models_flag = bin_dir.join("agy-fail-models.flag");
    let agy_exe = bin_dir.join(if cfg!(windows) { "agy.exe" } else { "agy" });
    let write_agy_shim = |version: &str| {
        #[cfg(windows)]
        {
            let src_rs = bin_dir.join("agy_fixture.rs");
            let code = format!(
                "use std::io::Write;\n\
                 fn main() {{\n\
                   let args: Vec<String> = std::env::args().collect();\n\
                   let exe = std::env::current_exe().unwrap();\n\
                   match args.get(1).map(String::as_str) {{\n\
                     Some(\"--version\") => {{\n\
                       let mut f = std::fs::OpenOptions::new().create(true).append(true).open(exe.with_file_name(\"agy-version.marker\")).unwrap();\n\
                       let _ = writeln!(f, \"ver\");\n\
                       if \"{version}\" == \"FAIL\" {{ std::process::exit(1); }}\n\
                       println!(\"agy {version}\");\n\
                     }}\n\
                     Some(\"models\") => {{\n\
                       let mut f = std::fs::OpenOptions::new().create(true).append(true).open(exe.with_file_name(\"agy-models.marker\")).unwrap();\n\
                       let _ = writeln!(f, \"models\");\n\
                       if exe.with_file_name(\"agy-fail-models.flag\").exists() {{ std::process::exit(1); }}\n\
                       println!(\"gemini-4-neon\\tGemini 4 Neon\");\n\
                     }}\n\
                     _ => {{\n\
                       let mut f = std::fs::OpenOptions::new().create(true).append(true).open(exe.with_file_name(\"agy-usage.marker\")).unwrap();\n\
                       let _ = writeln!(f, \"hit\");\n\
                       println!(\"{{{{}}}}\");\n\
                     }}\n\
                   }}\n\
                 }}\n"
            );
            fs::write(&src_rs, code).expect("write agy fixture rs");
            let mut cmd = std::process::Command::new("rustc");
            cmd.arg(&src_rs).arg("-o").arg(&agy_exe);
            if let Ok(linker) = std::env::var("CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER") {
                cmd.arg("-C").arg(format!("linker={linker}"));
            }
            let out = cmd.output().expect("compile agy.exe fixture");
            assert!(
                out.status.success(),
                "rustc agy.exe fixture failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let _ = fs::remove_file(&src_rs);
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::write(
                &agy_exe,
                format!(
                    "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then\n  echo ver >> \"{}\"\n  [ \"{version}\" = \"FAIL\" ] && exit 1\n  echo \"agy {version}\"\n  exit 0\nfi\nif [ \"$1\" = \"models\" ]; then\n  echo models >> \"{}\"\n  [ -f \"{}\" ] && exit 1\n  printf 'gemini-4-neon\\tGemini 4 Neon\\n'\n  exit 0\nfi\necho hit >> \"{}\"\necho '{{}}'\n",
                    agy_ver_marker.display(),
                    agy_models_marker.display(),
                    agy_fail_models_flag.display(),
                    agy_usage_marker.display(),
                ),
            )
            .expect("write agy probe sh");
            let mut perms = fs::metadata(&agy_exe).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&agy_exe, perms).unwrap();
        }
    };
    write_agy_shim("1.5.22");
    // V5: persisted DisplayVersionCache probes agy --version once on cold start, hits disk with
    // zero launches on subsequent startups, and re-runs only when the binary changes.
    let ver_cache_path = profile.join("v5-harness-versions.json");
    let present = vec![(
        sage_acp_core::InstalledHarness {
            id: "antigravity",
            executable: agy_exe.clone(),
            version: None,
        },
        sage_acp_core::DiscoverySource::Override,
    )];
    let cold_cache = sage_acp_core::DisplayVersionCache::open_persisted(ver_cache_path.clone());
    let first = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &present,
        &cold_cache,
        |_| {},
    );
    assert_eq!(first[0].0.version.as_deref(), Some("1.5.22"));
    assert_eq!(
        fs::read_to_string(&agy_ver_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        1,
        "V5: cold discovery probes --version once"
    );
    let warm_cache = sage_acp_core::DisplayVersionCache::open_persisted(ver_cache_path.clone());
    let second = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &present,
        &warm_cache,
        |_| {},
    );
    assert_eq!(second[0].0.version.as_deref(), Some("1.5.22"));
    assert_eq!(
        fs::read_to_string(&agy_ver_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        1,
        "V5: warm restart must reuse persisted version with ZERO agy --version launch"
    );
    write_agy_shim("1.5.230");
    let after_upgrade_cache = sage_acp_core::DisplayVersionCache::open_persisted(ver_cache_path);
    let upgraded = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &present,
        &after_upgrade_cache,
        |_| {},
    );
    assert_eq!(upgraded[0].0.version.as_deref(), Some("1.5.230"));
    assert_eq!(
        fs::read_to_string(&agy_ver_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        2,
        "V5: changing binary length/mtime must re-probe --version once"
    );

    // T5: failed --version persists a 1-hour negative cache so restarts don't re-spawn agy.
    write_agy_shim("FAIL");
    let fail_cache_path = profile.join("t5-fail-versions.json");
    let fail_cold = sage_acp_core::DisplayVersionCache::open_persisted(fail_cache_path.clone());
    let fail_r1 = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &present,
        &fail_cold,
        |_| {},
    );
    assert_eq!(fail_r1[0].0.version, None);
    let fail_hits = fs::read_to_string(&agy_ver_marker)
        .unwrap_or_default()
        .lines()
        .count();
    let fail_warm = sage_acp_core::DisplayVersionCache::open_persisted(fail_cache_path);
    let fail_r2 = sage_acp_core::enrich_installed_harness_versions_each_with_sources(
        &present,
        &fail_warm,
        |_| {},
    );
    assert_eq!(fail_r2[0].0.version, None);
    assert_eq!(
        fs::read_to_string(&agy_ver_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        fail_hits,
        "T5: failed --version must stay negatively cached across restart with 0 extra launches"
    );

    // T5: agy models persists by binary identity, coalesces concurrent probes, and backs off failures.
    write_agy_shim("1.5.230");
    let models_cache_path = profile.join("t5-agy-models.json");
    sage_acp_service::configure_antigravity_models_cache_path(models_cache_path.clone());
    rt.harnesses().apply_discovery_with_sources(vec![(
        sage_acp_core::InstalledHarness {
            id: "antigravity",
            executable: agy_exe.clone(),
            version: Some("1.5.230".to_owned()),
        },
        sage_acp_core::DiscoverySource::Override,
    )]);
    assert!(
        rt.harnesses()
            .binding_registry()
            .for_harness("antigravity")
            .is_some_and(|r| r.admission_available()),
        "W4/V5: admitted agy shim must be available before driving quota/models probe"
    );
    let (m1, m2) = std::thread::scope(|s| {
        let h1 = s.spawn(|| rt.models_for_harness("antigravity"));
        let h2 = s.spawn(|| rt.models_for_harness("antigravity"));
        (h1.join().unwrap(), h2.join().unwrap())
    });
    assert!(m1.iter().any(|m| m.id == "gemini-4-neon") && m2.len() == m1.len());
    assert_eq!(
        fs::read_to_string(&agy_models_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        1,
        "T5: concurrent agy models calls must coalesce to 1 subprocess"
    );
    // Simulate restart by reloading cache from disk -> 0 new agy models launches.
    sage_acp_service::configure_antigravity_models_cache_path(profile.join("other-empty.json"));
    sage_acp_service::configure_antigravity_models_cache_path(models_cache_path.clone());
    assert!(
        rt.models_for_harness("antigravity")
            .iter()
            .any(|m| m.id == "gemini-4-neon")
    );
    assert_eq!(
        fs::read_to_string(&agy_models_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        1,
        "T5: warm restart must serve persisted agy models with 0 launches"
    );
    // Binary upgrade + failure -> probes once on new identity, persists 1-hour failure backoff.
    fs::write(&agy_fail_models_flag, "1").unwrap();
    write_agy_shim("1.5.2400");
    rt.harnesses().apply_discovery_with_sources(vec![(
        sage_acp_core::InstalledHarness {
            id: "antigravity",
            executable: agy_exe,
            version: Some("1.5.2400".to_owned()),
        },
        sage_acp_core::DiscoverySource::Override,
    )]);
    assert!(rt.models_for_harness("antigravity").is_empty());
    assert_eq!(
        fs::read_to_string(&agy_models_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        2
    );
    sage_acp_service::configure_antigravity_models_cache_path(profile.join("other-empty2.json"));
    sage_acp_service::configure_antigravity_models_cache_path(models_cache_path);
    assert!(rt.models_for_harness("antigravity").is_empty());
    assert_eq!(
        fs::read_to_string(&agy_models_marker)
            .unwrap_or_default()
            .lines()
            .count(),
        2,
        "T5: failed agy models must persist backoff across restart with 0 extra launches"
    );

    // V1/T4: drive the real spawn_quota_probe_with_trigger path (no test-only queue export).
    // Background + OnDemand{claude} + OnDemand{codex} must NEVER escalate to ManualRefresh or
    // launch Antigravity; Background + OnDemand{antigravity} must NOT drop the on-demand probe.
    let mut rx = rt.subscribe();
    let wait_quota_events =
        |rx: &mut tokio::sync::broadcast::Receiver<sage_gpui::runtime::BackendEvent>,
         want: usize| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let mut seen = 0usize;
            while seen < want && std::time::Instant::now() < deadline {
                match rx.try_recv() {
                    Ok(sage_gpui::runtime::BackendEvent::QuotaUpdated(_)) => seen += 1,
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(15)),
                }
            }
            assert_eq!(seen, want, "expected {want} QuotaUpdated events");
        };
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::Background);
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::OnDemand {
        harness_id: "claude".into(),
    });
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::OnDemand {
        harness_id: "codex".into(),
    });
    wait_quota_events(&mut rx, 3);
    sage_acp_core::visibility::set_window_minimized(true);
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::OnDemand {
        harness_id: "antigravity".into(),
    });
    assert!(
        !agy_usage_marker.exists(),
        "V1/W4: Background + OnDemand(claude+codex) and unfocused probes must never launch Antigravity"
    );
    sage_acp_core::visibility::set_window_minimized(false);
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::Background);
    rt.spawn_quota_probe_with_trigger(sage_acp_service::QuotaProbeTrigger::OnDemand {
        harness_id: "antigravity".into(),
    });
    wait_quota_events(&mut rx, 2);
    assert!(
        agy_usage_marker.exists(),
        "T4/W4 positive control: focused OnDemand(antigravity) queued during Background must run"
    );
    drop(_vis_guard);

    // Failing --version exit must be rejected by strict verification.
    #[cfg(windows)]
    let bad_shim = {
        let p = bin_dir.join("broken-harness.cmd");
        fs::write(&p, "@echo off\r\nexit /b 1\r\n").expect("write broken shim");
        p
    };
    #[cfg(not(windows))]
    let bad_shim = {
        use std::os::unix::fs::PermissionsExt;
        let p = bin_dir.join("broken-harness");
        fs::write(&p, "#!/bin/sh\nexit 1\n").expect("write broken sh shim");
        let mut perms = fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&p, perms).unwrap();
        p
    };
    assert!(
        rt.verify_harness_binary_path(&bad_shim.display().to_string(), Some("pi"))
            .is_err(),
        "failing --version must not pass verification"
    );

    let saved = rt
        .save_harness_override("pi", Some(&shim.display().to_string()), None)
        .expect("save binary override");
    assert!(
        saved
            .iter()
            .any(|o| o.harness_id == "pi" && o.binary_path.is_some())
    );

    let cleared = rt
        .save_harness_override("pi", None, None)
        .expect("reset binary override");
    assert!(cleared.iter().all(|o| o.harness_id != "pi"));

    // 3. Config-dir overrides reject files, relative/UNC paths, unknown harnesses, and unsupported
    //    harnesses, while accepting a real local directory for harnesses with a config_dir_env_var.
    let cfg_dir_raw = temp_dir("harness-cfg");
    #[cfg(not(windows))]
    let cfg_dir = cfg_dir_raw.canonicalize().expect("canonicalize cfg_dir");
    #[cfg(windows)]
    let cfg_dir = cfg_dir_raw.clone();
    let cfg_file = cfg_dir.join("not-a-dir.txt");
    fs::write(&cfg_file, "x").expect("write regular file");
    assert!(
        rt.save_harness_override("unknown-harness", None, None)
            .is_err(),
        "unknown harness id must be rejected"
    );
    assert!(
        rt.save_harness_override("pi", None, Some(&cfg_dir.display().to_string()))
            .is_err(),
        "pi does not support config_dir_env_var"
    );
    for bad_cfg in [
        "relative/config",
        r"\\server\share\cfg",
        &cfg_file.display().to_string(),
    ] {
        assert!(
            rt.save_harness_override("claude-code", None, Some(bad_cfg))
                .is_err(),
            "config_dir must reject {bad_cfg}"
        );
    }
    let saved_cfg = rt
        .save_harness_override("claude-code", None, Some(&cfg_dir.display().to_string()))
        .expect("accept local directory config_dir for claude-code");
    assert!(
        saved_cfg
            .iter()
            .any(|o| o.harness_id == "claude-code" && o.config_dir.is_some())
    );
    rt.save_harness_override("claude-code", None, None)
        .expect("clear claude-code override");

    // 4. Onboarding definitions expose install metadata; custom ACP rejects `.cmd` shims on Windows
    //    (matching admission) and accepts a real local executable.
    let defs = rt.harness_definitions();
    assert!(
        defs.iter().any(|d| d.install_command.is_some()),
        "onboarding_definitions must populate install_command metadata"
    );
    #[cfg(windows)]
    assert!(
        rt.save_custom_acp_agent(CustomAcpAgentDraft {
            id: None,
            name: "Rejected Cmd Shim".into(),
            executable: shim.display().to_string(),
            args: vec!["--acp".into()],
            env: vec![],
        })
        .is_err(),
        "custom ACP must reject .cmd shims on Windows to match admission"
    );
    let real_exe = std::env::current_exe().expect("current test executable");
    let agents = rt
        .save_custom_acp_agent(CustomAcpAgentDraft {
            id: None,
            name: "Local Test Agent".into(),
            executable: real_exe.display().to_string(),
            args: vec!["--acp".into()],
            env: vec!["MY_API_KEY".into()],
        })
        .expect("save custom acp agent");
    assert_eq!(agents.len(), 1);
    let after_rm = rt
        .remove_custom_acp_agent(&agents[0].id)
        .expect("remove custom acp agent");
    assert!(after_rm.is_empty());

    let _ = fs::remove_dir_all(&cfg_dir);
    let _ = fs::remove_dir_all(&profile);
    let _ = fs::remove_dir_all(&bin_dir);
}

#[gpui::test]
async fn finalized_ui_projectless_chat_device_enrichment_slash_and_lightbox_contract(
    cx: &mut TestAppContext,
) {
    // Contracts locked in:
    // 1. Projectless-by-default New chat creates an unscoped private chat, attaches cleanly to
    //    a user project, and detaches back to projectless mode without losing state.
    // 2. Device rename/reset, SidebarEnrichment, DarkThemePreset, and slash_commands_for_composer
    //    persist and isolate cleanly across chats and pre-session drafts.
    // 3. Lightbox stepping, ReferencedThreadReturn jump/return, and Preview->Changes lens transitions
    //    behave deterministically.
    use sage_gpui::state::{LightboxImageItem, RightPaneLens};
    use sage_gpui::theme::DarkThemePreset;
    use sage_workbench_store::{SidebarEnrichment, UiTheme};

    let profile = temp_dir("finalized-ui-profile");
    let repo = temp_dir("finalized-ui-repo");
    fs::write(repo.join("README.md"), "# Sage\n").unwrap();

    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let proj_snap = runtime.create_project(&repo).expect("create project");
    let project_id = proj_snap.project.expect("project").id;
    let first_chat = runtime
        .create_chat(&project_id)
        .expect("create project chat");
    let second_chat = runtime
        .create_chat(&project_id)
        .expect("create second project chat");

    cx.update(gpui_component::init);
    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));

    // 1. Projectless New chat -> attach -> detach lifecycle.
    state.update(cx, |s, cx| s.create_projectless_new_chat(cx));
    state.read_with(cx, |s, _| {
        assert!(s.is_active_project_private(), "New chat starts projectless");
        assert!(s.active_chat_id.is_some());
    });
    let draft_chat_id = state.read_with(cx, |s, _| s.active_chat_id.clone().unwrap());
    state.update(cx, |s, cx| s.attach_active_chat_to_project(&project_id, cx));
    state.read_with(cx, |s, _| {
        assert!(
            !s.is_active_project_private(),
            "Chat attached to user project"
        );
        assert_eq!(
            s.active_project.as_ref().map(|p| p.id.as_str()),
            Some(project_id.as_str())
        );
        assert_eq!(s.active_chat_id.as_deref(), Some(draft_chat_id.as_str()));
    });

    // 2. Device rename/reset, SidebarEnrichment (incl. show_hover_overview), DarkThemePreset,
    //    durable Done chats, queued Plan mode, AskUserQuestion Answer, and composer slash resolver.
    state.update(cx, |s, cx| {
        assert!(s.rename_local_device(Some("Akaza Lab"), cx));
        s.set_sidebar_enrichment(
            SidebarEnrichment {
                show_project: true,
                show_device: false,
                show_pr: true,
                show_harness: true,
                show_diff_stats: false,
                show_hover_overview: false,
            },
            cx,
        );
        s.set_theme_and_preset(UiTheme::Dark, DarkThemePreset::Original, None, cx);
        s.toggle_done_chat(&first_chat, cx);
        // Seed real Codex (ReadOnly/WorkspaceWrite) & Claude (Plan/Ask) capabilities from curated defs
        // so `effective_access_mode(true)` resolves Codex Plan -> ReadOnly and survives a harness switch.
        use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
        let cap = |id, label: &str| AccessModeCapability {
            id,
            label: label.into(),
            description: String::new(),
            fallback: false,
            session_mode_id: None,
        };
        s.harnesses = s.runtime.harness_definitions();
        for h in &mut s.harnesses {
            if h.id == "codex" {
                h.access_modes = vec![
                    cap(SessionAccessMode::ReadOnly, "Read-only"),
                    cap(SessionAccessMode::WorkspaceWrite, "Workspace"),
                ];
            } else if h.id == "claude-code" {
                h.access_modes = vec![
                    cap(SessionAccessMode::Plan, "Plan"),
                    cap(SessionAccessMode::Ask, "Ask"),
                ];
            }
        }
        s.selected_harness_id = Some("codex".into());
        assert!(s.queue_prompt_with_plan(&first_chat, "Queued plan task".into(), true, cx));
        // Switch harness after queueing; snapshot must preserve the queued harness & access_mode.
        s.selected_harness_id = Some("claude-code".into());
        // Seed a probed command catalog under harness ID "claude-code" and select claude-code.
        let _ = s.runtime.settings().record_draft_commands(
            "claude-code",
            "",
            r#"[{"name":"review","description":"Code review","dispatch":"prompt"},{"name":"status","description":"Panel","dispatch":"panel"}]"#,
        );
        s.selected_harness_id = Some("claude-code".into());
    });
    state.read_with(cx, |s, _| {
        assert_eq!(s.local_device_name(), "Akaza Lab");
        assert!(!s.sidebar_enrichment.show_device);
        assert!(!s.sidebar_enrichment.show_hover_overview);
        assert_eq!(s.dark_preset, DarkThemePreset::Original);
        assert!(s.runtime.done_chat_ids().contains(&first_chat));
        let q = s.queued_prompts_for(&first_chat);
        assert_eq!(q.len(), 1);
        assert!(q[0].plan_mode);
        assert_eq!(q[0].harness_id.as_deref(), Some("codex"));
        assert_eq!(
            q[0].access_mode,
            sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly
        );
        let cmds = sage_gpui::agent::resolve_composer_slash_commands(
            s,
            sage_gpui::state::DRAFT_CHAT_KEY,
            None,
        );
        assert!(
            cmds.iter()
                .any(|c| c.name == "review" && !c.is_sage_builtin)
        );
        assert!(!cmds.iter().any(|c| c.name == "status"));
        assert!(
            cmds.iter()
                .any(|c| c.name == "changes" && c.is_sage_builtin)
        );
        assert!(cmds.iter().any(|c| c.name == "plan" && c.is_sage_builtin));

        // Exact slash command ranking beats description substring matches across harness & Sage.
        let mut rank_list = cmds.clone();
        rank_list.insert(
            0,
            sage_gpui::runtime::SlashCommandEntry {
                name: "z-custom-skill".into(),
                description: "Creates a plan for the task".into(),
                hint: None,
                source_label: Some("Skill".into()),
                is_sage_builtin: false,
                is_action: false,
                native_control: Some(sage_acp_core::NativeControl::ModelPicker),
            },
        );
        let ranked = sage_gpui::agent::ranked_slash_entries("/plan", &rank_list);
        assert_eq!(ranked[0].name, "plan");
        assert_eq!(ranked[1].name, "z-custom-skill");
        assert_eq!(
            rank_list[0].native_control,
            Some(sage_acp_core::NativeControl::ModelPicker)
        );
    });
    state.update(cx, |s, cx| {
        // SendFailed merges with an existing failure entry instead of dropping.
        s.handle_backend_event(
            sage_gpui::runtime::BackendEvent::SendFailed {
                chat_id: first_chat.clone(),
                prompt: "first failed".into(),
                error: "net".into(),
            },
            cx,
        );
        s.handle_backend_event(
            sage_gpui::runtime::BackendEvent::SendFailed {
                chat_id: first_chat.clone(),
                prompt: "second failed".into(),
                error: "net2".into(),
            },
            cx,
        );
        assert_eq!(
            s.restored_drafts.get(&first_chat).map(String::as_str),
            Some("first failed\n\nsecond failed")
        );
        s.restored_drafts.remove(&first_chat);
        assert!(s.rename_local_device(None, cx));
    });
    state.read_with(cx, |s, _| {
        assert_eq!(s.local_device_name(), s.device_prefs.detected_os_name);
    });

    // 2b. AskUserQuestion & multi-field form -> PermissionDecision::Answer round-trip builder contract.
    {
        use sage_acp_protocol::contract::{BoundedVec, RequiredText, SafeText};
        use sage_acp_protocol::intent::user_input::{
            UserInputOption, UserInputQuestion, UserInputRequest,
        };
        let mut q1 = UserInputQuestion::text(
            RequiredText::new("id", "q1").unwrap(),
            SafeText::new("h", "Choice").unwrap(),
            SafeText::new("q", "Pick one").unwrap(),
        );
        q1.options = Some(
            BoundedVec::new(
                "opts",
                vec![UserInputOption {
                    label: RequiredText::new("l", "Option A").unwrap(),
                    description: SafeText::new("d", "").unwrap(),
                    value: None,
                }],
            )
            .unwrap(),
        );
        let q2 = UserInputQuestion::text(
            RequiredText::new("id", "q2").unwrap(),
            SafeText::new("h", "Name").unwrap(),
            SafeText::new("q", "Enter name").unwrap(),
        );
        let q3 = UserInputQuestion::text(
            RequiredText::new("id", "q3").unwrap(),
            SafeText::new("h", "Region").unwrap(),
            SafeText::new("q", "Enter region").unwrap(),
        );
        let req = UserInputRequest {
            questions: BoundedVec::new("qs", vec![q1, q2, q3]).unwrap(),
            auto_resolution_ms: None,
            url: None,
        };
        let mut picks = std::collections::HashMap::new();
        picks.insert("q1".to_owned(), vec!["Option A".to_owned()]);
        let mut texts = std::collections::HashMap::new();
        texts.insert("q2".to_owned(), "Alice".to_owned());
        texts.insert("q3".to_owned(), "us-east".to_owned());
        let answers = sage_gpui::agent::build_user_input_answers(&req, &picks, &texts).unwrap();
        assert_eq!(answers.as_slice().len(), 3);
        assert_eq!(
            answers.as_slice()[1].text.as_ref().unwrap().as_str(),
            "Alice"
        );
        assert_eq!(
            answers.as_slice()[2].text.as_ref().unwrap().as_str(),
            "us-east"
        );
        assert!(req.admit(&answers).is_ok());
    }

    // 2c. Subagent child transcript read resolves native `external_session_id` != Sage `session_id`.
    state.read_with(cx, |s, _| {
        use sage_acp_protocol::contract::RuntimeEpoch;
        use sage_acp_service::ChildTranscriptRead;
        use sage_gpui::runtime::ChildTranscriptRequest;

        let conn = s.runtime.database().connection();
        let now = 1_700_000_000_000_i64;
        let sess_id = "sess-sage-child-1";
        let ext_id = "ext-native-parent-uuid-42";
        let turn_id = "turn-child-1";
        let item_id = "item-collab-1";
        let child_id = "child-native-thread-99";
        let hex64 = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        conn.execute(
            "INSERT INTO agent_sessions (id, project_id, chat_id, ordinal, binding_id, binding_digest, \
             external_session_id, state, residency, capabilities_json, revision, created_at, updated_at) \
             VALUES (?1, ?2, ?3, 1, 'claude-code-sdk', ?4, ?5, 'ready', 'cold', '{}', 1, ?6, ?6)",
            (sess_id, project_id.as_str(), first_chat.as_str(), hex64, ext_id, now),
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO chat_session_heads (project_id, chat_id, session_id, installed_revision, installed_at) \
             VALUES (?1, ?2, ?3, 1, ?4)",
            (project_id.as_str(), first_chat.as_str(), sess_id, now),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_runtime_epochs (project_id, chat_id, session_id, runtime_epoch, state, started_at, terminal_at) \
             VALUES (?1, ?2, ?3, 2, 'exited', ?4, ?4)",
            (project_id.as_str(), first_chat.as_str(), sess_id, now),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO turns (id, project_id, chat_id, session_id, runtime_epoch, ordinal, client_intent_id, \
             state, delivery_state, revision, created_at, updated_at, terminal_at) \
             VALUES (?1, ?2, ?3, ?4, 2, 1, 'intent-child-1', 'completed', 'correlated', 1, ?5, ?5, ?5)",
            (turn_id, project_id.as_str(), first_chat.as_str(), sess_id, now),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO items (id, project_id, chat_id, session_id, turn_id, runtime_epoch, ordinal, \
             origin, kind, lifecycle, payload_json, payload_bytes, payload_digest, revision, created_at, updated_at, terminal_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, 2, 1, 'primary', 'collaboration', 'completed', '{}', 2, ?6, 1, ?7, ?7, ?7)",
            (item_id, project_id.as_str(), first_chat.as_str(), sess_id, turn_id, hex64, now),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO acp_child_thread_owners (native_child_thread_id, project_id, chat_id, session_id, \
             runtime_epoch, parent_thread_id, source, created_at) \
             VALUES (?1, ?2, ?3, ?4, 2, ?5, 'codexSubAgentActivity', ?6)",
            (child_id, project_id.as_str(), first_chat.as_str(), sess_id, ext_id, now),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO acp_child_thread_bindings (item_id, project_id, chat_id, session_id, turn_id, \
             runtime_epoch, native_child_thread_id, created_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, 2, ?6, ?7)",
            (item_id, project_id.as_str(), first_chat.as_str(), sess_id, turn_id, child_id, now),
        )
        .unwrap();
        let snap_json = serde_json::to_string(
            &sage_acp_protocol::codex_protocol::ChildTranscriptSnapshot {
                child_thread_id: child_id.to_owned(),
                parent_thread_id: ext_id.to_owned(),
                turns: Vec::new(),
                retention_limited: false,
            },
        )
        .unwrap();
        let snap_bytes = snap_json.len() as i64;
        conn.execute(
            "INSERT INTO acp_child_thread_transcripts (native_child_thread_id, project_id, chat_id, \
             session_id, runtime_epoch, parent_thread_id, snapshot_json, snapshot_bytes, updated_at) \
             VALUES (?1, ?2, ?3, ?4, 2, ?5, ?6, ?7, ?8)",
            (
                child_id,
                project_id.as_str(),
                first_chat.as_str(),
                sess_id,
                ext_id,
                snap_json.as_str(),
                snap_bytes,
                now,
            ),
        )
        .unwrap();
        drop(conn);

        let read = s
            .runtime
            .read_child_transcript(&ChildTranscriptRequest {
                project_id: &project_id,
                chat_id: &first_chat,
                session_id: sess_id,
                runtime_epoch: RuntimeEpoch::new(2).unwrap(),
                item_id,
                child_thread_id: child_id,
            })
            .expect("child transcript should resolve external parent_thread_id");
        assert!(matches!(read, ChildTranscriptRead::FromEarlierSession(snap) if snap.child_thread_id == child_id));
    });

    // 3. Referenced thread jump + return pill (clears on unrelated chat), Lightbox step/close, and lazy Browser Preview lens.
    state.update(cx, |s, cx| {
        s.jump_to_referenced_thread(&project_id, first_chat.clone(), cx);
    });
    state.read_with(cx, |s, _| {
        assert_eq!(s.active_chat_id.as_deref(), Some(first_chat.as_str()));
        assert_eq!(
            s.return_thread.as_ref().map(|r| r.chat_id.as_str()),
            Some(draft_chat_id.as_str())
        );
        assert_eq!(
            s.return_thread.as_ref().map(|r| r.target_chat_id.as_str()),
            Some(first_chat.as_str())
        );
    });
    // Switching to an unrelated third chat clears `return_thread`.
    state.update(cx, |s, cx| s.select_chat(second_chat.clone(), cx));
    state.read_with(cx, |s, _| {
        assert_eq!(s.active_chat_id.as_deref(), Some(second_chat.as_str()));
        assert!(
            s.return_thread.is_none(),
            "return pill must not leak to unrelated chat"
        );
    });
    state.update(cx, |s, cx| {
        s.select_chat(draft_chat_id.clone(), cx);
        s.jump_to_referenced_thread(&project_id, first_chat.clone(), cx);
        s.return_to_origin_thread(cx);
    });
    state.read_with(cx, |s, _| {
        assert_eq!(s.active_chat_id.as_deref(), Some(draft_chat_id.as_str()));
        assert!(s.return_thread.is_none());
    });

    state.update(cx, |s, cx| {
        s.open_lightbox(
            vec![
                LightboxImageItem {
                    label: "a.png".into(),
                    caption: "first".into(),
                    data_url: None,
                    resource: None,
                    decoded: None,
                    render_image: None,
                    diagram_source: None,
                    text_overlay: None,
                    hit_index: None,
                },
                LightboxImageItem {
                    label: "b.png".into(),
                    caption: "second".into(),
                    data_url: None,
                    resource: None,
                    decoded: None,
                    render_image: None,
                    diagram_source: None,
                    text_overlay: None,
                    hit_index: None,
                },
            ],
            0,
            cx,
        );
        s.step_lightbox(1, cx);
        s.open_or_focus_browser_url("https://example.com".into(), cx);
    });
    state.read_with(cx, |s, _| {
        assert_eq!(s.lightbox.as_ref().map(|l| l.active_index), Some(1));
        assert!(matches!(s.right_pane_lens, RightPaneLens::Browser(_)));
        assert!(s.right_pane_open);
        // Universal cold slash controls (`/goal` + `/model`) exist across all 4 harnesses.
        for hid in ["claude-code", "codex", "antigravity", "pi"] {
            let cmds = s
                .runtime
                .slash_commands_for_composer(None, None, None, None, hid);
            assert!(
                cmds.iter().any(|c| c.name == "goal"
                    && c.native_control == Some(sage_acp_core::NativeControl::GoalEditor)),
                "{hid} missing /goal GoalEditor control"
            );
            assert!(
                cmds.iter().any(|c| c.name == "model"
                    && c.native_control == Some(sage_acp_core::NativeControl::ModelPicker)),
                "{hid} missing /model ModelPicker control"
            );
        }
    });
    // Image normalization facade admits valid PNG bytes and rejects corrupt input.
    let png_bytes = include_bytes!("../assets/harnesses/antigravity-official.png").to_vec();
    let prepared = sage_acp_service::prepare_prompt_images(
        "claude-code-sdk",
        &[(sage_acp_protocol::intent::ImageMediaType::Png, png_bytes)],
    )
    .expect("valid PNG must normalize");
    assert_eq!(prepared.0.len(), 1);
    assert!(
        sage_acp_service::prepare_prompt_images(
            "claude-code-sdk",
            &[(
                sage_acp_protocol::intent::ImageMediaType::Png,
                b"bad".to_vec()
            )],
        )
        .is_err()
    );
    state.update(cx, |s, cx| {
        s.set_overview_open(false, cx);
        s.close_lightbox(cx);
        s.open_right_pane_lens(RightPaneLens::Changes, cx);
        s.set_right_pane(false, false, cx);
    });
    state.read_with(cx, |s, _| {
        assert!(s.overlay.is_none());
        assert!(s.lightbox.is_none());
        assert!(!s.right_pane_open);
        assert_eq!(s.right_pane_lens, RightPaneLens::Changes);
    });

    let _ = fs::remove_dir_all(&repo);
    let _ = fs::remove_dir_all(&profile);
}

#[test]
fn multi_project_switch_syncs_acp_notifier_and_shown_chat_visibility() {
    let profile = temp_dir("multi-proj-profile");
    let repo_a = temp_dir("multi-proj-a");
    let repo_b = temp_dir("multi-proj-b");
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");

    let snap_a = runtime.create_project(&repo_a).expect("create project a");
    let proj_a = snap_a.project.expect("project a").id;
    let chat_a = runtime.create_chat(&proj_a).expect("chat a");

    let snap_b = runtime.create_project(&repo_b).expect("create project b");
    let proj_b = snap_b.project.expect("project b").id;
    let chat_b = runtime.create_chat(&proj_b).expect("chat b");
    assert_ne!(proj_a, proj_b);

    // Switching back and forth updates ACP's active project without error and tracks shown chats.
    let switched = runtime.switch_project(&proj_a).expect("switch to a");
    assert_eq!(
        switched.project.as_ref().map(|p| p.id.as_str()),
        Some(proj_a.as_str())
    );
    let _vis_guard = VisibilityTestGuard::lock();
    runtime.set_shown_chats([chat_a.clone()]);
    assert!(sage_acp_core::visibility::is_chat_visible(&chat_a));
    assert!(!sage_acp_core::visibility::is_chat_visible(&chat_b));

    let switched_b = runtime.switch_project(&proj_b).expect("switch to b");
    assert_eq!(
        switched_b.project.as_ref().map(|p| p.id.as_str()),
        Some(proj_b.as_str())
    );
    runtime.set_shown_chats([chat_b.clone()]);
    assert!(sage_acp_core::visibility::is_chat_visible(&chat_b));
    assert!(!sage_acp_core::visibility::is_chat_visible(&chat_a));

    let _ = fs::remove_dir_all(&repo_a);
    let _ = fs::remove_dir_all(&repo_b);
    let _ = fs::remove_dir_all(&profile);
}

#[gpui::test]
fn step_0_to_100_selections_git_status_and_persisted_prefs_contract(cx: &mut TestAppContext) {
    use sage_acp_protocol::access_mode::SessionAccessMode;
    use sage_gpui::state::GitStatusTone::{Accent, Danger, Success, Warning};
    use sage_gpui::state::{
        git_status_badge, git_status_badge_for_field, git_status_is_staged, git_status_is_unstaged,
    };
    use sage_workbench_store::{
        AgentRailOrdering, AgentRailOrganize, AgentRailView, NewChatDefaults,
    };

    // Contract 1: `sage-git` word-status classification maps staged/unstaged/badge+tone consistently
    // across both Agent Changes and Editor Source Control (`U` green = untracked, `!` red = conflicted).
    for (wt, idx, staged, unstaged, letter, tone) in [
        ("unchanged", "added", true, false, "A", Success),
        ("modified", "unchanged", false, true, "M", Warning),
        ("untracked", "untracked", false, true, "U", Success),
        ("??", "unchanged", false, true, "U", Success),
        ("modified", "modified", true, true, "M", Warning),
        ("deleted", "unchanged", false, true, "D", Danger),
        ("unchanged", "renamed", true, false, "R", Accent),
        ("conflicted", "conflicted", true, true, "!", Danger),
    ] {
        assert_eq!(git_status_is_staged(idx), staged, "staged {idx}");
        assert_eq!(git_status_is_unstaged(wt), unstaged, "unstaged {wt}");
        assert_eq!(
            git_status_badge(wt, idx),
            (letter, tone),
            "badge {wt}/{idx}"
        );
    }
    assert_eq!(git_status_badge_for_field("untracked"), ("U", Success));
    assert_eq!(git_status_badge_for_field("conflicted"), ("!", Danger));

    // Contract 2: Per-chat harness/model/effort/access selections stay isolated across split chats,
    // and split cleanup persists when a split chat is removed.
    let profile = temp_dir("step100-profile");
    let repo = temp_dir("step100-repo");
    fs::write(repo.join("README.md"), "hello\n").unwrap();
    let runtime = BackendRuntime::open_in(profile.clone()).expect("open runtime");
    let proj = runtime
        .create_project(&repo)
        .expect("create project")
        .project
        .expect("project");
    let chat_a = runtime.create_chat(&proj.id).expect("chat a");
    let chat_b = runtime.create_chat(&proj.id).expect("chat b");

    let state = cx.new(|_| WorkbenchState::new(runtime.clone()));
    state.update(cx, |s, cx| {
        s.select_chat(chat_a.clone(), cx);
        s.open_chat_to_side(chat_b.clone(), cx);
        s.select_harness_for_chat(&chat_a, "codex".into(), cx);
        s.select_model_for_chat(&chat_a, "gpt-6.3-astra".into(), cx);
        s.select_effort_for_chat(&chat_a, Some("high".into()), cx);
        s.select_access_mode_for_chat(&chat_a, Some(SessionAccessMode::FullAccess), cx);

        s.select_harness_for_chat(&chat_b, "antigravity".into(), cx);
        s.select_model_for_chat(&chat_b, "gemini-4-neon".into(), cx);
        s.select_effort_for_chat(&chat_b, Some("low".into()), cx);
        s.select_access_mode_for_chat(&chat_b, Some(SessionAccessMode::ReadOnly), cx);
    });
    state.read_with(cx, |s, _| {
        let sel_a = s.selection_for_chat(&chat_a);
        let sel_b = s.selection_for_chat(&chat_b);
        assert_eq!(sel_a.harness_id.as_deref(), Some("codex"));
        assert_eq!(sel_a.model_id.as_deref(), Some("gpt-6.3-astra"));
        assert_eq!(sel_a.effort.as_deref(), Some("high"));
        assert_eq!(sel_a.access_mode, Some(SessionAccessMode::FullAccess));

        assert_eq!(sel_b.harness_id.as_deref(), Some("antigravity"));
        assert_eq!(sel_b.model_id.as_deref(), Some("gemini-4-neon"));
        assert_eq!(sel_b.effort.as_deref(), Some("low"));
        assert_eq!(sel_b.access_mode, Some(SessionAccessMode::ReadOnly));
    });

    // Clearing split when chat_b is archived/removed clears both live and SQLite split state.
    state.update(cx, |s, cx| {
        s.clear_project_split_if_contains(&proj.id, &chat_b);
        s.complete_onboarding(cx);
    });
    state.read_with(cx, |s, _| {
        assert!(s.split_chats.is_none());
        assert_eq!(s.active_chat_id.as_deref(), Some(chat_a.as_str()));
        assert!(
            s.runtime
                .settings()
                .agent_chat_split(&proj.id)
                .unwrap()
                .is_none()
        );
        assert!(s.onboarding_completed);
    });

    // Contract 3: Onboarding, AgentRailView, starred_models, and NewChatDefaults.effort survive restart.
    runtime
        .settings()
        .set_agent_rail_view(AgentRailView {
            organize: AgentRailOrganize::Status,
            ordering: AgentRailOrdering::Manual,
            show_subtitle: false,
            show_timestamps: false,
            show_status_badges: false,
            auto_pin: true,
        })
        .expect("save rail view");
    runtime
        .settings()
        .set_model_starred("codex", "gpt-6.3-astra", true, 1_700_000_000_000)
        .expect("save starred models");
    runtime
        .settings()
        .set_new_chat_defaults(NewChatDefaults {
            harness_id: Some("codex".into()),
            model_id: Some("gpt-6.3-astra".into()),
            effort: Some("high".into()),
        })
        .expect("save defaults");

    let reopened = BackendRuntime::open_in(profile.clone()).expect("reopen runtime");
    assert!(reopened.settings().onboarding_completed().unwrap());
    let view = reopened.settings().agent_rail_view().unwrap();
    assert_eq!(view.organize, AgentRailOrganize::Status);
    assert!(view.auto_pin);
    assert!(!view.show_timestamps);
    assert_eq!(
        reopened
            .settings()
            .new_chat_defaults()
            .unwrap()
            .effort
            .as_deref(),
        Some("high")
    );
    let starred = reopened.settings().starred_models().unwrap();
    assert_eq!(
        starred.get("codex").map(Vec::as_slice),
        Some(&["gpt-6.3-astra".to_owned()][..])
    );

    let _ = fs::remove_dir_all(&repo);
    let _ = fs::remove_dir_all(&profile);
}
