use sage_core::error::AppError;
use sage_core::text::clip_utf8;

use crate::process::credential_helpers::is_auth_failure;

pub(crate) const MAX_PUBLIC_REPOSITORY_ERROR_BYTES: usize = 512;

pub(crate) const NEEDS_SIGN_IN: &str = "Git could not sign in, or this account has no access. Sign in from a terminal, for example with “git fetch”, then try again.";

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
        | AppError::ComputerDidNotAnswer(message)
        | AppError::ResourceLimit(message)
        | AppError::UnsafeRepositoryConfig(message) => message.as_str(),
        AppError::RepositoryOutsideRoot(layout) => layout.public_message(),
        AppError::GitCredentialHelper(failure) => failure.public_message(),
        AppError::Git(words) if is_auth_failure(words) => NEEDS_SIGN_IN,
        AppError::Git(words) => return bounded(&with_reason(messages.git, words)),
        AppError::Io(_) => "Git could not access the selected repository.",
        AppError::Database(_) => messages.database,
        AppError::Unsupported(_) => messages.unsupported,
        AppError::GitEffectUnknown(_) => messages.effect_unknown,
        AppError::GitTimedOut { .. } | AppError::GitContainment { .. } => {
            return error.public_message();
        }
        AppError::TaskInterrupted(_)
        | AppError::NewerProfile { .. }
        | AppError::UnknownHarness(_)
        | AppError::HarnessUnavailable(_) => messages.fallback,
    };
    bounded(message)
}

const REMOTE_IS_AHEAD: &str =
    "The remote has commits that you don't have yet. Pull or sync first, then push again.";

fn with_reason(what_failed: &str, words: &str) -> String {
    let refused = words.lines().find(|line| line.contains("rejected] "));
    let refusal = refused.and_then(|line| line.rsplit_once('(')?.1.strip_suffix(')'));
    if let Some("fetch first" | "non-fast-forward") = refusal {
        return REMOTE_IS_AHEAD.into();
    }
    let error = words.lines().find_map(|line| {
        line.strip_prefix("error: ")
            .or_else(|| line.strip_prefix("fatal: "))
    });
    let first = || {
        let mut lines = words.lines().map(str::trim);
        lines.find(|line| !line.is_empty() && !line.starts_with("hint: "))
    };
    match refusal.or(error).or_else(first) {
        Some(reason) => format!("{what_failed} Git says: {reason}"),
        None => what_failed.into(),
    }
}

pub(crate) fn failed_fetch(error: AppError) -> AppError {
    match error {
        AppError::Git(words) if !is_auth_failure(&words) => {
            AppError::InvalidRequest(with_reason("Git could not fetch from the remote.", &words))
        }
        error => error,
    }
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
    git: "Git could not complete the commit.",
    database: "Sage could not load the active Project for this Git commit.",
    unsupported: "Git commits are unavailable on this platform.",
    effect_unknown: "The Git commit outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git commit.",
};

const CREATE_BRANCH: OperationMessages = OperationMessages {
    git: "Git could not create that local branch.",
    database: "Sage could not load the active Project for this Git create branch.",
    unsupported: "Git create branch is unavailable on this platform.",
    effect_unknown: "The Git create branch outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git create branch.",
};

const SEQUENCE_ABORT: OperationMessages = OperationMessages {
    git: "Git could not abort that in-progress merge, rebase, cherry-pick, or revert.",
    database: "Sage could not load the active Project for this Git abort.",
    unsupported: "Git abort is unavailable on this platform.",
    effect_unknown: "The Git abort outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git abort.",
};

const CHECKOUT: OperationMessages = OperationMessages {
    git: "Git could not switch to that local branch.",
    database: "Sage could not load the active Project for this Git checkout.",
    unsupported: "Git checkout is unavailable on this platform.",
    effect_unknown: "The Git checkout outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git checkout.",
};

const REBASE: OperationMessages = OperationMessages {
    git: "Git could not continue the rebase.",
    database: "Sage could not load the active Project for this rebase continue.",
    unsupported: "Continue rebase is unavailable on this platform.",
    effect_unknown: "The Git rebase outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the rebase continue.",
};

const CHERRY_PICK: OperationMessages = OperationMessages {
    git: "Git could not continue the cherry-pick.",
    database: "Sage could not load the active Project for this cherry-pick continue.",
    unsupported: "Continue cherry-pick is unavailable on this platform.",
    effect_unknown: "The Git cherry-pick outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the cherry-pick continue.",
};

const REMOTE_TRANSPORT: OperationMessages = OperationMessages {
    git: "Git could not complete fetch or push for that remote.",
    database: "Sage could not load the active Project for this Git fetch or push.",
    unsupported: "Git fetch and push are unavailable on this platform.",
    effect_unknown: "The Git fetch or push outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git fetch or push.",
};

const PULL: OperationMessages = OperationMessages {
    git: "Git could not fast-forward the incoming history.",
    database: "Sage could not load the active Project for this Git pull.",
    unsupported: "Git pull is unavailable on this platform.",
    effect_unknown: "The Git pull outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the Git pull.",
};

const REVERT: OperationMessages = OperationMessages {
    git: "Git could not continue the revert.",
    database: "Sage could not load the active Project for this revert continue.",
    unsupported: "Continue revert is unavailable on this platform.",
    effect_unknown: "The Git revert outcome is uncertain. Refresh Source Control before continuing.",
    fallback: "Sage could not complete the revert continue.",
};

fn bounded(message: &str) -> String {
    clip_utf8(message, MAX_PUBLIC_REPOSITORY_ERROR_BYTES).into()
}
