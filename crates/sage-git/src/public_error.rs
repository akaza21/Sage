use sage_core::error::AppError;

pub(crate) const MAX_PUBLIC_REPOSITORY_ERROR_BYTES: usize = 512;

/// The wording one repository operation uses for each public error class.
struct OperationMessages {
    git: &'static str,
    database: &'static str,
    unsupported: &'static str,
    effect_unknown: &'static str,
    fallback: &'static str,
}

fn operation(error: &AppError, messages: &OperationMessages) -> String {
    let message = match error {
        AppError::InvalidRequest(message)
        | AppError::ResourceLimit(message)
        | AppError::UnsafeRepositoryConfig(message) => message.as_str(),
        AppError::RepositoryOutsideRoot(layout) => layout.public_message(),
        AppError::Git(_) => messages.git,
        AppError::Io(_) => "Git could not access the selected repository.",
        AppError::Database(_) => messages.database,
        AppError::Unsupported(_) => messages.unsupported,
        AppError::GitEffectUnknown(_) => messages.effect_unknown,
        AppError::GitContainment { .. } => containment(),
        AppError::MixedLineEndings
        | AppError::TaskInterrupted(_)
        | AppError::NewerProfile { .. }
        | AppError::UnknownHarness(_)
        | AppError::HarnessUnavailable(_) => messages.fallback,
    };
    bounded(message)
}

pub fn commit(error: &AppError) -> String {
    operation(error, &COMMIT)
}

pub fn create_branch(error: &AppError) -> String {
    operation(error, &CREATE_BRANCH)
}

pub fn sequence_abort(error: &AppError) -> String {
    operation(error, &SEQUENCE_ABORT)
}

pub fn rename_branch(error: &AppError) -> String {
    operation(error, &RENAME_BRANCH)
}

pub fn delete_branch(error: &AppError) -> String {
    operation(error, &DELETE_BRANCH)
}

pub fn checkout(error: &AppError) -> String {
    operation(error, &CHECKOUT)
}

pub fn rebase(error: &AppError) -> String {
    operation(error, &REBASE)
}

pub fn cherry_pick(error: &AppError) -> String {
    operation(error, &CHERRY_PICK)
}

pub fn remote_transport(error: &AppError) -> String {
    operation(error, &REMOTE_TRANSPORT)
}

pub fn pull(error: &AppError) -> String {
    operation(error, &PULL)
}

pub fn revert(error: &AppError) -> String {
    operation(error, &REVERT)
}

const COMMIT: OperationMessages = OperationMessages {
    git: "Git could not complete the commit. Refresh Source Control, resolve the repository error, and retry.",
    database: "Sage could not load the active Project for this Git commit.",
    unsupported: "Git commits are unavailable on this platform.",
    effect_unknown: "The Git commit outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git commit.",
};

const CREATE_BRANCH: OperationMessages = OperationMessages {
    git: "Git could not create that local branch. Refresh Source Control, resolve the repository error, and retry.",
    database: "Sage could not load the active Project for this Git create branch.",
    unsupported: "Git create branch is unavailable on this platform.",
    effect_unknown: "The Git create branch outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git create branch.",
};

const SEQUENCE_ABORT: OperationMessages = OperationMessages {
    git: "Git could not abort that in-progress merge, rebase, cherry-pick, or revert. Refresh Source Control, resolve the repository error, and retry.",
    database: "Sage could not load the active Project for this Git abort.",
    unsupported: "Git abort is unavailable on this platform.",
    effect_unknown: "The Git abort outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git abort.",
};

const RENAME_BRANCH: OperationMessages = OperationMessages {
    git: "Git could not rename that local branch. Refresh Source Control, resolve the repository error, and retry.",
    database: "Sage could not load the active Project for this Git rename branch.",
    unsupported: "Git rename branch is unavailable on this platform.",
    effect_unknown: "The Git rename branch outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git rename branch.",
};

const DELETE_BRANCH: OperationMessages = OperationMessages {
    git: "Git could not delete that local branch. Refresh Source Control, resolve the repository error, and retry.",
    database: "Sage could not load the active Project for this Git delete branch.",
    unsupported: "Git delete branch is unavailable on this platform.",
    effect_unknown: "The Git delete branch outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git delete branch.",
};

const CHECKOUT: OperationMessages = OperationMessages {
    git: "Git could not switch to that local branch. Refresh Source Control, resolve the repository error, and retry.",
    database: "Sage could not load the active Project for this Git checkout.",
    unsupported: "Git checkout is unavailable on this platform.",
    effect_unknown: "The Git checkout outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git checkout.",
};

const REBASE: OperationMessages = OperationMessages {
    git: "Git could not continue the rebase. Refresh Source Control, resolve remaining conflicts, and retry.",
    database: "Sage could not load the active Project for this rebase continue.",
    unsupported: "Continue rebase is unavailable on this platform.",
    effect_unknown: "The Git rebase outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the rebase continue.",
};

