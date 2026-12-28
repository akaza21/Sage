//! Repeated reads over one connection: asks only for what changed since the last answer.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use sage_core::sync::lock;
use sage_host_protocol::rpc::{
    ChangedRead, HostRequest, HostResponse, HostRpcError, MAX_KEPT_READS,
};
use serde::Deserialize;
use serde_json::Value;

type LastAnswer = Arc<tokio::sync::Mutex<Option<(u64, Value)>>>;

#[derive(Default)]
pub(crate) struct KeptAnswers(Mutex<VecDeque<(HostRequest, LastAnswer)>>);

impl KeptAnswers {
    pub(crate) fn of(&self, read: &HostRequest) -> LastAnswer {
        let mut kept = lock(&self.0);
        let found = kept.iter().position(|(other, _)| other == read);
        let entry = found
            .and_then(|at| kept.remove(at))
            .unwrap_or_else(|| (read.clone(), LastAnswer::default()));
        let answer = Arc::clone(&entry.1);
        kept.push_back(entry);
        if kept.len() > MAX_KEPT_READS {
            kept.pop_front();
        }
        answer
    }
}

pub(crate) fn full_answer(
    last: &mut Option<(u64, Value)>,
    read: ChangedRead,
) -> Result<HostResponse, HostRpcError> {
    let unreadable = |message: String| HostRpcError::InvalidRequest { message };
    let mut answer = last.take().map_or(Value::Null, |(_, answer)| answer);
    (read.changes.apply(&mut answer)).map_err(|error| unreadable(error.to_string()))?;
    let response = HostResponse::deserialize(&answer).map_err(|e| unreadable(e.to_string()))?;
    *last = Some((read.version, answer));
    Ok(response)
}
