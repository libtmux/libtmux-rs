use std::env;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::OnceCell;

#[cfg(feature = "control-mode")]
use crate::SessionId;
use crate::command::{CommandChain, CommandRequest, CommandResult, RequestId};
use crate::internal::executor::Executor;
use crate::internal::process::LaunchContext;
#[cfg(feature = "control-mode")]
use crate::internal::process::{PersistentChild, PersistentClients};
use crate::internal::subprocess::SubprocessExecutor;
use crate::internal::wait_for::ChannelWaits;
#[cfg(feature = "control-mode")]
use crate::limits::ControlClientLimits;
use crate::limits::{DispatchLimits, OutputLimits};
use crate::target::endpoint_resolution::{
    EndpointInputs, IdentityError, ResolvedSocketSelector, resolve_server_endpoint,
};
use crate::{
    Command, EngineCapabilities, Error, ServerConfigurationErrorKind, ServerIdentity, TmuxVersion,
};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// The socket path a caller names to every process it starts, as `-S`.
const SOCKET_PATH_ENV: &str = "LIBTMUX_SOCKET_PATH";

/// The socket name a caller names to every process it starts, as `-L`.
const SOCKET_NAME_ENV: &str = "LIBTMUX_SOCKET";

pub(crate) enum SocketSelection {
    Automatic,
    Name(OsString),
    Path(PathBuf),
}

pub(crate) struct BuildContext {
    working_directory: Option<PathBuf>,
    path: Option<OsString>,
    inherited_tmux: Option<OsString>,
    inherited_tmux_pane: Option<OsString>,
    socket_root: Option<OsString>,
    fallback_socket_root: Option<PathBuf>,
    real_uid: u32,
    socket_path_env: Option<OsString>,
    socket_name_env: Option<OsString>,
}

impl BuildContext {
    pub(crate) fn new(
        working_directory: Option<PathBuf>,
        path: Option<OsString>,
        inherited_tmux: Option<OsString>,
        inherited_tmux_pane: Option<OsString>,
        socket_root: Option<OsString>,
        fallback_socket_root: Option<PathBuf>,
        real_uid: u32,
    ) -> Self {
        Self {
            working_directory,
            path,
            inherited_tmux,
            inherited_tmux_pane,
            socket_root,
            fallback_socket_root,
            real_uid,
            socket_path_env: None,
            socket_name_env: None,
        }
    }

    /// Record what [`SOCKET_PATH_ENV`] and [`SOCKET_NAME_ENV`] held.
    pub(crate) fn with_socket_environment(
        mut self,
        socket_path: Option<OsString>,
        socket_name: Option<OsString>,
    ) -> Self {
        self.socket_path_env = socket_path;
        self.socket_name_env = socket_name;
        self
    }

    pub(crate) fn capture() -> Self {
        Self::new(
            env::current_dir().ok(),
            env::var_os("PATH"),
            env::var_os("TMUX"),
            env::var_os("TMUX_PANE"),
            env::var_os("TMUX_TMPDIR"),
            Path::new("/tmp").canonicalize().ok(),
            rustix::process::getuid().as_raw(),
        )
        .with_socket_environment(env::var_os(SOCKET_PATH_ENV), env::var_os(SOCKET_NAME_ENV))
    }
}

/// The socket the environment names, when the caller named none.
///
/// The path wins over the name, as tmux's `-S` does over `-L`. A value that
/// is empty or only whitespace counts as unset, each one alone.
fn environment_socket<'a>(
    path: Option<&'a OsStr>,
    name: Option<&'a OsStr>,
) -> (Option<&'a OsStr>, Option<&'a OsStr>) {
    let used = |value: Option<&'a OsStr>| {
        value.filter(|value| !value.as_bytes().iter().all(u8::is_ascii_whitespace))
    };
    match (used(path), used(name)) {
        (Some(path), _) => (Some(path), None),
        (None, name) => (None, name),
    }
}

