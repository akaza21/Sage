use super::*;
use crate::{BrowserAction, BrowserCommand, BrowserResult, ElementHandle, FillSecret};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicUsize},
        mpsc,
    },
    time::Duration,
};

struct Port<F> {
    dispatched: Rc<Cell<usize>>,
    after_dispatch: F,
}

impl<F> BrowserCapabilityDispatch for Port<F>
where
    F: Fn(&BrowserDispatchPermit) -> Result<(), BrowserFailure> + Clone + Send + 'static,
{
    fn dispatch(
        &mut self,
        request: &BrowserRequest,
        permit: BrowserDispatchPermit,
    ) -> Result<PendingBrowserResult, BrowserFailure> {
        permit.with_live_lock(|| Ok(()))?;
        self.dispatched.set(self.dispatched.get() + 1);
        let result = match &request.command {
            BrowserCommand::OpenTab { .. } => BrowserResult::OpenTab { tab_id: 9 },
            BrowserCommand::Navigate { url } => BrowserResult::Navigate {
                url: url.clone(),
                navigation_epoch: 2,
            },
            BrowserCommand::Act { .. } => BrowserResult::Act { applied: true },
            _ => BrowserResult::SnapshotPage {
                navigation_epoch: 1,
                text: "safe".into(),
                nodes: vec![],
            },
        };
        let after_dispatch = self.after_dispatch.clone();
        Ok(Box::new(move || after_dispatch(&permit).map(|()| result)))
    }
}

type AfterDispatch = fn(&BrowserDispatchPermit) -> Result<(), BrowserFailure>;

fn port(dispatched: &Rc<Cell<usize>>) -> Port<AfterDispatch> {
    Port {
        dispatched: Rc::clone(dispatched),
        after_dispatch: |_| Ok(()),
    }
}

fn scope(tab_id: u64) -> BrowserScope {
    BrowserScope {
        session_id: "session-1".into(),
        tab_id,
    }
}

fn request(command: BrowserCommand) -> BrowserRequest {
    BrowserRequest {
        scope: scope(7),
        command,
    }
}

fn snapshot() -> BrowserRequest {
    request(BrowserCommand::SnapshotPage {})
}

fn navigate() -> BrowserRequest {
    let url = "https://target.example/path".into();
    request(BrowserCommand::Navigate { url })
}

fn act(action: BrowserAction) -> BrowserRequest {
    request(BrowserCommand::Act { action })
}

fn click() -> BrowserRequest {
    let handle = ElementHandle::from_token("handle".into());
    act(BrowserAction::Click { handle })
}

fn authority() -> BrowserAuthority {
    BrowserAuthority::attached(scope(7), "https://example.com/page", 1).unwrap()
}

fn allow_once(_: &BrowserPermissionPrompt) -> BrowserPermissionChoice {
    BrowserPermissionChoice::AllowOnce
}

#[test]
fn every_request_asks_with_its_target_and_without_its_secret() {
    let dispatched = Rc::new(Cell::new(0));
    let prompts = Rc::new(RefCell::new(Vec::new()));
    let seen = prompts.clone();
    let mut gate = BrowserPermissionGate::new(
        port(&dispatched),
        move |prompt: &BrowserPermissionPrompt| {
            seen.borrow_mut().push(format!("{prompt:?}"));
            BrowserPermissionChoice::AllowOnce
        },
        authority(),
    );
    let fill = act(BrowserAction::Fill {
        handle: ElementHandle::from_token("handle".into()),
        value: FillSecret::new("do-not-leak".into()),
    });
    for (request, origin) in [
        (snapshot(), "https://example.com"),
        (snapshot(), "https://example.com"),
        (navigate(), "https://target.example"),
        (fill, "https://target.example"),
    ] {
        gate.perform(&request).unwrap();
        let prompt = prompts.borrow_mut().pop().expect("a prompt");
        assert!(prompt.contains(origin), "{prompt}");
        assert!(!prompt.contains("do-not-leak"), "{prompt}");
    }
    assert_eq!(dispatched.get(), 4);
}

