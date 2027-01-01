//! Native scope ownership, including cleanup while a body unwinds.

use crate::blocking::internal::core::Core;
use crate::blocking::{ObjectError as Error, ScopeError};

pub(in crate::blocking) fn run<R, T, E, Create, Cleanup, Operation>(
    operation_name: &'static str,
    create: Create,
    cleanup: Cleanup,
    operation: Operation,
) -> Result<T, ScopeError<T, E>>
where
    R: Clone,
    Create: FnOnce() -> Result<R, Error>,
    Cleanup: FnOnce(R) -> Result<(), Error>,
    Operation: FnOnce(&R) -> Result<T, E>,
{
    run_owned(
        operation_name,
        || {
            let created = create()?;
            Ok((created.clone(), created))
        },
        cleanup,
        operation,
    )
}

/// Run a scope on a server. A call that blocks cannot be abandoned, so nothing else counts it.
pub(in crate::blocking) fn run_in<R, T, E, Create, Cleanup, Operation>(
    _core: &Core,
    operation_name: &'static str,
    create: Create,
    cleanup: Cleanup,
    operation: Operation,
) -> Result<T, ScopeError<T, E>>
where
    R: Clone,
    Create: FnOnce() -> Result<R, Error>,
    Cleanup: FnOnce(R) -> Result<(), Error>,
    Operation: FnOnce(&R) -> Result<T, E>,
{
    run(operation_name, create, cleanup, operation)
}

pub(in crate::blocking) fn run_owned<R, Owner, T, E, Create, Cleanup, Operation>(
    operation_name: &'static str,
    create: Create,
    cleanup: Cleanup,
    operation: Operation,
) -> Result<T, ScopeError<T, E>>
where
    Create: FnOnce() -> Result<(R, Owner), Error>,
    Cleanup: FnOnce(Owner) -> Result<(), Error>,
    Operation: FnOnce(&R) -> Result<T, E>,
{
    let (created, owner) = create().map_err(ScopeError::Creation)?;
    let cleanup = ScopeCleanup {
        resource: Some(owner),
        cleanup: Some(cleanup),
    };
    let outcome = operation(&created);
    ScopeError::after_cleanup(
        outcome,
        cleanup
            .finish()
            .map_err(|error| error.after_effect(operation_name)),
    )
}

struct ScopeCleanup<R, Cleanup: FnOnce(R) -> Result<(), Error>> {
    resource: Option<R>,
    cleanup: Option<Cleanup>,
}

impl<R, Cleanup: FnOnce(R) -> Result<(), Error>> ScopeCleanup<R, Cleanup> {
    fn finish(mut self) -> Result<(), Error> {
        match (self.resource.take(), self.cleanup.take()) {
            (Some(resource), Some(cleanup)) => cleanup(resource),
            _ => Ok(()),
        }
    }
}

impl<R, Cleanup: FnOnce(R) -> Result<(), Error>> Drop for ScopeCleanup<R, Cleanup> {
    fn drop(&mut self) {
        if let (Some(resource), Some(cleanup)) = (self.resource.take(), self.cleanup.take()) {
            let _ = cleanup(resource);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn a_panicking_body_still_cleans_the_resource_once() {
        let cleaned = Arc::new(AtomicUsize::new(0));
        let mark = Arc::clone(&cleaned);
        let result = std::panic::catch_unwind(|| {
            let _: Result<(), ScopeError<(), ()>> = run(
                "with-resource",
                || Ok(7),
                move |resource| {
                    assert_eq!(resource, 7);
                    mark.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                },
                |_| panic!("the caller panicked"),
            );
        });
        assert!(result.is_err());
        assert_eq!(cleaned.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn failed_body_and_cleanup_retain_both_causes() {
        let result = run(
            "with-resource",
            || Ok(7),
            |_| Err(Error::from(libtmux_core::Error::Closed)),
            |_| Err::<(), _>("body failure"),
        );
        assert!(
            matches!(result, Err(ScopeError::OperationAndCleanup { operation: "body failure", cleanup })
            if cleanup.kind() == crate::blocking::ErrorKind::PartialEffect)
        );
    }
}
