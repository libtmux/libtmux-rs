use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;

use crate::tokio::internal::core::Core;
use crate::tokio::{Error, ErrorKind, ScopeError};

#[cfg(feature = "tracing")]
use tracing::instrument::WithSubscriber as _;

#[derive(Default)]
pub(in crate::tokio) struct ScopeTracker {
    state: Mutex<ScopeState>,
    empty: Notify,
}

#[derive(Default)]
struct ScopeState {
    closing: bool,
    active: usize,
    failure: Option<(&'static str, ErrorKind)>,
}

/// What the current task does for a scope.
#[derive(Clone, Copy, Eq, PartialEq)]
enum ScopeStep {
    Create,
    Cleanup,
}

// Creation and cleanup can dispatch after shutdown closes ordinary admission.
// The caller's callback keeps its ordinary handle.
tokio::task_local! {
    static SCOPE_EXECUTOR: (Arc<ScopeTracker>, ScopeStep);
}

pub(in crate::tokio) async fn on_scope_executor<T>(
    tracker: Option<Arc<ScopeTracker>>,
    cleanup: impl Future<Output = T>,
) -> T {
    in_step(ScopeStep::Cleanup, tracker, cleanup).await
}

async fn in_step<T>(
    step: ScopeStep,
    tracker: Option<Arc<ScopeTracker>>,
    future: impl Future<Output = T>,
) -> T {
    match tracker {
        Some(tracker) => SCOPE_EXECUTOR.scope((tracker, step), future).await,
        None => future.await,
    }
}

impl ScopeTracker {
    pub(in crate::tokio) fn owns_current_task(self: &Arc<Self>) -> bool {
        self.current_step().is_some()
    }

    /// Whether the current task's commands go to ordinary clients on a routed handle too.
    ///
    /// Cleanup outlives the connection. Creation uses it until shutdown begins.
    pub(in crate::tokio) fn replaces_the_connection(self: &Arc<Self>) -> bool {
        match self.current_step() {
            Some(ScopeStep::Cleanup) => true,
            Some(ScopeStep::Create) => self.state().closing,
            None => false,
        }
    }

    fn current_step(self: &Arc<Self>) -> Option<ScopeStep> {
        SCOPE_EXECUTOR
            .try_with(|(owner, step)| Arc::ptr_eq(self, owner).then_some(*step))
            .ok()
            .flatten()
    }

    fn state(&self) -> MutexGuard<'_, ScopeState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(in crate::tokio) fn register(
        self: &Arc<Self>,
        operation: &'static str,
    ) -> Option<ScopeLease> {
        let mut state = self.state();
        if state.closing {
            return None;
        }
        state.active += 1;
        Some(ScopeLease {
            tracker: Arc::clone(self),
            operation,
        })
    }

    pub(in crate::tokio) fn close(&self) {
        self.state().closing = true;
    }

    pub(in crate::tokio) async fn drain(&self) -> Result<(), Error> {
        loop {
            let changed = self.empty.notified();
            {
                let state = self.state();
                if state.active == 0 {
                    return match state.failure {
                        Some((operation, cause)) => {
                            Err(Error::ScopedCleanupFailed { operation, cause })
                        }
                        None => Ok(()),
                    };
                }
            }
            changed.await;
        }
    }
}

pub(in crate::tokio) struct ScopeLease {
    tracker: Arc<ScopeTracker>,
    operation: &'static str,
}

impl ScopeLease {
    pub(in crate::tokio) fn tracker(&self) -> Arc<ScopeTracker> {
        Arc::clone(&self.tracker)
    }
}

impl Drop for ScopeLease {
    fn drop(&mut self) {
        let mut state = self.tracker.state();
        state.active -= 1;
        if state.active == 0 {
            self.tracker.empty.notify_waiters();
        }
    }
}

pub(in crate::tokio) async fn run<R, T, E, Create, Cleanup, CleanupFuture, Operation>(
    operation_name: &'static str,
    create: Create,
    cleanup: Cleanup,
    operation: Operation,
) -> Result<T, ScopeError<T, E>>
where
    R: Clone + Send + 'static,
    Create: Future<Output = Result<R, Error>> + Send + 'static,
    Cleanup: FnOnce(R) -> CleanupFuture + Send + 'static,
    CleanupFuture: Future<Output = Result<(), Error>> + Send + 'static,
    Operation: AsyncFnOnce(&R) -> Result<T, E>,
{
    run_tracked(operation_name, None, create, cleanup, operation).await
}

