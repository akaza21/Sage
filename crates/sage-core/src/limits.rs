macro_rules! limits {
    ($name:ident, $table:ident { $($field:ident: $kind:ty = $value:expr,)+ }) => {
        #[derive(Debug, Clone, Copy)]
        pub struct $name {
            $(pub $field: $kind,)+
        }

        pub const $table: $name = $name {
            $($field: $value,)+
        };
    };
}

pub mod preview;
pub use preview::{PACKAGE_MANIFEST_BYTES, PACKAGE_SCRIPT_BYTES};
mod browser;
pub use browser::{BROWSER_LIMITS, BrowserLimits};
mod egress;
mod images;
mod invariants;
pub mod prompt_files;
pub use egress::*;
pub use images::*;

pub const RETAINED_TOOL_OUTPUT_LINES: usize = 200;
pub const DIFF_SIDE_BYTES_MAX: usize = 262_144;
pub const DIFFS_PER_TURN: i64 = 128;
pub const COMMAND_RESOURCE_LIMIT: usize = 64;
pub const MAX_REWIND_FILES: usize = 1_000;
pub const ATTACHED_CONTEXT_LIMIT: usize = 8;
pub const ATTACHED_CONTEXT_NOTE_BYTES: usize = 4 * 1024;
pub const SESSION_CONFIG_CHOICES_PER_SESSION: usize = 129;
pub const SESSION_CONFIG_CHOICE_BYTES: usize = 8_192;
pub const COMMAND_OUTPUT_REDACTION_BYTES: usize = "[redacted]".len();

limits! {
    Limits, LIMITS {
        wire: WireLimits = WIRE_LIMITS,
        codex: CodexLimits = CODEX_LIMITS,
        queues: QueueLimits = QUEUE_LIMITS,
        process: ProcessLimits = PROCESS_LIMITS,
        deadlines_ms: DeadlineLimits = DEADLINE_LIMITS,
        durable: DurableLimits = DURABLE_LIMITS,
        native_thread_projection: NativeThreadLimits = NATIVE_THREAD_LIMITS,
        migration: MigrationLimits = MIGRATION_LIMITS,
    }
}

limits! {
    WireLimits, WIRE_LIMITS {
        frame_bytes: u64 = 1_048_576,
        json_depth: u64 = 32,
        json_nodes: u64 = 16_384,
        object_members: u64 = 256,
        array_entries: u64 = 512,
        decoded_key_bytes: u64 = 256,
        method_bytes: u64 = 128,
        numeric_token_bytes: u64 = 64,
        external_id_bytes: u64 = 512,
        page_cursor_bytes: u64 = 512,
        metadata_bytes: u64 = 65_536,
        absolute_path_bytes_native_only: u64 = 32_768,
        relative_path_bytes_native_only: u64 = 16_384,
        capability_metadata_bytes: u64 = 65_536,
        models_or_config_entries: u64 = 128,
        models_or_config_bytes: u64 = 131_072,
        normalized_item_bytes: u64 = 262_144,
        retained_tool_output_bytes: u64 = 65_536,
        permission_payload_bytes: u64 = 65_536,
        error_bytes: u64 = 8_192,
        items_per_turn: u64 = 2_048,
        item_bytes_per_turn: u64 = 8_388_608,
    }
}

limits! {
    CodexLimits, CODEX_LIMITS {
        model_catalog_pages: u64 = 4,
        reasoning_efforts_per_model: u64 = 32,
    }
}

limits! {
    QueueLimits, QUEUE_LIMITS {
        driver_data_messages: u64 = 256,
        driver_data_bytes: u64 = 2_097_152,
        driver_control_messages: u64 = 8,
        driver_control_bytes: u64 = 262_144,
        egress_frames: u64 = 64,
        egress_bytes: u64 = 2_097_152,
        egress_control_frames_inside_total: u64 = 8,
        egress_control_bytes_inside_total: u64 = 262_144,
        journal_batches: u64 = 128,
        journal_bytes: u64 = 4_194_304,
        journal_control_batches_inside_total: u64 = 8,
        journal_control_bytes_inside_total: u64 = 262_144,
        journal_facts_per_transaction: u64 = 128,
        journal_bytes_per_transaction: u64 = 4_194_304,
        outstanding_rpc_per_session: u64 = 16,
        server_requests_per_session: u64 = 32,
        server_requests_global: u64 = 128,
        runtime_tasks_per_session: u64 = 16,
    }
}

limits! {
    ProcessLimits, PROCESS_LIMITS {
        arguments: u64 = 32,
        argument_bytes_each: u64 = 8_192,
        argument_bytes_total: u64 = 32_768,
        environment_entries: u64 = 1_024,
        environment_key_bytes: u64 = 256,
        environment_value_bytes: u64 = 32_767,
        environment_bytes_total: u64 = 1_048_576,
        descendants_per_tree: u64 = 128,
        descendants_global: u64 = 1_024,
        windows_job_active_process_limit: u64 = 129,
        stderr_ring_bytes: u64 = 262_144,
        stderr_line_bytes: u64 = 16_384,
        operational_live_trees: u64 = 8,
    }
}

limits! {
    DeadlineLimits, DEADLINE_LIMITS {
        spawn: u64 = 10_000,
        initialize: u64 = 30_000,
        ordinary_rpc: u64 = 30_000,
        cancel_dispatch: u64 = 100,
        explicit_close: u64 = 5_000,
        tree_termination: u64 = 5_000,
        wal_convergence: u64 = 5_000,
    }
}

limits! {
    DurableLimits, DURABLE_LIMITS {
        chats_per_project: u64 = 512,
        chats_global: u64 = 4_096,
        sessions_per_chat: u64 = 128,
        sessions_per_project: u64 = 2_048,
        sessions_global: u64 = 16_384,
        turns_per_session: u64 = 5_000,
        turns_per_project: u64 = 32_768,
        turns_global: u64 = 131_072,
        requests_per_session: u64 = 2_048,
        requests_global: u64 = 16_384,
        request_bytes_global: u64 = 16_777_216,
        items_per_session: u64 = 25_000,
        items_global: u64 = 250_000,
        item_bytes_per_session: u64 = 67_108_864,
        item_bytes_global: u64 = 268_435_456,
        facts_per_session: u64 = 200_000,
        facts_global: u64 = 2_000_000,
        fact_bytes_each: u64 = 8_192,
        fact_bytes_global: u64 = 268_435_456,
        shared_payload_bytes_global: u64 = 1_073_741_824,
        history_page_turns: u64 = 20,
        history_page_items: u64 = 256,
        history_page_bytes: u64 = 2_097_152,
    }
}

limits! {
    NativeThreadLimits, NATIVE_THREAD_LIMITS {
        observed_depth: u64 = 4,
        activity_groups_per_turn: u64 = 128,
        activity_nodes_per_page: u64 = 128,
    }
}

limits! {
    MigrationLimits, MIGRATION_LIMITS {
        live_sqlite_bytes: u64 = 1_073_741_824,
        wal_checkpoint_target_bytes: u64 = 16_777_216,
        wal_hard_stop_bytes: u64 = 33_554_432,
    }
}
