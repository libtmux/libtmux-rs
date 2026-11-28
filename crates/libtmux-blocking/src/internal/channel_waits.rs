use std::sync::{Mutex, PoisonError};

use crate::{ObjectError, ServerGeneration};

#[derive(Debug, Default)]
pub(crate) struct ChannelWaits {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    next: u64,
    reported: u64,
    generation: Option<ServerGeneration>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct GenerationObservation {
    ticket: u64,
    previous: Option<ServerGeneration>,
}

impl ChannelWaits {
    pub(crate) fn begin_observation(&self) -> GenerationObservation {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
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
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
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
