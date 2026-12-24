//! Copies a repository into a new folder. The folder is Sage's own until the end, so it is
//! removed again when the clone fails or is cancelled.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use sage_core::error::{AppError, AppResult};
use sage_workspace::Workspace;

use crate::{
    GitProcessPolicy, budget, ensure_success,
    process::{self, CloneProgress, credential_helpers::is_auth_failure},
    public_error::NEEDS_SIGN_IN,
    workspace::{run_git, run_git_with_policy},
};

const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const FORBIDDEN_IN_NAMES: &str = "\\/:*?\"<>|";

struct NewFolder {
    path: PathBuf,
    is_finished: bool,
}

impl NewFolder {
    fn create(path: PathBuf) -> AppResult<Self> {
        std::fs::create_dir(&path).map_err(|error| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            AppError::InvalidRequest(if error.kind() == std::io::ErrorKind::AlreadyExists {
                format!("“{name}” already exists there. Choose another folder.")
            } else {
                format!("“{name}” could not be created there: {error}")
            })
        })?;
        Ok(Self {
            path,
            is_finished: false,
        })
    }
}

impl Drop for NewFolder {
    fn drop(&mut self) {
        if !self.is_finished {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// The folder name Git itself would choose for `address`.
pub fn repository_name(address: &str) -> AppResult<&str> {
    let refuse = |why: &str| Err(AppError::InvalidRequest(why.into()));
    let (host, is_url) = match address.split_once("://") {
        Some(("https" | "http" | "ssh" | "git" | "file", rest)) => {
            (rest.split('/').next().unwrap_or_default(), true)
        }
        Some(_) => return refuse("Use an https, ssh or git address."),
        None => ("", false),
    };
    if host
        .rsplit_once('@')
        .is_some_and(|(user, _)| user.contains(':'))
    {
        return refuse(
            "Remove the password from the address. Git asks for it or takes it from its own store.",
        );
    }
    let is_ssh = !is_url
        && address
            .split_once(':')
            .is_some_and(|(host, path)| host.contains('@') && !path.is_empty());
    if !is_url && !is_ssh && !Path::new(address).is_absolute() {
        return refuse("Type the address of a Git repository.");
    }
    let address = address.trim_end_matches(['/', '\\']);
    let address = address.strip_suffix(".git").unwrap_or(address);
    let address = address.trim_end_matches(['/', '\\']);
    let name = address.rsplit(['/', '\\', ':']).next().unwrap_or_default();
    if name.is_empty()
        || address.ends_with(&format!("//{host}")) && is_url
        || name.starts_with('.')
        || name.ends_with([' ', '.'])
        || name.contains(|c: char| c.is_control() || FORBIDDEN_IN_NAMES.contains(c))
    {
        return refuse("This address has no repository name at its end.");
    }
    Ok(name)
}

pub async fn clone_repository(
    address: &str,
    parent: &Path,
    cancelled: Arc<AtomicBool>,
    progress: impl Fn(&str) + Send + Sync + 'static,
) -> AppResult<PathBuf> {
    let mut folder = NewFolder::create(parent.canonicalize()?.join(repository_name(address)?))?;
    let progress: CloneProgress = Arc::new(progress);
    let cloned = process::cancellable(
        Arc::clone(&cancelled),
        fill(address, &folder.path, progress),
    )
    .await;
    let failure = if cancelled.load(Ordering::Acquire) {
        AppError::InvalidRequest("Cloning was cancelled.".into())
    } else if let Err(error) = cloned {
        error
    } else {
        folder.is_finished = true;
        return Ok(folder.path.clone());
    };
    let path = folder.path.clone();
    drop(folder);
    if path.exists() {
        let left = path.display();
        return Err(AppError::InvalidRequest(format!(
            "{failure} The unfinished folder {left} could not be removed."
        )));
    }
    Err(failure)
}

async fn fill(address: &str, folder: &Path, progress: CloneProgress) -> AppResult<()> {
    let files = Arc::clone(&progress);
    let arguments = [
        "clone",
        "-q",
        "--progress",
        "--no-checkout",
        "--",
        address,
        ".",
    ];
    let cloned = process::run_in_new_folder(folder, &arguments, MAX_OUTPUT_BYTES, progress).await?;
    if !cloned.succeeded() && is_auth_failure(&String::from_utf8_lossy(&cloned.stderr)) {
        return Err(match cloned.credential_discovery_failure {
            Some(failure) => AppError::GitCredentialHelper(failure),
            None => AppError::InvalidRequest(NEEDS_SIGN_IN.into()),
        });
    }
    ensure_success(&cloned)?;
    files("Writing files");
    let workspace = Workspace::open("", "", folder)?;
    let head = ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"];
    if !run_git(&workspace, &head, 128).await?.succeeded() {
        return Ok(());
    }
    let policy = GitProcessPolicy::mutation(budget::CLONE);
    let reset = ["reset", "--hard", "--quiet"];
    ensure_success(&run_git_with_policy(&workspace, &reset, MAX_OUTPUT_BYTES, policy).await?)
}
