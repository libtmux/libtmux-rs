use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Instant;

use crate::blocking::{CancellationToken, ChannelWait};

use crate::blocking::{ObjectError, ServerGeneration};

#[derive(Debug, Default)]
pub(in crate::blocking) struct ChannelWaits {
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
pub(in crate::blocking) struct GenerationObservation {
    ticket: u64,
    previous: Option<ServerGeneration>,
}

impl ChannelWaits {
    pub(in crate::blocking) fn begin_observation(&self) -> GenerationObservation {
        let mut state = self.registry.state();
        state.next += 1;
        GenerationObservation {
            ticket: state.next,
            previous: state.generation,
        }
    }

    pub(in crate::blocking) fn observed_generation(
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

/// The registry and the native child share this reservation until cleanup completes.
#[derive(Debug)]
pub(in crate::blocking) struct Reservation {
    registry: Weak<Registry>,
    id: u64,
    pub(in crate::blocking) cancellation: CancellationToken,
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
pub(in crate::blocking) struct Signal {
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

    pub(in crate::blocking) fn wait(
        &self,
        generation: ServerGeneration,
        deadline: Option<Instant>,
    ) -> Result<Option<ChannelWait>, ObjectError> {
        let state = self.state();
        let pending = |state: &mut SignalState| matches!(state.completion, Completion::Pending);
        let mut state = match deadline {
            Some(end) => {
                self.changed
                    .wait_timeout_while(
                        state,
                        end.saturating_duration_since(Instant::now()),
                        pending,
                    )
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => self
                .changed
                .wait_while(state, pending)
                .unwrap_or_else(PoisonError::into_inner),
        };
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

pub(in crate::blocking) enum Join {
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

    pub(in crate::blocking) fn reserve(
        &self,
        generation: ServerGeneration,
        limit: usize,
    ) -> Result<Arc<Reservation>, ObjectError> {
        self.reservation(&mut self.registry.state(), generation, limit)
    }

    pub(in crate::blocking) fn join(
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
                shared.reservation.take();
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

    pub(in crate::blocking) fn finish(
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

    pub(in crate::blocking) fn shutdown(&self) -> Result<(), ObjectError> {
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

#[cfg(test)]
mod tests {
    use super::{ChannelWaits, Join};
    use crate::blocking::ChannelWait;
    use crate::blocking::{ObjectError, ServerGeneration};
    use std::time::Instant;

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
    #[test]
    fn a_signal_after_timeout_occupies_one_slot_until_a_later_caller_takes_it() {
        let registry = ChannelWaits::default();
        let generation = ServerGeneration::from_raw(1, 1);
        let Join::Waiting(signal, Some(worker)) = registry.join(generation, "kept", 1).unwrap()
        else {
            panic!("first waiter must open a client")
        };
        assert_eq!(
            signal.wait(generation, Some(Instant::now())).unwrap(),
            Some(ChannelWait::TimedOut)
        );
        drop(worker);
        registry.finish(generation, "kept".to_owned(), &signal, Ok(()));
        assert!(matches!(
            registry.join(generation, "full", 1),
            Err(ObjectError::ParkedLimitExceeded { limit: 1 })
        ));
        assert!(matches!(
            registry.join(generation, "kept", 1),
            Ok(Join::Kept)
        ));
        assert!(registry.reserve(generation, 1).is_ok());
        drop(signal);
    }

    #[test]
    fn replacement_wakes_an_existing_waiter_and_cancels_its_client() {
        let registry = ChannelWaits::default();
        let old = ServerGeneration::from_raw(42, 1);
        let new = ServerGeneration::from_raw(42, 2);
        registry
            .observed_generation(registry.begin_observation(), old)
            .unwrap();
        let Join::Waiting(signal, Some(worker)) = registry.join(old, "ready", 1).unwrap() else {
            panic!("first waiter must open a client")
        };
        registry
            .observed_generation(registry.begin_observation(), new)
            .unwrap();
        assert!(worker.cancellation.is_cancelled());
        assert!(
            matches!(signal.wait(old, None), Err(ObjectError::ServerGenerationChanged { expected, found }) if expected == old && found == new)
        );
        drop(worker);
        assert!(registry.reserve(new, 1).is_ok());
    }
}
