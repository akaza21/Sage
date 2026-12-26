use std::{
    fs::{self, File},
    sync::Mutex,
    time::Duration,
};

use gpui::{
    AppContext as _, Context, Entity, Modifiers, MouseButton, Point, TestAppContext,
    VisualTestContext, point, px, size,
};
use sage_domain::chat::WorkbenchWindowMode::{Editor, Surface};
use sage_gpui::{
    runtime::{BackendEvent, BackendRuntime},
    shell,
    state::WorkbenchState,
};
use sage_workbench_store::{EditorValue, ProjectRegistryStore as _, SettingsStore};

mod editor_steps;
use editor_steps::{click, settle, wait_until};

static SERIAL: Mutex<()> = Mutex::new(());
type St = Entity<WorkbenchState>;

fn init_rt(
    cx: &mut TestAppContext,
    name: &str,
    keys: Option<bool>,
) -> (sage_test_support::TestTempDir, BackendRuntime) {
    cx.executor().allow_parking();
    let base = sage_test_support::TestTempDir::new(name);
    let rt = BackendRuntime::open_in(base.join("profile")).unwrap();
    cx.update(|cx| {
        if keys == Some(true) {
            cx.clear_key_bindings();
        } else {
            gpui_component::init(cx);
        }
        if keys.is_some() {
            shell::load_shortcuts(rt.settings(), cx);
        }
        shell::register_keybindings(cx);
    });
    (base, rt)
}

fn open_win(cx: &mut TestAppContext, rt: &BackendRuntime, editor: bool) -> (St, VisualTestContext) {
    let st = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        if editor {
            s.window_mode = Editor;
            s.overlay = None;
        }
        s
    });
    let shown = st.clone();
    let win = cx.add_window(move |w, cx| shell::WorkbenchView::new(shown, w, cx));
    (st, VisualTestContext::from_window(win.into(), cx))
}

fn mbtn(v: &mut VisualTestContext, down: Option<bool>, btn: MouseButton, pos: Point<gpui::Pixels>) {
    v.simulate_mouse_move(pos, None, Modifiers::default());
    if down != Some(false) {
        v.simulate_mouse_down(pos, btn, Modifiers::default());
    }
    if down != Some(true) {
        v.simulate_mouse_up(pos, btn, Modifiers::default());
    }
    settle(v);
}

fn open_f(st: &St, v: &mut VisualTestContext, rid: &str, rel: &str) {
    let r = sage_domain::resource::ResourceRef {
        root_id: rid.into(),
        relative_path: rel.into(),
    };
    st.update(v, |s, cx| s.open_file_tab(r, cx));
    wait_until(v, "ed", |v| {
        v.debug_bounds("code-tab-editor-body").is_some()
    });
}

fn active(st: &St, v: &VisualTestContext) -> String {
    st.read_with(v, |s, _| {
        s.active_editor_tab_id
            .as_deref()
            .and_then(|id| s.editor_tabs.iter().find(|t| t.id == id))
            .map(|t| t.title.clone())
    })
    .unwrap_or_default()
}

fn run_chk(
    st: &St,
    rt: &BackendRuntime,
    v: &mut VisualTestContext,
    pid: &str,
    acp: bool,
    f: impl FnOnce(&mut WorkbenchState, &mut Context<WorkbenchState>),
) {
    st.update(v, f);
    v.run_until_parked();
    let ui = st.read_with(v, |s, _| s.active_project.as_ref().map(|p| p.id.clone()));
    assert_eq!(
        (ui, rt.database().active_project_id().unwrap()),
        (Some(pid.into()), Some(pid.into()))
    );
    if acp {
        assert_eq!(rt.synced_acp_project_id(), Some(pid.into()));
    }
}

