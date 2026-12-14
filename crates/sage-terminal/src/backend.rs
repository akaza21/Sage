#![cfg_attr(
    not(feature = "test-support"),
    allow(
        unreachable_pub,
        reason = "re-exported only under test-support feature"
    )
)]

use sage_project::ProjectRootAuthority;

use crate::{output::TerminalOutputBuffer, types::TerminalError};

pub trait TerminalProcess: Send {
    fn shell_path(&self) -> &str;
    fn write(&mut self, bytes: &[u8]) -> Result<(), TerminalError>;
    fn resize(&mut self, columns: u16, rows: u16) -> Result<(), TerminalError>;
    fn terminate(&mut self) -> Result<(), TerminalError>;
}

pub enum TerminalSpawnFailure {
    Clean(TerminalError),
    Retained(Box<dyn TerminalProcess>),
}

impl From<TerminalError> for TerminalSpawnFailure {
    fn from(error: TerminalError) -> Self {
        Self::Clean(error)
    }
}

pub trait TerminalFactory: Send + Sync {
    fn spawn(
        &self,
        root: &ProjectRootAuthority,
        columns: u16,
        rows: u16,
        output: TerminalOutputBuffer,
    ) -> Result<Box<dyn TerminalProcess>, TerminalSpawnFailure>;

    fn spawn_with_shell(
        &self,
        root: &ProjectRootAuthority,
        columns: u16,
        rows: u16,
        output: TerminalOutputBuffer,
        _shell_override: Option<&str>,
    ) -> Result<Box<dyn TerminalProcess>, TerminalSpawnFailure> {
        self.spawn(root, columns, rows, output)
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(crate) struct UnsupportedFactory;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl TerminalFactory for UnsupportedFactory {
    fn spawn(
        &self,
        _root: &ProjectRootAuthority,
        _columns: u16,
        _rows: u16,
        _output: TerminalOutputBuffer,
    ) -> Result<Box<dyn TerminalProcess>, TerminalSpawnFailure> {
        Err(TerminalError::Backend.into())
    }
}
