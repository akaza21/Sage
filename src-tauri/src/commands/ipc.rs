#[macro_use]
mod acp;
#[macro_use]
mod app;
#[macro_use]
mod browser;
#[macro_use]
mod chat;
#[macro_use]
mod editor;
#[macro_use]
mod git;
#[macro_use]
mod project;
#[macro_use]
mod settings;

use tauri::Manager;

macro_rules! handler {
    ([$($commands:tt)*]) => {
        tauri::generate_handler![$($commands)*]
    };
    ([$($commands:tt)*] $area:ident $($rest:ident)*) => {
        $area!(handler [$($commands)*] $($rest)*)
    };
}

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
        app_commands acp_commands browser_commands chat_commands
        editor_commands git_commands project_commands settings_commands
    );
    handle(invoke)
}
