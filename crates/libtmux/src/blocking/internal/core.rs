use std::ffi::OsString;
use std::path::Path;
#[cfg(feature = "control-mode")]
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use libtmux_core::driver::{ProcessStatus, RequestId, feature_policy};
use libtmux_core::{
    Command, CommandChain, EngineCapabilities, ObjectKey, ServerGeneration, TmuxVersion,
};

use crate::blocking::{ActiveRequest, CommandResult, ObjectError, RequestOptions, supervisor};

use super::channel_waits::ChannelWaits;

pub(in crate::blocking) use super::configuration::{
    BuildContext, CoreConfiguration, SocketSelection,
};

#[derive(Clone, Debug)]
pub(in crate::blocking) struct Core {
    pub(in crate::blocking) config: CoreConfiguration,
    pub(in crate::blocking) children: supervisor::Children,
    generation: Option<ServerGeneration>,
    ids: Arc<AtomicU64>,
    capabilities: Arc<OnceLock<EngineCapabilities>>,
    channel_waits: Arc<ChannelWaits>,
    #[cfg(feature = "control-mode")]
    pub(in crate::blocking) control_pids: Arc<std::sync::Mutex<std::collections::HashSet<u32>>>,
    #[cfg(feature = "control-mode")]
    pub(in crate::blocking) control_clients: Arc<crate::blocking::control::clients::Clients>,
    #[cfg(feature = "control-mode")]
    pub(in crate::blocking) control: Option<crate::blocking::control::ControlSender>,
    #[cfg(feature = "control-mode")]
    pub(in crate::blocking) native_source: Option<Arc<Self>>,
}

impl Core {
    pub(in crate::blocking) fn new(config: CoreConfiguration) -> Self {
        let children = supervisor::Children::with_limits(config.dispatch_limits());
        #[cfg(feature = "control-mode")]
        let children = children.with_control_client_limits(config.control_client_limits());
        Self {
            config,
            children,
            generation: None,
            ids: Arc::new(AtomicU64::new(1)),
            capabilities: Arc::default(),
            channel_waits: Arc::default(),
            #[cfg(feature = "control-mode")]
            control_pids: Arc::default(),
            #[cfg(feature = "control-mode")]
            control_clients: Arc::default(),
            #[cfg(feature = "control-mode")]
            control: None,
            #[cfg(feature = "control-mode")]
            native_source: None,
        }
    }

    pub(in crate::blocking) fn set_executable(&mut self, executable: OsString) {
        self.config.launch.executable = executable;
        self.capabilities = Arc::default();
    }

    #[cfg(feature = "control-mode")]
    pub(in crate::blocking) fn pinned(
        &self,
        socket: PathBuf,
        executable: &std::ffi::OsStr,
        arg0: &std::ffi::OsStr,
    ) -> Self {
        let mut pinned = self.clone();
        pinned.config.pin(socket);
        pinned.config.launch = pinned
            .config
            .launch
            .with_pinned_executable(executable, arg0);
        pinned.capabilities = Arc::default();
        pinned
    }

    pub(in crate::blocking) fn configuration(&self) -> &CoreConfiguration {
        &self.config
    }

    pub(in crate::blocking) fn weak_channel_waits(&self) -> std::sync::Weak<ChannelWaits> {
        Arc::downgrade(&self.channel_waits)
    }

    pub(in crate::blocking) fn channel_waits(&self) -> &ChannelWaits {
        &self.channel_waits
    }

    pub(in crate::blocking) fn shutdown(&self) -> Result<(), ObjectError> {
        let parked = self.channel_waits.shutdown();
        #[cfg(feature = "control-mode")]
        let persistent = self.control_clients.shutdown();
        #[cfg(not(feature = "control-mode"))]
        let persistent = Ok(());
        let ordinary = self.children.shutdown().map_err(Into::into);
        ObjectError::after_cleanup(ObjectError::after_cleanup(parked, persistent), ordinary)
    }