const CHERRY_PICK: OperationMessages = OperationMessages {
    git: "Git could not continue the cherry-pick. Refresh Source Control, resolve remaining conflicts, and retry.",
    database: "Sage could not load the active Project for this cherry-pick continue.",
    unsupported: "Continue cherry-pick is unavailable on this platform.",
    effect_unknown: "The Git cherry-pick outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the cherry-pick continue.",
};

const REMOTE_TRANSPORT: OperationMessages = OperationMessages {
    git: "Git could not complete fetch or push for that remote. Refresh Source Control, resolve the repository error, and retry.",
    database: "Sage could not load the active Project for this Git fetch or push.",
    unsupported: "Git fetch and push are unavailable on this platform.",
    effect_unknown: "The Git fetch or push outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git fetch or push.",
};

const PULL: OperationMessages = OperationMessages {
    git: "Git could not fast-forward the incoming history. Refresh Source Control, resolve authentication, network, or conflict errors, and retry.",
    database: "Sage could not load the active Project for this Git pull.",
    unsupported: "Git pull is unavailable on this platform.",
    effect_unknown: "The Git pull outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git pull.",
};

const REVERT: OperationMessages = OperationMessages {
    git: "Git could not continue the revert. Refresh Source Control, resolve remaining conflicts, and retry.",
    database: "Sage could not load the active Project for this revert continue.",
    unsupported: "Continue revert is unavailable on this platform.",
    effect_unknown: "The Git revert outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the revert continue.",
};

pub(crate) fn projection(error: &AppError) -> String {
    let message = match error {
        AppError::UnsafeRepositoryConfig(message) => message.as_str(),
        AppError::RepositoryOutsideRoot(layout) => layout.public_message(),
        AppError::InvalidRequest(_) => {
            "Repository status is unavailable because the selected root changed or is no longer valid."
        }
        AppError::ResourceLimit(_) => {
            "Repository status exceeded its bounded safety limit. Refresh Source Control after reducing the repository change set."
        }
        AppError::Git(_) => {
            "Git could not produce the bounded repository projection. Refresh Source Control after resolving the repository state."
        }
        AppError::Io(_) => "Repository status could not access the selected root.",
        AppError::Database(_) => "Repository status could not load the active Project.",
        AppError::Unsupported(_) => "Repository status is unavailable on this platform.",
        AppError::GitEffectUnknown(_) => {
            "Repository status is unavailable while a Git outcome remains uncertain. Refresh Source Control."
        }
        AppError::GitContainment { .. } => containment(),
        AppError::MixedLineEndings
        | AppError::TaskInterrupted(_)
        | AppError::NewerProfile { .. }
        | AppError::UnknownHarness(_)
        | AppError::HarnessUnavailable(_) => "Repository status is unavailable.",
    };
    bounded(message)
}

pub(crate) fn projection_task() -> String {
    "Repository status task did not complete. Refresh Source Control.".into()
}

pub fn containment() -> &'static str {
    "A prior Git process has not finished exiting. Wait for Source Control recovery before retrying."
}

fn bounded(message: &str) -> String {
    if message.len() <= MAX_PUBLIC_REPOSITORY_ERROR_BYTES {
        return message.into();
    }
    let mut boundary = MAX_PUBLIC_REPOSITORY_ERROR_BYTES;
    while !message.is_char_boundary(boundary) {
        boundary -= 1;
    }
    message[..boundary].into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_platform_diagnostics_never_cross_the_public_git_boundary() {
        let native = AppError::Unsupported(
            r"unsupported native operation at C:\private\workspace\.git".into(),
        );

        for message in [
            commit(&native),
            checkout(&native),
            create_branch(&native),
            delete_branch(&native),
            rename_branch(&native),
            sequence_abort(&native),
            rebase(&native),
            cherry_pick(&native),
            revert(&native),
            remote_transport(&native),
            pull(&native),
            projection(&native),
        ] {
            assert!(message.len() <= MAX_PUBLIC_REPOSITORY_ERROR_BYTES);
            assert!(!message.contains("C:\\private"));
            assert!(!message.contains(".git"));
        }
    }

    #[test]
    fn git_remote_transport_errors_never_include_urls() {
        let leaked = AppError::Git(
            "fatal: could not read from remote https://secret.example/repo.git".into(),
        );
        let message = remote_transport(&leaked);
        assert!(!message.contains("secret.example"));
        assert!(!message.contains("http"));
        assert!(!message.contains(".git"));
    }

    #[test]
    fn git_pull_errors_never_include_urls() {
        let leaked = AppError::Git(
            "fatal: could not read from remote https://secret.example/repo.git".into(),
        );
        let message = pull(&leaked);
        assert!(!message.contains("secret.example"));
        assert!(!message.contains("http"));
        assert!(!message.contains(".git"));
    }
}