/// Run a scope that [`Server::shutdown`](crate::tokio::Server::shutdown) waits for.
///
/// It is counted from before anything is created until the cleanup is done. Creation runs on the
/// scope's executor, because a request that shutdown interrupts can leave an object nobody knows.
pub(in crate::tokio) fn run_in<R, T, E, Create, Cleanup, CleanupFuture, Operation>(
    core: &Core,
    operation_name: &'static str,
    create: Create,
    cleanup: Cleanup,
    operation: Operation,
) -> impl Future<Output = Result<T, ScopeError<T, E>>>
where
    R: Clone + Send + 'static,
    Create: Future<Output = Result<R, Error>> + Send + 'static,
    Cleanup: FnOnce(R) -> CleanupFuture + Send + 'static,
    CleanupFuture: Future<Output = Result<(), Error>> + Send + 'static,
    Operation: AsyncFnOnce(&R) -> Result<T, E>,
{
    let lease = core.register_scope(operation_name);
    // The caller's future would otherwise hold the creation's state twice.
    let create = Box::pin(create);
    async move {
        let lease = lease.map_err(ScopeError::Creation)?;
        let tracker = lease.as_ref().map(ScopeLease::tracker);
        let create = in_step(ScopeStep::Create, tracker, create);
        run_tracked(operation_name, lease, create, cleanup, operation).await
    }
}

pub(in crate::tokio) async fn run_tracked<R, T, E, Create, Cleanup, CleanupFuture, Operation>(
    operation_name: &'static str,
    lease: Option<ScopeLease>,
    create: Create,
    cleanup: Cleanup,
    operation: Operation,
) -> Result<T, ScopeError<T, E>>
where
    R: Clone + Send + 'static,
    Create: Future<Output = Result<R, Error>> + Send + 'static,
    Cleanup: FnOnce(R) -> CleanupFuture + Send + 'static,
    CleanupFuture: Future<Output = Result<(), Error>> + Send + 'static,
    Operation: AsyncFnOnce(&R) -> Result<T, E>,
{
    run_owned_tracked(
        operation_name,
        lease,
        async move {
            let created = create.await?;
            Ok((created.clone(), created))
        },
        cleanup,
        operation,
    )
    .await
}

/// Hand the callback its borrowed resource while the supervisor owns cleanup.
#[cfg(feature = "control-mode")]
pub(in crate::tokio) fn run_owned<R, Owner, T, E, Create, Cleanup, CleanupFuture, Operation>(
    operation_name: &'static str,
    create: Create,
    cleanup: Cleanup,
    operation: Operation,
) -> impl Future<Output = Result<T, ScopeError<T, E>>>
where
    R: Send + 'static,
    Owner: Send + 'static,
    Create: Future<Output = Result<(R, Owner), Error>> + Send + 'static,
    Cleanup: FnOnce(Owner) -> CleanupFuture + Send + 'static,
    CleanupFuture: Future<Output = Result<(), Error>> + Send + 'static,
    Operation: AsyncFnOnce(&R) -> Result<T, E>,
{
    run_owned_tracked(operation_name, None, create, cleanup, operation)
}

fn run_owned_tracked<R, Owner, T, E, Create, Cleanup, CleanupFuture, Operation>(
    operation_name: &'static str,
    lease: Option<ScopeLease>,
    create: Create,
    cleanup: Cleanup,
    operation: Operation,
) -> impl Future<Output = Result<T, ScopeError<T, E>>>
where
    R: Send + 'static,
    Owner: Send + 'static,
    Create: Future<Output = Result<(R, Owner), Error>> + Send + 'static,
    Cleanup: FnOnce(Owner) -> CleanupFuture + Send + 'static,
    CleanupFuture: Future<Output = Result<(), Error>> + Send + 'static,
    Operation: AsyncFnOnce(&R) -> Result<T, E>,
{
    // The supervisor takes the attachment state on first poll. Keep that
    // state out of the callback's future while the caller is doing other work.
    let create = Box::pin(create);
    async move {
        let (created, cleanup) = acquire(lease, create, cleanup)
            .await
            .map_err(ScopeError::Creation)?;
        let outcome = operation(&created).await;

        ScopeError::after_cleanup(
            outcome,
            cleanup
                .finish()
                .await
                .map_err(|error| error.after_effect(operation_name)),
        )
    }
}

