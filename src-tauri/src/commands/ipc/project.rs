macro_rules! project_commands {
    ($next:ident [$($commands:tt)*] $($rest:tt)*) => {
        $next!([$($commands)*
            crate::commands::project::workspace::notify::watch_workspace_notify,
            crate::commands::project::workspace::notify::unwatch_workspace_notify,
            crate::commands::project::create::pick_project_source_folder,
            crate::commands::project::create::create_project,
            crate::commands::project::add_project_root_from_picker,
            crate::commands::project::ensure_local_project,
            crate::commands::project::persist_project_layout,
            crate::commands::project::persist_project_layout_and_close,
            crate::commands::project::trace_close_stage,
            crate::commands::project::switch_project,
            crate::commands::project::workspace::search::search_workspace,
            crate::commands::project::workspace::search::cancel_workspace_search,
            crate::commands::project::workspace::replace::preview_workspace_replace,
            crate::commands::project::workspace::replace::apply_workspace_replace,
            crate::commands::project::workspace::replace::replace_workspace_text,
            crate::commands::project::workspace::quick_open::quick_open_query,
            crate::commands::project::app_preview::discover_preview_targets,
            crate::commands::project::app_preview::get_preview_health,
            crate::commands::project::app_preview::start_preview_target,
            crate::commands::project::app_preview::stop_preview_target,
        ] $($rest)*)
    };
}
