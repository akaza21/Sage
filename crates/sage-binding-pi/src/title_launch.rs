use sage_acp_core::{AdapterRuntimeError, LaunchSpec};
use std::{ffi::OsString, path::PathBuf, process::Command};

pub(super) struct TitleLaunch {
    program: OsString,
    args: Vec<OsString>,
    environment: Vec<(OsString, OsString)>,
    directory: PathBuf,
    configuration: Vec<(PathBuf, Option<String>)>,
}

impl TitleLaunch {
    pub(super) fn capture(spec: &LaunchSpec) -> Option<Self> {
        let environment = spec.environment.as_slice();
        let directory = |name: &str| {
            environment
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| PathBuf::from(value))
        };
        let agent = directory("PI_CODING_AGENT_DIR").or_else(|| {
            let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
            Some(directory(home)?.join(".pi").join("agent"))
        })?;
        let paths = [
            agent.join("models.json"),
            agent.join("settings.json"),
            spec.project_root.as_path().join(".pi/settings.json"),
        ];
        let configuration = paths
            .into_iter()
            .map(|path| fingerprint(&path).map(|digest| (path, digest)))
            .collect::<Option<Vec<_>>>()?;
        let (program, entry_args) = sage_core::win32_path::ordinary_invocation(
            &spec.artifact.canonical_absolute_path,
            std::slice::from_ref(spec.fixed_args.as_slice().first()?),
        );
        let title_args = super::title_request::TITLE_ARGS.iter().map(OsString::from);
        Some(Self {
            program: program.into(),
            args: entry_args.into_iter().chain(title_args).collect(),
            environment: environment.to_vec(),
            directory: sage_core::win32_path::simplified(spec.project_root.as_path()),
            configuration,
        })
    }

    pub(super) fn command(
        &self,
        model: &super::ModelSummary,
    ) -> Result<Command, AdapterRuntimeError> {
        for (path, expected) in &self.configuration {
            if fingerprint(path).as_ref() != Some(expected) {
                return Err(AdapterRuntimeError::LaunchUnavailable);
            }
        }
        if model.provider.is_empty() || model.id.is_empty() {
            return Err(AdapterRuntimeError::LaunchUnavailable);
        }
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .args(["--provider", &model.provider, "--model", &model.id])
            .env_clear()
            .envs(self.environment.iter().cloned())
            .current_dir(&self.directory);
        Ok(command)
    }
}

fn fingerprint(path: &PathBuf) -> Option<Option<String>> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.len() <= 256 * 1024 => {
            sage_acp_core::cached_sha256_file(path).map(Some)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(None),
        _ => None,
    }
}