async fn acquire<R, Owner, Create, Cleanup, CleanupFuture>(
    lease: Option<ScopeLease>,
    create: Create,
    cleanup: Cleanup,
) -> Result<(R, ScopeCleanup), Error>
where
    R: Send + 'static,
    Owner: Send + 'static,
    Create: Future<Output = Result<(R, Owner), Error>> + Send + 'static,
    Cleanup: FnOnce(Owner) -> CleanupFuture + Send + 'static,
    CleanupFuture: Future<Output = Result<(), Error>> + Send + 'static,
{
    let (handoff, receive) = oneshot::channel();
    let (observed, observation) = oneshot::channel();
    let supervisor = async move {
        let mut lease = lease;
        let outcome = create.await.map(|(created, owner)| {
            let cleanup = ScopeCleanup::new(lease.take(), cleanup(owner));
            (created, cleanup)
        });
        let failure = match &outcome {
            Err(Error::OperationAndCleanup { cleanup, .. }) => Some(CleanupFailure::new(cleanup)),
            _ => None,
        };
        report_outcome(outcome, handoff, observation, failure, lease).await;
    };
    #[cfg(feature = "tracing")]
    let supervisor = tokio::spawn(supervisor.with_current_subscriber());
    #[cfg(not(feature = "tracing"))]
    let supervisor = tokio::spawn(supervisor);

    match receive.await {
        Ok(outcome) => {
            let _ = observed.send(());
            outcome
        }
        Err(_) => match supervisor.await {
            Err(error) => std::panic::resume_unwind(error.into_panic()),
            Ok(()) => unreachable!("the creation supervisor ended without a handoff"),
        },
    }
}

struct ScopeCleanup {
    release: oneshot::Sender<()>,
    outcome: oneshot::Receiver<Result<(), Error>>,
    observed: oneshot::Sender<()>,
    supervisor: JoinHandle<()>,
}

impl ScopeCleanup {
    fn new(
        lease: Option<ScopeLease>,
        cleanup: impl Future<Output = Result<(), Error>> + Send + 'static,
    ) -> Self {
        let (release, released) = oneshot::channel();
        let (outcome_sender, outcome) = oneshot::channel();
        let (observed, observation) = oneshot::channel();
        let tracker = lease.as_ref().map(ScopeLease::tracker);
        let supervisor = async move {
            let _ = released.await;
            let outcome = on_scope_executor(tracker, cleanup).await;
            let failure = outcome.as_ref().err().map(CleanupFailure::new);
            report_outcome(outcome, outcome_sender, observation, failure, lease).await;
        };
        #[cfg(feature = "tracing")]
        let supervisor = tokio::spawn(supervisor.with_current_subscriber());
        #[cfg(not(feature = "tracing"))]
        let supervisor = tokio::spawn(supervisor);

        Self {
            release,
            outcome,
            observed,
            supervisor,
        }
    }

    async fn finish(self) -> Result<(), Error> {
        let _ = self.release.send(());
        match self.outcome.await {
            Ok(outcome) => {
                let _ = self.observed.send(());
                outcome
            }
            Err(_) => match self.supervisor.await {
                Err(error) => std::panic::resume_unwind(error.into_panic()),
                Ok(()) => unreachable!("the cleanup supervisor ended without an outcome"),
            },
        }
    }
}

struct CleanupFailure {
    cause: ErrorKind,
    #[cfg(feature = "tracing")]
    diagnostic: String,
}

impl CleanupFailure {
    fn new(error: &Error) -> Self {
        Self {
            cause: error.kind(),
            #[cfg(feature = "tracing")]
            diagnostic: error.to_string(),
        }
    }
}

