use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use libtmux_core::driver::{ProcessStatus, RequestId, feature_policy};
use libtmux_core::{
    Command, CommandChain, EngineCapabilities, ObjectKey, ServerGeneration, ServerIdentity,
    TmuxVersion,
};

use crate::{
    ActiveRequest, CommandResult, ObjectError, RequestOptions, RequestTimeout, supervisor,
};

use super::channel_waits::ChannelWaits;

#[derive(Clone, Debug)]
pub(crate) struct CoreConfiguration {
    identity: ServerIdentity,
    pub(crate) executable: OsString,
    cwd: PathBuf,
    path: Option<OsString>,
    pub(crate) config_file: Option<PathBuf>,
    pub(crate) colors: Option<u16>,
    pub(crate) socket_name: Option<OsString>,
    pub(crate) timeout: Duration,
}

impl CoreConfiguration {
    pub(crate) fn explicit(socket: PathBuf) -> std::io::Result<Self> {
        Ok(Self {
            identity: ServerIdentity::from_socket_path(socket),
            executable: "tmux".into(),
            cwd: std::env::current_dir()?,
            path: std::env::var_os("PATH"),
            config_file: None,
            colors: None,
            socket_name: None,
            timeout: Duration::from_secs(5),
        })
    }

    pub(crate) fn identity(&self) -> &ServerIdentity {
        &self.identity
    }

    pub(crate) fn resolved_executable(&self) -> Option<PathBuf> {
        let exe = Path::new(&self.executable);
        let runnable = |candidate: &Path| {
            candidate
                .metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        };
        if exe.components().count() > 1 || exe.is_absolute() {
            let full = self.cwd.join(exe);
            return runnable(&full).then_some(full);
        }
        std::env::split_paths(self.path.as_ref()?)
            .map(|dir| self.cwd.join(dir).join(exe))
            .find(|candidate| runnable(candidate))
    }