#[gpui::test]
fn mouse_down_tab_activation_mru_cycling_scroll_and_explorer_root_click(cx: &mut TestAppContext) {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (base, rt) = init_rt(cx, "sage-ergonomics", None);
    let cfg = std::collections::BTreeMap::from([("workbench.startupEditor".into(), "none".into())]);
    rt.settings().set_editor_settings(&cfg).unwrap();
    let folder = base.join("repo");
    fs::create_dir_all(folder.join("sub")).unwrap();
    fs::write(folder.join("one.txt"), "one\n").unwrap();
    fs::write(folder.join("two.txt"), "two\n").unwrap();
    fs::write(folder.join("sub/nested.txt"), "nested\n").unwrap();
    fs::write(folder.join("long.txt"), "line\n".repeat(400)).unwrap();
    let proj = rt.create_project(&folder).unwrap().project.unwrap();
    let rid = proj.roots[0].id.clone();
    let (st, mut vcx) = open_win(cx, &rt, true);
    let cy = |v: &mut VisualTestContext, k, want| {
        v.simulate_keystrokes(k);
        settle(v);
        assert_eq!(active(&st, v), want, "{k}");
    };
    let mk = |v: &mut VisualTestContext, n, p: &std::path::Path| {
        v.dispatch_action(sage_gpui::editor::EditorCommand::NewFile);
        settle(v);
        v.simulate_input(n);
        v.simulate_keystrokes("enter");
        wait_until(v, n, |_| p.exists());
    };
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    st.update(&mut vcx, |s, cx| {
        s.open_project_folder(&proj.id, cx);
        s.window_mode = Editor;
        cx.notify();
    });
    settle(&mut vcx);
    for name in ["one.txt", "two.txt", "long.txt"] {
        open_f(&st, &mut vcx, &rid, name);
    }
    let first = vcx.debug_bounds("editor-tab-left-0").unwrap().center();
    mbtn(&mut vcx, Some(true), MouseButton::Left, first);
    assert_eq!(active(&st, &vcx), "one.txt");
    mbtn(&mut vcx, Some(false), MouseButton::Left, first);
    let second = vcx.debug_bounds("editor-tab-left-1").unwrap();
    vcx.simulate_mouse_move(second.center(), None, Modifiers::default());
    settle(&mut vcx);
    let close_two = point(second.right() - px(14.0), second.center().y);
    mbtn(&mut vcx, Some(true), MouseButton::Left, close_two);
    assert_eq!(active(&st, &vcx), "one.txt");
    mbtn(&mut vcx, Some(false), MouseButton::Left, close_two);
    assert_eq!(active(&st, &vcx), "one.txt");
    assert_eq!(st.read_with(&vcx, |s, _| s.editor_tabs.len()), 2);
    open_f(&st, &mut vcx, &rid, "two.txt");
    mbtn(&mut vcx, None, MouseButton::Left, first);
    cy(&mut vcx, "ctrl-tab", "two.txt");
    cy(&mut vcx, "ctrl-tab", "long.txt");
    cy(&mut vcx, "ctrl-shift-tab", "two.txt");
    vcx.executor().advance_clock(Duration::from_secs(2));
    cy(&mut vcx, "ctrl-tab", "one.txt");
    cy(&mut vcx, "ctrl-pagedown", "long.txt");
    cy(&mut vcx, "ctrl-pageup", "one.txt");
    let tab1 = vcx.debug_bounds("editor-tab-left-1").unwrap().center();
    mbtn(&mut vcx, None, MouseButton::Left, tab1);
    click(&mut vcx, "code-tab-editor-body");
    vcx.simulate_keystrokes("ctrl-home");
    settle(&mut vcx);
    assert!(vcx.debug_bounds("code-tab-cursor-1-1").is_some());
    let scroll = |v: &mut VisualTestContext, k, n| {
        for _ in 0..n {
            v.simulate_keystrokes(k);
        }
        v.executor().advance_clock(Duration::from_millis(350));
        settle(v);
        assert!(v.debug_bounds("code-tab-cursor-1-1").is_some());
        st.read_with(v, |s, _| s.active_editor_scroll_top())
            .unwrap_or(0.0)
    };
    let down_y = scroll(&mut vcx, "ctrl-down", 6);
    assert!(down_y < 0.0 && scroll(&mut vcx, "ctrl-up", 3) > down_y);
    wait_until(&mut vcx, "sub", |v| {
        v.debug_bounds("explorer-entry-sub").is_some()
    });
    click(&mut vcx, "explorer-entry-sub");
    mk(&mut vcx, "in_sub.txt", &folder.join("sub/in_sub.txt"));
    let list = vcx.debug_bounds("explorer-list").unwrap();
    let empty = point(list.center().x, list.bottom() - px(16.0));
    mbtn(&mut vcx, None, MouseButton::Left, empty);
    mk(&mut vcx, "in_root.txt", &folder.join("in_root.txt"));
    // Drag-to-reorder after mouse-down activation on a non-active tab.
    let last = st.read_with(&vcx, |s, _| s.editor_tabs.len()) - 1;
    let inactive = st.read_with(&vcx, |s, _| s.editor_tabs[0].title.clone());
    let first_tab = vcx.debug_bounds("editor-tab-left-0").unwrap().center();
    let last_tab = vcx
        .debug_bounds(format!("editor-tab-left-{last}").leak())
        .unwrap();
    assert_ne!(active(&st, &vcx), inactive);
    mbtn(&mut vcx, Some(true), MouseButton::Left, first_tab);
    assert_eq!(active(&st, &vcx), inactive);
    let drop = point(last_tab.right() - px(4.0), last_tab.center().y);
    vcx.simulate_mouse_move(
        point(first_tab.x + px(12.0), first_tab.y),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    settle(&mut vcx);
    vcx.simulate_mouse_move(drop, Some(MouseButton::Left), Modifiers::default());
    settle(&mut vcx);
    mbtn(&mut vcx, Some(false), MouseButton::Left, drop);
    let last_title = st.read_with(&vcx, |s, _| s.editor_tabs.last().unwrap().title.clone());
    assert_eq!(
        (last_title, active(&st, &vcx)),
        (inactive.clone(), inactive)
    );
    // Mouse Back / Forward navigation across Editor <-> Surface.
    st.update(&mut vcx, |s, cx| {
        s.open_surface_page(sage_gpui::state::SurfacePage::Settings, cx)
    });
    settle(&mut vcx);
    assert_eq!(st.read_with(&vcx, |s, _| s.window_mode), Surface);
    let mid = point(px(640.0), px(400.0));
    mbtn(
        &mut vcx,
        Some(true),
        MouseButton::Navigate(gpui::NavigationDirection::Back),
        mid,
    );
    assert_eq!(st.read_with(&vcx, |s, _| s.window_mode), Editor);
    mbtn(
        &mut vcx,
        Some(true),
        MouseButton::Navigate(gpui::NavigationDirection::Forward),
        mid,
    );
    assert_eq!(st.read_with(&vcx, |s, _| s.window_mode), Surface);
}

#[gpui::test]
fn quick_a_b_a_project_switch_and_resync_land_on_latest_choice(cx: &mut TestAppContext) {
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let (base, rt) = init_rt(cx, "sage-proj-switch-aba", None);
    let (da, db, dc) = (
        base.join("proj-a"),
        base.join("proj-b"),
        base.join("proj-c"),
    );
    for d in [&da, &db, &dc] {
        fs::create_dir_all(d).unwrap();
    }
    let (pa, pb) = (
        rt.create_project(&da).unwrap().project.unwrap(),
        rt.create_project(&db).unwrap().project.unwrap(),
    );
    rt.switch_project(&pa.id).unwrap();
    let (st, mut vcx) = open_win(cx, &rt, false);
    settle(&mut vcx);
    assert_eq!(
        st.read_with(&vcx, |s, _| s.active_project.as_ref().map(|p| p.id.clone())),
        Some(pa.id.clone())
    );
    // Quick A -> B -> (Resync) -> A without yielding in between must end on A in UI and DB.
    run_chk(&st, &rt, &mut vcx, &pa.id, false, |s, cx| {
        s.open_project_folder(&pb.id, cx);
        s.handle_backend_event(BackendEvent::Resync, cx);
        s.open_project_folder(&pa.id, cx);
    });
    // Quick A -> B while Resync and synchronous reload_bootstrap fire mid-flight -> ends on B.
    run_chk(&st, &rt, &mut vcx, &pb.id, false, |s, cx| {
        s.open_project_folder(&pb.id, cx);
        s.handle_backend_event(BackendEvent::Resync, cx);
        s.reload_bootstrap();
    });
    // Open Folder vs switch_project race: newest choice wins across UI, DB, and ACP.
    st.update(&mut vcx, |s, cx| s.open_project_folder(&pa.id, cx));
    vcx.run_until_parked();
    run_chk(&st, &rt, &mut vcx, &pa.id, true, |s, cx| {
        s.open_new_folder_async(dc.clone(), cx);
        s.open_project_folder(&pa.id, cx);
    });
    st.update(&mut vcx, |s, cx| {
        s.open_project_folder(&pb.id, cx);
        s.open_new_folder_async(dc.clone(), cx);
    });
    vcx.run_until_parked();
    let pc_id = rt.database().active_project_id().unwrap().unwrap();
    assert!(pc_id != pa.id && pc_id != pb.id);
    run_chk(&st, &rt, &mut vcx, &pc_id, true, |_, _| {});
    // restore_last_archived during an in-flight switch must not clobber the switch.
    let _kept_cid = rt.create_chat(&pa.id).unwrap();
    let archived_cid = rt.create_chat(&pa.id).unwrap();
    rt.archive_chat(&pa.id, &archived_cid).unwrap();
    run_chk(&st, &rt, &mut vcx, &pb.id, true, |s, cx| {
        s.undo_archive = Some(sage_gpui::state::ArchivedUndo {
            project_id: pa.id.clone(),
            chat_id: archived_cid.clone(),
            title: "Restored chat".into(),
        });
        s.open_project_folder(&pb.id, cx);
        s.restore_last_archived(cx);
    });
    let ps = rt.bootstrap().unwrap().projects;
    assert!(
        ps.iter()
            .find(|p| p.id == pa.id)
            .unwrap()
            .rail_chats
            .iter()
            .any(|c| c.id == archived_cid)
    );
    // Failed queued project write followed by a succeeding user write rolls back only the failed key.
    let ed =
        |v: &VisualTestContext, k: &str| st.read_with(v, |s, _| s.editor_settings.get(k).cloned());
    assert_eq!(ed(&vcx, "editor.tabSize"), Some(EditorValue::Int(2)));
    st.update(&mut vcx, |s, cx| {
        s.active_project.as_mut().unwrap().id = "x".repeat(513);
        s.save_project_editor_setting("editor.tabSize", Some(&serde_json::json!(8)), cx);
        s.save_user_editor_setting("editor.wordWrap", serde_json::json!(false), cx);
    });
    vcx.run_until_parked();
    assert_eq!(ed(&vcx, "editor.tabSize"), Some(EditorValue::Int(2)));
    assert_eq!(ed(&vcx, "editor.wordWrap"), Some(EditorValue::Bool(false)));
    let disk_ed = rt.settings().editor_settings().unwrap();
    assert_eq!(
        disk_ed.get("editor.wordWrap"),
        Some(&EditorValue::Bool(false))
    );
    st.update(&mut vcx, |s, _| {
        s.active_project.as_mut().unwrap().id = pb.id.clone()
    });
    // Pending non-default editor option write is flushed before checkpoint_and_close on exit.
    st.update(&mut vcx, |s, cx| {
        s.save_user_editor_setting("editor.tabSize", serde_json::json!(4), cx)
    });
    rt.shutdown_background_workers();
    let db = SettingsStore::open(&base.join("profile/settings.db")).unwrap();
    let ed_db = db.editor_settings().unwrap();
    assert_eq!(ed_db.get("editor.tabSize"), Some(&EditorValue::Int(4)));
}

#[gpui::test]
fn shortcut_write_failure_rolls_back_and_pending_shortcut_flushes_on_quit(cx: &mut TestAppContext) {
    const TID: &str = "shortcut-change-View: Toggle Dark/Light Theme";
    let _guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let open_sc = |s: &St, v: &mut VisualTestContext| {
        v.simulate_resize(size(px(1440.0), px(4000.0)));
        s.update(v, |s, cx| {
            s.open_settings_section(sage_gpui::state::SettingsSection::Shortcuts, cx)
        });
        settle(v);
    };
    // 1. Failed SQLite shortcut write shows a toast and rolls back in-memory bindings.
    let (fail_dir, fail_rt) = init_rt(cx, "sage-shortcut-rollback", Some(false));
    let (st, mut vcx) = open_win(cx, &fail_rt, false);
    open_sc(&st, &mut vcx);
    let toggles = |keys: &str, v: &mut VisualTestContext| {
        let b = st.read_with(v, |it, _| it.palette().is_dark);
        v.simulate_keystrokes(keys);
        b != st.read_with(v, |it, _| it.palette().is_dark)
    };
    assert!(toggles("secondary-shift-l", &mut vcx));
    // Hold SQLite's `WAL_WRITE_LOCK` byte (120) on `settings.db-shm` so `set_keyboard_shortcuts` fails with `SQLITE_BUSY`.
    let mut rx = fail_rt.subscribe();
    let shm_lock = lock_sqlite_wal_write(&fail_dir.join("profile/settings.db-shm"));
    click(&mut vcx, TID);
    assert!(vcx.debug_bounds("record-shortcut").is_some());
    vcx.simulate_keystrokes("secondary-b");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    drop(shm_lock);
    assert!(fail_rt.settings().keyboard_shortcuts().unwrap().is_empty());
    while let Ok(ev) = rx.try_recv() {
        st.update(&mut vcx, |s, cx| s.handle_backend_event(ev, cx));
    }
    let toast = st.read_with(&vcx, |s, _| {
        s.toasts
            .iter()
            .any(|t| t.is_error && t.message.contains("shortcut was not saved"))
    });
    assert!(toast);
    assert!(!toggles("secondary-b", &mut vcx) && toggles("secondary-shift-l", &mut vcx));
    drop(vcx);
    fail_rt.shutdown_background_workers();
    // 2. Pending shortcut write is flushed before checkpoint_and_close on exit.
    let (flush_dir, flush_rt) = init_rt(cx, "sage-shortcut-flush", Some(true));
    let (st2, mut vcx2) = open_win(cx, &flush_rt, false);
    open_sc(&st2, &mut vcx2);
    click(&mut vcx2, TID);
    vcx2.simulate_keystrokes("secondary-b");
    vcx2.update(|w, cx| w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
    drop(vcx2);
    flush_rt.shutdown_background_workers();
    let ks = SettingsStore::open(&flush_dir.join("profile/settings.db"))
        .unwrap()
        .keyboard_shortcuts()
        .unwrap();
    assert!(ks.contains_key("view-toggle-dark-light-theme"));
}

#[cfg(windows)]
fn lock_sqlite_wal_write(shm_path: &std::path::Path) -> File {
    use std::os::windows::io::AsRawHandle as _;
    #[repr(C)]
    struct Overlapped(usize, usize, u32, u32, isize);
    unsafe extern "system" {
        fn LockFileEx(f: isize, flags: u32, res: u32, lo: u32, hi: u32, ov: *mut Overlapped)
        -> i32;
    }
    let mut o = File::options();
    o.read(true).write(true);
    let file = o.open(shm_path).unwrap();
    let mut ov = Overlapped(0, 0, 120, 0, 0);
    // SAFETY: `file` is an open Win32 file handle and `ov` targets SQLite's 1-byte WAL_WRITE_LOCK at offset 120.
    let ok = unsafe { LockFileEx(file.as_raw_handle() as isize, 3, 0, 1, 0, &mut ov) };
    assert_ne!(ok, 0, "failed to acquire SQLite WAL_WRITE_LOCK byte");
    file
}

#[cfg(not(windows))]
fn lock_sqlite_wal_write(shm_path: &std::path::Path) -> File {
    let mut o = File::options();
    o.read(true).write(true);
    let file = o.open(shm_path).unwrap();
    file.lock().unwrap();
    file
}
