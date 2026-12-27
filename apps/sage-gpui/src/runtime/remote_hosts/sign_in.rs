//! Questions of `ssh` that wait for a person: password, passphrase, verification code.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sage_host_protocol::route::{HostConnectError, HostConnectionState, SshTarget};
use sage_remote_transport::sign_in::{Secret, SignInPrompts};
use tokio::sync::{broadcast, oneshot};

use super::transport::lock;
use crate::runtime::{BackendRuntime, RuntimeEvent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInQuestion {
    pub id: u64,
    pub computer: String,
    pub words: String,
}

struct OpenQuestion {
    question: SignInQuestion,
    answer: oneshot::Sender<Secret>,
}

pub(crate) struct SignInDesk {
    open: Mutex<Vec<OpenQuestion>>,
    next_id: AtomicU64,
    events: broadcast::Sender<RuntimeEvent>,
    prompts: Mutex<HashMap<SshTarget, Arc<SignInPrompts>>>,
}

impl SignInDesk {
    pub(crate) fn new(events: broadcast::Sender<RuntimeEvent>) -> Arc<Self> {
        Arc::new(Self {
            open: Mutex::default(),
            next_id: AtomicU64::new(1),
            events,
            prompts: Mutex::default(),
        })
    }

    pub(crate) fn prompts_for(
        self: &Arc<Self>,
        target: &SshTarget,
        computer: &str,
    ) -> Arc<SignInPrompts> {
        let mut prompts = lock(&self.prompts);
        let known = prompts.entry(target.clone()).or_insert_with(|| {
            let desk = Arc::downgrade(self);
            let computer = computer.to_owned();
            SignInPrompts::new(Arc::new(move |words| {
                let (desk, computer) = (desk.clone(), computer.clone());
                Box::pin(async move { desk.upgrade()?.ask(computer, words).await })
            }))
        });
        Arc::clone(known)
    }

    pub(crate) fn forget(&self, target: &SshTarget) {
        lock(&self.prompts).remove(target);
    }

    async fn ask(self: Arc<Self>, computer: String, words: String) -> Option<Secret> {
        if self.events.receiver_count() == 0 {
            return None;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        lock(&self.open).push(OpenQuestion {
            question: SignInQuestion {
                id,
                computer,
                words,
            },
            answer,
        });
        let _shown = ShownQuestion { desk: &self, id };
        let _ = self.events.send(RuntimeEvent::SignInQuestionsChanged);
        answered.await.ok()
    }
}

struct ShownQuestion<'a> {
    desk: &'a SignInDesk,
    id: u64,
}

impl Drop for ShownQuestion<'_> {
    fn drop(&mut self) {
        lock(&self.desk.open).retain(|open| open.question.id != self.id);
        let _ = self.desk.events.send(RuntimeEvent::SignInQuestionsChanged);
    }
}

impl BackendRuntime {
    pub(crate) fn is_sign_in_cancelled(&self, host_id: &str) -> bool {
        matches!(
            self.host_connection_state(host_id),
            HostConnectionState::Failed {
                error: HostConnectError::SignInCancelled
            }
        )
    }

    pub async fn ask_to_sign_in(&self, computer: String, words: String) -> Option<Secret> {
        let desk = Arc::clone(&self.inner.remote_hosts.sign_in);
        desk.ask(computer, words).await
    }

    pub fn sign_in_question(&self) -> Option<SignInQuestion> {
        let open = lock(&self.inner.remote_hosts.sign_in.open);
        open.first().map(|open| open.question.clone())
    }

    pub fn answer_sign_in(&self, id: u64, answer: Option<Secret>) {
        let mut open = lock(&self.inner.remote_hosts.sign_in.open);
        let Some(index) = open.iter().position(|open| open.question.id == id) else {
            return;
        };
        let asked = open.remove(index);
        if let Some(answer) = answer {
            let _ = asked.answer.send(answer);
        }
    }
}
