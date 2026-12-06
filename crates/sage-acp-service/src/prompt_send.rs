#[derive(Debug, PartialEq, Eq)]
pub struct PromptSendError<E> {
    pub error: E,
    pub prompt_dispatch: super::ipc::PromptDispatch,
}

impl<E> PromptSendError<E> {
    pub fn not_started(error: E) -> Self {
        Self {
            error,
            prompt_dispatch: super::ipc::PromptDispatch::NotStarted,
        }
    }

    pub fn unknown(error: E) -> Self {
        Self {
            error,
            prompt_dispatch: super::ipc::PromptDispatch::Unknown,
        }
    }

    pub fn map<F>(self, map: impl FnOnce(E) -> F) -> PromptSendError<F> {
        PromptSendError {
            error: map(self.error),
            prompt_dispatch: self.prompt_dispatch,
        }
    }
}