    #[cfg(feature = "control-mode")]
    pub(in crate::blocking) fn owns_control_client(&self, pid: u32) -> bool {
        self.control_pids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&pid)
    }

    pub(in crate::blocking) fn socket_path(&self) -> &Path {
        self.config.identity.socket_path()
    }

    pub(in crate::blocking) fn bound_to(
        &self,
        expected: ServerGeneration,
    ) -> Result<Self, ObjectError> {
        self.bind_generation(expected)
            .map_err(|found| ObjectError::ServerGenerationChanged { expected, found })
    }

    pub(in crate::blocking) fn bind_generation(
        &self,
        expected: ServerGeneration,
    ) -> Result<Self, ServerGeneration> {
        if let Some(found) = self.generation {
            if expected != found {
                return Err(found);
            }
        }
        Ok(Self {
            generation: Some(expected),
            ..self.clone()
        })
    }

    pub(in crate::blocking) fn expected_generation(&self) -> Option<ServerGeneration> {
        self.generation
    }

    pub(in crate::blocking) fn observed_key<I>(&self, id: I) -> Result<ObjectKey<I>, ObjectError> {
        let generation = self.generation.ok_or(libtmux_core::Error::InvalidKey)?;
        Ok(ObjectKey::new(self.config.identity.clone(), generation, id))
    }

    pub(in crate::blocking) fn require_same_instance(
        &self,
        other: &Self,
        operation: &'static str,
    ) -> Result<(), ObjectError> {
        if self.config.identity != other.config.identity {
            return Err(ObjectError::server_mismatch(operation));
        }
        let expected = self.generation.ok_or(libtmux_core::Error::InvalidKey)?;
        let found = other.generation.ok_or(libtmux_core::Error::InvalidKey)?;
        if expected != found {
            return Err(ObjectError::ServerGenerationChanged { expected, found });
        }
        Ok(())
    }

    pub(in crate::blocking) fn operation_deadline(&self) -> Option<Instant> {
        Instant::now().checked_add(self.config.timeout)
    }

    pub(in crate::blocking) fn request(
        &self,
        deadline: Option<Instant>,
    ) -> Result<ActiveRequest, libtmux_core::Error> {
        RequestOptions::default().start(deadline, self.config.output_limits())
    }

    pub(in crate::blocking) fn format_version_until(
        &self,
        deadline: Option<Instant>,
    ) -> Result<TmuxVersion, ObjectError> {
        let (version, _) = self.qualified_version(&self.request(deadline)?, false)?;
        Ok(version)
    }
    pub(in crate::blocking) fn format_version(&self) -> Result<TmuxVersion, ObjectError> {
        self.format_version_until(self.operation_deadline())
    }

    pub(in crate::blocking) fn key_locale_version(
        &self,
    ) -> Result<Option<TmuxVersion>, ObjectError> {
        #[cfg(feature = "control-mode")]
        if self.control.is_some() {
            return Ok(None);
        }
        let version = self.format_version()?;
        Ok(version.needs_key_locale_probe().then_some(version))
    }

    pub(in crate::blocking) fn discover_daemon_version(
        &self,
    ) -> Result<Option<TmuxVersion>, ObjectError> {
        let id = self.next_request_id();
        let options = self.request(self.operation_deadline())?;
        let probe =
            libtmux_core::OrdinaryVersionProbe::new(crate::blocking::fresh_nonce(&options)?);
        let command = probe.query_command();
        let summary = command.summary();

        #[cfg(feature = "control-mode")]
        if let Some(sender) = &self.control {
            let result = self
                .execute_control(&CommandChain::new(command), &options, id, summary)?
                .ok_or_else(ObjectError::control_mode_unrepresentable)?;
            return probe.decode_query(&result, self.socket_path(), Some(sender.version()));
        }

        let mut args = vec!["-N".into()];
        command.extend_argv(&mut args);
        let result = self.collect_command(id, summary, args, options)?;
        probe.decode_query(&result, self.socket_path(), None)
    }

    pub(in crate::blocking) fn capabilities_until(
        &self,
        deadline: Option<Instant>,
    ) -> Result<&EngineCapabilities, ObjectError> {
        let options = self.request(deadline)?;
        supervisor::check_before_spawn(&options)?;
        #[cfg(feature = "control-mode")]
        if self.control.is_some() {
            self.children.ensure_open()?;
        }
        if let Some(caps) = self.capabilities.get() {
            return Ok(caps);
        }
        let (output, late) = self.output(["-V"], options, None)?;
        if late {
            return Err(libtmux_core::Error::Deadline.into());
        }
        if !output.status.success() {
            return Err(ObjectError::from_invalid_version_output(
                output.stdout.len(),
            ));
        }
        let version =
            TmuxVersion::parse_executable_output(self.config.executable(), &output.stdout)?;
        version.ensure_supported()?;
        Ok(self
            .capabilities
            .get_or_init(|| EngineCapabilities::from_tmux_version(version)))
    }
    pub(in crate::blocking) fn capabilities(&self) -> Result<&EngineCapabilities, ObjectError> {
        self.capabilities_until(self.operation_deadline())
    }

    pub(in crate::blocking) fn next_request_id(&self) -> RequestId {
        RequestId::new(self.ids.fetch_add(1, Ordering::Relaxed))
    }

    pub(in crate::blocking) fn execute(
        &self,
        command: Command,
    ) -> Result<CommandResult, ObjectError> {
        self.execute_chain(CommandChain::new(command))
    }

    pub(in crate::blocking) fn execute_chain(
        &self,
        chain: CommandChain,
    ) -> Result<CommandResult, ObjectError> {
        self.run_chain(chain, None)
    }

    pub(super) fn execute_listing(
        &self,
        listing: super::listing::Listing,
    ) -> Result<CommandResult, ObjectError> {
        self.run_chain(CommandChain::new(listing.into_command()), self.generation)
    }

    pub(in crate::blocking) fn execute_guarded(
        &self,
        command: Command,
    ) -> Result<CommandResult, ObjectError> {
        self.run_chain(CommandChain::new(command), self.generation)
    }

    fn run_chain(
        &self,
        chain: CommandChain,
        listing_generation: Option<ServerGeneration>,
    ) -> Result<CommandResult, ObjectError> {
        let deadline = self.operation_deadline();
        let id = self.next_request_id();
        let summary = chain.summary();
        let options = self
            .request(deadline)
            .map_err(|error| self.command_error(id, &summary, error, true))?;
        let launcher = self.config.command();
        let globals = launcher.get_args();
        let first = globals.len();
        let words = chain.commands().flat_map(Command::logical_words);
        libtmux_core::driver::validate_argv(
            id,
            launcher.get_program(),
            globals.chain(words),
            first,
        )?;
        if let Some(flag) = chain.client_diagnostic() {
            return self.collect_command(id, summary, vec![flag.to_owned()], options);
        }
        #[cfg(feature = "control-mode")]
        let checked = self.control.as_ref().map(|sender| sender.version().clone());
        #[cfg(not(feature = "control-mode"))]
        let checked: Option<TmuxVersion> = None;
        let version = match checked {
            Some(version) => version,
            None => {
                self.qualified_version(&options, self.generation.is_none())
                    .map_err(|error| self.command_error(id, &summary, error, true))?
                    .0
            }
        };
        for member in chain.commands() {
            feature_policy::require_command(member, &version)?;
        }
        #[cfg(feature = "control-mode")]
        if let Some(result) = self.execute_control(&chain, &options, id, summary.clone())? {
            return Ok(result);
        }
        if let Some(expected) = listing_generation {
            let probe =
                libtmux_core::OrdinaryGenerationProbe::new(crate::blocking::fresh_nonce(&options)?);
            let (args, _) = chain.into_argv(&["-N".into()]);
            let guarded = probe.guard_read(expected, &version.fence_ordinary_argv(args))?;
            let result = self.collect_command(id, summary, guarded, options)?;
            probe.check_read(expected, &result, false)?;
            return Ok(result);
        }
        let mut prefix = Vec::new();
        if let Some(generation) = self.generation {
            prefix.push("-N".into());
            generation.queue_guard().extend_argv(&mut prefix);
            prefix.push(";".into());
        }
        let (args, _) = chain.into_argv(&prefix);
        self.collect_command(id, summary, version.fence_ordinary_argv(args), options)
    }

    fn command_error(
        &self,
        id: RequestId,
        summary: &libtmux_core::CommandSummary,
        error: libtmux_core::Error,
        before_dispatch: bool,
    ) -> ObjectError {
        use libtmux_core::Error;
        match error {
            Error::Busy { limit } => ObjectError::from_overloaded(id.get(), summary.clone(), limit),
            Error::Closed => ObjectError::executor_shutdown(id.get(), summary.clone()),
            Error::BeforeSpawn => {
                ObjectError::timeout_before_dispatch(id.get(), summary.clone(), self.config.timeout)
            }
            Error::Deadline if before_dispatch => {
                ObjectError::timeout_before_dispatch(id.get(), summary.clone(), self.config.timeout)
            }
            Error::Deadline => ObjectError::timeout(id.get(), summary.clone(), self.config.timeout),
            Error::CleanupPending(source) => ObjectError::OperationCleanupPending {
                source: Box::new(self.command_error(id, summary, *source, before_dispatch)),
            },
            other if before_dispatch => crate::blocking::before_submission(other).into(),
            other => other.into(),
        }
    }

    fn collect_command(
        &self,
        id: RequestId,
        summary: libtmux_core::CommandSummary,
        args: Vec<OsString>,
        options: ActiveRequest,
    ) -> Result<CommandResult, ObjectError> {
        let (result, late) = self
            .output(args, options, None)
            .map_err(|error| self.command_error(id, &summary, error, false))?;
        if late {
            return Err(ObjectError::timeout(id.get(), summary, self.config.timeout));
        }
        Ok(CommandResult::new(
            id,
            summary,
            ProcessStatus::from_exit_status(result.status),
            result.stdout,
            result.stderr,
        ))
    }
}
