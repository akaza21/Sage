//! Host-aware pull-request URL parsing, `owner`/`repo` validation and Git
//! remote identity parsing. Everything that reaches a `gh` argv is validated
//! here first.

/// GitHub's own host; every other host needs `gh auth status --hostname`.
pub const GITHUB_HOST: &str = "github.com";
const MAX_SLUG_BYTES: usize = 100;
const MAX_HOST_BYTES: usize = 253;
/// Forges that are known not to be GitHub: no `gh` process is ever started for them.
const KNOWN_NON_GITHUB_HOSTS: &[&str] = &[
    "gitlab.com",
    "bitbucket.org",
    "codeberg.org",
    "dev.azure.com",
    "ssh.dev.azure.com",
    "vs-ssh.visualstudio.com",
    "sr.ht",
    "git.sr.ht",
];

/// One pull request on one forge host.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PrKey {
    pub host: String,
    pub owner: String,
    pub repo: String,
    pub number: u64,
}

impl PrKey {
    /// `owner/repo`, the form the store and the UI use.
    pub fn repo_slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    pub fn url(&self) -> String {
        format!(
            "https://{}/{}/{}/pull/{}",
            self.host, self.owner, self.repo, self.number
        )
    }

    /// Rebuilds a key from a stored `host` + `owner/repo` + number, validating again.
    pub fn from_parts(host: &str, repo_slug: &str, number: u64) -> Option<Self> {
        let (owner, repo) = repo_slug.split_once('/')?;
        let host = host.to_ascii_lowercase();
        (number > 0 && is_valid_host(&host) && is_valid_slug(owner) && is_valid_slug(repo)).then(
            || Self {
                host,
                owner: owner.to_owned(),
                repo: repo.to_owned(),
                number,
            },
        )
    }
}

/// A Git remote's forge identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RemoteIdentity {
    pub host: String,
    pub owner: String,
    pub repo: String,
}

/// `^[A-Za-z0-9._-]{1,100}$`, excluding the `.`/`..` path segments.
pub fn is_valid_slug(segment: &str) -> bool {
    (1..=MAX_SLUG_BYTES).contains(&segment.len())
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// A lowercase DNS host name with at least one dot and no port.
pub fn is_valid_host(host: &str) -> bool {
    (1..=MAX_HOST_BYTES).contains(&host.len())
        && host.contains('.')
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// True for hosts that are definitely not GitHub or GitHub Enterprise.
pub fn is_known_non_github_host(host: &str) -> bool {
    KNOWN_NON_GITHUB_HOSTS.contains(&host)
}

/// `https://<host>/<owner>/<repo>/pull/<n>` with any trailing path, query or fragment.
pub fn parse_pr_url(raw: &str) -> Option<PrKey> {
    let trimmed = raw
        .trim()
        .trim_end_matches(['.', ',', ')', ']', ';', '"', '\'', '>']);
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))?;
    let mut parts = rest.split('/');
    let host = parts.next()?.to_ascii_lowercase();
    let owner = parts.next()?;
    let repo = parts.next()?;
    if parts.next()? != "pull" {
        return None;
    }
    let number: u64 = parts.next()?.split(['?', '#']).next()?.parse().ok()?;
    let host = host.strip_prefix("www.").unwrap_or(&host).to_owned();
    if is_known_non_github_host(&host) {
        return None;
    }
    PrKey::from_parts(&host, &format!("{owner}/{repo}"), number)
}

/// `https://H/o/r(.git)`, `git@H:o/r(.git)` and `ssh://git@H(:port)/o/r(.git)`.
pub fn parse_remote_url(raw: &str) -> Option<RemoteIdentity> {
    let raw = raw.trim();
    let (host, path) = if let Some(rest) = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("http://"))
        .or_else(|| raw.strip_prefix("ssh://"))
        .or_else(|| raw.strip_prefix("git://"))
    {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        (host.split(':').next()?, path)
    } else {
        let (user_host, path) = raw.split_once(':')?;
        let host = user_host.rsplit('@').next()?;
        if host.contains('/') || path.starts_with('/') {
            return None;
        }
        (host, path)
    };
    let mut segments = path.trim_end_matches('/').split('/');
    let owner = segments.next()?;
    let repo = segments.next()?;
    if segments.next().is_some() {
        return None;
    }
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let host = host.to_ascii_lowercase();
    (is_valid_host(&host) && is_valid_slug(owner) && is_valid_slug(repo)).then(|| RemoteIdentity {
        host,
        owner: owner.to_owned(),
        repo: repo.to_owned(),
    })
}
