//! Black-box contract tests for `sage-ui-model`.
//!
//! Contracts locked in:
//! 1. `project_access_mode` truncates candidates to `MAX_ACCESS_MODES` and surfaces loud downgrades.
//! 2. `reduce_agent_chat_split` enforces max-2 persistent pairs, clamps `30..=70`, mirrors swap, rejects stale close, and returns survivor.
//! 3. `project_chat_rail_status` derives rail status, attention, live flag, and label.

use sage_acp_core::{AccessDowngradeReason, Unavailable, admitted_modes};
use sage_acp_protocol::{
    access_mode::SessionAccessMode::{ReadOnly, WorkspaceWrite},
    lifecycle::TurnState as T,
};
use sage_acp_store::TurnStatus;
use sage_ui_model::{
    AgentChatSplitIntent as I, MAX_ACCESS_MODES, RailAttention as A, RailSessionStatus as S,
    project_access_mode, project_chat_rail_status, reduce_agent_chat_split,
};

fn chk(t: Option<(T, bool, bool)>, exp: (S, Option<A>, &str, bool)) {
    let ts = t.map(|(state, sign_in, background)| TurnStatus {
        state,
        updated_at: 1,
        created_at: 1,
        terminal_at: None,
        sign_in,
        background,
    });
    let r = project_chat_rail_status(ts.as_ref());
    assert_eq!((r.status, r.attention, r.label, r.live), exp);
}

#[test]
fn access_split_and_rail_status_contracts() {
    let ro = admitted_modes("pi-rpc", false, Err(Unavailable::Missing));
    let many: Vec<_> = std::iter::repeat_n(ro[0].clone(), MAX_ACCESS_MODES + 2).collect();
    let vm = project_access_mode(&many, Some(WorkspaceWrite), Some(ReadOnly));
    assert_eq!(vm.effective, Some(ReadOnly));
    assert_eq!(vm.candidates.as_slice().len(), MAX_ACCESS_MODES);
    assert_eq!(
        vm.downgrade.unwrap().reason,
        AccessDowngradeReason::NotAdmittedByHarness
    );

    let run = |cur, i| reduce_agent_chat_split("p", cur, i);
    let side = |a: &str, b: &str| I::OpenToSide {
        focused_chat_id: a.into(),
        target_chat_id: b.into(),
    };
    for (a, b) in [
        ("chat:a", "chat:a"),
        ("chat:a", "side-1"),
        ("sub-1", "chat:b"),
    ] {
        assert!(!run(None, side(a, b)).changed);
    }
    let open = run(None, side("chat:a", "chat:b")).pair.unwrap();
    let res = run(Some(&open), I::SetPercent { split_percent: 95 })
        .pair
        .unwrap();
    let sw = run(Some(&res), I::SwapPanes).pair.unwrap();
    assert_eq!(
        (
            &*sw.primary_chat_id,
            &*sw.secondary_chat_id,
            sw.split_percent
        ),
        ("chat:b", "chat:a", 30)
    );
    assert!(
        !run(
            Some(&sw),
            I::CloseSlot {
                closing_chat_id: "stale".into()
            }
        )
        .changed
    );
    let cl = run(
        Some(&sw),
        I::CloseSlot {
            closing_chat_id: "chat:b".into(),
        },
    );
    assert_eq!((cl.pair, cl.survivor.as_deref()), (None, Some("chat:a")));

    chk(None, (S::Idle, None, "", false));
    chk(
        Some((T::Completed, false, true)),
        (S::Working, None, "Working…", true),
    );
    chk(
        Some((T::WaitingApproval, false, false)),
        (S::Waiting, Some(A::Approval), "Waiting", true),
    );
    chk(
        Some((T::WaitingUser, false, false)),
        (S::Waiting, Some(A::Input), "Waiting", true),
    );
    chk(
        Some((T::Failed, true, false)),
        (S::Failed, Some(A::SignIn), "Sign in", false),
    );
    chk(
        Some((T::DeliveryUnknown, false, false)),
        (S::Failed, None, "Failed", false),
    );
    chk(
        Some((T::Cancelled, false, false)),
        (S::Idle, None, "", false),
    );
}