/// The environment tmux runs in. `PATH` and `TMUX_TMPDIR` are the captured
/// ones, and `TMUX` and `TMUX_PANE` are set only when they name the server.
fn launch_context(
    executable: OsString,
    working_directory: &Path,
    path: Option<OsString>,
    tmux: Option<OsString>,
    tmux_pane: Option<OsString>,
    socket_root: Option<PathBuf>,
) -> LaunchContext {
    let set = |launch: LaunchContext, name: &str, value: Option<OsString>| match value {
        Some(value) => launch.with_environment(name, value),
        None => launch.with_environment_removed(name),
    };
    let launch = LaunchContext::new(executable).with_current_dir(working_directory);
    let launch = set(launch, "PATH", path);
    let launch = set(launch, "TMUX", tmux);
    let launch = set(launch, "TMUX_PANE", tmux_pane);
    set(
        launch,
        "TMUX_TMPDIR",
        socket_root.map(PathBuf::into_os_string),
    )
}

#[derive(Clone)]
pub(crate) struct CoreConfiguration {
    identity: ServerIdentity,
    socket_name: Option<OsString>,
    config_file: Option<PathBuf>,
    colors: Option<u16>,
    timeout: Duration,
    global_argv: Vec<OsString>,
    launch: LaunchContext,
    output_limits: OutputLimits,
    dispatch_limits: DispatchLimits,
    #[cfg(feature = "control-mode")]
    control_client_limits: ControlClientLimits,
    #[cfg(feature = "test-support")]
    synchronous_reap_on_supervisor_drop: bool,
}

impl CoreConfiguration {
    /// Replace the budgets this server's dispatches run under.
    pub(crate) const fn with_limits(
        mut self,
        output: OutputLimits,
        dispatch: DispatchLimits,
    ) -> Self {
        self.output_limits = output;
        self.dispatch_limits = dispatch;
        self
    }

    #[cfg(feature = "control-mode")]
    pub(crate) const fn with_control_client_limits(mut self, limits: ControlClientLimits) -> Self {
        self.control_client_limits = limits;
        self
    }

    pub(crate) fn resolve(
        selection: &SocketSelection,
        config_file: Option<PathBuf>,
        colors: Option<u16>,
        executable: OsString,
        timeout: Duration,
        context: BuildContext,
    ) -> Result<Self, ServerConfigurationErrorKind> {
        let working_directory = context
            .working_directory
            .filter(|path| path.is_absolute())
            .ok_or(ServerConfigurationErrorKind::WorkingDirectoryUnavailable)?;

        if !matches!(colors, None | Some(256)) {
            return Err(ServerConfigurationErrorKind::InvalidColorMode);
        }

        let (explicit_path, socket_name) = match selection {
            SocketSelection::Automatic => environment_socket(
                context.socket_path_env.as_deref(),
                context.socket_name_env.as_deref(),
            ),
            SocketSelection::Name(name) => (None, Some(name.as_os_str())),
            SocketSelection::Path(path) => (Some(path.as_os_str()), None),
        };
        let inputs = EndpointInputs::new(
            &working_directory,
            context.socket_root.as_deref(),
            context.real_uid,
            context.inherited_tmux.as_deref(),
        )
        .with_captured_fallback_socket_root(context.fallback_socket_root.as_deref());
        let endpoint = resolve_server_endpoint(explicit_path, socket_name, inputs)
            .map_err(|error| map_identity_error(&error))?;
        let identity = endpoint.identity;
        // With nothing chosen, tmux gets neither `-S` nor `-L` and picks the
        // server itself: the one `TMUX` names, else its default socket.
        let (socket_name, mut global_argv, inherited, left_to_tmux, socket_root) =
            match endpoint.selector {
                ResolvedSocketSelector::Path {
                    path,
                    inherited,
                    left_to_tmux,
                } => (
                    None,
                    if left_to_tmux {
                        Vec::new()
                    } else {
                        vec![OsString::from("-S"), path.into_os_string()]
                    },
                    inherited,
                    left_to_tmux,
                    None,
                ),
                ResolvedSocketSelector::Name {
                    name,
                    socket_root,
                    configured,
                } => (
                    configured.then(|| name.clone()),
                    if configured {
                        vec![OsString::from("-L"), name]
                    } else {
                        Vec::new()
                    },
                    false,
                    false,
                    Some(socket_root),
                ),
            };

        let config_file = config_file
            .map(|path| capture_config_path(&path, &working_directory))
            .transpose()?;
        if let Some(path) = &config_file {
            global_argv.push(OsString::from("-f"));
            global_argv.push(path.as_os_str().to_os_string());
        }
        if colors == Some(256) {
            global_argv.push(OsString::from("-2"));
        }
        // tmux replaces every byte outside `0x20..=0x7e` with `_` when it does
        // not believe its client speaks UTF-8, and it decides that from the
        // client process's own `TMUX`, `LANG`, `LC_ALL`, and `LC_CTYPE`. This
        // crate unsets `TMUX` unless it names the server, and inherits whatever
        // locale its caller had, so a listing run from a container or a unit
        // file returned `______` for a name and no error. `-u` says it
        // directly instead of hoping.
        global_argv.push(OsString::from("-u"));

        let launch = launch_context(
            executable,
            &working_directory,
            context.path,
            left_to_tmux.then_some(context.inherited_tmux).flatten(),
            inherited.then_some(context.inherited_tmux_pane).flatten(),
            socket_root,
        );

        Ok(Self {
            identity,
            socket_name,
            config_file,
            colors,
            timeout,
            global_argv,
            launch,
            output_limits: OutputLimits::default(),
            dispatch_limits: DispatchLimits::default(),
            #[cfg(feature = "control-mode")]
            control_client_limits: ControlClientLimits::default(),
            #[cfg(feature = "test-support")]
            synchronous_reap_on_supervisor_drop: false,
        })
    }

