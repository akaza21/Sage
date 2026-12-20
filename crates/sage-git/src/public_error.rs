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
        AppError::Git(raw) if raw.contains("[host credential helper not admitted]") => {
            "Your configured Git credential helper is not admitted by Sage (supported: manager, osxkeychain, libsecret, gnome-keyring, wincred, cache). Use the terminal for Git here."
        }
        AppError::Git(raw) if raw.contains("[host credential helper discovery failed:") => {
            "Host credential helper discovery failed; Git could not authenticate with the remote. Check your Git config or use the terminal."
        }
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
