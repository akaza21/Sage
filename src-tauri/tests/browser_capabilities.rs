use std::fs;

#[path = "../build_command_list.rs"]
mod build_command_list;

#[test]
fn browser_webviews_receive_no_tauri_capability() {
    let capabilities = concat!(env!("CARGO_MANIFEST_DIR"), "/capabilities");
    let mut found = false;
    let mut directories = vec![capabilities.into()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
                continue;
            }
            if path.extension().and_then(|value| value.to_str()) != Some("json") {
                continue;
            }
            found = true;
            let value: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert!(
                value.get("remote").is_none(),
                "{} grants remote origins",
                path.display()
            );
            assert!(
                value.get("windows").is_none(),
                "{} grants a whole window",
                path.display()
            );
            let labels = value["webviews"]
                .as_array()
                .expect("explicit webview scope");
            assert!(!labels.is_empty());
            for label in labels {
                let label = label.as_str().unwrap();
                assert_eq!(
                    label,
                    "main",
                    "{} grants an untrusted webview",
                    path.display()
                );
            }
        }
    }
    assert!(found);
}

#[test]
fn every_browser_command_is_registered_once_behind_the_main_invoke_guard() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let body = build_command_list::handler_bodies(manifest_dir).unwrap();
    let commands: Vec<_> = body
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .collect();
    let expected = [
        "crate::browser::lifecycle::browser_open",
        "crate::browser::lifecycle::browser_close",
        "crate::browser::clear_data::browser_clear_data",
        "crate::browser::bounds::browser_set_bounds",
        "crate::browser::page_controls::browser_hide",
        "crate::browser::downloads::browser_downloads",
        "crate::browser::downloads::browser_cancel_download",
        "crate::browser::navigation::browser_status",
        "crate::browser::state_query::browser_live_tabs",
        "crate::browser::state_query::browser_history",
        "crate::browser::browsing_history::commands::browser_history_page",
        "crate::browser::browsing_history::commands::browser_history_highlights",
        "crate::browser::browsing_history::commands::browser_history_remove",
        "crate::browser::state_query::browser_suggested_sites",
        "crate::browser::page_controls::browser_navigate",
        "crate::browser::navigation::control::browser_control",
        "crate::browser::page_controls::browser_zoom",
        "crate::browser::device::browser_set_device",
        "crate::browser::page_controls::browser_open_external",
        "crate::browser::page_controls::browser_find",
        "crate::browser::page_controls::browser_print",
        "crate::browser::passwords::commands::browser_passwords",
        "crate::browser::passwords::commands::browser_passwords_import_csv",
        "crate::browser::passwords::commands::browser_passwords_cancel_import",
        "crate::browser::passwords::commands::browser_passwords_delete_imported_file",
        "crate::browser::passwords::commands::browser_passwords_update",
        "crate::browser::passwords::commands::browser_passwords_delete",
        "crate::browser::passwords::commands::browser_passwords_delete_all",
        "crate::browser::passwords::commands::browser_passwords_reveal",
        "crate::browser::passwords::commands::browser_passwords_copy",
        "crate::commands::settings::browser_preferences::browser_preferences",
        "crate::commands::settings::browser_preferences::browser_set_preferences",
        "crate::commands::settings::browser_developer::browser_developer_mode",
        "crate::commands::settings::browser_developer::browser_set_developer_mode",
        "crate::commands::settings::browser_download_folder::browser_download_folder",
        "crate::commands::settings::browser_download_folder::browser_choose_download_folder",
        "crate::commands::settings::browser_download_folder::browser_reset_download_folder",
        "crate::browser::site_permissions::commands::browser_permission_status",
        "crate::browser::site_permissions::commands::browser_permission_resolve",
        "crate::browser::site_permissions::commands::browser_site_settings",
        "crate::browser::site_permissions::commands::browser_site_setting_set",
        "crate::browser::site_permissions::commands::browser_permission_reset",
        "crate::browser::site_permissions::commands::browser_site_settings_reset_all",
        "crate::browser::site_permissions::commands::browser_site_reload_tabs",
        "crate::acp::browser::attachment::commands::attach_browser_tab",
        "crate::acp::browser::attachment::commands::detach_browser_tab",
        "crate::acp::browser::attachment::commands::stop_browser_tab",
        "crate::acp::browser::attachment::commands::browser_attachment_status",
    ];
    for command in expected {
        assert_eq!(
            commands.iter().filter(|entry| **entry == command).count(),
            1,
            "{command}"
        );
    }
    let source = fs::read_to_string(manifest_dir.join("src/commands/ipc.rs")).unwrap();
    for area in fs::read_dir(manifest_dir.join("src/commands/ipc")).unwrap() {
        let area = area.unwrap().path();
        let stem = area.file_stem().unwrap().to_str().unwrap();
        assert!(source.contains(&format!(" {stem}_commands")), "{stem}");
    }
    let guarded_registration = r#"
        pub(crate) fn handle_main_invoke(invoke: tauri::ipc::Invoke) -> bool {
            let webview = invoke.message.webview_ref();
            let admitted = webview.url().is_ok_and(|url| {
                crate::browser::ipc_guard::admits_main_invoke(
                    webview.label(),
                    &url,
                    webview.app_handle().config().build.dev_url.as_ref(),
                )
            });
            if !admitted {
                invoke
                    .resolver
                    .reject("Sage commands are available only to the main app webview");
                return true;
            }
            let handle: fn(tauri::ipc::Invoke) -> bool = handler!([]
    "#;
    assert!(
        source
            .split_whitespace()
            .collect::<String>()
            .contains(&guarded_registration.split_whitespace().collect::<String>())
    );
    assert!(
        source.contains(".reject(\"Sage commands are available only to the main app webview\")")
    );
}