    pub(crate) fn default_timeout() -> Duration {
        DEFAULT_TIMEOUT
    }

    #[cfg(feature = "test-support")]
    pub(crate) fn prevent_server_start(mut self) -> Self {
        self.global_argv.insert(0, OsString::from("-N"));
        self.launch = self.launch.with_environment("TERM", "xterm-256color");
        self.synchronous_reap_on_supervisor_drop = true;
        self
    }

    pub(crate) fn identity(&self) -> &ServerIdentity {
        &self.identity
    }

    pub(crate) fn socket_name(&self) -> Option<&OsStr> {
        self.socket_name.as_deref()
    }

    pub(crate) fn config_file(&self) -> Option<&Path> {
        self.config_file.as_deref()
    }

    pub(crate) const fn colors(&self) -> Option<u16> {
        self.colors
    }

    pub(crate) fn executable(&self) -> &OsStr {
        self.launch.executable()
    }

    pub(crate) fn resolved_executable(&self) -> Option<PathBuf> {
        self.launch.resolved_executable()
    }

    pub(crate) const fn timeout(&self) -> Duration {
        self.timeout
    }

    #[cfg(test)]
    pub(crate) fn working_directory(&self) -> &Path {
        self.launch
            .current_dir()
            .expect("resolved Core launch context has a working directory")
    }

    pub(crate) fn global_argv(&self) -> &[OsString] {
        &self.global_argv
    }

    #[cfg(test)]
    #[allow(
        clippy::option_option,
        reason = "tests distinguish an absent action from removal and assignment"
    )]
    pub(crate) fn environment_value(&self, key: &OsStr) -> Option<Option<&OsStr>> {
        self.launch.environment_value(key)
    }
}

fn capture_config_path(
    path: &Path,
    working_directory: &Path,
) -> Result<PathBuf, ServerConfigurationErrorKind> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() || bytes.contains(&0) {
        return Err(ServerConfigurationErrorKind::InvalidConfigPath);
    }
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        Ok(working_directory.join(path))
    }
}

