macro_rules! git_commands {
    ($next:ident [$($commands:tt)*] $($rest:tt)*) => {
        $next!([$($commands)*
            crate::commands::editor::resource::get_repository_status,
            crate::commands::git::change_stamp::get_repository_change_stamp,
            crate::commands::editor::resource::get_file_diff,
            crate::commands::git::git_base::get_file_git_base,
            crate::commands::git::refs::discover_project_repositories,
            crate::commands::git::refs::resolve_resource_repository,
            crate::commands::git::refs::get_repository_ref_status,
            crate::commands::git::refs::get_repository_ref_file_diff,
            crate::commands::git::mutation::mutate_git_file,
            crate::commands::git::batch::stage_git_paths,
            crate::commands::git::batch::unstage_git_paths,
            crate::commands::git::batch::discard_git_paths,
            crate::commands::git::commit::commit_git_repository,
            crate::commands::git::checkout::checkout_git_local_branch,
            crate::commands::git::branch_create::create_git_local_branch,
            crate::commands::git::branch_delete::delete_git_local_branch,
            crate::commands::git::branch_rename::rename_git_local_branch,
            crate::commands::git::sequence_abort::abort_git_in_progress,
            crate::commands::git::cherry_pick::continue_git_cherry_pick,
            crate::commands::git::rebase::continue_git_rebase,
            crate::commands::git::revert::continue_git_revert,
            crate::commands::git::remote_transport::fetch_git_remote,
            crate::commands::git::remote_transport::push_git_remote,
            crate::commands::git::pull::pull_git_repository,
        ] $($rest)*)
    };
}
