use crate::{AdapterBatchJournal, NonfatalRefusal, PromptWrite};
use sage_acp_protocol::contract::RequiredText;

use super::{DriverError, HarnessProcess, PreparedProcessWrite, PreparedWriteError};

impl<H: HarnessProcess, J: AdapterBatchJournal> PreparedProcessWrite<H, J> {
    pub async fn dispatch_once(
        &mut self,
        now_millis: i64,
    ) -> Result<PromptWrite, PreparedWriteError> {
        self.turn.dispatch.begin_send(now_millis).await?;
        self.write_prompt(now_millis).await
    }

    pub(crate) async fn retry_send_projection(
        &mut self,
        now_millis: i64,
    ) -> Result<PromptWrite, PreparedWriteError> {
        self.turn.dispatch.retry_projection()?;
        self.write_prompt(now_millis).await
    }

    async fn write_prompt(&mut self, now_millis: i64) -> Result<PromptWrite, PreparedWriteError> {
        let turn_id = self.turn.dispatch.turn_id();
        let (prompt, access_mode) = self.delivery.begin_write(turn_id)?;
        let client_message_id = RequiredText::new("clientMessageId", turn_id.as_str().to_owned())
            .map_err(|_| PreparedWriteError::Intent)?;
        let driver = &mut self.turn.driver;
        match driver.dispatch_prompt_with_access_mode(prompt, client_message_id, access_mode) {
            Ok(progress) => match (progress.written_frames, progress.zero_byte_failures) {
                (1, 0) => Ok(PromptWrite::Complete),
                (0, 1) => Ok(PromptWrite::ZeroBytes),
                _ => Err(PreparedWriteError::Intent),
            },
            Err(DriverError::TeardownRequired(_)) if driver.first_delivery_unknown().is_some() => {
                Ok(PromptWrite::PossibleBytes)
            }
            Err(refused @ DriverError::Refused(NonfatalRefusal::SignIn)) => {
                let failed = driver.fail_unwritten_prompt_for_sign_in(now_millis).await;
                Err(PreparedWriteError::Driver(failed.err().unwrap_or(refused)))
            }
            Err(error) => Err(PreparedWriteError::Driver(error)),
        }
    }
}
