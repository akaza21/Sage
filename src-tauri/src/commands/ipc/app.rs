macro_rules! app_commands {
    ($next:ident [$($commands:tt)*] $($rest:tt)*) => {
        $next!([$($commands)*
            #[cfg(windows)]
            crate::window::frame::set_window_caption_controls,
            crate::user_terminal::ipc::terminal_create,
            crate::user_terminal::ipc::terminal_write,
            crate::user_terminal::ipc::terminal_resize,
            crate::user_terminal::ipc::terminal_read,
            crate::user_terminal::ipc::terminal_close,
            crate::launch_trace::mark_frontend_launch_milestone,
            crate::app_log::record_loading_trace,
            crate::notifications::get_notification_preference,
            crate::notifications::set_notification_preference,
            crate::notifications::begin_notification_visibility,
            crate::notifications::report_notification_visibility,
            crate::notifications::take_notification_chat,
            crate::voice_input::get_voice_status,
            crate::voice_input::list_voice_input_devices,
            crate::voice_input::start_voice_mic_test,
            crate::voice_input::stop_voice_mic_test,
            crate::voice_input::start_voice_model_download,
            crate::voice_input::cancel_voice_model_download,
            crate::voice_input::delete_voice_model,
            crate::voice_input::unload_voice_worker,
            crate::voice_input::start_voice_input,
            crate::voice_input::seal_voice_utterance,
            crate::voice_input::stop_voice_input,
            crate::voice_input::write_voice_clipboard_fallback,
            crate::voice_input::read_terminal_clipboard_text,
        ] $($rest)*)
    };
}
