use sage_core::sync::lock;
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

use crate::contract::{RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeOwner {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
}

impl RuntimeOwner {
    pub fn id_bytes(&self) -> usize {
        self.project_id.as_str().len()
            + self.chat_id.as_str().len()
            + self.session_id.as_str().len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveAllocation {
    pub tree: RuntimeOwner,
    pub turn_id: Option<SageTurnId>,
    pub turn_reserved: bool,
    /// When the tree last had no Turn: its reservation or its last Turn's
    /// end. None while a Turn is reserved.
    pub idle_since: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SchedulerError {
    #[error("the one-tree operational slot is occupied")]
    TreeCapacity,
    #[error("the one-running-Turn operational slot is occupied")]
    TurnCapacity,
    #[error("the runtime owner or epoch is stale")]
    StaleOwner,
    #[error("the monotonic scheduler token is stale")]
    StaleToken,
    #[error("the monotonic scheduler token is exhausted")]
    TokenExhausted,
    #[error("a Turn still owns the tree")]
    TurnStillActive,
}

#[derive(Debug, Clone)]
pub struct Scheduler {
    inner: Arc<Mutex<State>>,
}

#[derive(Debug)]
struct State {
    next_token: u64,
    tree: Option<TreeSlot>,
    turn: Option<TurnSlot>,
    idle_since: Instant,
}

#[derive(Debug)]
struct TreeSlot {
    token: u64,
    owner: RuntimeOwner,
    draining: bool,
}

#[derive(Debug)]
struct TurnSlot {
    token: u64,
    tree_token: u64,
    turn_id: Option<SageTurnId>,
}

/// Dropping a lease or a reservation never frees its slot: only proven
/// zero-process convergence, a durable terminal or explicit recovery does.
#[derive(Debug)]
pub struct TreeLease {
    inner: Arc<Mutex<State>>,
    token: u64,
    owner: RuntimeOwner,
}

#[derive(Debug)]
pub struct TurnReservation {
    inner: Arc<Mutex<State>>,
    token: u64,
    tree_token: u64,
}

#[derive(Debug)]
pub struct RunningTurnLease {
    inner: Arc<Mutex<State>>,
    token: u64,
    tree_token: u64,
    turn_id: SageTurnId,
}

impl State {
    fn leased_tree(&mut self, lease: &TreeLease) -> Result<&mut TreeSlot, SchedulerError> {
        let tree = self.tree.as_mut().ok_or(SchedulerError::StaleToken)?;
        if tree.token != lease.token || tree.owner != lease.owner {
            return Err(SchedulerError::StaleOwner);
        }
        Ok(tree)
    }

    fn idle_tree(&mut self) -> Result<&mut TreeSlot, SchedulerError> {
        if self.turn.is_some() {
            return Err(SchedulerError::TurnStillActive);
        }
        self.tree.as_mut().ok_or(SchedulerError::StaleToken)
    }

    fn reserved_turn(
        &mut self,
        token: u64,
        tree_token: u64,
    ) -> Result<&mut TurnSlot, SchedulerError> {
        self.turn
            .as_mut()
            .filter(|turn| turn.token == token && turn.tree_token == tree_token)
            .ok_or(SchedulerError::StaleToken)
    }

    fn clear_turn(
        &mut self,
        token: u64,
        tree_token: u64,
        turn_id: Option<&SageTurnId>,
    ) -> Result<(), SchedulerError> {
        if self.reserved_turn(token, tree_token)?.turn_id.as_ref() != turn_id {
            return Err(SchedulerError::StaleToken);
        }
        self.turn = None;
        self.idle_since = Instant::now();
        Ok(())
    }
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl Scheduler {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(State {
                next_token: 1,
                tree: None,
                turn: None,
                idle_since: Instant::now(),
            })),
        }
    }

    pub fn reserve_tree(&self, owner: RuntimeOwner) -> Result<TreeLease, SchedulerError> {
        let mut state = self.lock();
        if state.tree.is_some() {
            return Err(SchedulerError::TreeCapacity);
        }
        let token = take_token(&mut state)?;
        state.tree = Some(TreeSlot {
            token,
            owner: owner.clone(),
            draining: false,
        });
        state.idle_since = Instant::now();
        drop(state);
        Ok(TreeLease {
            inner: Arc::clone(&self.inner),
            token,
            owner,
        })
    }

    pub fn active(&self) -> Option<ActiveAllocation> {
        let state = self.lock();
        state.tree.as_ref().map(|tree| ActiveAllocation {
            tree: tree.owner.clone(),
            turn_id: state.turn.as_ref().and_then(|turn| turn.turn_id.clone()),
            turn_reserved: state.turn.is_some(),
            idle_since: state.turn.is_none().then_some(state.idle_since),
        })
    }

    pub fn begin_idle_drain(&self, owner: &RuntimeOwner) -> Result<(), SchedulerError> {
        let mut state = self.lock();
        let tree = state.idle_tree()?;
        if &tree.owner != owner {
            return Err(SchedulerError::StaleOwner);
        }
        if tree.draining {
            return Err(SchedulerError::TreeCapacity);
        }
        tree.draining = true;
        Ok(())
    }

    pub fn cancel_idle_drain(&self, owner: &RuntimeOwner) -> Result<(), SchedulerError> {
        let mut state = self.lock();
        let tree = state.idle_tree()?;
        if &tree.owner != owner || !tree.draining {
            return Err(SchedulerError::StaleOwner);
        }
        tree.draining = false;
        Ok(())
    }

    pub fn project_switched(&self, _active_project: &SageProjectId) {
        // A project switch changes only the disposable projection. A running
        // Turn and its tree retain both global slots in the background.
    }

    /// Releases the exact scheduler tree after durable terminalization and a
    /// native zero-process proof. This is the only recovery path allowed to
    /// clear an active Turn together with its failed runtime tree.
    pub fn recover_owner_after_zero_process(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<(), SchedulerError> {
        let mut state = self.lock();
        let Some(tree) = state.tree.as_ref() else {
            return Ok(());
        };
        if &tree.owner != owner {
            return Err(SchedulerError::StaleOwner);
        }
        if state
            .turn
            .as_ref()
            .is_some_and(|turn| turn.tree_token != tree.token)
        {
            return Err(SchedulerError::StaleToken);
        }
        state.turn = None;
        state.tree = None;
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        lock(&self.inner)
    }
}

impl TreeLease {
    pub fn owner(&self) -> &RuntimeOwner {
        &self.owner
    }

    pub fn reserve_turn(&self) -> Result<TurnReservation, SchedulerError> {
        let mut state = lock(&self.inner);
        if state.leased_tree(self)?.draining {
            return Err(SchedulerError::TreeCapacity);
        }
        if state.turn.is_some() {
            return Err(SchedulerError::TurnCapacity);
        }
        let token = take_token(&mut state)?;
        state.turn = Some(TurnSlot {
            token,
            tree_token: self.token,
            turn_id: None,
        });
        drop(state);
        Ok(TurnReservation {
            inner: Arc::clone(&self.inner),
            token,
            tree_token: self.token,
        })
    }

    /// Stops new Turn reservations after the durable session-close intent has
    /// committed. An already-owned Turn remains charged until its own durable
    /// terminal, allowing cancellation/teardown to converge in order.
    pub fn begin_draining(&self) -> Result<(), SchedulerError> {
        lock(&self.inner).leased_tree(self)?.draining = true;
        Ok(())
    }

    pub fn zero_process_converged(self) -> Result<(), SchedulerError> {
        self.release()
    }

    pub fn zero_process_converged_retained(self) -> Result<(), (Self, SchedulerError)> {
        let released = self.release();
        released.map_err(|error| (self, error))
    }

    fn release(&self) -> Result<(), SchedulerError> {
        let mut state = lock(&self.inner);
        state.leased_tree(self)?;
        state.idle_tree()?;
        state.tree = None;
        Ok(())
    }
}

impl TurnReservation {
    #[cfg(any(test, feature = "test-support"))]
    pub fn bind(self, turn_id: SageTurnId) -> Result<RunningTurnLease, SchedulerError> {
        self.bind_retained(turn_id).map_err(|(_, error)| error)
    }

    pub fn bind_retained(
        self,
        turn_id: SageTurnId,
    ) -> Result<RunningTurnLease, (Self, SchedulerError)> {
        if let Err(error) = self.assign(&turn_id) {
            return Err((self, error));
        }
        Ok(RunningTurnLease {
            inner: self.inner,
            token: self.token,
            tree_token: self.tree_token,
            turn_id,
        })
    }

    fn assign(&self, turn_id: &SageTurnId) -> Result<(), SchedulerError> {
        let mut state = lock(&self.inner);
        let turn = state.reserved_turn(self.token, self.tree_token)?;
        if turn.turn_id.is_some() {
            return Err(SchedulerError::TurnCapacity);
        }
        turn.turn_id = Some(turn_id.clone());
        Ok(())
    }

    pub fn abort_before_durable_commit(self) -> Result<(), SchedulerError> {
        lock(&self.inner).clear_turn(self.token, self.tree_token, None)
    }
}

impl RunningTurnLease {
    pub fn terminal_committed(self) -> Result<(), SchedulerError> {
        let mut state = lock(&self.inner);
        if state.tree.as_ref().map(|tree| tree.token) != Some(self.tree_token) {
            return Err(SchedulerError::StaleToken);
        }
        state.clear_turn(self.token, self.tree_token, Some(&self.turn_id))
    }
}

fn take_token(state: &mut State) -> Result<u64, SchedulerError> {
    let token = state.next_token;
    state.next_token = state
        .next_token
        .checked_add(1)
        .filter(|next| *next <= i64::MAX as u64)
        .ok_or(SchedulerError::TokenExhausted)?;
    Ok(token)
}

#[cfg(test)]
mod tests;
