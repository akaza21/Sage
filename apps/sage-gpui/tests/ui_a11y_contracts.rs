//! Every button a screen reader finds has a name. The test opens a real Windows window and asks it
//! the way a screen reader does, because the test platform of GPUI has no accessibility tree.

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
use sage_gpui_core::state::WorkbenchState;

#[cfg(windows)]
fn main() {
    use std::rc::Rc;
    use std::time::Duration;

    use gpui::{AppContext as _, Bounds, WindowBounds, WindowOptions, point, px, size};
    use sage_domain::chat::WorkbenchWindowMode;
    use sage_gpui_core::runtime::BackendRuntime;
    use sage_gpui_shell::shell::WorkbenchView;

    let base = sage_test_support::TestTempDir::new("sage-button-names");
    let (profile, repo) = (base.join("profile"), base.join("repo"));
    std::fs::create_dir(&repo).unwrap();
    std::fs::write(repo.join("README.md"), "# fixture\n").unwrap();
    let rt = BackendRuntime::open_in(profile).unwrap();
    let proj = rt.create_project(&repo).unwrap().project.unwrap();
    let chat = rt.create_chat(&proj.id).unwrap();
    rt.rename_chat(&proj.id, &chat, "Plan the release").unwrap();
    let untitled_chat = rt.create_chat(&proj.id).unwrap();
    rt.upsert_chat_artifact(&sage_core::artifacts::CreateArtifactInput {
        id: "plan".into(),
        project_id: proj.id.clone(),
        chat_id: chat.clone(),
        turn_id: None,
        title: "Plan".into(),
        kind: sage_core::artifacts::ArtifactKind::Markdown,
        language: None,
        summary: String::new(),
        content: "# Plan\n\nShip it.".into(),
        actionable: false,
        now_ms: 1,
    })
    .unwrap();

    gpui_platform::application()
        .with_assets(sage_gpui_core::theme_icons::SageAssets)
        .run(move |cx| {
            gpui_component::init(cx);
            sage_gpui_shell::shell::register_keybindings(cx);
            let state = cx.new(|cx| {
                let mut s = WorkbenchState::new(rt.clone());
                s.overlay = None;
                s.set_window_mode(WorkbenchWindowMode::Agent, cx);
                s.active_project = Some(proj);
                s.composer_drafts
                    .insert(untitled_chat, "Not sent yet".into());
                s.select_chat(chat, cx);
                s
            });
            let st = state.clone();
            let bounds = Bounds::new(point(px(-4000.0), px(-4000.0)), size(px(1440.0), px(900.0)));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: false,
                ..Default::default()
            };
            let win = cx
                .open_window(options, move |w, cx| {
                    let view = cx.new(|cx| {
                        WorkbenchView::new_with_titlebar(
                            st,
                            Rc::new(sage_gpui_titlebar::render_titlebar),
                            w,
                            cx,
                        )
                    });
                    cx.new(|cx| gpui_component::Root::new(view, w, cx))
                })
                .unwrap();
            cx.spawn(async move |cx| {
                let mut unnamed = Vec::new();
                for (surface, enter) in surfaces() {
                    state.update(cx, enter);
                    let mut json = String::new();
                    for _ in 0..6 {
                        win.update(cx, |_, w, _| {
                            activate_accesskit(w);
                            w.refresh();
                            json = w.debug_a11y_tree_json().unwrap_or_default();
                        })
                        .unwrap();
                        cx.background_executor()
                            .timer(Duration::from_millis(250))
                            .await;
                    }
                    unnamed.extend(unnamed_buttons(&surface, &json));
                }
                if unnamed.is_empty() {
                    report("ui_a11y_contracts: 0 unnamed Role::Button nodes on every surface");
                    std::process::exit(0);
                }
                report(&format!(
                    "unnamed Role::Button nodes:\n{}",
                    unnamed.join("\n")
                ));
                std::process::exit(1);
            })
            .detach();
        });
}

#[cfg(windows)]
type Enter = fn(&mut WorkbenchState, &mut gpui::Context<WorkbenchState>);

