use super::*;
#[cfg(test)]
pub(super) use crate::acp::core::fixture_selection::claim_launch;
#[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
use crate::acp::core::fixture_selection::verify_fixture_artifact;

pub(super) const CODEX_ENVIRONMENT_KEYS: [&str; 4] = [
    "SAGE_CODEX_FIXTURE_PATH",
    "SAGE_CODEX_FIXTURE_SHA256",
    "SAGE_CODEX_FIXTURE_BYTES",
    "SAGE_CODEX_FIXTURE_CASE",
];
pub(super) const CLAUDE_ENVIRONMENT_KEYS: [&str; 4] = [
    "SAGE_CLAUDE_FIXTURE_PATH",
    "SAGE_CLAUDE_FIXTURE_SHA256",
    "SAGE_CLAUDE_FIXTURE_BYTES",
    "SAGE_CLAUDE_FIXTURE_CASE",
];
pub(super) const PI_ENVIRONMENT_KEYS: [&str; 4] = [
    "SAGE_PI_FIXTURE_PATH",
    "SAGE_PI_FIXTURE_SHA256",
    "SAGE_PI_FIXTURE_BYTES",
    "SAGE_PI_FIXTURE_CASE",
];
const ENVIRONMENT_KEYS: [[&str; 4]; 4] = [
    [
        "SAGE_CHARACTERIZATION_FIXTURE_PATH",
        "SAGE_CHARACTERIZATION_FIXTURE_SHA256",
        "SAGE_CHARACTERIZATION_FIXTURE_BYTES",
        "SAGE_CHARACTERIZATION_CASE",
    ],
    CODEX_ENVIRONMENT_KEYS,
    CLAUDE_ENVIRONMENT_KEYS,
    PI_ENVIRONMENT_KEYS,
];

pub(super) fn validate_inputs(inputs: [[Option<&OsStr>; 4]; 4], available: bool) -> io::Result<()> {
    let selected = inputs
        .iter()
        .filter(|values| values.iter().any(Option::is_some))
        .count();
    if selected > 1
        || (!available && selected != 0)
        || inputs
            .iter()
            .any(|values| values.iter().any(Option::is_some) && values.iter().any(Option::is_none))
    {
        return Err(invalid_profile());
    }
    Ok(())
}

pub(crate) fn reject_unavailable_fixture_environment_inputs() -> io::Result<()> {
    let values = ENVIRONMENT_KEYS.map(|keys| keys.map(std::env::var_os));
    validate_inputs(
        values
            .each_ref()
            .map(|values| values.each_ref().map(Option::as_deref)),
        cfg!(all(windows, feature = "acp-fixture", debug_assertions)),
    )?;
    Ok(())
}

#[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
pub(crate) fn resolve_selection(
    profile: &LaunchProfile,
    values: [Option<&OsStr>; 4],
    proof_root: &Path,
    protocol: &str,
) -> io::Result<Option<FixtureSelection>> {
    let [artifact_path, artifact_sha256, artifact_bytes, case] = values;
    let inputs = [
        artifact_path.is_some(),
        artifact_sha256.is_some(),
        artifact_bytes.is_some(),
        case.is_some(),
    ];
    if inputs.iter().all(|present| !present) {
        return Ok(None);
    }
    if !inputs.iter().all(|present| *present)
        || !profile.is_disposable()
        || profile.project_root().is_none()
        || !case.and_then(OsStr::to_str).is_some_and(|case| {
            sage_acp_protocol::native_cases::native_case_matches(case, protocol)
        })
    {
        return Err(invalid_profile());
    }
    require_plain_directory(proof_root)?;
    let proof_root = proof_root.canonicalize()?;
    let profile_root = profile.disposable_root().ok_or_else(invalid_profile)?;
    if !profile_root.starts_with(&proof_root) || profile_root == proof_root {
        return Err(invalid_profile());
    }
    let mut suffix = proof_root.clone();
    for component in profile_root
        .strip_prefix(&proof_root)
        .map_err(|_| invalid_profile())?
        .components()
    {
        suffix.push(component);
        require_plain_directory(&suffix)?;
    }
    require_marker(profile_root)?;
    let artifact_path = PathBuf::from(artifact_path.expect("complete selector"));
    let artifact_sha256 = parse_sha256(artifact_sha256.expect("complete selector"))?;
    let artifact_bytes = artifact_bytes
        .expect("complete selector")
        .to_str()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0 && *value <= 512 * 1024 * 1024)
        .ok_or_else(invalid_profile)?;
    if [
        profile_root,
        profile.durable_dir(),
        profile.project_root().ok_or_else(invalid_profile)?,
        &artifact_path,
    ]
    .iter()
    .any(|path| path.to_str().is_none())
    {
        return Err(invalid_profile());
    }
    verify_fixture_artifact(&artifact_path, artifact_sha256, artifact_bytes)?;
    let selection = FixtureSelection {
        case: case
            .and_then(OsStr::to_str)
            .ok_or_else(invalid_profile)?
            .to_owned(),
        proof_root,
        profile_root: profile_root.to_path_buf(),
        durable_dir: profile.durable_dir().to_path_buf(),
        project_root: profile
            .project_root()
            .ok_or_else(invalid_profile)?
            .to_path_buf(),
        artifact_path: artifact_path.canonicalize()?,
        artifact_sha256,
        artifact_bytes,
    };
    selection.revalidate()?;
    Ok(Some(selection))
}
