use super::*;

const REBASE: GitCommandLabels<'static> =
    GitCommandLabels::new("Continue rebase", "rebase continue", "rebase");

fn invalid(result: AppResult<()>) -> String {
    match result {
        Err(AppError::InvalidRequest(message)) => message,
        other => panic!("expected InvalidRequest, got {other:?}"),
    }
}

#[test]
fn identity_bounds_keep_each_command_wording_and_exact_byte_limits() {
    let at_limit = "p".repeat(MAX_GIT_PROJECT_ID_BYTES);
    let over = "p".repeat(MAX_GIT_PROJECT_ID_BYTES + 1);
    assert!(check_root_identity(&at_limit, &at_limit, &REBASE).is_ok());
    assert_eq!(
        invalid(check_root_identity(&over, "root", &REBASE)),
        "Continue rebase Project identity exceeds its bounded contract"
    );
    assert_eq!(
        invalid(check_root_identity("project", "", &REBASE)),
        "Continue rebase root identity exceeds its bounded contract"
    );
}

#[test]
fn only_an_uncertain_effect_becomes_a_typed_result_error() {
    assert!(effect_unknown_error(Ok(()), &REBASE).unwrap().is_none());
    let uncertain = effect_unknown_error(Err(AppError::GitEffectUnknown("raw".into())), &REBASE)
        .unwrap()
        .expect("typed error");
    assert_eq!(uncertain.kind, GitFileMutationErrorKind::EffectUnknown);
    assert_eq!(
        uncertain.message,
        "The Git rebase outcome is uncertain. Source Control recovery is incomplete; refresh to reconcile authoritative Git state."
    );
    assert!(effect_unknown_error(Err(AppError::Git("x".into())), &REBASE).is_err());
}

#[test]
fn command_errors_hide_raw_git_output_and_type_containment() {
    let failed = command_error(
        AppError::Git(r"fatal: C:\private\repo".into()),
        sage_git::public_error::rebase,
    );
    let GitFileMutationCommandError::Failed { message } = failed else {
        panic!("expected Failed");
    };
    assert!(!message.contains("private"));
    let contained = command_error(
        AppError::GitContainment {
            state: GitContainmentState::PotentiallyRunning,
            message: "raw".into(),
        },
        sage_git::public_error::rebase,
    );
    assert!(matches!(
        contained,
        GitFileMutationCommandError::Containment {
            process_state: GitProcessState::PotentiallyRunning,
            ..
        }
    ));
}
