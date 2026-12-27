//! Questions that `ssh` asks a person during a sign-in, answered once per connection.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use zeroize::Zeroizing;

use crate::TransportError;
use crate::askpass::{AskpassBroker, AskpassPromptHandler};

pub type Secret = Zeroizing<String>;

pub struct SignInPrompts {
    ask: AskpassPromptHandler,
    answers: Mutex<HashMap<String, Zeroizing<String>>>,
    open: AtomicUsize,
    took_time: AtomicBool,
    cancelled: AtomicBool,
}

impl SignInPrompts {
    pub fn new(ask: AskpassPromptHandler) -> Arc<Self> {
        Arc::new(Self {
            ask,
            answers: Mutex::default(),
            open: AtomicUsize::new(0),
            took_time: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
        })
    }

    pub(crate) fn start_over(&self) {
        self.cancelled.store(false, Ordering::Release);
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn forget_answers(&self) {
        self.known().clear();
    }

    pub(crate) async fn broker(self: &Arc<Self>) -> Result<AskpassBroker, TransportError> {
        let prompts = Arc::clone(self);
        let answered = Arc::new(Mutex::new(HashSet::new()));
        AskpassBroker::bind(Arc::new(move |prompt| {
            let prompts = Arc::clone(&prompts);
            let refused = !answered
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(prompt.clone());
            Box::pin(async move { prompts.answer(prompt, refused).await })
        }))
        .await
    }

    async fn answer(&self, prompt: String, refused: bool) -> Option<Zeroizing<String>> {
        if self.is_cancelled() {
            return None;
        }
        if refused {
            self.known().remove(&prompt);
        } else if let Some(known) = self.known().get(&prompt) {
            return Some(known.clone());
        }
        let open = OpenPrompt::new(self);
        let answer = (self.ask)(prompt.clone()).await;
        drop(open);
        match &answer {
            Some(secret) => {
                self.known().insert(prompt, secret.clone());
            }
            None => self.cancelled.store(true, Ordering::Release),
        }
        answer
    }

    pub(crate) fn person_took_time(&self) -> bool {
        self.took_time.swap(false, Ordering::AcqRel) || self.open.load(Ordering::Acquire) > 0
    }

    fn known(&self) -> std::sync::MutexGuard<'_, HashMap<String, Zeroizing<String>>> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct OpenPrompt<'a>(&'a SignInPrompts);

impl<'a> OpenPrompt<'a> {
    fn new(prompts: &'a SignInPrompts) -> Self {
        prompts.open.fetch_add(1, Ordering::AcqRel);
        Self(prompts)
    }
}

impl Drop for OpenPrompt<'_> {
    fn drop(&mut self) {
        self.0.took_time.store(true, Ordering::Release);
        self.0.open.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) async fn within<F: Future>(
    prompts: Option<&Arc<SignInPrompts>>,
    limit: Duration,
    work: F,
) -> Result<F::Output, TransportError> {
    tokio::pin!(work);
    loop {
        if let Ok(done) = tokio::time::timeout(limit, &mut work).await {
            return Ok(done);
        }
        if !prompts.is_some_and(|prompts| prompts.person_took_time()) {
            return Err(TransportError::Timeout);
        }
    }
}
