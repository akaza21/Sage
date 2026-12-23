use sage_core::error::{AppError, AppResult};

pub(crate) const MAX_GIT_OID_BYTES: usize = 128;

pub(crate) fn bounded_oid(output: &crate::GitOutput, label: &str) -> AppResult<String> {
    if output.stdout_truncated {
        return Err(AppError::ResourceLimit(format!(
            "Git {label} object identity exceeds its bounded contract"
        )));
    }
    let oid = std::str::from_utf8(&output.stdout)
        .map_err(|_| AppError::Git(format!("Git returned a non-UTF-8 {label} object identity")))?
        .trim_end_matches(['\r', '\n']);
    admit_oid(oid)
        .map_err(|_| AppError::Git(format!("Git returned an invalid {label} object identity")))?;
    Ok(oid.into())
}

pub(crate) fn admit_oid(oid: &str) -> AppResult<()> {
    let is_oid = (40..=MAX_GIT_OID_BYTES).contains(&oid.len())
        && oid.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_oid
        .then_some(())
        .ok_or_else(|| AppError::InvalidRequest("this is not a commit id".into()))
}
