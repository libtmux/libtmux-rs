use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Instant;

use crate::{CancellationToken, ChannelWait};

use crate::{ObjectError, ServerGeneration};

#[derive(Debug, Default)]
pub(crate) struct ChannelWaits {
    registry: Arc<Registry>,
}

#[derive(Debug, Default)]
struct Registry {
    state: Mutex<State>,
    active: Mutex<HashMap<u64, (ServerGeneration, CancellationToken)>>,
    drained: Condvar,
}

impl Registry {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Default)]
struct State {
    next: u64,
    reported: u64,
    next_parked: u64,
    closed: bool,
    signals: HashMap<(ServerGeneration, String), Arc<Signal>>,
    generation: Option<ServerGeneration>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GenerationObservation {
    ticket: u64,
    previous: Option<ServerGeneration>,
}

impl ChannelWaits {
    pub(crate) fn begin_observation(&self) -> GenerationObservation {
        let mut state = self.registry.state();
        state.next += 1;
        GenerationObservation {
            ticket: state.next,
            previous: state.generation,
        }
    }

    pub(crate) fn observed_generation(
        &self,
        observation: GenerationObservation,
        generation: ServerGeneration,
    ) -> Result<(), ObjectError> {
        let mut state = self.registry.state();
        let superseded =
            observation.ticket < state.reported || state.generation != observation.previous;
        state.reported = state.reported.max(observation.ticket);
        if superseded {
            if let Some(found) = state.generation.filter(|found| *found != generation) {
                return Err(ObjectError::ServerGenerationChanged {
                    expected: generation,
                    found,
                });
            }
        }
        if state.generation != Some(generation) {
            for (owner, token) in self
                .registry
                .active
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .values()
            {
                if *owner != generation {
                    token.cancel();
                }
            }
            state.signals.retain(|(owner, _), signal| {
                if *owner == generation {
                    return true;
                }
                signal.finish(Completion::Replaced(generation));
                false
            });
        }
        state.generation = Some(generation);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::ChannelWaits;
    use crate::{ObjectError, ServerGeneration};

    #[test]
    fn a_late_observation_cannot_restore_a_replaced_generation() {
        for stale_registered_last in [false, true] {
            let waits = ChannelWaits::default();
            let original = ServerGeneration::from_raw(12, 1);
            let replacement = ServerGeneration::from_raw(13, 1);
            waits
                .observed_generation(waits.begin_observation(), original)
                .expect("initial generation");
            let first = waits.begin_observation();
            let second = waits.begin_observation();
            let (stale, fresh) = if stale_registered_last {
                (second, first)
            } else {
                (first, second)
            };
            waits
                .observed_generation(fresh, replacement)
                .expect("replacement generation");
            assert!(matches!(
                waits.observed_generation(stale, original),
                Err(ObjectError::ServerGenerationChanged { expected, found })
                    if expected == original && found == replacement
            ));
            waits
                .observed_generation(waits.begin_observation(), replacement)
                .expect("the replacement remains current");
        }
    }
}

/// The registry and the native child share this reservation until cleanup completes.
#[derive(Debug)]
pub(crate) struct Reservation {
    registry: Weak<Registry>,
    id: u64,
    pub(crate) cancellation: CancellationToken,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(registry) = self.registry.upgrade() {
            registry
                .active
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&self.id);
            registry.drained.notify_all();
        }
    }
}

#[derive(Debug, Default)]
enum Completion {
    #[default]
    Pending,
    Signalled,
    Failed(Option<ObjectError>),
    Replaced(ServerGeneration),
    Closed,
}

#[derive(Debug, Default)]
struct SignalState {
    callers: usize,
    reservation: Option<Arc<Reservation>>,
    completion: Completion,
}

#[derive(Debug, Default)]
pub(crate) struct Signal {
    state: Mutex<SignalState>,
    changed: Condvar,
}

// Keep a reservation with an unheard signal until another caller takes it.
impl Signal {
    fn state(&self) -> MutexGuard<'_, SignalState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn finish(&self, completion: Completion) -> usize {
        let mut state = self.state();
        if state.callers != 0 || !matches!(completion, Completion::Signalled) {
            state.reservation.take();
        }
        state.completion = completion;
        self.changed.notify_all();
        state.callers
    }

    pub(crate) fn wait(
        &self,
        generation: ServerGeneration,
        deadline: Instant,
    ) -> Result<Option<ChannelWait>, ObjectError> {
        let state = self.state();
        let (mut state, _) = self
            .changed
            .wait_timeout_while(
                state,
                deadline.saturating_duration_since(Instant::now()),
                |s| matches!(s.completion, Completion::Pending),
            )
            .unwrap_or_else(PoisonError::into_inner);
        state.callers -= 1;
        match &mut state.completion {
            Completion::Signalled => Ok(Some(ChannelWait::Signalled)),
            Completion::Pending => Ok(Some(ChannelWait::TimedOut)),
            Completion::Closed => Err(libtmux_core::Error::Closed.into()),
            Completion::Replaced(found) => Err(ObjectError::ServerGenerationChanged {
                expected: generation,
                found: *found,
            }),
            Completion::Failed(error) => error.take().map_or(Ok(None), Err),
        }
    }
}

