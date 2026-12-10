use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::Instant;

use super::{ControlError, ControlFault, INTERVAL, Shared};
use crate::blocking::ObjectError;

#[derive(Debug, Default)]
pub(in crate::blocking) struct Clients {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct State {
    closed: bool,
    connections: Vec<Weak<Shared>>,
    failure: Option<ControlError>,
}

impl Clients {
    pub(super) fn register(&self, shared: &Arc<Shared>) -> Result<(), ControlError> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.closed {
            return Err(libtmux_core::Error::Closed.into());
        }
        state.connections.retain(|entry| {
            entry
                .upgrade()
                .is_some_and(|shared| !shared.ended.load(Ordering::Acquire))
        });
        state.connections.push(Arc::downgrade(shared));
        Ok(())
    }

    fn finished(&self, shared: &Shared) {
        let failure = shared
            .lock()
            .cleanup
            .as_ref()
            .and_then(|result| result.as_ref().err())
            .cloned();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.failure.is_none() {
            state.failure = failure;
        }
        shared.ended.store(true, Ordering::Release);
        self.changed.notify_all();
    }

    pub(in crate::blocking) fn shutdown(&self) -> Result<(), ObjectError> {
        let deadline = Instant::now() + libtmux_core::supervision::CLEANUP_ALLOWANCE;
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.closed = true;
        for shared in state.connections.iter().filter_map(Weak::upgrade) {
            shared.stop.store(true, Ordering::Release);
        }
        loop {
            let pending = state
                .connections
                .iter()
                .filter_map(Weak::upgrade)
                .any(|shared| !shared.ended.load(Ordering::Acquire));
            if !pending {
                return state
                    .failure
                    .clone()
                    .map_or(Ok(()), |error| Err(error.into()));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(state
                    .failure
                    .clone()
                    .map_or(ObjectError::ShutdownPending, |error| error.pending().into()));
            }
            state = self
                .changed
                .wait_timeout(state, remaining.min(INTERVAL))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

pub(super) struct Completion(pub(super) Arc<Shared>);

impl Drop for Completion {
    fn drop(&mut self) {
        {
            let mut state = self.0.lock();
            if state.cleanup.is_none() {
                let error = ControlError::protocol(ControlFault::Disconnected, true);
                state.terminal = Some(error.clone());
                state.cleanup = Some(Err(error));
                self.0.changed.notify_all();
            }
        }
        self.0.native_server.core.control_clients.finished(&self.0);
    }
}

pub(super) struct Pid {
    pids: Arc<Mutex<HashSet<u32>>>,
    pid: u32,
}

impl Pid {
    pub(super) fn new(pids: Arc<Mutex<HashSet<u32>>>, pid: u32) -> Self {
        pids.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(pid);
        Self { pids, pid }
    }
}

impl Drop for Pid {
    fn drop(&mut self) {
        self.pids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.pid);
    }
}
