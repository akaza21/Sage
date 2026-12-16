use serde_json::{Value, json};

use sage_acp_core::ScopePolicy;

pub const MAX_LEASES: usize = 4;
const MAX_THREADS_PER_LEASE: usize = 16;
const MAX_PENDING_PER_LEASE: usize = 64;
const MAX_SERVER_REQUESTS_PER_LEASE: usize = 64;
const MAX_HOST_PENDING: usize = 16;
const MAX_THREAD_ID_BYTES: usize = 512;
const MAX_OWN_ID_BYTES: usize = 128;
const MAX_SERVER_REQUEST_ID_BYTES: usize = 128;
const NO_OWNER_CODE: i64 = -32001;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LeaseSlot {
    index: u8,
    generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RouterError {
    #[error("the shared host has no free lease")]
    Full,
    #[error("the lease is not admitted")]
    UnknownLease,
    #[error("the frame is not a JSON-RPC message")]
    Malformed,
    #[error("the lease owns too many threads")]
    ThreadsFull,
    #[error("another lease owns the thread")]
    ThreadOwned,
    #[error("too many requests are waiting")]
    PendingFull,
    #[error("the lease answered a request it was never given")]
    ForeignAnswer,
    #[error("the host handshake has not completed")]
    HandshakePending,
}

#[derive(Debug, PartialEq)]
pub enum Outbound {
    Write(Value),
    Answer(Value),
    Drop,
}

#[derive(Debug, Default, PartialEq)]
pub struct Routed {
    pub deliveries: Vec<(LeaseSlot, Value)>,
    pub replies: Vec<Value>,
    pub host: Option<Value>,
    pub fault: Option<(LeaseSlot, RouterError)>,
}

struct Pending {
    host_id: u64,
    own_id: Value,
    opens: bool,
    is_fork: bool,
}

#[derive(Default)]
struct Lease {
    generation: u64,
    threads: Vec<String>,
    forked_threads: Vec<String>,
    requests: Vec<Pending>,
    server_requests: Vec<Value>,
}

pub struct HostRouter<P> {
    policy: P,
    leases: [Option<Lease>; MAX_LEASES],
    next_host_id: u64,
    host_pending: Vec<u64>,
    handshake: Option<Value>,
}

fn slot_of(index: usize, lease: &Lease) -> LeaseSlot {
    LeaseSlot {
        index: index as u8,
        generation: lease.generation,
    }
}

fn refusal(id: Value) -> Value {
    json!({"id": id, "error": {"code": NO_OWNER_CODE, "message": "no chat can answer this request"}})
}

impl<P: ScopePolicy> HostRouter<P> {
    pub fn new(policy: P) -> Self {
        Self {
            policy,
            leases: Default::default(),
            next_host_id: 1,
            host_pending: Vec::new(),
            handshake: None,
        }
    }

    pub fn set_handshake(&mut self, result: Value) {
        self.handshake = Some(result);
    }

    pub fn host_request_id(&mut self) -> Result<u64, RouterError> {
        if self.host_pending.len() >= MAX_HOST_PENDING {
            return Err(RouterError::PendingFull);
        }
        let id = self.take_host_id();
        self.host_pending.push(id);
        Ok(id)
    }

    pub fn admit(&mut self) -> Result<LeaseSlot, RouterError> {
        let index = self
            .leases
            .iter()
            .position(Option::is_none)
            .ok_or(RouterError::Full)?;
        let generation = self.take_host_id();
        self.leases[index] = Some(Lease {
            generation,
            ..Lease::default()
        });
        Ok(LeaseSlot {
            index: index as u8,
            generation,
        })
    }

    pub fn leases(&self) -> usize {
        self.leases.iter().flatten().count()
    }

    pub fn release(&mut self, slot: LeaseSlot) -> Result<(Vec<String>, Vec<Value>), RouterError> {
        self.lease_mut(slot)?;
        let lease = self.leases[usize::from(slot.index)]
            .take()
            .ok_or(RouterError::UnknownLease)?;
        let refusals = lease.server_requests.into_iter().map(refusal).collect();
        Ok((lease.threads, refusals))
    }

    pub fn owner(&self, thread: &str) -> Option<LeaseSlot> {
        self.leases.iter().enumerate().find_map(|(index, lease)| {
            lease
                .as_ref()
                .filter(|lease| lease.threads.iter().any(|owned| owned == thread))
                .map(|lease| slot_of(index, lease))
        })
    }

    pub fn bind_thread(&mut self, slot: LeaseSlot, thread: &str) -> Result<(), RouterError> {
        if thread.len() > MAX_THREAD_ID_BYTES {
            return Err(RouterError::Malformed);
        }
        if self.owner(thread).is_some_and(|owner| owner != slot) {
            return Err(RouterError::ThreadOwned);
        }
        let lease = self.lease_mut(slot)?;
        if !lease.threads.iter().any(|owned| owned == thread) {
            if lease.threads.len() >= MAX_THREADS_PER_LEASE {
                return Err(RouterError::ThreadsFull);
            }
            lease.threads.push(thread.to_owned());
        }
        Ok(())
    }

    pub fn outbound(&mut self, slot: LeaseSlot, mut frame: Value) -> Result<Outbound, RouterError> {
        let method = frame
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let id = frame.get("id").cloned();
        self.lease_mut(slot)?;
        match (method, id) {
            (Some(method), Some(id)) if self.policy.is_handshake_request(&method) => {
                let result = self
                    .handshake
                    .clone()
                    .ok_or(RouterError::HandshakePending)?;
                Ok(Outbound::Answer(json!({"id": id, "result": result})))
            }
            (Some(method), Some(own_id)) => {
                if !own_id.is_u64()
                    && !own_id
                        .as_str()
                        .is_some_and(|id| id.len() <= MAX_OWN_ID_BYTES)
                {
                    return Err(RouterError::Malformed);
                }
                if self.lease_mut(slot)?.requests.len() >= MAX_PENDING_PER_LEASE {
                    return Err(RouterError::PendingFull);
                }
                if let Some(thread) = self.policy.thread_released(&frame).map(str::to_owned) {
                    let lease = self.lease_mut(slot)?;
                    lease.threads.retain(|owned| *owned != thread);
                    if let Some(pos) = lease.forked_threads.iter().position(|id| id == &thread) {
                        // FF1: releasing a committed fork hands off routing ownership without
                        // unsubscribing it in the shared app-server so the child's thread/resume
                        // finds the freshly forked thread in memory even before rollout flush.
                        lease.forked_threads.swap_remove(pos);
                        return Ok(Outbound::Answer(json!({"id": own_id, "result": {}})));
                    }
                }
                let host_id = self.take_host_id();
                let opens = self.policy.opens_thread(&method);
                let is_fork = self.policy.is_fork_request(&method);
                let pending = Pending {
                    host_id,
                    own_id,
                    opens,
                    is_fork,
                };
                self.lease_mut(slot)?.requests.push(pending);
                frame["id"] = json!(host_id);
                Ok(Outbound::Write(frame))
            }
            (None, Some(id)) => {
                let lease = self.lease_mut(slot)?;
                let index = lease
                    .server_requests
                    .iter()
                    .position(|owned| *owned == id)
                    .ok_or(RouterError::ForeignAnswer)?;
                lease.server_requests.swap_remove(index);
                Ok(Outbound::Write(frame))
            }
            (Some(method), None) if self.policy.is_handshake_notification(&method) => {
                Ok(Outbound::Drop)
            }
            (Some(_), None) => Ok(Outbound::Write(frame)),
            (None, None) => Err(RouterError::Malformed),
        }
    }

    pub fn inbound(&mut self, frame: Value) -> Result<Routed, RouterError> {
        let has_method = frame.get("method").is_some_and(Value::is_string);
        let mut routed = Routed::default();
        match (has_method, frame.get("id").cloned()) {
            (false, Some(id)) => self.response(&mut routed, frame, &id),
            (true, _) => self.dispatch(&mut routed, frame),
            (false, None) => return Err(RouterError::Malformed),
        }
        Ok(routed)
    }

    fn response(&mut self, routed: &mut Routed, mut frame: Value, id: &Value) {
        let Some(host_id) = id.as_u64() else {
            return;
        };
        if let Some(at) = self.host_pending.iter().position(|owned| *owned == host_id) {
            self.host_pending.swap_remove(at);
            routed.host = Some(frame);
            return;
        }
        let found = self
            .leases
            .iter_mut()
            .enumerate()
            .find_map(|(index, lease)| {
                let lease = lease.as_mut()?;
                let at = lease
                    .requests
                    .iter()
                    .position(|pending| pending.host_id == host_id)?;
                Some((slot_of(index, lease), lease.requests.swap_remove(at)))
            });
        let Some((slot, pending)) = found else {
            return;
        };
        let opened = frame
            .get("result")
            .filter(|_| pending.opens)
            .and_then(|result| self.policy.thread_in_result(result))
            .map(str::to_owned);
        frame["id"] = pending.own_id;
        routed.deliveries.push((slot, frame));
        if let Some(thread) = opened {
            self.bind_into(routed, slot, &thread);
            if pending.is_fork
                && let Ok(lease) = self.lease_mut(slot)
                && !lease.forked_threads.iter().any(|id| id == &thread)
                && lease.forked_threads.len() < MAX_THREADS_PER_LEASE
            {
                lease.forked_threads.push(thread);
            }
        }
    }

    fn dispatch(&mut self, routed: &mut Routed, frame: Value) {
        let Some(thread) = self.policy.thread_of(&frame).map(str::to_owned) else {
            self.unscoped(routed, frame);
            return;
        };
        if let Some(resolved) = self.policy.request_resolved(&frame) {
            for lease in self.leases.iter_mut().flatten() {
                lease.server_requests.retain(|open| open != resolved);
            }
        }
        let Some(slot) = self.owner(&thread) else {
            if let Some(id) = frame.get("id") {
                routed.replies.push(refusal(id.clone()));
            }
            return;
        };
        let child = self.policy.child_announced(&frame).map(str::to_owned);
        let closed = self.policy.thread_closed(&frame) == Some(thread.as_str());
        self.deliver(routed, slot, frame);
        if let Some(child) = child {
            self.bind_into(routed, slot, &child);
        }
        if closed && let Ok(lease) = self.lease_mut(slot) {
            lease.threads.retain(|owned| *owned != thread);
        }
    }

    fn unscoped(&mut self, routed: &mut Routed, frame: Value) {
        let Some(id) = frame.get("id").cloned() else {
            if !is_safe_unscoped_broadcast(&frame) {
                tracing::warn!("Shared host dropped malformed unscoped broadcast before fan-out");
                return;
            }
            for slot in self.slots() {
                routed.deliveries.push((slot, frame.clone()));
            }
            return;
        };
        routed.replies.push(refusal(id));
    }

    fn deliver(&mut self, routed: &mut Routed, slot: LeaseSlot, frame: Value) {
        let Ok(lease) = self.lease_mut(slot) else {
            return;
        };
        if let Some(id) = frame.get("id").filter(|_| frame.get("method").is_some()) {
            let id_bytes = serde_json::to_vec(id).map_or(usize::MAX, |bytes| bytes.len());
            if lease.server_requests.len() >= MAX_SERVER_REQUESTS_PER_LEASE
                || id_bytes > MAX_SERVER_REQUEST_ID_BYTES
            {
                routed.replies.push(refusal(id.clone()));
                return;
            }
            lease.server_requests.push(id.clone());
        }
        routed.deliveries.push((slot, frame));
    }

    fn bind_into(&mut self, routed: &mut Routed, slot: LeaseSlot, thread: &str) {
        if let Err(error) = self.bind_thread(slot, thread) {
            routed.fault = Some((slot, error));
        }
    }

    fn take_host_id(&mut self) -> u64 {
        let id = self.next_host_id;
        self.next_host_id += 1;
        id
    }

    fn slots(&self) -> Vec<LeaseSlot> {
        self.leases
            .iter()
            .enumerate()
            .filter_map(|(index, lease)| lease.as_ref().map(|lease| slot_of(index, lease)))
            .collect()
    }

    fn lease_mut(&mut self, slot: LeaseSlot) -> Result<&mut Lease, RouterError> {
        self.leases
            .get_mut(usize::from(slot.index))
            .and_then(Option::as_mut)
            .filter(|lease| lease.generation == slot.generation)
            .ok_or(RouterError::UnknownLease)
    }
}

fn is_safe_unscoped_broadcast(frame: &Value) -> bool {
    let Some(object) = frame.as_object() else {
        return false;
    };
    if object.contains_key("result") || object.contains_key("error") {
        return false;
    }
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return false;
    };
    if method.is_empty()
        || method.len() > sage_core::limits::LIMITS.wire.method_bytes as usize
        || method.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return false;
    }
    object.get("params").is_none_or(Value::is_object)
}
