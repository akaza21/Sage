//! Questions that `ssh` asks a person during a sign-in, answered once per connection.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use sage_core::sync::lock;
use sage_host_protocol::route::HostConnectError;
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::TransportError;
use crate::askpass::{AskpassBroker, AskpassPromptHandler};

pub type Secret = Zeroizing<String>;
pub type KnownAnswers = Arc<Mutex<HashMap<String, Secret>>>;

const QUESTION_LIMIT: Duration = Duration::from_secs(120);

pub struct SignInPrompts {
    ask: AskpassPromptHandler,
    answers: KnownAnswers,
    open: watch::Sender<usize>,
    took_time: AtomicBool,
    cancelled: AtomicBool,
}

impl SignInPrompts {
    pub fn new(ask: AskpassPromptHandler, answers: KnownAnswers) -> Arc<Self> {
        Arc::new(Self {
            ask,
            answers,
            open: watch::Sender::new(0),
            took_time: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
        })
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn forget_answers(&self) {
        self.known().clear();
    }

    pub async fn broker(self: &Arc<Self>) -> Result<AskpassBroker, TransportError> {
        let prompts = Arc::clone(self);
        let answered = Arc::new(Mutex::new(HashSet::new()));
        AskpassBroker::bind(Arc::new(move |prompt| {
            let prompts = Arc::clone(&prompts);
            let refused = !lock(&answered).insert(prompt.clone());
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
        let words = if refused {
            format!("That was not accepted. Try again.\n{prompt}")
        } else {
            prompt.clone()
        };
        let open = OpenPrompt::new(self);
        let answer = tokio::time::timeout(QUESTION_LIMIT, (self.ask)(words)).await;
        let answer = answer.ok().flatten();
        drop(open);
        match &answer {
            Some(secret) if stays_the_same(&prompt) => {
                self.known().insert(prompt, secret.clone());
            }
            Some(_) => {}
            None => self.cancelled.store(true, Ordering::Release),
        }
        answer
    }

    pub(crate) fn person_took_time(&self) -> bool {
        self.took_time.swap(false, Ordering::AcqRel) || *self.open.borrow() > 0
    }

    fn known(&self) -> MutexGuard<'_, HashMap<String, Zeroizing<String>>> {
        lock(&self.answers)
    }
}

fn stays_the_same(prompt: &str) -> bool {
    let names = |word: &&str| word.contains(['@', '/', '\\', '\'', '"', '`']);
    let words: Vec<_> = prompt
        .split_whitespace()
        .filter(|word| !names(word))
        .collect();
    let prompt = words.join(" ").to_ascii_lowercase();
    let is_used_once = ["one-time", "one time", "otp", "code"];
    ["password", "passphrase", "pin for"]
        .iter()
        .any(|word| prompt.contains(word))
        && !is_used_once.iter().any(|word| prompt.contains(word))
}

struct OpenPrompt<'a>(&'a SignInPrompts);

impl<'a> OpenPrompt<'a> {
    fn new(prompts: &'a SignInPrompts) -> Self {
        prompts.open.send_modify(|open| *open += 1);
        Self(prompts)
    }
}

impl Drop for OpenPrompt<'_> {
    fn drop(&mut self) {
        self.0.took_time.store(true, Ordering::Release);
        self.0.open.send_modify(|open| *open -= 1);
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

pub(crate) fn unless_cancelled(
    prompts: Option<&Arc<SignInPrompts>>,
    err: TransportError,
) -> TransportError {
    if prompts.is_some_and(|prompts| prompts.is_cancelled()) {
        return TransportError::Connect(HostConnectError::SignInCancelled);
    }
    err
}

pub(crate) async fn free_while_asking<P, F: Future>(
    prompts: Option<&Arc<SignInPrompts>>,
    permit: P,
    work: F,
) -> F::Output {
    let question_opened = async {
        match prompts {
            Some(prompts) => {
                let _ = prompts.open.subscribe().wait_for(|open| *open > 0).await;
            }
            None => std::future::pending().await,
        }
    };
    tokio::pin!(work);
    tokio::select! {
        done = &mut work => return done,
        () = question_opened => drop(permit),
    }
    work.await
}
