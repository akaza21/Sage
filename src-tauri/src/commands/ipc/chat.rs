macro_rules! chat_commands {
    ($next:ident [$($commands:tt)*] $($rest:tt)*) => {
        $next!([$($commands)*
            crate::commands::chat::create_chat,
            crate::commands::chat::set_chat_project,
            crate::side_chat::open_side_chat,
            crate::side_chat::close_side_chat,
            crate::side_chat::get_confirm_close_side_chat,
            crate::side_chat::list_side_chats,
            crate::chat::fork::fork_chat,
            crate::native_session_import::list_native_sessions,
            crate::native_session_import::import_native_session,
            crate::native_session_import::read_imported_history,
            crate::commands::chat::move_chat,
            crate::commands::chat::pin_chat,
            crate::commands::chat::activate_chat,
            crate::commands::chat::archive::archive_chat,
            crate::commands::chat::rename_chat,
            crate::commands::chat::archive::restore_chat,
            crate::commands::chat::archive::delete_chat,
            crate::commands::chat::search::search_project_chats,
            crate::commands::chat::queue::get_project_chat_queued_prompts,
            crate::commands::chat::queue::replace_chat_queued_prompts,
            crate::commands::chat::image_artifacts::upload_chat_image,
            crate::commands::chat::image_artifacts::remove_chat_image,
            crate::commands::chat::image_artifacts::read_chat_image_thumbnail,
        ] $($rest)*)
    };
}
