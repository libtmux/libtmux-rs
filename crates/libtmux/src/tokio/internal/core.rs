use std::ffi::OsString;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(feature = "control-mode")]
use std::time::Duration;

use tokio::sync::OnceCell;

#[cfg(feature = "control-mode")]
use crate::tokio::SessionId;
use crate::tokio::command::{CommandChain, CommandRequest, CommandResult, RequestId};
use crate::tokio::internal::executor::Executor;
#[cfg(feature = "control-mode")]
use crate::tokio::internal::process::{PersistentChild, PersistentClients};
use crate::tokio::internal::subprocess::SubprocessExecutor;
use crate::tokio::internal::wait_for::ChannelWaits;

use crate::tokio::{Command, EngineCapabilities, Error, ServerIdentity, TmuxVersion};

pub(in crate::tokio) use super::configuration::{BuildContext, CoreConfiguration, SocketSelection};
#[cfg(test)]
use super::launch::LaunchContext;
#[cfg(all(test, feature = "control-mode"))]
use crate::tokio::limits::ControlClientLimits;
#[cfg(test)]
use crate::tokio::limits::{DispatchLimits, OutputLimits};

pub(in crate::tokio) struct Core {
    driver: Arc<DriverState>,
    generation: Option<crate::tokio::ServerGeneration>,
    #[cfg(test)]
    check_versions: bool,
}

struct DriverState {
    configuration: CoreConfiguration,
    executor: Arc<dyn Executor>,
    ordinary_executor: Arc<dyn Executor>,
    capabilities: OnceCell<EngineCapabilities>,
    next_request_id: Arc<AtomicU64>,
    server_version: Arc<crate::tokio::internal::support::versions::VersionCache>,
    /// The `wait-for` channels this handle has a client on, or a signal for.
    ///
    /// Shared by every clone of a [`crate::tokio::Server`], because the clients are
    /// this process's and a channel is one name on the tmux server.
    channel_waits: Arc<ChannelWaits>,
    #[cfg(feature = "control-mode")]
    persistent_clients: PersistentClients,
    /// PIDs of control clients this process itself spawned with
    /// [`Self::spawn_control`], for as long as each is still running.
    ///
    /// Shared with every [`PersistentChild`] this spawns, which removes its
    /// own entry on drop -- so this reflects processes, not connection
    /// handles, and stays correct across [`crate::tokio::control::ControlSender`]
    /// and [`crate::tokio::control::ControlEvents`] being dropped independently.
    #[cfg(feature = "control-mode")]
    control_client_pids: Arc<std::sync::Mutex<std::collections::HashSet<u32>>>,
}

impl Core {
    pub(in crate::tokio) fn new(configuration: CoreConfiguration) -> Self {
        let executor = SubprocessExecutor::new(
            configuration.launch.executable().to_os_string(),
            configuration.timeout,
        )
        .with_launch_context(configuration.launch.clone())
        .with_output_limits(configuration.output_limits())
        .with_dispatch_limits(configuration.dispatch_limits());
        #[cfg(feature = "test-support")]
        let executor = executor.with_synchronous_reap_on_supervisor_drop(
            configuration.synchronous_reap_on_supervisor_drop,
        );
        Self::with_executor(configuration, Arc::new(executor))
    }

    fn with_executor(configuration: CoreConfiguration, executor: Arc<dyn Executor>) -> Self {
        let parked_limit = configuration.dispatch_limits().parked();
        #[cfg(feature = "control-mode")]
        let control_client_limits = configuration.control_client_limits();
        let driver = DriverState {
            configuration,
            ordinary_executor: Arc::clone(&executor),
            executor,
            capabilities: OnceCell::new(),
            next_request_id: Arc::new(AtomicU64::new(1)),
            server_version: Arc::default(),
            channel_waits: Arc::new(ChannelWaits::new(parked_limit)),
            #[cfg(feature = "control-mode")]
            persistent_clients: PersistentClients::new(control_client_limits),
            #[cfg(feature = "control-mode")]
            control_client_pids: Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
        };
        Self {
            driver: Arc::new(driver),
            generation: None,
            #[cfg(test)]
            check_versions: true,
        }
    }

    #[cfg(all(test, feature = "test-support"))]
    pub(in crate::tokio) fn with_configured_test_executor(
        configuration: CoreConfiguration,
        executor: Arc<dyn Executor>,
    ) -> Self {
        Self::with_executor(configuration, executor)
    }

    pub(in crate::tokio) const fn expected_generation(
        &self,
    ) -> Option<crate::tokio::ServerGeneration> {
        self.generation
    }

    pub(in crate::tokio) fn observed_key<I>(
        &self,
        id: I,
    ) -> Result<libtmux_core::ObjectKey<I>, Error> {
        let generation = self
            .expected_generation()
            .ok_or(libtmux_core::Error::InvalidKey)?;
        Ok(libtmux_core::ObjectKey::new(
            self.configuration().identity().clone(),
            generation,
            id,
        ))
    }

    pub(in crate::tokio) fn require_same_instance(
        &self,
        peer: &Self,
        operation: &'static str,
    ) -> Result<(), Error> {
        self.require_same_server(peer.configuration().identity(), operation)?;
        let expected = self
            .expected_generation()
            .ok_or(libtmux_core::Error::InvalidKey)?;
        let found = peer
            .expected_generation()
            .ok_or(libtmux_core::Error::InvalidKey)?;
        if expected == found {
            Ok(())
        } else {
            Err(Error::ServerGenerationChanged { expected, found })
        }
    }

    /// Bind derived handles to the daemon that supplied their IDs.
    pub(in crate::tokio) fn bound_to(
        &self,
        expected: crate::tokio::ServerGeneration,
    ) -> Result<Self, Error> {
        if let Some(found) = self.generation {
            if found != expected {
                return Err(Error::ServerGenerationChanged { expected, found });
            }
        }
        Ok(Self {
            driver: Arc::clone(&self.driver),
            generation: Some(expected),
            #[cfg(test)]
            check_versions: self.check_versions,
        })
    }