pub(crate) enum Join {
    Kept,
    Waiting(Arc<Signal>, Option<Arc<Reservation>>),
}

impl ChannelWaits {
    fn validate(state: &State, generation: ServerGeneration) -> Result<(), ObjectError> {
        if state.closed {
            return Err(libtmux_core::Error::Closed.into());
        }
        if let Some(found) = state.generation.filter(|&found| found != generation) {
            return Err(ObjectError::ServerGenerationChanged {
                expected: generation,
                found,
            });
        }
        Ok(())
    }

    fn reservation(
        &self,
        state: &mut State,
        generation: ServerGeneration,
        limit: usize,
    ) -> Result<Arc<Reservation>, ObjectError> {
        Self::validate(state, generation)?;
        let mut active = self
            .registry
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if active.len() >= limit {
            return Err(ObjectError::ParkedLimitExceeded { limit });
        }
        state.next_parked += 1;
        let id = state.next_parked;
        let cancellation = CancellationToken::default();
        active.insert(id, (generation, cancellation.clone()));
        Ok(Arc::new(Reservation {
            id,
            cancellation,
            registry: Arc::downgrade(&self.registry),
        }))
    }

    pub(crate) fn reserve(
        &self,
        generation: ServerGeneration,
        limit: usize,
    ) -> Result<Arc<Reservation>, ObjectError> {
        self.reservation(&mut self.registry.state(), generation, limit)
    }

    pub(crate) fn join(
        &self,
        generation: ServerGeneration,
        name: &str,
        limit: usize,
    ) -> Result<Join, ObjectError> {
        let mut state = self.registry.state();
        Self::validate(&state, generation)?;
        let key = (generation, name.to_owned());
        if let Some(signal) = state.signals.get(&key).cloned() {
            let mut shared = signal.state();
            if matches!(shared.completion, Completion::Signalled) {
                state.signals.remove(&key);
                return Ok(Join::Kept);
            }
            shared.callers += 1;
            drop(shared);
            return Ok(Join::Waiting(signal, None));
        }
        let reservation = self.reservation(&mut state, generation, limit)?;
        let signal = Arc::new(Signal::default());
        {
            let mut pending = signal.state();
            pending.callers = 1;
            pending.reservation = Some(Arc::clone(&reservation));
        }
        state.signals.insert(key, Arc::clone(&signal));
        Ok(Join::Waiting(signal, Some(reservation)))
    }

    pub(crate) fn finish(
        &self,
        generation: ServerGeneration,
        name: String,
        signal: &Arc<Signal>,
        result: Result<(), ObjectError>,
    ) {
        let mut state = self.registry.state();
        let key = (generation, name);
        if state
            .signals
            .get(&key)
            .is_some_and(|pending| Arc::ptr_eq(signal, pending))
        {
            let successful = result.is_ok();
            let callers = signal.finish(match result {
                Ok(()) => Completion::Signalled,
                Err(error) => Completion::Failed(Some(error)),
            });
            if callers != 0 || !successful {
                state.signals.remove(&key);
            }
        }
    }

    fn stop(&self) {
        let mut state = self.registry.state();
        state.closed = true;
        for (_, token) in self
            .registry
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
        {
            token.cancel();
        }
        for (_, signal) in state.signals.drain() {
            signal.finish(Completion::Closed);
        }
    }

    pub(crate) fn shutdown(&self) -> Result<(), ObjectError> {
        self.stop();
        let active = self
            .registry
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (active, _) = self
            .registry
            .drained
            .wait_timeout_while(
                active,
                libtmux_core::supervision::CLEANUP_ALLOWANCE,
                |owners| !owners.is_empty(),
            )
            .unwrap_or_else(PoisonError::into_inner);
        if active.is_empty() {
            Ok(())
        } else {
            Err(ObjectError::ShutdownPending)
        }
    }
}

impl Drop for ChannelWaits {
    fn drop(&mut self) {
        self.stop();
    }
}
