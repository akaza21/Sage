use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PromptDispatch {
    NotStarted,
    Unknown,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PromptSendError<E> {
    pub error: E,
    pub prompt_dispatch: PromptDispatch,
}

impl<E> PromptSendError<E> {
    pub fn not_started(error: E) -> Self {
        Self {
            error,
            prompt_dispatch: PromptDispatch::NotStarted,
        }
    }

    pub fn unknown(error: E) -> Self {
        Self {
            error,
            prompt_dispatch: PromptDispatch::Unknown,
        }
    }

    pub fn map<F>(self, map: impl FnOnce(E) -> F) -> PromptSendError<F> {
        PromptSendError {
            error: map(self.error),
            prompt_dispatch: self.prompt_dispatch,
        }
    }
}
