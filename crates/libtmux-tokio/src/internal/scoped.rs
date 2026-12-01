use std::future::Future;

use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::{Error, ScopeError};

#[cfg(feature = "tracing")]
use tracing::instrument::WithSubscriber as _;

pub(crate) async fn run<R, T, E, Create, Cleanup, CleanupFuture, Operation>(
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
    run_owned(
        operation_name,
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
pub(crate) fn run_owned<R, Owner, T, E, Create, Cleanup, CleanupFuture, Operation>(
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
    // The supervisor takes the attachment state on first poll. Keep that
    // state out of the callback's future while the caller is doing other work.
    let create = Box::pin(create);
    async move {
        let (created, cleanup) = acquire(create, cleanup)
            .await
            .map_err(ScopeError::Creation)?;
        let outcome = operation(&created).await;

        match (outcome, cleanup.finish().await) {
            (outcome, Ok(())) => outcome.map_err(ScopeError::Operation),
            (Ok(value), Err(error)) => Err(ScopeError::Cleanup {
                value,
                cleanup: error.after_effect(operation_name),
            }),
            (Err(operation), Err(cleanup)) => Err(ScopeError::OperationAndCleanup {
                operation,
                cleanup: cleanup.after_effect(operation_name),
            }),
        }
    }
}

async fn acquire<R, Owner, Create, Cleanup, CleanupFuture>(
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
    #[cfg(feature = "tracing")]
    let (observed, observation) = oneshot::channel();
    let supervisor = async move {
        let outcome = create.await.map(|(created, owner)| {
            let cleanup = ScopeCleanup::new(cleanup(owner));
            (created, cleanup)
        });
        #[cfg(feature = "tracing")]
        let failure = match &outcome {
            Err(Error::OperationAndCleanup { cleanup, .. }) => Some(cleanup.to_string()),
            _ => None,
        };
        #[cfg(feature = "tracing")]
        let delivered = handoff.send(outcome).is_ok();
        #[cfg(feature = "tracing")]
        if let Some(error) = failure {
            let acknowledged = delivered && observation.await.is_ok();
            if !acknowledged {
                trace_cleanup_failure(&error);
            }
        }
        #[cfg(not(feature = "tracing"))]
        let _ = handoff.send(outcome);
    };
    #[cfg(feature = "tracing")]
    let supervisor = tokio::spawn(supervisor.with_current_subscriber());
    #[cfg(not(feature = "tracing"))]
    let supervisor = tokio::spawn(supervisor);

    match receive.await {
        Ok(outcome) => {
            #[cfg(feature = "tracing")]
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
    #[cfg(feature = "tracing")]
    observed: oneshot::Sender<()>,
    supervisor: JoinHandle<()>,
}

impl ScopeCleanup {
    fn new(cleanup: impl Future<Output = Result<(), Error>> + Send + 'static) -> Self {
        let (release, released) = oneshot::channel();
        let (outcome_sender, outcome) = oneshot::channel();
        #[cfg(feature = "tracing")]
        let (observed, observation) = oneshot::channel();
        let supervisor = async move {
            let _ = released.await;
            let outcome = cleanup.await;

            #[cfg(feature = "tracing")]
            let failure = outcome.as_ref().err().map(ToString::to_string);
            #[cfg(feature = "tracing")]
            let delivered = outcome_sender.send(outcome).is_ok();
            #[cfg(not(feature = "tracing"))]
            let _ = outcome_sender.send(outcome);

            #[cfg(feature = "tracing")]
            if let Some(error) = failure {
                let acknowledged = delivered && observation.await.is_ok();
                if !acknowledged {
                    trace_cleanup_failure(&error);
                }
            }
        };
        #[cfg(feature = "tracing")]
        let supervisor = tokio::spawn(supervisor.with_current_subscriber());
        #[cfg(not(feature = "tracing"))]
        let supervisor = tokio::spawn(supervisor);

        Self {
            release,
            outcome,
            #[cfg(feature = "tracing")]
            observed,
            supervisor,
        }
    }

    async fn finish(self) -> Result<(), Error> {
        let _ = self.release.send(());
        match self.outcome.await {
            Ok(outcome) => {
                #[cfg(feature = "tracing")]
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

#[cfg(feature = "tracing")]
fn trace_cleanup_failure(error: &impl std::fmt::Display) {
    tracing::debug!(error = %error, "scoped operation cleanup failed");
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use tokio::sync::Notify;

    use crate::{Command, Error, ErrorKind, ObjectKind, ScopeError};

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