    pub(crate) fn command(&self) -> std::process::Command {
        let mut cmd = std::process::Command::new(&self.executable);
        cmd.current_dir(&self.cwd)
            .arg("-S")
            .arg(self.identity.socket_path())
            .arg("-u");
        if let Some(config) = &self.config_file {
            cmd.arg("-f").arg(config);
        }
        if self.colors == Some(256) {
            cmd.arg("-2");
        }
        if let Some(path) = &self.path {
            cmd.env("PATH", path);
        } else {
            cmd.env_remove("PATH");
        }
        for name in ["TMUX", "TMUX_PANE", "LIBTMUX_SOCKET", "LIBTMUX_SOCKET_PATH"] {
            cmd.env_remove(name);
        }
        cmd
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Core {
    pub(crate) config: CoreConfiguration,
    pub(crate) children: supervisor::Children,
    generation: Option<ServerGeneration>,
    ids: Arc<AtomicU64>,
    capabilities: Arc<OnceLock<EngineCapabilities>>,
    channel_waits: Arc<ChannelWaits>,
}

impl Core {
    pub(crate) fn new(config: CoreConfiguration) -> Self {
        Self {
            config,
            children: supervisor::Children::default(),
            generation: None,
            ids: Arc::new(AtomicU64::new(1)),
            capabilities: Arc::default(),
            channel_waits: Arc::default(),
        }
    }

    pub(crate) fn set_executable(&mut self, executable: OsString) {
        self.config.executable = executable;
        self.capabilities = Arc::default();
    }

    #[cfg(feature = "control-mode")]
    pub(crate) fn pinned(&self, socket: PathBuf, executable: &std::ffi::OsStr) -> Self {
        let mut pinned = self.clone();
        pinned.config.identity = ServerIdentity::from_socket_path(socket);
        pinned.set_executable(executable.to_owned());
        pinned
    }

    pub(crate) fn configuration(&self) -> &CoreConfiguration {
        &self.config
    }

    pub(crate) fn channel_waits(&self) -> &ChannelWaits {
        &self.channel_waits
    }

    pub(crate) fn socket_path(&self) -> &Path {
        self.config.identity.socket_path()
    }

    pub(crate) fn bound_to(&self, expected: ServerGeneration) -> Result<Self, ObjectError> {
        if let Some(found) = self.generation {
            if expected != found {
                return Err(ObjectError::ServerGenerationChanged { expected, found });
            }
        }
        Ok(Self {
            generation: Some(expected),
            ..self.clone()
        })
    }

    pub(crate) fn expected_generation(&self) -> Option<ServerGeneration> {
        self.generation
    }

    pub(crate) fn observed_key<I>(&self, id: I) -> Result<ObjectKey<I>, ObjectError> {
        let generation = self.generation.ok_or(libtmux_core::Error::InvalidKey)?;
        Ok(ObjectKey::new(self.config.identity.clone(), generation, id))
    }

    pub(crate) fn require_same_instance(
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

    pub(crate) fn operation_deadline(&self) -> Option<Instant> {
        Instant::now().checked_add(self.config.timeout)
    }

    pub(crate) fn request(
        &self,
        deadline: Option<Instant>,
    ) -> Result<ActiveRequest, libtmux_core::Error> {
        RequestOptions {
            timeout: deadline.map_or(
                RequestTimeout::After(self.config.timeout),
                RequestTimeout::At,
            ),
            ..RequestOptions::default()
        }
        .start()
    }

    pub(crate) fn format_version_until(
        &self,
        deadline: Option<Instant>,
    ) -> Result<TmuxVersion, ObjectError> {
        let (version, _) = self.qualified_version(&self.request(deadline)?, false)?;
        Ok(version)
    }
    pub(crate) fn format_version(&self) -> Result<TmuxVersion, ObjectError> {
        self.format_version_until(self.operation_deadline())
    }

    pub(crate) fn capabilities_until(
        &self,
        deadline: Option<Instant>,
    ) -> Result<&EngineCapabilities, ObjectError> {
        let options = self.request(deadline)?;
        supervisor::check_before_spawn(&options)?;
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
            TmuxVersion::parse_executable_output(&self.config.executable, &output.stdout)?;
        version.ensure_supported()?;
        Ok(self
            .capabilities
            .get_or_init(|| EngineCapabilities::from_tmux_version(version)))
    }
    pub(crate) fn capabilities(&self) -> Result<&EngineCapabilities, ObjectError> {
        self.capabilities_until(self.operation_deadline())
    }

    pub(crate) fn next_request_id(&self) -> RequestId {
        RequestId::new(self.ids.fetch_add(1, Ordering::Relaxed))
    }

    pub(crate) fn execute(&self, command: Command) -> Result<CommandResult, ObjectError> {
        self.execute_chain(CommandChain::new(command))
    }

    pub(crate) fn execute_chain(&self, chain: CommandChain) -> Result<CommandResult, ObjectError> {
        let options = self.request(self.operation_deadline())?;
        let id = self.next_request_id();
        let summary = chain.summary();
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
        let mut words = chain.commands().flat_map(Command::logical_words);
        if let (Some(flag), None) = (words.next(), words.next()) {
            if flag == "-V" || flag == "-h" {
                return self.collect_command(id, summary, vec![flag.to_owned()], options);
            }
        }
        let (version, _) = self
            .qualified_version(&options, self.generation.is_none())
            .map_err(crate::before_submission)?;
        for member in chain.commands() {
            if let Some((name, floor)) = member.version_requirement() {
                version.require(name, floor)?;
            }
            for &(name, broken, fixed) in member.refused_intervals() {
                feature_policy::refuse_interval(&version, name, broken, fixed)?;
            }
            let words: Vec<_> = member.logical_words().collect();
            feature_policy::require(&words, &version)?;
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

    fn collect_command(
        &self,
        id: RequestId,
        summary: libtmux_core::CommandSummary,
        args: Vec<OsString>,
        options: ActiveRequest,
    ) -> Result<CommandResult, ObjectError> {
        let (result, late) = self.output(args, options, None)?;
        if late {
            return Err(libtmux_core::Error::Deadline.into());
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
