//! Session-level requests of a remote window: access, goals, background work, subagents, sign-in.

use sage_acp_core::{GoalAction, TerminalAction};
use sage_acp_service::ChildTranscriptRead;
use sage_core::error::AppError;
use sage_host_protocol::rpc::{
    HostRpcError, SessionOpRequest, SessionOpResponse, WireBackgroundTerminal, WireGoalChange,
    WireRewoundPicture,
};

use crate::access_limits::enforce_max_access_mode;
use crate::harness_discovery::HarnessSignInAction;
use crate::local_engine::{LocalHostEngine, map_app_error};

fn refused(error: impl ToString) -> HostRpcError {
    HostRpcError::InvalidRequest {
        message: error.to_string(),
    }
}

impl LocalHostEngine {
    pub(crate) fn handle_session_op(
        &self,
        client_id: &str,
        op: SessionOpRequest,
    ) -> Result<SessionOpResponse, HostRpcError> {
        use SessionOpRequest as Op;
        let done = |changed: Result<(), AppError>| {
            changed
                .map(|()| SessionOpResponse::Done)
                .map_err(map_app_error)
        };
        match op {
            Op::RenameChat {
                project_id,
                chat_id,
                title,
            } => done(self.rename_chat(&project_id, &chat_id, &title)),
            Op::TogglePin {
                project_id,
                chat_id,
            } => done(self.toggle_pin_chat(&project_id, &chat_id)),
            Op::SetAccessMode {
                project_id,
                chat_id,
                binding_id,
                access_mode,
            } => {
                enforce_max_access_mode(self, client_id, access_mode)?;
                done(self.set_chat_access_mode(
                    &project_id,
                    &chat_id,
                    binding_id.as_deref(),
                    access_mode,
                ))
            }
            Op::ChangeGoal {
                project_id,
                chat_id,
                session_id,
                change,
            } => {
                let action = match change {
                    WireGoalChange::Pause => GoalAction::PauseExisting,
                    WireGoalChange::Clear => GoalAction::ClearExisting,
                };
                self.mutate_goal_async(project_id, chat_id, session_id, action);
                Ok(SessionOpResponse::Done)
            }
            Op::StopActivity {
                owner,
                activity_key,
            } => done(self.stop_session_activity(owner, &activity_key)),
            Op::ListBackgroundTerminals { owner } => {
                let listed = self.background_terminals(owner, TerminalAction::List);
                let listed = listed.map_err(|_| refused("The agent did not list its tasks."))?;
                let on_wire =
                    |terminal: sage_acp_core::BackgroundTerminal| WireBackgroundTerminal {
                        handle: terminal.handle,
                        command: terminal.command,
                        cwd: terminal.cwd,
                    };
                let listed = listed.into_iter().map(on_wire);
                Ok(SessionOpResponse::BackgroundTerminals(listed.collect()))
            }
            Op::StopBackgroundTerminal { owner, handle } => self
                .background_terminals(owner, TerminalAction::Stop(handle))
                .map(|_| SessionOpResponse::Done)
                .map_err(|_| refused("The agent did not stop this task.")),
            Op::ReadChildTranscript {
                owner,
                item_id,
                child_thread_id,
            } => match self.read_child_transcript(owner, item_id, child_thread_id) {
                Ok(
                    ChildTranscriptRead::Current(snapshot)
                    | ChildTranscriptRead::FromEarlierSession(snapshot),
                ) => Ok(SessionOpResponse::ChildTranscript(snapshot)),
                Ok(ChildTranscriptRead::TooLarge) => Ok(SessionOpResponse::ChildTranscriptTooLarge),
                Err(error) => Err(refused(error)),
            },
            Op::ReadSentTurn {
                session_id,
                turn_id,
                message_id,
            } => {
                let pictures = self
                    .pictures_sent_with_message(&session_id, &message_id)
                    .map_err(map_app_error)?;
                let access_mode = self
                    .turn_access(&session_id, &turn_id)
                    .map_err(map_app_error)?;
                let pictures = pictures.into_iter();
                Ok(SessionOpResponse::SentTurn {
                    access_mode,
                    pictures: pictures
                        .map(|(media_type, bytes)| WireRewoundPicture {
                            media_type: media_type.as_str().to_owned(),
                            bytes,
                        })
                        .collect(),
                })
            }
            Op::Project { project } => self.handle_project_op(project),
            Op::StartHarnessLogin { harness_id } => match self.start_harness_login(&harness_id) {
                Ok(Some(login)) => Ok(SessionOpResponse::HarnessLogin(login)),
                Ok(None) => Ok(SessionOpResponse::HarnessSignedIn),
                Err(error) => Err(map_app_error(error)),
            },
            Op::FinishHarnessLogin { login_id, code } => self
                .finish_harness_login(&login_id, code.as_ref())
                .map(|()| SessionOpResponse::HarnessSignedIn)
                .map_err(map_app_error),
            Op::CancelHarnessLogin { login_id } => {
                self.cancel_harness_login(&login_id);
                Ok(SessionOpResponse::Done)
            }
            Op::StartHarnessSignIn { harness_id } => {
                match self.start_harness_sign_in(&harness_id) {
                    Ok(HarnessSignInAction::Authenticated) => {
                        Ok(SessionOpResponse::HarnessSignedIn)
                    }
                    Ok(HarnessSignInAction::RunInTerminal { command, hint }) => {
                        Ok(SessionOpResponse::RunInTerminal { command, hint })
                    }
                    Err(error) => Err(map_app_error(error)),
                }
            }
            Op::ScanImportableSessions {
                harnesses,
                project_ids,
            } => self
                .scan_importable_sessions(harnesses, project_ids)
                .map(SessionOpResponse::ImportScan)
                .map_err(map_app_error),
            Op::StartSessionImport {
                harnesses,
                project_ids,
                create_missing_projects,
                include_deleted,
            } => self
                .start_session_import(
                    harnesses,
                    project_ids,
                    create_missing_projects,
                    include_deleted,
                )
                .map(SessionOpResponse::SessionImportStatus)
                .map_err(map_app_error),
            Op::GetSessionImportStatus => Ok(SessionOpResponse::SessionImportStatus(
                self.session_import_status(),
            )),
            Op::CancelSessionImport { job_id } => Ok(SessionOpResponse::SessionImportStatus(
                self.cancel_session_import(&job_id),
            )),
            Op::InstallHarness { harness_id } => self
                .install_harness(&harness_id)
                .map(SessionOpResponse::HarnessInstallStarted)
                .map_err(map_app_error),
            Op::CancelHarnessInstall { install_id } => {
                self.cancel_harness_install(&install_id);
                Ok(SessionOpResponse::Done)
            }
        }
    }
}