#[test]
fn deny_and_foreign_scope_never_reach_the_port() {
    let dispatched = Rc::new(Cell::new(0));
    let open_tab = BrowserRequest {
        scope: scope(0),
        command: BrowserCommand::OpenTab {
            url: "https://example.com/page".into(),
        },
    };
    for (request, attached_to, choice, expected) in [
        (
            &open_tab,
            0,
            BrowserPermissionChoice::Deny,
            Err(BrowserFailure::Denied),
        ),
        (
            &open_tab,
            0,
            BrowserPermissionChoice::AllowOnce,
            Ok(BrowserResult::OpenTab { tab_id: 9 }),
        ),
        (
            &snapshot(),
            7,
            BrowserPermissionChoice::Deny,
            Err(BrowserFailure::Denied),
        ),
        (
            &snapshot(),
            8,
            BrowserPermissionChoice::AllowOnce,
            Err(BrowserFailure::Denied),
        ),
    ] {
        dispatched.set(0);
        let mut gate = BrowserPermissionGate::new(
            port(&dispatched),
            |_: &BrowserPermissionPrompt| choice,
            BrowserAuthority::attached(scope(attached_to), "https://example.com/", 1).unwrap(),
        );
        assert_eq!(gate.perform(request), expected, "{request:?} {choice:?}");
        assert_eq!(dispatched.get(), usize::from(expected.is_ok()));
    }
}

#[test]
fn origin_grant_is_revoked_on_navigation_stop_close_and_owner_change() {
    let dispatched = Rc::new(Cell::new(0));
    let prompts = Rc::new(Cell::new(0));
    let seen = prompts.clone();
    let authority = authority();
    let mut gate = BrowserPermissionGate::new(
        port(&dispatched),
        move |_: &BrowserPermissionPrompt| {
            seen.set(seen.get() + 1);
            BrowserPermissionChoice::AllowForOriginSession
        },
        authority.clone(),
    );
    gate.perform(&snapshot()).unwrap();
    gate.perform(&snapshot()).unwrap();
    assert_eq!(prompts.get(), 1);
    authority.set_origin("https://other.example/path").unwrap();
    gate.perform(&snapshot()).unwrap();
    assert_eq!(prompts.get(), 2);
    authority.owner_changed(2);
    gate.perform(&snapshot()).unwrap();
    assert_eq!(prompts.get(), 3);
    authority.close_tab();
    assert_eq!(gate.perform(&snapshot()), Err(BrowserFailure::Denied));
    assert_eq!(dispatched.get(), 4);
}

type Change = fn(&Attached);

struct Attached {
    authority: BrowserAuthority,
    tab_is_current: AtomicBool,
    owner_is_current: AtomicBool,
}

fn attached() -> Arc<Attached> {
    Arc::new(Attached {
        authority: authority(),
        tab_is_current: AtomicBool::new(true),
        owner_is_current: AtomicBool::new(true),
    })
}

fn guarded<P, D>(port: P, decider: D, attached: &Arc<Attached>) -> BrowserPermissionGate<P, D> {
    let (tab, owner) = (attached.clone(), attached.clone());
    BrowserPermissionGate::new(port, decider, attached.authority.clone())
        .with_tab_revision_guard(move || tab.tab_is_current.load(Ordering::SeqCst))
        .with_owner_guard(move || owner.owner_is_current.load(Ordering::SeqCst))
}