fn map_identity_error(error: &IdentityError) -> ServerConfigurationErrorKind {
    match error {
        IdentityError::EmptySocketPath | IdentityError::SocketPathContainsNul => {
            ServerConfigurationErrorKind::InvalidSocketPath
        }
        IdentityError::RelativeWorkingDirectory => {
            ServerConfigurationErrorKind::WorkingDirectoryUnavailable
        }
        IdentityError::ConflictingSelectors => {
            ServerConfigurationErrorKind::ConflictingSocketSelectors
        }
        IdentityError::InvalidSocketName => ServerConfigurationErrorKind::InvalidSocketName,
        IdentityError::NoSocketRoot => ServerConfigurationErrorKind::SocketRootUnavailable,
    }
}

pub(crate) struct Core {
    driver: Arc<DriverState>,
    generation: Option<crate::ServerGeneration>,
    #[cfg(test)]
    check_versions: bool,
}

struct DriverState {
    configuration: CoreConfiguration,
    executor: Arc<dyn Executor>,
    ordinary_executor: Arc<dyn Executor>,
    capabilities: OnceCell<EngineCapabilities>,
    next_request_id: Arc<AtomicU64>,
    server_version: Arc<crate::internal::support::versions::VersionCache>,
    /// The `wait-for` channels this handle has a client on, or a signal for.
    ///
    /// Shared by every clone of a [`crate::Server`], because the clients are
    /// this process's and a channel is one name on the tmux server.
    channel_waits: Arc<ChannelWaits>,
    #[cfg(feature = "control-mode")]
    persistent_clients: PersistentClients,
    /// PIDs of control clients this process itself spawned with
    /// [`Self::spawn_control`], for as long as each is still running.
    ///
    /// Shared with every [`PersistentChild`] this spawns, which removes its
    /// own entry on drop -- so this reflects processes, not connection
    /// handles, and stays correct across [`crate::control::ControlSender`]
    /// and [`crate::control::ControlEvents`] being dropped independently.
    #[cfg(feature = "control-mode")]
    control_client_pids: Arc<std::sync::Mutex<std::collections::HashSet<u32>>>,
}

impl Core {
    pub(crate) fn new(configuration: CoreConfiguration) -> Self {
        let executor = SubprocessExecutor::new(
            configuration.launch.executable().to_os_string(),
            configuration.timeout,
        )
        .with_launch_context(configuration.launch.clone())
        .with_output_limits(configuration.output_limits)
        .with_dispatch_limits(configuration.dispatch_limits);
        #[cfg(feature = "test-support")]
        let executor = executor.with_synchronous_reap_on_supervisor_drop(
            configuration.synchronous_reap_on_supervisor_drop,
        );
        Self::with_executor(configuration, Arc::new(executor))
    }