    /// Build a core that dispatches over an already-attached connection.
    ///
    /// The capabilities are carried across rather than re-probed: the version
    /// probe is `tmux -V`, a client flag and not a command, so it has no
    /// control-mode spelling at all.
    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) fn over_control_mode(
        &self,
        sender: crate::tokio::control::ControlSender,
        capabilities: EngineCapabilities,
    ) -> Result<Self, Error> {
        let generation = sender.generation();
        let native_server = match self.native_server() {
            Some(native) => native.bound_to(generation)?,
            None => crate::tokio::Server::from_core(Arc::new(self.bound_to(generation)?)),
        };
        let executor = crate::tokio::internal::control_executor::ControlModeExecutor::new(
            sender,
            self.driver.configuration.output_limits(),
            Arc::clone(&self.driver.ordinary_executor),
            native_server,
        );

        let driver = DriverState {
            ordinary_executor: Arc::clone(&self.driver.ordinary_executor),
            configuration: self.driver.configuration.clone(),
            executor: Arc::new(executor),
            capabilities: OnceCell::new_with(Some(capabilities)),
            next_request_id: Arc::clone(&self.driver.next_request_id),
            server_version: Arc::clone(&self.driver.server_version),
            channel_waits: Arc::clone(&self.driver.channel_waits),
            persistent_clients: self.driver.persistent_clients.for_routed_server(),
            // Shared with the parent: a control client this process spawned is
            // the same process whichever handle dispatches through it.
            control_client_pids: Arc::clone(&self.driver.control_client_pids),
        };
        Ok(Self {
            driver: Arc::new(driver),
            generation: Some(generation),
            #[cfg(test)]
            check_versions: true,
        })
    }

    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) fn native_server(&self) -> Option<&crate::tokio::Server> {
        self.driver.executor.native_server()
    }

    #[cfg(test)]
    pub(in crate::tokio) fn from_executor_for_test(executor: Arc<dyn Executor>) -> Self {
        let configuration = CoreConfiguration {
            identity: ServerIdentity::from_socket_path(PathBuf::from(
                "/tmp/libtmux-rs-test/no-such-socket",
            )),
            socket_name: None,
            config_file: None,
            colors: None,
            timeout: CoreConfiguration::default_timeout(),
            output_limits: OutputLimits::default(),
            dispatch_limits: DispatchLimits::default(),
            #[cfg(feature = "control-mode")]
            control_client_limits: ControlClientLimits::default(),
            global_argv: Vec::new(),
            launch: LaunchContext::new("tmux").with_current_dir("/"),
            #[cfg(feature = "test-support")]
            synchronous_reap_on_supervisor_drop: false,
        };
        let mut core = Self::with_executor(configuration, executor);
        core.check_versions = false;
        core
    }

    fn next_request_id(&self) -> RequestId {
        RequestId::new(self.driver.next_request_id.fetch_add(1, Ordering::Relaxed))
    }

    fn dispatch_executor(&self) -> &Arc<dyn Executor> {
        if self
            .driver
            .ordinary_executor
            .scope_tracker()
            .is_some_and(super::scoped::ScopeTracker::replaces_the_connection)
        {
            &self.driver.ordinary_executor
        } else {
            &self.driver.executor
        }
    }

    pub(in crate::tokio) async fn execute(&self, command: Command) -> Result<CommandResult, Error> {
        let request = self.command_request(command);
        if request.is_client_diagnostic() {
            return self.driver.ordinary_executor.execute(request).await;
        }
        self.dispatch_checked(request, false).await
    }

    pub(super) async fn execute_listing(
        &self,
        listing: super::listing::Listing,
    ) -> Result<CommandResult, Error> {
        let mut request = self.command_request(listing.into_command());
        request.listing_generation = self.generation;
        self.dispatch_checked(request, false).await
    }

    pub(in crate::tokio) async fn execute_guarded(
        &self,
        command: Command,
    ) -> Result<CommandResult, Error> {
        let mut request = self.command_request(command);
        request.listing_generation = self.generation;
        self.dispatch_checked(request, false).await
    }

    fn command_request(&self, command: Command) -> CommandRequest {
        // Rendered before the command is consumed, and only for the transport
        // that reads a line. A subprocess dispatch pays nothing for it.
        #[cfg(feature = "control-mode")]
        let control_line = self.driver.executor.renders_control_line().then(|| {
            command.control_mode_line_bounded(
                self.driver
                    .executor
                    .control_line_limit()
                    .unwrap_or(usize::MAX),
            )
        });
        let request = CommandRequest::with_global_argv(
            self.next_request_id(),
            &self.driver.configuration.global_argv,
            command,
        );
        #[cfg(feature = "control-mode")]
        let request = request.with_control_line(control_line.flatten());
        request
    }

    pub(in crate::tokio) fn operation_deadline(&self) -> Option<tokio::time::Instant> {
        tokio::time::Instant::now().checked_add(self.driver.configuration.timeout)
    }

    pub(in crate::tokio) async fn execute_operation(
        &self,
        arguments: Vec<OsString>,
        summary: crate::tokio::CommandSummary,
        operation: super::operation::OperationContext,
    ) -> Result<(CommandResult, bool), Error> {
        let request = CommandRequest::native_argv(
            self.next_request_id(),
            &self.driver.configuration.global_argv,
            arguments,
            summary,
        );
        let request = request.for_generation(self.generation);
        super::process::validate_request(&self.driver.configuration.launch, &request)
            .map_err(super::operation::OperationContext::before_dispatch)?;
        #[cfg(test)]
        if !self.check_versions {
            let result = self
                .driver
                .ordinary_executor
                .execute_operation(request, operation.clone())
                .await?;
            return Ok((result, operation.is_late()));
        }
        let result = super::support::versions::dispatch(
            Arc::clone(&self.driver.ordinary_executor),
            self.driver.configuration.clone(),
            request,
            self.next_request_id(),
            self.next_request_id(),
            false,
            Arc::clone(&self.driver.server_version),
            Some(operation.clone()),
        )
        .await
        .map_err(super::operation::OperationContext::before_dispatch)?;
        Ok((result, operation.is_late()))
    }

    pub(in crate::tokio) async fn execute_guarded_observation(
        &self,
        arguments: Vec<OsString>,
        summary: crate::tokio::CommandSummary,
        operation: super::operation::OperationContext,
    ) -> Result<(CommandResult, bool), Error> {
        // The qualified core request already fences its generation and version.
        // Extra ordinary guards would add unaccounted control reply frames.
        let request = CommandRequest::native_argv(
            self.next_request_id(),
            &self.driver.configuration.global_argv,
            arguments,
            summary,
        );
        super::process::validate_request(&self.driver.configuration.launch, &request)
            .map_err(super::operation::OperationContext::before_dispatch)?;
        let result = self
            .driver
            .ordinary_executor
            .execute_operation(request, operation.clone())
            .await?;
        Ok((result, operation.is_late()))
    }

    /// Start a dispatch with no deadline of its own, and name it.
    ///
    /// For `wait-for` only, where older tmux releases retain a disconnected
    /// waiter or locker: this ends when tmux answers or the executor shuts
    /// down. The caller bounds its own wait and names this dispatch when
    /// it gives up, so the id comes back with the future.
    pub(in crate::tokio) fn dispatch_without_deadline(
        &self,
        command: Command,
        reservation: Arc<tokio::sync::OwnedSemaphorePermit>,
    ) -> (RequestId, crate::tokio::internal::executor::DispatchFuture) {
        #[cfg(feature = "control-mode")]
        let control_line = self.driver.executor.renders_control_line().then(|| {
            command.control_mode_line_bounded(
                self.driver
                    .executor
                    .control_line_limit()
                    .unwrap_or(usize::MAX),
            )
        });
        let request = CommandRequest::with_global_argv(
            self.next_request_id(),
            &self.driver.configuration.global_argv,
            command,
        )
        .without_deadline(reservation);
        #[cfg(feature = "control-mode")]
        let request = request.with_control_line(control_line.flatten());
        let request_id = request.request_id();
        (request_id, self.dispatch_checked(request, false))
    }

    /// The `wait-for` channels this handle has a client on, or a signal for.
    pub(in crate::tokio) fn channel_waits(&self) -> &ChannelWaits {
        &self.driver.channel_waits
    }

    pub(in crate::tokio) async fn execute_chain(
        &self,
        chain: CommandChain,
    ) -> Result<CommandResult, Error> {
        #[cfg(feature = "control-mode")]
        let control_line = self.driver.executor.renders_control_line().then(|| {
            chain.control_mode_line_bounded(
                self.driver
                    .executor
                    .control_line_limit()
                    .unwrap_or(usize::MAX),
            )
        });
        let request = CommandRequest::chain_with_global_argv(
            self.next_request_id(),
            &self.driver.configuration.global_argv,
            chain,
        );
        #[cfg(feature = "control-mode")]
        let request = request.with_control_line(control_line.flatten());
        self.dispatch_checked(request, false).await
    }

    fn dispatch_checked(
        &self,
        request: CommandRequest,
        absent_cleanup: bool,
    ) -> crate::tokio::internal::executor::DispatchFuture {
        let mut request = request.for_generation(self.generation);
        let executor = self.dispatch_executor();
        #[cfg(feature = "control-mode")]
        let executor = if executor.renders_control_line()
            && (!request.can_share_control()
                || !request.control_line_fits(executor.control_line_limit().unwrap_or(usize::MAX)))
        {
            &self.driver.ordinary_executor
        } else {
            executor
        };
        if let Err(error) = crate::tokio::internal::process::validate_request(
            &self.driver.configuration.launch,
            &request,
        ) {
            #[cfg(feature = "control-mode")]
            let transport = if executor.renders_control_line() {
                "control"
            } else {
                "subprocess"
            };
            #[cfg(not(feature = "control-mode"))]
            let transport = "subprocess";
            return crate::tokio::internal::executor::DispatchSpan::new(&request, transport)
                .run(async { Err(error) });
        }
        if !request.has_parked_reservation() && request.requires_parked_admission() {
            match self.driver.channel_waits.reserve() {
                Ok(reservation) => request = request.with_parked_reservation(reservation),
                Err(error) => {
                    return crate::tokio::internal::executor::DispatchSpan::new(
                        &request,
                        "subprocess",
                    )
                    .run(async { Err(error) });
                }
            }
        }
        #[cfg(test)]
        if !self.check_versions {
            return executor.execute(request);
        }
        crate::tokio::internal::support::versions::dispatch(
            Arc::clone(executor),
            self.driver.configuration.clone(),
            request,
            self.next_request_id(),
            self.next_request_id(),
            absent_cleanup,
            Arc::clone(&self.driver.server_version),
            None,
        )
    }

    pub(in crate::tokio) async fn format_version(&self) -> Result<TmuxVersion, Error> {
        #[cfg(test)]
        if !self.check_versions {
            return Ok(self.capabilities().await?.tmux_version().clone());
        }
        crate::tokio::internal::support::versions::format_version(
            self.dispatch_executor(),
            &self.driver.configuration,
            self.next_request_id(),
            self.next_request_id(),
            &self.driver.server_version,
        )
        .await
    }

    pub(in crate::tokio) async fn key_locale_version(&self) -> Result<Option<TmuxVersion>, Error> {
        let version = self.format_version().await?;
        Ok(version.needs_key_locale_probe().then_some(version))
    }

    pub(in crate::tokio) async fn format_version_until(
        &self,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<TmuxVersion, Error> {
        match deadline {
            Some(end) => tokio::time::timeout_at(end, self.format_version())
                .await
                .map_err(|_| libtmux_core::Error::LateObservation {
                    operation: libtmux_core::CommandKind::CapturePane,
                })?,
            None => self.format_version().await,
        }
    }

    pub(in crate::tokio) async fn capabilities_until(
        &self,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<&EngineCapabilities, Error> {
        match deadline {
            Some(end) => tokio::time::timeout_at(end, self.capabilities())
                .await
                .map_err(|_| libtmux_core::Error::LateObservation {
                    operation: libtmux_core::CommandKind::CapturePane,
                })?,
            None => self.capabilities().await,
        }
    }

    pub(in crate::tokio) async fn discover_daemon_version(
        &self,
    ) -> Result<Option<TmuxVersion>, Error> {
        crate::tokio::internal::support::versions::discover_daemon_version(
            &self.driver.executor,
            &self.driver.configuration,
            self.next_request_id(),
        )
        .await
    }

    pub(in crate::tokio) async fn endpoint_version(&self) -> Result<TmuxVersion, Error> {
        #[cfg(test)]
        if !self.check_versions {
            return TmuxVersion::parse_output(
                format!("tmux {}\n", TmuxVersion::MIN_SUPPORTED).as_bytes(),
            )
            .map_err(Into::into);
        }
        crate::tokio::internal::support::versions::endpoint_version(
            self.dispatch_executor(),
            &self.driver.configuration,
            self.next_request_id(),
            self.next_request_id(),
            &self.driver.server_version,
        )
        .await
    }

    pub(in crate::tokio) async fn kill_server(&self) -> Result<CommandResult, Error> {
        let command = Command::new("kill-server");
        #[cfg(feature = "control-mode")]
        let control_line = self.driver.executor.renders_control_line().then(|| {
            command.control_mode_line_bounded(
                self.driver
                    .executor
                    .control_line_limit()
                    .unwrap_or(usize::MAX),
            )
        });
        let request = CommandRequest::with_global_argv(
            self.next_request_id(),
            &self.driver.configuration.global_argv,
            command,
        );
        #[cfg(feature = "control-mode")]
        let request = request.with_control_line(control_line.flatten());
        self.dispatch_checked(request, true).await
    }

    pub(in crate::tokio) async fn daemon_pid(&self) -> Result<CommandResult, Error> {
        let request = CommandRequest::with_global_argv(
            self.next_request_id(),
            &self.driver.configuration.global_argv,
            Command::new("display-message").arg("-p").arg("#{pid}"),
        );
        self.driver.executor.execute(request).await
    }

    async fn probe_capabilities(&self) -> Result<EngineCapabilities, Error> {
        let request = CommandRequest::new(self.next_request_id(), Command::new("-V"));
        let result = self.driver.executor.execute(request).await?;
        if !result.success() {
            return Err(Error::version_probe_failed(
                result.request_id(),
                result.command().clone(),
                result.exit_code(),
                result.signal(),
            ));
        }
        let version = TmuxVersion::parse_output(result.stdout())?;
        Ok(EngineCapabilities::from_tmux_version(version))
    }

    pub(in crate::tokio) async fn capabilities(&self) -> Result<&EngineCapabilities, Error> {
        self.driver
            .capabilities
            .get_or_try_init(|| self.probe_capabilities())
            .await
    }

    #[cfg(feature = "control-mode")]
    #[expect(
        clippy::too_many_lines,
        reason = "pinning and both identity probes share the attach deadline and reservation"
    )]
    pub(in crate::tokio) async fn spawn_control(
        &self,
        session: &SessionId,
        deadline: Option<tokio::time::Instant>,
    ) -> Result<PersistentChild, Error> {
        let request_id = self.next_request_id();
        let command = Command::new("attach")
            .arg("-E")
            .arg("-t")
            .arg(session.to_string());
        let summary = command.summary();
        if self.driver.ordinary_executor.is_closed() {
            return Err(Error::executor_shutdown(request_id.get(), summary));
        }
        let reservation = self
            .driver
            .persistent_clients
            .reserve(request_id, summary.clone(), deadline)
            .await?;
        let mut stopped = reservation.stopped();
        let prepare = async {
            let observation = self.channel_waits().begin_observation();
            let native = SubprocessExecutor::new(
                self.driver.configuration.executable(),
                self.driver.configuration.timeout,
            )
            .with_launch_context(self.driver.configuration.launch.clone())
            .with_output_limits(self.driver.configuration.output_limits())
            .with_dispatch_limits(self.driver.configuration.dispatch_limits());
            let identity = self
                .control_identity(
                    &native,
                    self.driver.configuration.global_argv(),
                    session,
                    None,
                )
                .await?;
            if let Some(expected) = self.expected_generation() {
                if identity.generation() != expected {
                    return Err(Error::ServerGenerationChanged {
                        expected,
                        found: identity.generation(),
                    });
                }
            }
            let launch = self.driver.configuration.launch.clone();
            let socket = self.driver.configuration.identity.socket_path().to_owned();
            let reservation = tokio::task::spawn_blocking(move || {
                let mut carrier = super::control_socket::PinnedSocket::new(&socket)?;
                let executable = carrier.pin_executable(&launch)?;
                Ok::<_, Error>(reservation.with_pins(carrier, executable))
            })
            .await
            .map_err(|_| Error::control_mode_closed())??;
            let (carrier, executable) = &reservation.pins;
            let launch = self
                .driver
                .configuration
                .launch
                .clone()
                .with_pinned_executable(executable.path(), executable.arg0());
            let pinned_native =
                SubprocessExecutor::new(executable.path(), self.driver.configuration.timeout)
                    .with_launch_context(launch.clone())
                    .with_output_limits(self.driver.configuration.output_limits())
                    .with_dispatch_limits(self.driver.configuration.dispatch_limits());
            let binary = loop {
                match pinned_native
                    .execute(CommandRequest::new(
                        self.next_request_id(),
                        Command::new("-V"),
                    ))
                    .await
                {
                    // A concurrent fork can retain the copy writer until exec.
                    Err(Error::Spawn { source, .. })
                        if source.kind() == std::io::ErrorKind::ExecutableFileBusy
                            && deadline.is_some_and(|end| tokio::time::Instant::now() < end) =>
                    {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                    result => break result?,
                }
            };
            if !binary.success() {
                let context = executable
                    .wrapper()
                    .filter(|_| binary.exit_code().is_some());
                return Err(Error::control_mode_closed().with_control_wrapper(context));
            }
            TmuxVersion::parse_executable_output(executable.path(), binary.stdout())?
                .ensure_supported()?;
            let mut global_argv = carrier.arguments(self.driver.configuration.global_argv());
            let pinned = self
                .control_identity(&pinned_native, &global_argv, session, executable.wrapper())
                .await?;
            if pinned != identity {
                return Err(Error::control_mode(std::io::Error::other(
                    "control daemon changed while pinning",
                )));
            }
            let version = pinned.version().clone();
            self.channel_waits()
                .observed_generation(observation, pinned.generation())?;
            self.driver.server_version.remember(version.clone());
            global_argv.push(OsString::from("-N"));
            global_argv.push(OsString::from("-C"));
            if self.driver.ordinary_executor.is_closed() {
                return Err(Error::executor_shutdown(request_id.get(), summary.clone()));
            }
            // Opening an observer must not copy this process's environment
            // into the session it is inspecting.
            let request = CommandRequest::with_global_argv(request_id, &global_argv, command)
                .fence_ordinary_version(&version)
                .for_generation(Some(pinned.generation()));
            PersistentChild::spawn(
                launch,
                request,
                reservation,
                Arc::clone(&self.driver.control_client_pids),
                pinned,
            )
            .await
        };
        let acquisition = async {
            tokio::select! {
                biased;
                _ = stopped.changed() => {
                    Err(Error::executor_shutdown(request_id.get(), summary.clone()))
                }
                result = prepare => result,
            }
        };
        super::support::versions::within(
            acquisition,
            deadline,
            request_id,
            &summary,
            self.driver.configuration.timeout,
            false,
        )
        .await
    }

    #[cfg(feature = "control-mode")]
    async fn control_identity(
        &self,
        native: &SubprocessExecutor,
        global: &[OsString],
        session: &SessionId,
        wrapper: Option<&std::path::Path>,
    ) -> Result<libtmux_core::control::ControlIdentity, Error> {
        let probe =
            libtmux_core::control::ControlProbe::new(session.clone(), super::operation::nonce()?);
        let request = CommandRequest::native_argv(
            self.next_request_id(),
            global,
            probe.arguments(),
            Command::new("run-shell").summary(),
        );
        let result = native.execute(request).await?;
        probe
            .decode_ordinary(result.exit_code(), result.stdout(), result.stderr(), false)
            .map_err(|error| {
                let context = wrapper.filter(|_| error.is_probe_exit());
                Error::from(error).with_control_wrapper(context)
            })
    }

    /// Report whether this process itself spawned the control client with
    /// this pid, and it is still running.
    ///
    /// For a caller telling a human's attached client apart from a control
    /// connection this same process opened to watch or wait on the server:
    /// [`Self::spawn_control`] is the only thing that adds an entry.
    #[cfg(feature = "control-mode")]
    pub(in crate::tokio) fn owns_control_client(&self, pid: u32) -> bool {
        self.driver
            .control_client_pids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&pid)
    }

    pub(in crate::tokio) fn register_scope(
        &self,
        operation: &'static str,
    ) -> Result<Option<super::scoped::ScopeLease>, Error> {
        self.driver
            .ordinary_executor
            .scope_tracker()
            .map(|scopes| {
                scopes.register(operation).ok_or_else(|| {
                    Error::executor_shutdown(
                        self.next_request_id().get(),
                        Command::new(operation).summary(),
                    )
                })
            })
            .transpose()
    }

    pub(in crate::tokio) fn close_admission(&self) {
        self.driver.executor.close_admission();
        #[cfg(feature = "control-mode")]
        self.driver.persistent_clients.close_admission();
    }

    pub(in crate::tokio) async fn shutdown(&self) -> Result<(), Error> {
        #[cfg(feature = "control-mode")]
        {
            let (executor, ()) = tokio::join!(
                self.driver.executor.shutdown(),
                self.driver.persistent_clients.shutdown()
            );
            executor
        }
        #[cfg(not(feature = "control-mode"))]
        {
            self.driver.executor.shutdown().await
        }
    }

    pub(in crate::tokio) fn configuration(&self) -> &CoreConfiguration {
        &self.driver.configuration
    }

    pub(in crate::tokio) fn require_same_server(
        &self,
        other: &ServerIdentity,
        operation: &'static str,
    ) -> Result<(), Error> {
        if self.driver.configuration.identity() == other {
            Ok(())
        } else {
            Err(Error::server_mismatch(operation))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error as StdError;
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::process;
    use std::time::{Duration, Instant};

    use super::{BuildContext, Core, CoreConfiguration, SocketSelection};
    use crate::tokio::{Command, Error, ServerConfigurationErrorKind};
    use rustix::io::Errno;

    const CAPTURE_CHILD_ENV: &str = "LIBTMUX_RS_CAPTURE_CONTEXT_CHILD";
    const CAPTURE_CHILD_TEST: &str =
        "tokio::internal::core::tests::captured_fallback_ignores_generic_tmpdir_child";

    #[test]
    fn captured_fallback_ignores_generic_tmpdir_child() {
        if std::env::var_os(CAPTURE_CHILD_ENV).is_none() {
            return;
        }
        let captured = BuildContext::capture();
        assert_eq!(
            captured.fallback_socket_root.as_deref(),
            Some(
                Path::new("/tmp")
                    .canonicalize()
                    .expect("system temporary root exists")
                    .as_path()
            )
        );
    }

    #[test]
    fn captured_fallback_is_independent_of_generic_tmpdir() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let output = process::Command::new(std::env::current_exe().expect("test executable"))
            .arg("--exact")
            .arg(CAPTURE_CHILD_TEST)
            .arg("--nocapture")
            .env(CAPTURE_CHILD_ENV, "1")
            .env("TMPDIR", directory.path())
            .output()
            .expect("capture helper starts");
        assert!(output.status.success(), "capture helper succeeds");
        // A renamed helper matches no test and still exits 0.
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("test result: ok. 1 passed"),
            "the helper ran: {output:?}"
        );
    }

    fn context(
        cwd: Option<&Path>,
        path: Option<&OsStr>,
        tmux: Option<&OsStr>,
        pane: Option<&OsStr>,
        socket_root: Option<&OsStr>,
        fallback_root: Option<&Path>,
    ) -> BuildContext {
        BuildContext::new(
            cwd.map(Path::to_path_buf),
            path.map(OsStr::to_os_string),
            tmux.map(OsStr::to_os_string),
            pane.map(OsStr::to_os_string),
            socket_root.map(OsStr::to_os_string),
            fallback_root.map(Path::to_path_buf),
            1000,
        )
    }

    fn resolve(
        selection: &SocketSelection,
        config_file: Option<PathBuf>,
        colors: Option<u16>,
        context: BuildContext,
    ) -> Result<CoreConfiguration, ServerConfigurationErrorKind> {
        CoreConfiguration::resolve(
            selection,
            config_file,
            colors,
            OsString::from("tmux"),
            Duration::from_secs(9),
            context,
        )
    }

    fn argv(configuration: &CoreConfiguration) -> Vec<&[u8]> {
        configuration
            .global_argv()
            .iter()
            .map(|value| value.as_os_str().as_bytes())
            .collect()
    }

    #[test]
    fn explicit_paths_freeze_cwd_and_remove_unrelated_tmux_context() {
        let configuration = resolve(
            &SocketSelection::Path(PathBuf::from("relative-socket;")),
            Some(PathBuf::from("relative-config;")),
            Some(256),
            context(
                Some(Path::new("/captured/work")),
                Some(OsStr::new("/captured/bin")),
                Some(OsStr::new("/live/socket,1,0")),
                Some(OsStr::new("%99")),
                Some(OsStr::new("/ignored/root")),
                Some(Path::new("/fallback")),
            ),
        )
        .expect("explicit capture succeeds");

        assert_eq!(
            argv(&configuration),
            [
                b"-S".as_slice(),
                b"/captured/work/relative-socket;".as_slice(),
                b"-f".as_slice(),
                b"/captured/work/relative-config;".as_slice(),
                b"-2".as_slice(),
                b"-u".as_slice(),
            ]
        );
        assert_eq!(
            configuration.working_directory(),
            Path::new("/captured/work")
        );
        assert_eq!(
            configuration.identity().socket_path(),
            Path::new("/captured/work/relative-socket;")
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("PATH")),
            Some(Some(OsStr::new("/captured/bin")))
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("TMUX")),
            Some(None)
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("TMUX_PANE")),
            Some(None)
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("TMUX_TMPDIR")),
            Some(None)
        );
    }

    #[cfg(feature = "test-support")]
    #[test]
    fn test_support_adds_one_no_start_global_option() {
        let configuration = resolve(
            &SocketSelection::Path(PathBuf::from("/tmp/libtmux-rs-test/test-support.sock")),
            Some(PathBuf::from("/tmp/libtmux-test-support.conf")),
            None,
            context(
                Some(Path::new("/captured/work")),
                Some(OsStr::new("/captured/bin")),
                None,
                None,
                None,
                Some(Path::new("/fallback")),
            ),
        )
        .expect("test-support configuration resolves")
        .prevent_server_start();

        let arguments = argv(&configuration);
        assert_eq!(
            arguments
                .iter()
                .filter(|argument| **argument == b"-N")
                .count(),
            1,
        );
        assert!(arguments.windows(2).any(|pair| {
            pair == [
                b"-S".as_slice(),
                b"/tmp/libtmux-rs-test/test-support.sock".as_slice(),
            ]
        }));
        assert!(arguments.windows(2).any(|pair| {
            pair == [
                b"-f".as_slice(),
                b"/tmp/libtmux-test-support.conf".as_slice(),
            ]
        }));
    }

    #[test]
    fn named_and_default_sockets_freeze_the_canonical_socket_root() {
        let workspace = tempfile::tempdir().expect("temporary directory");
        let root = workspace.path().join("root");
        std::fs::create_dir(&root).expect("socket root exists");
        let canonical = root.canonicalize().expect("socket root canonicalizes");
        let named = resolve(
            &SocketSelection::Name(OsString::from("named;")),
            None,
            None,
            context(
                Some(workspace.path()),
                Some(OsStr::new("/captured/bin")),
                None,
                Some(OsStr::new("%8")),
                Some(root.as_os_str()),
                Some(Path::new("/fallback")),
            ),
        )
        .expect("named socket resolves");
        let fallback = resolve(
            &SocketSelection::Automatic,
            None,
            None,
            context(
                Some(workspace.path()),
                None,
                Some(OsStr::new("malformed")),
                Some(OsStr::new("%7")),
                Some(OsStr::new("/missing/socket-root")),
                Some(Path::new("/fallback")),
            ),
        )
        .expect("default socket uses the captured fallback");

        assert_eq!(
            argv(&named),
            [b"-L".as_slice(), b"named;".as_slice(), b"-u".as_slice()]
        );
        assert_eq!(
            named.identity().socket_path(),
            canonical.join("tmux-1000/named;")
        );
        assert_eq!(
            named.environment_value(OsStr::new("TMUX_TMPDIR")),
            Some(Some(canonical.as_os_str()))
        );
        assert_eq!(named.environment_value(OsStr::new("TMUX_PANE")), Some(None));
        assert_eq!(argv(&fallback), [b"-u".as_slice()]);
        assert_eq!(
            fallback.environment_value(OsStr::new("TMUX_TMPDIR")),
            Some(Some(OsStr::new("/fallback")))
        );
        assert_eq!(
            fallback.identity().socket_path(),
            Path::new("/fallback/tmux-1000/default")
        );
        assert_eq!(fallback.environment_value(OsStr::new("PATH")), Some(None));
        assert_eq!(fallback.environment_value(OsStr::new("TMUX")), Some(None));
        assert_eq!(
            fallback.environment_value(OsStr::new("TMUX_PANE")),
            Some(None)
        );
    }

    #[test]
    fn inherited_endpoint_is_left_to_tmux_with_its_pane_context() {
        let configuration = resolve(
            &SocketSelection::Automatic,
            None,
            None,
            context(
                Some(Path::new("/captured/work")),
                Some(OsStr::new("/captured/bin")),
                Some(OsStr::new("relative/socket,10,4")),
                Some(OsStr::new("%4")),
                Some(OsStr::new("/unrelated/root")),
                Some(Path::new("/fallback")),
            ),
        )
        .expect("inherited endpoint resolves");

        assert_eq!(argv(&configuration), [b"-u".as_slice()]);
        assert_eq!(configuration.socket_name(), None);
        assert_eq!(
            configuration.identity().socket_path(),
            Path::new("/captured/work/relative/socket")
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("TMUX")),
            Some(Some(OsStr::new("relative/socket,10,4")))
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("TMUX_PANE")),
            Some(Some(OsStr::new("%4")))
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("TMUX_TMPDIR")),
            Some(None)
        );
    }

    #[test]
    fn an_inherited_path_holding_a_comma_stays_explicit_because_tmux_would_cut_it() {
        let configuration = resolve(
            &SocketSelection::Automatic,
            None,
            None,
            context(
                Some(Path::new("/captured/work")),
                Some(OsStr::new("/captured/bin")),
                Some(OsStr::new("/inside/with,comma,10,4")),
                Some(OsStr::new("%4")),
                Some(OsStr::new("/unrelated/root")),
                Some(Path::new("/fallback")),
            ),
        )
        .expect("inherited endpoint resolves");

        assert_eq!(
            argv(&configuration),
            [
                b"-S".as_slice(),
                b"/inside/with,comma".as_slice(),
                b"-u".as_slice()
            ]
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("TMUX")),
            Some(None)
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("TMUX_PANE")),
            Some(Some(OsStr::new("%4")))
        );
    }

    /// Resolve with nothing chosen but the two socket variables, inside the
    /// tmux server `/inside/socket` and with a private socket root.
    fn automatic(socket_path: Option<&str>, socket_name: Option<&str>) -> CoreConfiguration {
        resolve(
            &SocketSelection::Automatic,
            None,
            None,
            context(
                Some(Path::new("/captured/work")),
                Some(OsStr::new("/captured/bin")),
                Some(OsStr::new("/inside/socket,10,4")),
                Some(OsStr::new("%4")),
                Some(OsStr::new("/private/root")),
                Some(Path::new("/private/root")),
            )
            .with_socket_environment(
                socket_path.map(OsString::from),
                socket_name.map(OsString::from),
            ),
        )
        .expect("automatic selection resolves")
    }

    #[test]
    fn the_socket_path_variable_selects_dash_s_over_the_inherited_server() {
        let configuration = automatic(Some("/chosen/by-env.sock"), None);

        assert_eq!(
            argv(&configuration),
            [
                b"-S".as_slice(),
                b"/chosen/by-env.sock".as_slice(),
                b"-u".as_slice()
            ]
        );
        assert_eq!(
            configuration.identity().socket_path(),
            Path::new("/chosen/by-env.sock")
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("TMUX")),
            Some(None)
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("TMUX_PANE")),
            Some(None)
        );
    }

    #[test]
    fn a_relative_socket_path_variable_is_joined_to_the_working_directory() {
        let configuration = automatic(Some("rel.sock"), None);

        assert_eq!(
            configuration.identity().socket_path(),
            Path::new("/captured/work/rel.sock")
        );
    }

    #[test]
    fn the_socket_name_variable_selects_dash_l_over_the_inherited_server() {
        let configuration = automatic(None, Some("by-env"));

        assert_eq!(
            argv(&configuration),
            [b"-L".as_slice(), b"by-env".as_slice(), b"-u".as_slice()]
        );
        assert_eq!(configuration.socket_name(), Some(OsStr::new("by-env")));
        assert_eq!(
            configuration.identity().socket_path(),
            Path::new("/private/root/tmux-1000/by-env")
        );
        assert_eq!(
            configuration.environment_value(OsStr::new("TMUX")),
            Some(None)
        );
    }

    #[test]
    fn the_socket_path_variable_wins_when_both_are_set() {
        let configuration = automatic(Some("/chosen/by-env.sock"), Some("by-env"));

        assert_eq!(
            argv(&configuration),
            [
                b"-S".as_slice(),
                b"/chosen/by-env.sock".as_slice(),
                b"-u".as_slice()
            ]
        );
        assert_eq!(configuration.socket_name(), None);
    }

    #[test]
    fn an_empty_or_blank_variable_counts_as_unset_each_alone() {
        for blank in ["", " ", "\t\n "] {
            let neither = automatic(Some(blank), Some(blank));
            assert_eq!(argv(&neither), [b"-u".as_slice()], "{blank:?}");
            assert_eq!(
                neither.identity().socket_path(),
                Path::new("/inside/socket"),
                "{blank:?}"
            );

            let name_only = automatic(Some(blank), Some("by-env"));
            assert_eq!(
                argv(&name_only),
                [b"-L".as_slice(), b"by-env".as_slice(), b"-u".as_slice()],
                "a blank path must not hide the name: {blank:?}"
            );

            let path_only = automatic(Some("/chosen/by-env.sock"), Some(blank));
            assert_eq!(
                argv(&path_only),
                [
                    b"-S".as_slice(),
                    b"/chosen/by-env.sock".as_slice(),
                    b"-u".as_slice()
                ],
                "a blank name must not hide the path: {blank:?}"
            );
        }
    }

    #[test]
    fn a_variable_value_is_used_as_written() {
        let configuration = automatic(None, Some(" padded "));

        assert_eq!(configuration.socket_name(), Some(OsStr::new(" padded ")));
    }

    #[test]
    fn an_explicit_selection_leaves_both_variables_unread() {
        let named = |selection| {
            resolve(
                &selection,
                None,
                None,
                context(
                    Some(Path::new("/captured/work")),
                    Some(OsStr::new("/captured/bin")),
                    None,
                    None,
                    Some(OsStr::new("/private/root")),
                    Some(Path::new("/private/root")),
                )
                .with_socket_environment(
                    Some(OsString::from("/chosen/by-env.sock")),
                    Some(OsString::from("by-env")),
                ),
            )
            .expect("explicit selection resolves")
        };
        let by_name = named(SocketSelection::Name(OsString::from("explicit")));
        let by_path = named(SocketSelection::Path(PathBuf::from("/explicit.sock")));

        assert_eq!(
            argv(&by_name),
            [b"-L".as_slice(), b"explicit".as_slice(), b"-u".as_slice()]
        );
        assert_eq!(
            argv(&by_path),
            [
                b"-S".as_slice(),
                b"/explicit.sock".as_slice(),
                b"-u".as_slice()
            ]
        );
    }

    #[test]
    fn a_bad_variable_value_is_refused_like_a_bad_explicit_one() {
        let name = resolve(
            &SocketSelection::Automatic,
            None,
            None,
            context(
                Some(Path::new("/captured/work")),
                None,
                None,
                None,
                None,
                Some(Path::new("/private/root")),
            )
            .with_socket_environment(None, Some(OsString::from("a/b"))),
        );
        let path = resolve(
            &SocketSelection::Automatic,
            None,
            None,
            context(
                Some(Path::new("/captured/work")),
                None,
                None,
                None,
                None,
                Some(Path::new("/private/root")),
            )
            .with_socket_environment(Some(OsString::from("a\0b")), None),
        );

        assert!(matches!(
            name,
            Err(ServerConfigurationErrorKind::InvalidSocketName)
        ));
        assert!(matches!(
            path,
            Err(ServerConfigurationErrorKind::InvalidSocketPath)
        ));
    }

    #[test]
    fn an_overlong_inherited_socket_is_never_replaced_by_the_default() {
        let path = format!("/tmp/libtmux-rs-test/{}", "x".repeat(256));
        let tmux = format!("{path},1000,0");
        for inherited in [true, false] {
            let inputs = context(
                Some(Path::new("/captured/work")),
                None,
                inherited.then_some(OsStr::new(&tmux)),
                None,
                None,
                Some(Path::new("/private/root")),
            )
            .with_socket_environment((!inherited).then(|| OsString::from(&path)), None);
            assert!(matches!(
                resolve(&SocketSelection::Automatic, None, None, inputs),
                Err(ServerConfigurationErrorKind::SocketPathTooLong { bytes })
                    if bytes == path.len()
            ));
        }
    }

    #[test]
    fn captured_context_failures_map_to_exact_configuration_kinds() {
        let missing_cwd = resolve(
            &SocketSelection::Path(PathBuf::from("relative")),
            None,
            None,
            context(None, None, None, None, None, Some(Path::new("/fallback"))),
        );
        assert!(matches!(
            missing_cwd,
            Err(ServerConfigurationErrorKind::WorkingDirectoryUnavailable)
        ));

        let missing_root = resolve(
            &SocketSelection::Automatic,
            None,
            None,
            context(
                Some(Path::new("/captured/work")),
                None,
                None,
                None,
                Some(OsStr::new("/missing/root")),
                None,
            ),
        );
        assert!(matches!(
            missing_root,
            Err(ServerConfigurationErrorKind::SocketRootUnavailable)
        ));
    }

    #[tokio::test]
    async fn captured_context_is_applied_to_the_real_subprocess_boundary() {
        let workspace = tempfile::tempdir().expect("temporary directory");
        let bin = workspace.path().join("bin");
        std::fs::create_dir(&bin).expect("bin directory exists");
        let executable = bin.join("fake-tmux");
        std::fs::write(
            &executable,
            r#"#!/bin/sh
if [ "${1-}" = __libtmux_fixture_ready__ ]; then
    exit 0
fi
set -eu
pwd
for argument do printf '<%s>\n' "$argument"; done
printf '<PATH=%s>\n' "${PATH-unset}"
printf '<TMUX=%s>\n' "${TMUX-unset}"
printf '<TMUX_PANE=%s>\n' "${TMUX_PANE-unset}"
printf '<TMUX_TMPDIR=%s>\n' "${TMUX_TMPDIR-unset}"
"#,
        )
        .expect("fake executable is writable");
        let mut permissions = std::fs::metadata(&executable)
            .expect("fake executable metadata")
            .permissions();
        permissions.set_mode(0o700);
        std::fs::set_permissions(&executable, permissions).expect("fake executable is runnable");
        let readiness_deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match process::Command::new(&executable)
                .arg("__libtmux_fixture_ready__")
                .status()
            {
                Ok(status) => {
                    assert!(
                        status.success(),
                        "fixture readiness probe exited with {status}"
                    );
                    break;
                }
                Err(source) => {
                    assert_eq!(
                        source.raw_os_error(),
                        Some(Errno::TXTBSY.raw_os_error()),
                        "fixture readiness probe failed"
                    );
                    assert!(
                        Instant::now() < readiness_deadline,
                        "fixture remained busy past the readiness deadline"
                    );
                    std::thread::yield_now();
                }
            }
        }

        let configuration = CoreConfiguration::resolve(
            &SocketSelection::Path(PathBuf::from("socket;")),
            Some(PathBuf::from("config;")),
            Some(256),
            OsString::from("fake-tmux"),
            Duration::from_secs(5),
            context(
                Some(workspace.path()),
                Some(bin.as_os_str()),
                Some(OsStr::new("/live/socket,2,1")),
                Some(OsStr::new("%9")),
                Some(OsStr::new("/live/root")),
                Some(Path::new("/fallback")),
            ),
        )
        .expect("captured configuration resolves");
        let core = Core::new(configuration);
        let result = core
            .driver
            .executor
            .execute(crate::tokio::command::CommandRequest::with_global_argv(
                core.next_request_id(),
                core.driver.configuration.global_argv(),
                Command::new("display-message").arg("value;"),
            ))
            .await
            .expect("fake subprocess executes");
        let stdout = result.stdout_utf8().expect("fixture output is UTF-8");

        // The working directory is captured canonically, so the expectation
        // has to be too: on macOS a temporary path arrives as `/var/...` and
        // resolves to `/private/var/...`.
        let canonical_workspace = workspace.path().canonicalize().expect("workspace resolves");
        assert_eq!(
            stdout,
            format!(
                "{}\n<-S>\n<{}>\n<-f>\n<{}>\n<-2>\n<-u>\n<display-message>\n<value\\;>\n<PATH={}>\n<TMUX=unset>\n<TMUX_PANE=unset>\n<TMUX_TMPDIR=unset>\n",
                canonical_workspace.display(),
                workspace.path().join("socket;").display(),
                workspace.path().join("config;").display(),
                bin.display(),
            )
        );
        core.shutdown().await.expect("shutdown succeeds");
    }

    #[tokio::test]
    async fn removed_captured_cwd_is_not_misreported_as_a_missing_executable() {
        let workspace = tempfile::tempdir().expect("temporary directory");
        let working_directory = workspace.path().join("sentinel-deleted-cwd");
        std::fs::create_dir(&working_directory).expect("captured cwd exists initially");
        let executable = std::env::current_exe().expect("absolute test executable");
        let configuration = CoreConfiguration::resolve(
            &SocketSelection::Path(workspace.path().join("socket")),
            None,
            None,
            executable.into_os_string(),
            Duration::from_secs(5),
            context(
                Some(&working_directory),
                Some(OsStr::new("/captured/bin")),
                None,
                None,
                None,
                Some(Path::new("/fallback")),
            ),
        )
        .expect("captured configuration resolves");
        let core = Core::new(configuration);
        std::fs::remove_dir(&working_directory).expect("captured cwd is removed");

        let error = core
            .execute(Command::new("display-message"))
            .await
            .expect_err("spawn fails when its captured cwd disappears");
        assert!(matches!(error, Error::Spawn { .. }));
        let mut source: Option<&dyn StdError> = Some(&error);
        while let Some(current) = source {
            assert!(!current.to_string().contains("sentinel-deleted-cwd"));
            assert!(!format!("{current:?}").contains("sentinel-deleted-cwd"));
            source = current.source();
        }
        core.shutdown().await.expect("shutdown remains clean");
    }
}