async fn report_outcome<T>(
    outcome: T,
    sender: oneshot::Sender<T>,
    observed: oneshot::Receiver<()>,
    failure: Option<CleanupFailure>,
    lease: Option<ScopeLease>,
) {
    let delivered = sender.send(outcome).is_ok();
    let Some(failure) = failure else {
        return;
    };
    if delivered && observed.await.is_ok() {
        return;
    }
    if let Some(lease) = lease {
        lease
            .tracker
            .state()
            .failure
            .get_or_insert((lease.operation, failure.cause));
    }
    #[cfg(feature = "tracing")]
    tracing::debug!(error = %failure.diagnostic, "scoped operation cleanup failed");
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use tokio::sync::Notify;

    use super::{ScopeStep, ScopeTracker, in_step};
    use crate::tokio::{Command, Error, ErrorKind, ObjectKind, ScopeError};

    #[cfg(feature = "tracing")]
    use tracing::subscriber::Subscriber;
    #[cfg(feature = "tracing")]
    use tracing_subscriber::layer::{Context, Layer, SubscriberExt as _};
    #[cfg(feature = "tracing")]
    use tracing_subscriber::registry::LookupSpan;

    const TEST_TIMEOUT: Duration = Duration::from_secs(5);

    #[derive(Clone)]
    struct Resource {
        cleaned: Arc<Notify>,
    }

    #[tokio::test]
    async fn creation_leaves_the_connection_once_shutdown_begins() {
        let tracker = Arc::new(ScopeTracker::default());
        let replaces = async |step| {
            let asked = async { tracker.replaces_the_connection() };
            in_step(step, Some(Arc::clone(&tracker)), asked).await
        };
        assert!(!tracker.replaces_the_connection());
        assert!(replaces(ScopeStep::Cleanup).await);
        assert!(!replaces(ScopeStep::Create).await);
        tracker.close();
        assert!(replaces(ScopeStep::Create).await);
        assert!(!tracker.replaces_the_connection());
    }

    #[tokio::test]
    async fn cleanup_failure_after_a_successful_operation_marks_the_effect() {
        let error = super::run(
            "with-pane",
            async {
                Ok::<_, Error>(Resource {
                    cleaned: Arc::new(Notify::new()),
                })
            },
            |_resource: Resource| async {
                Err(Error::from_overloaded(
                    9,
                    Command::new("kill-pane").summary(),
                    1,
                ))
            },
            async |_resource: &Resource| Ok::<_, Error>(()),
        )
        .await
        .expect_err("cleanup fails after the scoped operation succeeded");

        let ScopeError::Cleanup {
            value: (),
            cleanup: error,
        } = error
        else {
            panic!("cleanup failed after the operation succeeded");
        };
        assert_eq!(error.kind(), ErrorKind::PartialEffect);
        assert!(
            matches!(
                error,
                Error::AfterEffect { operation: "with-pane", source, .. }
                    if source.kind() == ErrorKind::Refused && source.is_transient()
            ),
            "cleanup keeps its diagnostic source",
        );
    }

    #[tokio::test]
    async fn cleanup_failure_owns_the_replay_boundary_when_the_operation_also_fails() {
        let error = super::run(
            "with-window",
            async {
                Ok::<_, Error>(Resource {
                    cleaned: Arc::new(Notify::new()),
                })
            },
            |_resource: Resource| async {
                Err(Error::from_overloaded(
                    10,
                    Command::new("kill-window").summary(),
                    1,
                ))
            },
            async |_resource: &Resource| {
                Err::<(), Error>(Error::from_object_gone(
                    ObjectKind::Window,
                    String::from("@1"),
                ))
            },
        )
        .await
        .expect_err("both operation and cleanup fail");

        let ScopeError::OperationAndCleanup { operation, cleanup } = error else {
            panic!("operation and cleanup both failed");
        };
        assert!(matches!(
            operation,
            Error::ObjectGone {
                kind: ObjectKind::Window,
                ..
            }
        ));
        assert!(matches!(
            cleanup,
            Error::AfterEffect { operation: "with-window", source, .. }
                if matches!(*source, Error::Overloaded { .. })
        ));
    }

    #[cfg(feature = "tracing")]
    #[derive(Clone, Default)]
    struct CleanupFailures {
        seen: Arc<Notify>,
        count: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[cfg(feature = "tracing")]
    impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for CleanupFailures {
        fn on_event(&self, event: &tracing::Event<'_>, _context: Context<'_, S>) {
            struct Message(bool);

            impl tracing::field::Visit for Message {
                fn record_debug(
                    &mut self,
                    field: &tracing::field::Field,
                    value: &dyn std::fmt::Debug,
                ) {
                    if field.name() == "message"
                        && format!("{value:?}").contains("scoped operation cleanup failed")
                    {
                        self.0 = true;
                    }
                }
            }

            let mut message = Message(false);
            event.record(&mut message);
            if message.0 {
                self.count.fetch_add(1, Ordering::Relaxed);
                self.seen.notify_one();
            }
        }
    }

    #[tokio::test]
    async fn cancellation_during_creation_cleans_the_created_resource() {
        let creation_started = Arc::new(Notify::new());
        let creation_release = Arc::new(Notify::new());
        let cleaned = Arc::new(Notify::new());
        let operation_polled = Arc::new(AtomicBool::new(false));

        let scope = tokio::spawn(super::run(
            "with-session",
            {
                let creation_started = Arc::clone(&creation_started);
                let creation_release = Arc::clone(&creation_release);
                let cleaned = Arc::clone(&cleaned);
                async move {
                    creation_started.notify_one();
                    creation_release.notified().await;
                    Ok::<_, Error>(Resource { cleaned })
                }
            },
            |resource: Resource| async move {
                resource.cleaned.notify_one();
                Ok(())
            },
            {
                let operation_polled = Arc::clone(&operation_polled);
                async move |_resource: &Resource| {
                    operation_polled.store(true, Ordering::Relaxed);
                    Ok::<(), Error>(())
                }
            },
        ));

        tokio::time::timeout(TEST_TIMEOUT, creation_started.notified())
            .await
            .expect("creation starts");
        scope.abort();
        assert!(scope.await.expect_err("scope is aborted").is_cancelled());

        creation_release.notify_one();
        tokio::time::timeout(TEST_TIMEOUT, cleaned.notified())
            .await
            .expect("the owned creation supervisor cleans up");
        assert!(!operation_polled.load(Ordering::Relaxed));
    }

    #[cfg(feature = "tracing")]
    #[tokio::test]
    async fn cancellation_during_failed_creation_records_the_cleanup_failure() {
        for abandon_before_reply in [true, false] {
            let creation_started = Arc::new(Notify::new());
            let creation_release = Arc::new(Notify::new());
            let creation_finished = Arc::new(Notify::new());
            let failures = CleanupFailures::default();
            let subscriber = tracing_subscriber::registry().with(failures.clone());
            let _guard = tracing::subscriber::set_default(subscriber);
            let mut scope = Box::pin(super::run(
                "with-window",
                {
                    let started = Arc::clone(&creation_started);
                    let release = Arc::clone(&creation_release);
                    let finished = Arc::clone(&creation_finished);
                    async move {
                        started.notify_one();
                        release.notified().await;
                        finished.notify_one();
                        Err::<Resource, _>(Error::OperationAndCleanup {
                            primary: Box::new(Error::from_object_gone(
                                ObjectKind::Window,
                                "@1".into(),
                            )),
                            cleanup: Box::new(Error::from_object_gone(
                                ObjectKind::Window,
                                "@2".into(),
                            )),
                        })
                    }
                },
                |_resource: Resource| async { Ok(()) },
                async |_resource: &Resource| Ok::<(), Error>(()),
            ));
            tokio::select! {
                outcome = &mut scope => panic!("creation remains pending: {outcome:?}"),
                () = creation_started.notified() => {}
            }
            if abandon_before_reply {
                drop(scope);
                creation_release.notify_one();
            } else {
                creation_release.notify_one();
                creation_finished.notified().await;
                drop(scope);
            }
            tokio::time::timeout(TEST_TIMEOUT, failures.seen.notified())
                .await
                .expect("the detached acquisition reports its cleanup failure");
        }
    }

    #[cfg(feature = "tracing")]
    #[tokio::test]
    async fn cancellation_during_cleanup_records_a_cleanup_failure() {
        let cleanup_started = Arc::new(Notify::new());
        let cleanup_release = Arc::new(Notify::new());
        let failures = CleanupFailures::default();
        let subscriber = tracing_subscriber::registry().with(failures.clone());
        let _guard = tracing::subscriber::set_default(subscriber);

        let mut scope = Box::pin(super::run(
            "with-window",
            async {
                Ok::<_, Error>(Resource {
                    cleaned: Arc::new(Notify::new()),
                })
            },
            {
                let cleanup_started = Arc::clone(&cleanup_started);
                let cleanup_release = Arc::clone(&cleanup_release);
                move |_resource: Resource| async move {
                    cleanup_started.notify_one();
                    cleanup_release.notified().await;
                    Err(Error::from_object_gone(
                        ObjectKind::Session,
                        String::from("$detached"),
                    ))
                }
            },
            async |_resource: &Resource| Ok::<(), Error>(()),
        ));

        tokio::select! {
            outcome = &mut scope => {
                let _ = outcome;
                panic!("cleanup must remain pending")
            }
            () = cleanup_started.notified() => {}
        }
        drop(scope);
        cleanup_release.notify_one();

        tokio::time::timeout(TEST_TIMEOUT, failures.seen.notified())
            .await
            .expect("the detached cleanup failure is traced");
    }

    #[cfg(feature = "tracing")]
    #[tokio::test]
    async fn an_observed_cleanup_failure_is_not_traced() {
        let failures = CleanupFailures::default();
        let subscriber = tracing_subscriber::registry().with(failures.clone());
        let _guard = tracing::subscriber::set_default(subscriber);

        let outcome = super::run(
            "with-pane",
            async {
                Ok::<_, Error>(Resource {
                    cleaned: Arc::new(Notify::new()),
                })
            },
            |_resource: Resource| async {
                Err(Error::from_object_gone(
                    ObjectKind::Session,
                    String::from("$observed"),
                ))
            },
            async |_resource: &Resource| Ok::<(), Error>(()),
        )
        .await;

        assert!(outcome.is_err());
        assert_eq!(failures.count.load(Ordering::Relaxed), 0);
    }
}