    fn with_executor(configuration: CoreConfiguration, executor: Arc<dyn Executor>) -> Self {
        let parked_limit = configuration.dispatch_limits.max_parked;
        #[cfg(feature = "control-mode")]
        let control_client_limits = configuration.control_client_limits;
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
    pub(crate) fn with_configured_test_executor(
        configuration: CoreConfiguration,
        executor: Arc<dyn Executor>,
    ) -> Self {
        Self::with_executor(configuration, executor)
    }

    pub(crate) const fn expected_generation(&self) -> Option<crate::ServerGeneration> {
        self.generation
    }

    pub(crate) fn observed_key<I>(&self, id: I) -> Result<libtmux_core::ObjectKey<I>, Error> {
        let generation = self
            .expected_generation()
            .ok_or(libtmux_core::Error::InvalidKey)?;
        Ok(libtmux_core::ObjectKey::new(
            self.configuration().identity().clone(),
            generation,
            id,
        ))
    }

    pub(crate) fn require_same_instance(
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
    pub(crate) fn bound_to(&self, expected: crate::ServerGeneration) -> Result<Self, Error> {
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
    pub(crate) fn over_control_mode(
        &self,
        sender: crate::control::ControlSender,
        capabilities: EngineCapabilities,
    ) -> Result<Self, Error> {
        let generation = sender.generation();
        let native_server = match self.native_server() {
            Some(native) => native.bound_to(generation)?,
            None => crate::Server::from_core(Arc::new(self.bound_to(generation)?)),
        };
        let executor = crate::internal::control_executor::ControlModeExecutor::new(
            sender,
            self.driver.configuration.output_limits,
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
            persistent_clients: PersistentClients::new(
                self.driver.configuration.control_client_limits,
            ),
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
    pub(crate) fn native_server(&self) -> Option<&crate::Server> {
        self.driver.executor.native_server()
    }

    #[cfg(test)]
    pub(crate) fn from_executor_for_test(executor: Arc<dyn Executor>) -> Self {
        let configuration = CoreConfiguration {
            identity: ServerIdentity::from_socket_path(PathBuf::from(
                "/tmp/libtmux-rs-test/no-such-socket",
            )),
            socket_name: None,
            config_file: None,
            colors: None,
            timeout: DEFAULT_TIMEOUT,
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

    pub(crate) async fn execute(&self, command: Command) -> Result<CommandResult, Error> {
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
        if request.is_client_diagnostic() {
            return self.driver.ordinary_executor.execute(request).await;
        }
        self.dispatch_checked(request, false).await
    }

    pub(crate) fn operation_deadline(&self) -> Option<tokio::time::Instant> {
        tokio::time::Instant::now().checked_add(self.driver.configuration.timeout)
    }

    pub(crate) async fn execute_operation(
        &self,
        arguments: Vec<OsString>,
        summary: crate::CommandSummary,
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

    pub(crate) async fn execute_guarded_observation(
        &self,
        arguments: Vec<OsString>,
        summary: crate::CommandSummary,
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
    pub(crate) fn dispatch_without_deadline(
        &self,
        command: Command,
        reservation: Arc<tokio::sync::OwnedSemaphorePermit>,
    ) -> (RequestId, crate::internal::executor::DispatchFuture) {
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
    pub(crate) fn channel_waits(&self) -> &ChannelWaits {
        &self.driver.channel_waits
    }

    pub(crate) async fn execute_chain(&self, chain: CommandChain) -> Result<CommandResult, Error> {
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
    ) -> crate::internal::executor::DispatchFuture {
        let mut request = request.for_generation(self.generation);
        let executor = &self.driver.executor;
        #[cfg(feature = "control-mode")]
        let executor = if executor.renders_control_line()
            && (!request.can_share_control()
                || !request.control_line_fits(executor.control_line_limit().unwrap_or(usize::MAX)))
        {
            &self.driver.ordinary_executor
        } else {
            executor
        };
        if let Err(error) =
            crate::internal::process::validate_request(&self.driver.configuration.launch, &request)
        {
            #[cfg(feature = "control-mode")]
            let transport = if executor.renders_control_line() {
                "control"
            } else {
                "subprocess"
            };
            #[cfg(not(feature = "control-mode"))]
            let transport = "subprocess";
            return crate::internal::executor::DispatchSpan::new(&request, transport)
                .run(async { Err(error) });
        }
        if request.parked_reservation().is_none() && request.requires_parked_admission() {
            match self.driver.channel_waits.reserve() {
                Ok(reservation) => request = request.with_parked_reservation(reservation),
                Err(error) => {
                    return crate::internal::executor::DispatchSpan::new(&request, "subprocess")
                        .run(async { Err(error) });
                }
            }
        }
        #[cfg(test)]
        if !self.check_versions {
            return executor.execute(request);
        }
        crate::internal::support::versions::dispatch(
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

    pub(crate) async fn format_version(&self) -> Result<TmuxVersion, Error> {
        #[cfg(test)]
        if !self.check_versions {
            return Ok(self.capabilities().await?.tmux_version().clone());
        }
        crate::internal::support::versions::format_version(
            &self.driver.executor,
            &self.driver.configuration,
            self.next_request_id(),
            self.next_request_id(),
            &self.driver.server_version,
        )
        .await
    }

    pub(crate) async fn format_version_until(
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

    pub(crate) async fn capabilities_until(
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

    pub(crate) async fn endpoint_version(&self) -> Result<TmuxVersion, Error> {
        #[cfg(test)]
        if !self.check_versions {
            return TmuxVersion::parse_output(
                format!("tmux {}\n", TmuxVersion::MIN_SUPPORTED).as_bytes(),
            )
            .map_err(Into::into);
        }
        crate::internal::support::versions::endpoint_version(
            &self.driver.executor,
            &self.driver.configuration,
            self.next_request_id(),
            self.next_request_id(),
            &self.driver.server_version,
        )
        .await
    }

    pub(crate) async fn kill_server(&self) -> Result<CommandResult, Error> {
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

    #[cfg(feature = "test-support")]
    pub(crate) async fn fixture_pid(&self) -> Result<CommandResult, Error> {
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

    pub(crate) async fn capabilities(&self) -> Result<&EngineCapabilities, Error> {
        self.driver
            .capabilities
            .get_or_try_init(|| self.probe_capabilities())
            .await
    }

    #[cfg(feature = "control-mode")]
    #[allow(
        clippy::too_many_lines,
        reason = "pinning and both identity probes share the attach deadline and reservation"
    )]
    pub(crate) async fn spawn_control(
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
            .with_output_limits(self.driver.configuration.output_limits)
            .with_dispatch_limits(self.driver.configuration.dispatch_limits);
            let identity = self
                .control_identity(&native, self.driver.configuration.global_argv(), session)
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
            let (reservation, carrier, executable) = tokio::task::spawn_blocking(move || {
                let carrier = super::control_socket::PinnedSocket::new(&socket)?;
                let executable = carrier.pin_executable(&launch)?;
                Ok::<_, Error>((reservation, carrier, executable))
            })
            .await
            .map_err(|_| Error::control_mode_closed())??;
            let launch = self
                .driver
                .configuration
                .launch
                .clone()
                .with_executable(executable.path());
            let pinned_native =
                SubprocessExecutor::new(executable.path(), self.driver.configuration.timeout)
                    .with_launch_context(launch.clone())
                    .with_output_limits(self.driver.configuration.output_limits)
                    .with_dispatch_limits(self.driver.configuration.dispatch_limits);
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
                return Err(Error::control_mode_closed());
            }
            TmuxVersion::parse_executable_output(executable.path(), binary.stdout())?
                .ensure_supported()?;
            let mut global_argv = carrier.arguments(self.driver.configuration.global_argv());
            let pinned = self
                .control_identity(&pinned_native, &global_argv, session)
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
                carrier.into_directory(),
                executable,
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
            .map_err(Error::from)
    }

    /// Report whether this process itself spawned the control client with
    /// this pid, and it is still running.
    ///
    /// For a caller telling a human's attached client apart from a control
    /// connection this same process opened to watch or wait on the server:
    /// [`Self::spawn_control`] is the only thing that adds an entry.
    #[cfg(feature = "control-mode")]
    pub(crate) fn owns_control_client(&self, pid: u32) -> bool {
        self.driver
            .control_client_pids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&pid)
    }

    pub(crate) async fn shutdown(&self) -> Result<(), Error> {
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

    pub(crate) fn configuration(&self) -> &CoreConfiguration {
        &self.driver.configuration
    }

    pub(crate) fn require_same_server(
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
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::process;
    use std::time::{Duration, Instant};

    use super::{BuildContext, Core, CoreConfiguration, SocketSelection};
    use crate::{Command, Error, ServerConfigurationErrorKind};
    use rustix::io::Errno;

    const CAPTURE_CHILD_ENV: &str = "LIBTMUX_RS_CAPTURE_CONTEXT_CHILD";
    const CAPTURE_CHILD_TEST: &str =
        "internal::core::tests::captured_fallback_ignores_generic_tmpdir_child";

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
        let status = process::Command::new(std::env::current_exe().expect("test executable"))
            .arg("--exact")
            .arg(CAPTURE_CHILD_TEST)
            .arg("--nocapture")
            .env(CAPTURE_CHILD_ENV, "1")
            .env("TMPDIR", directory.path())
            .status()
            .expect("capture helper starts");
        assert!(status.success(), "capture helper succeeds");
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
        use std::os::unix::ffi::OsStrExt as _;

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
            .execute(crate::command::CommandRequest::with_global_argv(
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
