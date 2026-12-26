use std::{
    fs,
    path::{Path, PathBuf},
};

use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;
pub(crate) use sage_test_support::factories::{
    fixture_git_stdout as git_stdout, init_fixture_git_repo as init, run_fixture_git as git,
};
use sage_test_support::temp_dir::TestTempDir;
use sage_workspace::Workspace;

pub(crate) struct Repository {
    dir: TestTempDir,
    pub(crate) workspace: Workspace,
    runtime: tokio::runtime::Runtime,
}

impl Repository {
    pub(crate) fn unborn() -> Self {
        let dir = TestTempDir::new("sage-git-contract");
        init(dir.path());
        Self {
            workspace: open(dir.path()),
            runtime: tokio::runtime::Runtime::new().unwrap(),
            dir,
        }
    }

    pub(crate) fn with(files: &[(&str, &[u8])]) -> Self {
        let repository = Self::unborn();
        for (name, content) in files {
            repository.write(name, content);
        }
        repository.commit("seed");
        repository
    }

    pub(crate) fn root(&self) -> &Path {
        self.dir.path()
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub(crate) fn write(&self, name: &str, content: impl AsRef<[u8]>) {
        fs::write(self.path(name), content).unwrap();
    }

    pub(crate) fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        git_stdout(self.root(), args)
    }

    pub(crate) fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
    }

    pub(crate) fn status(&self) -> String {
        self.git(&["status", "--porcelain"])
    }

    pub(crate) fn run<T>(&self, work: impl Future<Output = T>) -> T {
        self.runtime.block_on(work)
    }
}

pub(crate) fn open(root: &Path) -> Workspace {
    Workspace::open("project", "root", root).unwrap()
}

pub(crate) fn resource(path: &str) -> ResourceRef {
    ResourceRef {
        root_id: "root".into(),
        relative_path: path.into(),
    }
}

pub(crate) fn refusal<T: std::fmt::Debug>(result: AppResult<T>) -> String {
    match result {
        Err(AppError::InvalidRequest(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}