#[test]
fn a_change_between_the_prompt_and_the_action_sends_nothing() {
    let changes: [(&str, Change); 5] = [
        ("origin", |attached| {
            let other = "https://other.example";
            attached.authority.set_origin(other).unwrap();
        }),
        ("navigation", |attached| {
            attached.authority.navigation_started();
        }),
        ("stop", |attached| attached.authority.stop()),
        ("tab", |attached| {
            attached.tab_is_current.store(false, Ordering::SeqCst);
        }),
        ("owner", |attached| {
            attached.owner_is_current.store(false, Ordering::SeqCst);
        }),
    ];
    for (name, change) in changes {
        let dispatched = Rc::new(Cell::new(0));
        let attached = attached();
        let changing = attached.clone();
        let decider = move |_: &BrowserPermissionPrompt| {
            change(&changing);
            BrowserPermissionChoice::AllowOnce
        };
        let mut gate = guarded(port(&dispatched), decider, &attached);
        let outcome = gate.perform(&snapshot());
        assert_eq!(outcome, Err(BrowserFailure::Denied), "{name}");
        assert_eq!(dispatched.get(), 0, "{name}");
    }
}

#[test]
fn a_change_after_the_action_was_sent_reports_an_unknown_outcome_unless_it_navigated() {
    let changes: [(&str, BrowserRequest, Change, bool); 5] = [
        (
            "owner",
            snapshot(),
            |attached| attached.owner_is_current.store(false, Ordering::SeqCst),
            false,
        ),
        (
            "stop",
            snapshot(),
            |attached| attached.authority.stop(),
            false,
        ),
        (
            "navigate",
            navigate(),
            |attached| attached.authority.navigation_started(),
            true,
        ),
        (
            "click that navigates",
            click(),
            |attached| attached.authority.navigation_started(),
            true,
        ),
        (
            "navigate, then another owner",
            navigate(),
            |attached| {
                attached.authority.navigation_started();
                attached.authority.owner_changed(2);
            },
            false,
        ),
    ];
    for (name, request, change, is_applied) in changes {
        let attached = attached();
        let changing = attached.clone();
        let sent = Port {
            dispatched: Rc::default(),
            after_dispatch: move |permit: &BrowserDispatchPermit| {
                permit.mark_issued();
                change(&changing);
                Ok(())
            },
        };
        let outcome = guarded(sent, allow_once, &attached).perform(&request);
        assert_eq!(outcome.is_ok(), is_applied, "{name}");
        assert!(
            is_applied || outcome == Err(BrowserFailure::OutcomeUnknown),
            "{name}: {outcome:?}"
        );
    }

    let timed_out = Port {
        dispatched: Rc::default(),
        after_dispatch: |permit: &BrowserDispatchPermit| {
            permit.revoke();
            Err(BrowserFailure::OutcomeUnknown)
        },
    };
    let outcome = guarded(timed_out, allow_once, &attached()).perform(&snapshot());
    assert_eq!(outcome, Err(BrowserFailure::OutcomeUnknown));
}

#[test]
fn owner_guard_is_not_queried_by_the_pending_poll() {
    let polling = Port {
        dispatched: Rc::default(),
        after_dispatch: |permit: &BrowserDispatchPermit| {
            for _ in 0..5 {
                assert!(permit.is_live());
            }
            Ok(())
        },
    };
    let checks = Arc::new(AtomicUsize::new(0));
    let seen = checks.clone();
    let mut gate =
        BrowserPermissionGate::new(polling, allow_once, authority()).with_owner_guard(move || {
            seen.fetch_add(1, Ordering::SeqCst);
            true
        });
    gate.perform(&snapshot()).unwrap();
    assert_eq!(checks.load(Ordering::SeqCst), 2);
}

#[test]
fn stop_from_another_thread_ends_a_pending_dispatch_that_then_sends_nothing() {
    let authority = authority();
    let stopper = authority.clone();
    let (ready, started) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        let pending = Port {
            dispatched: Rc::default(),
            after_dispatch: move |permit: &BrowserDispatchPermit| {
                ready.send(()).unwrap();
                while permit.is_live() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                permit.with_live_lock(|| panic!("a stopped request was sent"))
            },
        };
        BrowserPermissionGate::new(pending, allow_once, authority).perform(&snapshot())
    });
    started.recv_timeout(Duration::from_secs(1)).unwrap();
    stopper.stop();
    assert_eq!(worker.join().unwrap(), Err(BrowserFailure::Denied));
}
