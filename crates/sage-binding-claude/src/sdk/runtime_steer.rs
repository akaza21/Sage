use super::{SdkBridge, Sent, sdk_frame};
use crate::sdk::bridge::SteerState;
use sage_acp_core::{
    AdapterEgress, AdapterEvent, AdapterRuntimeError, EgressResolution, EgressToken,
};

const STEER_REQUESTS: u64 = 1 << 62;

struct OpenSteer {
    uuid: String,
    request_id: u64,
    waiting: bool,
}

pub(super) struct Steering {
    open: Vec<OpenSteer>,
    unsent: Vec<u64>,
    next: u64,
}

impl Default for Steering {
    fn default() -> Self {
        Self {
            open: Vec::new(),
            unsent: Vec::new(),
            next: STEER_REQUESTS,
        }
    }
}

fn response(request_id: u64, accepted: bool) -> AdapterEvent {
    AdapterEvent::SteerResponse {
        request_id,
        accepted,
    }
}

impl Steering {
    pub(super) fn egress(
        &mut self,
        bridge: &mut SdkBridge,
        prompt: &sage_acp_core::Prompt,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        let text = prompt.resources.inline(prompt.as_str());
        let (sdk, uuid) = bridge
            .steer(&text)
            .map_err(|_| AdapterRuntimeError::Operation)?;
        let frame = match sdk_frame(&sdk) {
            Ok(frame) => frame,
            Err(error) => {
                bridge.undo(&Sent::Steer(uuid));
                return Err(error);
            }
        };
        let request_id = self.next;
        self.next += 1;
        self.open.push(OpenSteer {
            uuid,
            request_id,
            waiting: false,
        });
        Ok(AdapterEgress::new(frame, EgressToken::request(request_id)))
    }

    pub(super) fn answers(&mut self, steers: Vec<(String, SteerState)>) -> Vec<AdapterEvent> {
        let mut answers: Vec<_> = std::mem::take(&mut self.unsent)
            .into_iter()
            .map(|request_id| response(request_id, false))
            .collect();
        for (uuid, state) in steers {
            let Some(index) = self.open.iter().position(|open| open.uuid == uuid) else {
                continue;
            };
            let request_id = self.open[index].request_id;
            let waited = self.open[index].waiting;
            self.open[index].waiting = true;
            if state != SteerState::Waiting {
                self.open.swap_remove(index);
            }
            match state {
                SteerState::Waiting if !waited => {
                    answers.push(AdapterEvent::SteerWaiting { request_id });
                }
                SteerState::Read => answers.push(response(request_id, true)),
                SteerState::Dropped if !waited => answers.push(response(request_id, false)),
                _ => {}
            }
        }
        answers
    }

    pub(super) fn resolve(
        &mut self,
        token: &EgressToken,
        resolution: EgressResolution,
        bridge: Option<&mut SdkBridge>,
    ) -> bool {
        let Some(index) = token
            .request_id()
            .and_then(|id| self.open.iter().position(|open| open.request_id == id))
        else {
            return false;
        };
        if matches!(
            resolution,
            EgressResolution::QueueRejected | EgressResolution::WriteZeroBytes
        ) {
            let OpenSteer {
                uuid, request_id, ..
            } = self.open.swap_remove(index);
            self.unsent.push(request_id);
            if let Some(bridge) = bridge {
                bridge.undo(&Sent::Steer(uuid));
            }
        }
        true
    }
}