/// Agent mode (+ each right-pane lens), Editor mode, then Settings on every section.
#[cfg(windows)]
fn surfaces() -> Vec<(String, Enter)> {
    use sage_domain::chat::WorkbenchWindowMode as M;
    use sage_gpui_core::state::{RightPaneLens as L, SettingsSection as S, SurfacePage as P};
    let mut out: Vec<(String, Enter)> = vec![
        ("agent".into(), |_, _| {}),
        ("agent/changes".into(), |s, cx| {
            s.open_right_pane_lens(L::Changes, cx)
        }),
        ("agent/files".into(), |s, cx| {
            s.open_right_pane_lens(L::Files, cx)
        }),
        ("agent/artifacts".into(), |s, cx| {
            s.open_right_pane_lens(L::Artifacts, cx)
        }),
        ("editor".into(), |s, cx| s.set_window_mode(M::Editor, cx)),
        ("editor/search".into(), |s, cx| {
            s.editor_rail_tab = sage_gpui_core::state::EditorRailTab::Search;
            cx.notify();
        }),
    ];
    let sections: [(&str, Enter); 11] = [
        ("Appearance", |s, cx| {
            s.open_settings_section(S::Appearance, cx)
        }),
        ("Surface", |s, cx| s.open_settings_section(S::Surface, cx)),
        ("Shortcuts", |s, cx| {
            s.open_settings_section(S::Shortcuts, cx)
        }),
        ("Resources", |s, cx| {
            s.open_settings_section(S::Resources, cx)
        }),
        ("Data", |s, cx| s.open_settings_section(S::Data, cx)),
        ("Harnesses", |s, cx| {
            s.open_settings_section(S::Harnesses, cx)
        }),
        ("Chats", |s, cx| s.open_settings_section(S::Chats, cx)),
        ("Voice", |s, cx| s.open_settings_section(S::Voice, cx)),
        ("Browser", |s, cx| s.open_settings_section(S::Browser, cx)),
        ("Passwords", |s, cx| {
            s.open_settings_section(S::Passwords, cx)
        }),
        ("Editor", |s, cx| s.open_settings_section(S::Editor, cx)),
    ];
    out.push(("surface".into(), |s, cx| s.set_window_mode(M::Surface, cx)));
    out.push(("surface/threads".into(), |s, cx| {
        s.open_surface_page(P::Threads, cx)
    }));
    out.push(("surface/projects".into(), |s, cx| {
        s.open_surface_page(P::Projects, cx)
    }));
    out.push(("surface/recents".into(), |s, cx| {
        s.open_surface_page(P::Recents, cx)
    }));
    out.push(("agent/return".into(), |s, cx| {
        s.set_window_mode(M::Agent, cx)
    }));
    out.extend(sections.map(|(n, f)| (format!("settings/{n}"), f)));
    out
}

#[cfg(windows)]
fn unnamed_buttons(surface: &str, json: &str) -> Vec<String> {
    let tree: serde_json::Value = serde_json::from_str(json)
        .unwrap_or_else(|e| panic!("{surface}: AccessKit tree must be captured ({e})"));
    let nodes = tree["nodes"].as_object().expect("nodes");
    let buttons = nodes
        .values()
        .filter(|n| n["aria"]["role"] == "Button")
        .count();
    report(&format!(
        "{surface}: {} AccessKit nodes, {buttons} buttons",
        nodes.len()
    ));
    if buttons == 0 {
        return vec![format!(
            "{surface}: AccessKit tree has no buttons (not rendered?)"
        )];
    }
    let expected: &[(&str, &str)] = match surface {
        "agent" | "surface" => &[
            ("Button", "Add to message"),
            ("Button", "Model: "),
            ("Button", "Access: "),
        ],
        "surface/threads" => &[
            ("ListBoxOption", "Plan the release"),
            ("ListBoxOption", "New chat, not sent: Not sent yet"),
        ],
        "surface/projects" => &[("ListBoxOption", "repo")],
        "surface/recents" => &[("ListBoxOption", "Plan the release")],
        "settings/Appearance" => &[
            ("Tab", "Keyboard Shortcuts"),
            ("RadioButton", "Linear Charcoal"),
            ("Switch", "Reduce Motion"),
        ],
        _ => &[],
    };
    let is_missing = |(role, name): &&(&str, &str)| {
        !nodes.values().any(|n| {
            let label = n["aria"]["label"].as_str().unwrap_or_default();
            n["aria"]["role"] == *role && label.starts_with(name)
        })
    };
    let missing = expected
        .iter()
        .filter(is_missing)
        .map(|(role, name)| format!("{surface}: no {role} named {name:?}"));
    nodes
        .values()
        .filter(|n| n["aria"]["role"] == "Button")
        .filter(|n| {
            n["aria"]["label"]
                .as_str()
                .is_none_or(|l| l.trim().is_empty())
        })
        .map(|n| format!("{surface}: {} @ {}", n["element_id"], n["source_location"]))
        .chain(missing)
        .collect()
}

/// Test-harness output (harness = false has no libtest capture).
#[cfg(windows)]
fn report(line: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stdout(), "{line}");
}

/// Sends the UI Automation root `WM_GETOBJECT`, which activates GPUI's AccessKit adapter.
#[cfg(windows)]
fn activate_accesskit(window: &gpui::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Accessibility::UiaRootObjectId;
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_GETOBJECT};
    let RawWindowHandle::Win32(h) = HasWindowHandle::window_handle(window).unwrap().as_raw() else {
        panic!("Win32 window expected");
    };
    // SAFETY: `h.hwnd` is this live GPUI window's handle; WM_GETOBJECT only queries it.
    unsafe {
        SendMessageW(
            HWND(h.hwnd.get() as *mut _),
            WM_GETOBJECT,
            Some(WPARAM(0)),
            Some(LPARAM(UiaRootObjectId as isize)),
        );
    }
}
