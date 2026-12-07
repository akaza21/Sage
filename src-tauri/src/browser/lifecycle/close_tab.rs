use super::*;

pub(crate) async fn close_browser_tab(
    app: &AppHandle,
    state: &BrowserState,
    tab_id: String,
) -> Result<(), String> {
    let webview = {
        let mut tabs = state.tabs.lock().map_err(|error| error.to_string())?;
        if let Some(handle) = tabs.entries.get(&tab_id).map(|tab| tab.handle.clone()) {
            Some(handle)
        } else if tabs.hibernated.remove(&tab_id).is_some() {
            tabs.hibernating.remove(&tab_id);
            None
        } else {
            return Err("browser tab unavailable".into());
        }
    };
    let Some(webview) = webview else {
        if let Ok(mut popups) = state.popups.lock() {
            popups.forget_child(&tab_id);
        }
        if state.pinned_apps.unbind_tab(&tab_id).is_some() {
            let _ = app.emit_to("main", "browser:pinned-apps-changed", ());
        }
        finish_browser_tab_close(&state.downloads, &state.permissions, &tab_id, |id| {
            app.state::<crate::state::AppState>()
                .acp
                .revoke_browser_tab(id);
        });
        let _ = app.emit_to("main", "browser:tab-closed", &tab_id);
        return Ok(());
    };
    crate::browser::annotate::leave(app, &tab_id, crate::browser::annotate::Exit::Closed);
    let children = state
        .popups
        .lock()
        .map_err(|error| error.to_string())?
        .take_for_opener(&tab_id);
    for (intent_id, child_id) in children {
        Box::pin(popups::cleanup::close_popup(
            app, state, intent_id, &child_id,
        ))
        .await
        .map_err(|error| format!("popup native close is unresolved: {error}"))?;
    }
    let pending_permissions = state
        .permissions
        .lock()
        .map_err(|error| error.to_string())?
        .cancel_tab(&tab_id);
    #[cfg(windows)]
    site_permissions::cancel_tab_native(&webview, pending_permissions).await?;
    #[cfg(not(windows))]
    let _ = (webview, pending_permissions);
    close_with_unlocked(&state.tabs, &tab_id, |webview| {
        let closing_tab_id = tab_id.clone();
        async move {
            #[cfg(windows)]
            devtools::detach(&webview).map_err(|error| format!("{error:?}"))?;
            if let Err(error) = sage_browser::downloads::cancel_tab_after_native(
                &state.downloads,
                &closing_tab_id,
                |ids| {
                    #[cfg(windows)]
                    downloads::cancel_native(&webview, ids)?;
                    #[cfg(not(windows))]
                    let _ = ids;
                    Ok::<(), String>(())
                },
            ) {
                tracing::warn!(
                    "browser native download cancellation failed during tab close: {error}"
                );
                if let Ok(registry) = state.downloads.lock() {
                    let _ = app.emit_to(
                        "main",
                        "browser:downloads",
                        serde_json::json!({
                            "tabId": closing_tab_id,
                            "downloads": registry.views(&closing_tab_id),
                        }),
                    );
                }
            }
            close_webview_on_main_thread(app, &state.tabs, webview, true).await
        }
    })
    .await?;
    state
        .popups
        .lock()
        .map_err(|error| error.to_string())?
        .forget_child(&tab_id);
    Ok(())
}
