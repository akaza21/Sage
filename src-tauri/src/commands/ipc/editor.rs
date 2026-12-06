macro_rules! editor_commands {
    ($next:ident [$($commands:tt)*] $($rest:tt)*) => {
        $next!([$($commands)*
            crate::commands::editor::resource::get_bootstrap_snapshot,
            crate::editor_runtime::watch::watch_editor_document,
            crate::editor_runtime::watch::unwatch_editor_document,
            crate::commands::editor::resource::list_directory,
            crate::commands::editor::resource::read_text_file,
            crate::commands::editor::resource::image_preview::read_workspace_image_preview,
            crate::commands::editor::resource::open_editor_document,
            crate::commands::editor::resource::snapshot_editor_buffer,
            crate::commands::editor::resource::rebase_editor_buffer,
            crate::commands::editor::resource::save_editor_document,
            crate::commands::editor::resource::discard_editor_buffer,
            crate::commands::editor::file_create::create_project_file,
            crate::commands::editor::file_create::create_project_folder,
            crate::commands::editor::file_rename::rename_project_file,
            crate::commands::editor::file_rename::rename_project_folder,
            crate::commands::editor::resource_trash::trash_project_resource,
        ] $($rest)*)
    };
}
